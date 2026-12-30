use anyhow::{Context, Result, bail, ensure};
use librqbit::{limits::LimitsConfig, spawn_utils::BlockingSpawner, *};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::OsString,
    fs,
    io::{BufWriter, ErrorKind, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub type Job = Arc<ManagedTorrent>;

pub struct Session {
    inner: Arc<librqbit::Session>,
    add_lock: tokio::sync::Mutex<()>,
}

impl Session {
    pub async fn new_with_opts(folder: PathBuf, opts: SessionOptions) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            inner: librqbit::Session::new_with_opts(folder, opts).await?,
            add_lock: tokio::sync::Mutex::new(()),
        }))
    }
}

impl std::ops::Deref for Session {
    type Target = Arc<librqbit::Session>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// GTK owns the session between restore and process exit. Once it hands a
/// clone to a task, keep the full shutdown grace even if the list later looks
/// idle. For example, delete removes the last handle before flushing JSON.
pub struct UiSession {
    session: Arc<Session>,
    needs_grace: std::cell::Cell<bool>,
}

impl UiSession {
    pub fn new(session: Arc<Session>, upnp: bool) -> Self {
        Self {
            session,
            needs_grace: std::cell::Cell::new(upnp),
        }
    }

    pub fn require_grace(&self) {
        self.needs_grace.set(true);
    }

    pub fn for_task(&self) -> Arc<Session> {
        self.require_grace();
        self.session.clone()
    }

    /// Only after GTK stops dispatching work and immediately before runtime
    /// shutdown. A paused flag alone can still mean an ongoing initial check.
    pub async fn stop_for_exit(&self) {
        if !self.needs_grace.get()
            && self.with_torrents(|jobs| {
                jobs.map(|(_, h)| h)
                    .all(|h| h.with_state(|s| matches!(s, ManagedTorrentState::Paused(_))))
            })
        {
            self.cancellation_token().cancel();
        } else {
            self.stop().await;
        }
    }
}

impl std::ops::Deref for UiSession {
    type Target = Session;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

pub const PUBLIC_TRACKER: &str = "udp://tracker.opentrackr.org:1337/announce";

pub fn can_add_public_tracker(h: &ManagedTorrent) -> bool {
    h.with_metadata(|m| !m.info.info().private).unwrap_or(false)
        && !h
            .shared()
            .trackers
            .iter()
            .any(|url| url.as_str() == PUBLIC_TRACKER)
}

pub fn use_public_tracker(h: &ManagedTorrent, enabled: bool) -> Result<()> {
    let url = enabled
        .then(|| url::Url::parse(PUBLIC_TRACKER))
        .transpose()?;
    h.set_extra_tracker(url)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub folder: PathBuf,
    pub sidebar: bool,
    pub down: u32,
    pub up: u32,
    pub port: u16,
    pub peers: usize,
    pub dht: bool,
    pub lan: bool,
    pub upnp: bool,
    pub utp: bool,
    pub interface: String,
    pub tags: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub opentrackr: BTreeSet<String>,
    pub slots: usize,
    pub queue: Vec<String>,
    pub watch: String,
    pub scheduled: bool,
    pub start: u8,
    pub end: u8,
    pub alt_down: u32,
    pub alt_up: u32,
}
impl Default for Config {
    fn default() -> Self {
        let user = directories::UserDirs::new().unwrap();
        Self {
            folder: user
                .download_dir()
                .map(Path::to_owned)
                .unwrap_or_else(|| user.home_dir().join("Downloads")),
            sidebar: true,
            down: 0,
            up: 0,
            port: 0,
            peers: 250,
            dht: true,
            lan: true,
            utp: true,
            upnp: false,
            interface: String::new(),
            tags: Default::default(),
            opentrackr: BTreeSet::new(),
            slots: 0,
            queue: vec![],
            watch: String::new(),
            scheduled: false,
            start: 8,
            end: 18,
            alt_down: 4096,
            alt_up: 1024,
        }
    }
}
#[cfg(test)]
pub static STORE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
#[cfg(test)]
fn data() -> PathBuf {
    STORE
        .get()
        .expect("tests must use a temporary settings directory")
        .clone()
}
#[cfg(not(test))]
pub fn data() -> PathBuf {
    directories::BaseDirs::new()
        .unwrap()
        .data_local_dir()
        .join("flow")
}
impl Config {
    pub fn load() -> Result<Self> {
        match fs::read(data().join("settings.json")) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save(&self) -> Result<()> {
        let dir = data();
        fs::create_dir_all(&dir)?;
        let f = tempfile::NamedTempFile::new_in(&dir)?;
        {
            let mut writer = BufWriter::new(f.as_file());
            serde_json::to_writer_pretty(&mut writer, self)?;
            writer.flush()?;
        }
        f.as_file().sync_all()?;
        f.persist(dir.join("settings.json"))?;
        Ok(())
    }
    pub fn has_slot(&self, session: &Session) -> bool {
        self.slots == 0
            || session.with_torrents(|jobs| {
                jobs.filter(|(_, h)| {
                    !h.is_paused()
                        && h.with_state(|state| match state {
                            ManagedTorrentState::Initializing(_) => true,
                            ManagedTorrentState::Live(live) => {
                                !live.get_hns().is_some_and(|p| p.finished())
                            }
                            _ => false,
                        })
                })
                .nth(self.slots - 1)
                .is_none()
            })
    }
    pub fn limits(&self) -> LimitsConfig {
        self.limits_at(gtk::glib::DateTime::now_local().map_or(0, |t| t.hour() as u8))
    }
    fn limits_at(&self, hour: u8) -> LimitsConfig {
        let scheduled = self.scheduled
            && if self.start < self.end {
                (self.start..self.end).contains(&hour)
            } else {
                hour >= self.start || hour < self.end
            };
        let (down, up) = if scheduled {
            (self.alt_down, self.alt_up)
        } else {
            (self.down, self.up)
        };
        let rate = |n: u32| {
            NonZeroU32::new(n.saturating_mul(1024)).map(|v| v.max(NonZeroU32::new(16384).unwrap()))
        };
        LimitsConfig {
            download_bps: rate(down),
            upload_bps: rate(up),
        }
    }
    fn connections() -> ConnectionOptions {
        ConnectionOptions {
            peer_opts: Some(PeerConnectionOptions {
                // The engine starts at 500 blocks and scales up only when
                // the peer advertises a larger queue and delivers fast enough.
                max_request_window: Some(1024),
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    pub async fn start(&self) -> Result<Arc<Session>> {
        let mut listen = ListenerOptions::default();
        listen.listen_addr.set_port(self.port);
        listen.enable_upnp_port_forwarding = self.upnp;
        if self.utp {
            listen.mode = ListenerMode::TcpAndUtp
        }
        let session = Session::new_with_opts(
            self.folder.clone(),
            SessionOptions {
                persistence: Some(SessionPersistenceConfig::Json {
                    folder: Some(data().join("session")),
                }),
                fastresume: true,
                listen: Some(listen),
                connect: Some(Self::connections()),
                dht: self.dht.then_some(DhtSessionConfig {
                    bootstrap_addrs: Some(
                        [
                            "dht.transmissionbt.com:6881",
                            "dht.libtorrent.org:25401",
                            "router.bittorrent.com:6881",
                            "router.utorrent.com:6881",
                        ]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                    ),
                    port: None,
                    persistence: Some(dht::DhtPersistenceConfig {
                        dump_interval: Some(Duration::from_secs(30)),
                        config_filename: Some(data().join("dht.json")),
                    }),
                }),
                disable_local_service_discovery: !self.lan,
                peer_limit: Some(self.peers.max(1)),
                bind_device_name: (!self.interface.is_empty()).then(|| self.interface.clone()),
                ratelimits: self.limits(),
                client_name_and_version: Some("Flow/0.1".into()),
                ..Default::default()
            },
        )
        .await?;
        if !self.opentrackr.is_empty() {
            for h in jobs(&session) {
                if self.opentrackr.contains(&h.info_hash().as_string())
                    && can_add_public_tracker(&h)
                {
                    use_public_tracker(&h, true)?;
                }
            }
        }
        Ok(session)
    }
}
pub fn responsive_nodes(session: &Session) -> Option<(usize, usize)> {
    session.get_dht().map(|dht| dht.responsive_nodes())
}
pub fn jobs(s: &Session) -> Vec<Job> {
    s.with_torrents(|it| it.map(|(_, h)| h.clone()).collect())
}

/// Dashboard snapshot without copying per-file progress under the torrent lock.
pub fn summary_stats(h: &ManagedTorrent) -> TorrentStats {
    h.stats_without_file_progress()
}
pub fn is_magnet(s: &str) -> bool {
    s.starts_with("magnet:") || (s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn peer_hints(s: &str) -> Vec<std::net::SocketAddr> {
    if !s.starts_with("magnet:") {
        return vec![];
    }
    url::Url::parse(s)
        .map(|u| {
            u.query_pairs()
                .filter(|(k, _)| k == "x.pe")
                .filter_map(|(_, v)| v.parse().ok())
                .take(32)
                .collect()
        })
        .unwrap_or_default()
}
pub async fn inspect(s: Arc<Session>, source: String) -> Result<ListOnlyResponse> {
    let hints = peer_hints(&source);
    let magnet = is_magnet(&source);
    let input = if magnet || source.starts_with("https://") || source.starts_with("http://") {
        AddTorrent::from_url(source)
    } else {
        let bytes = tokio::task::spawn_blocking(move || -> Result<_> {
            ensure!(
                Path::new(&source).is_file(),
                "Select a torrent file or enter a magnet link"
            );
            Ok(fs::read(source)?)
        })
        .await??;
        AddTorrent::from_bytes(bytes)
    };
    let timeout_message = if magnet {
        "No peer supplied metadata within 2 minutes. Try again later, add a tracker from the publisher, or open a .torrent file."
    } else {
        "The source did not respond within 2 minutes."
    };
    let response = tokio::time::timeout(
        Duration::from_secs(120),
        s.add_torrent(
            input,
            Some(AddTorrentOptions {
                list_only: true,
                initial_peers: Some(hints),
                ..Default::default()
            }),
        ),
    )
    .await
    .context(timeout_message)??;
    match response {
        AddTorrentResponse::ListOnly(r) => Ok(r),
        _ => bail!("Already in the transfer list"),
    }
}
pub fn default_destination(mut folder: PathBuf, meta: &ListOnlyResponse) -> PathBuf {
    if meta.info.iter_file_details().nth(1).is_some()
        && let Some(part) = meta.output_folder.file_name()
    {
        folder.push(part);
    }
    folder
}

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[cfg(unix)]
type FileIdentity = (u64, u64);
#[cfg(windows)]
type FileIdentity = same_file::Handle;

#[cfg(unix)]
fn file_identity(_: &Path, m: &fs::Metadata) -> std::io::Result<FileIdentity> {
    Ok((m.dev(), m.ino()))
}

#[cfg(windows)]
fn file_identity(path: &Path, _: &fs::Metadata) -> std::io::Result<FileIdentity> {
    same_file::Handle::from_path(path)
}

#[derive(Default)]
struct DestinationPaths {
    paths: HashSet<PathBuf>,
    reused: HashSet<FileIdentity>,
    names: HashSet<OsString>,
    hard_links: bool,
}

impl DestinationPaths {
    fn reuses(&self, folder: &Path, file: &Path) -> bool {
        // Directory aliases preserve the basename. Only hard links can give
        // a reused file another name, so avoid probing unrelated files.
        if !self.hard_links && !file.file_name().is_some_and(|n| self.names.contains(n)) {
            return false;
        }
        let path = folder.join(file);
        path.metadata()
            .and_then(|m| file_identity(&path, &m))
            .is_ok_and(|id| self.reused.contains(&id))
    }
}

fn destination_paths(r: &ListOnlyResponse, folder: &Path, reuse: bool) -> Result<DestinationPaths> {
    let files = r.info.iter_file_details();
    let mut dest = DestinationPaths {
        paths: HashSet::with_capacity(files.size_hint().0),
        ..Default::default()
    };
    for f in files {
        let path = f.filename.to_pathbuf();
        let mut p = folder.to_owned();
        let mut components = path.components().peekable();
        while let Some(c) = components.next() {
            ensure!(
                matches!(c, std::path::Component::Normal(_)),
                "Invalid file path"
            );
            p.push(c);
            match p.symlink_metadata() {
                Ok(meta) => {
                    ensure!(!meta.is_symlink(), "Refusing to write through a symlink");
                    if components.peek().is_none() {
                        ensure!(
                            reuse,
                            "{} already exists. Enable rechecking to reuse existing data.",
                            p.display()
                        );
                        ensure!(
                            meta.is_file(),
                            "Cannot reuse {} as a regular file",
                            p.display()
                        );
                        ensure!(
                            dest.reused.insert(file_identity(&p, &meta)?),
                            "Duplicate file path"
                        );
                        dest.names.insert(c.as_os_str().to_owned());
                        #[cfg(unix)]
                        {
                            dest.hard_links |= meta.nlink() > 1;
                        }
                        #[cfg(windows)]
                        {
                            dest.hard_links = true;
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("Checking {}", p.display())),
            }
        }
        ensure!(dest.paths.insert(p), "Duplicate file path");
    }
    Ok(dest)
}

fn prepare_destination(
    s: &Session,
    r: &ListOnlyResponse,
    folder: &Path,
    reuse: bool,
    checked: Option<DestinationPaths>,
) -> Result<()> {
    ensure!(s.get(r.info_hash.into()).is_none(), "Torrent already added");
    let dest = match checked {
        Some(paths) => paths,
        None => destination_paths(r, folder, reuse)?,
    };
    for h in jobs(s) {
        let other = h.output_folder();
        let overlapping = other.starts_with(folder) || folder.starts_with(other);
        if !overlapping && dest.reused.is_empty() {
            continue;
        }
        if let Some(m) = h.metadata.load().as_ref() {
            for file in &m.file_infos {
                let name = &file.relative_filename;
                if (overlapping && dest.paths.contains(&other.join(name)))
                    || (!dest.reused.is_empty() && dest.reuses(other, name))
                {
                    bail!("Another transfer uses this path");
                }
            }
        }
    }
    fs::create_dir_all(folder)?;
    Ok(())
}

pub async fn add(
    s: Arc<Session>,
    r: Arc<ListOnlyResponse>,
    folder: PathBuf,
    files: Vec<usize>,
    paused: bool,
    reuse: bool,
) -> Result<Job> {
    ensure!(folder.is_absolute(), "Choose an absolute destination path");
    ensure!(!files.is_empty(), "Select at least one file");
    // Probe new top-level files concurrently. librqbit opens them with
    // create_new. For reuse or nested paths, keep symlink checks after the
    // wait so they don't go stale while other transfers commit.
    let checked = if reuse {
        None
    } else {
        let r = r.clone();
        let folder = folder.clone();
        tokio::task::spawn_blocking(move || {
            if r.info
                .iter_file_details()
                .any(|f| f.filename.to_pathbuf().components().count() > 1)
            {
                return Ok(None);
            }
            destination_paths(&r, &folder, false).map(Some)
        })
        .await??
    };

    // librqbit 9.1's JSON store chooses max(id) + 1 without reserving it.
    // Check session conflicts under the same lock as the persisted add.
    let _guard = s.add_lock.lock().await;
    let session = s.clone();
    let (r, folder) = tokio::task::spawn_blocking(move || {
        prepare_destination(&session, &r, &folder, reuse, checked)?;
        Ok::<_, anyhow::Error>((r, folder))
    })
    .await??;
    // Keep full selections unrestricted to avoid storing and indexing every file ID.
    let all = files
        .iter()
        .copied()
        .eq(0..r.info.iter_file_details().count());
    let opts = AddTorrentOptions {
        output_folder: Some(folder.to_str().context("Invalid folder")?.into()),
        only_files: (!all).then_some(files),
        overwrite: reuse,
        initial_peers: Some(r.seen_peers.clone()),
        paused,
        ..Default::default()
    };
    match s
        .add_torrent(AddTorrent::from_bytes(r.torrent_bytes.clone()), Some(opts))
        .await?
    {
        AddTorrentResponse::Added(_, h) => Ok(h),
        _ => bail!("Already added"),
    }
}
pub async fn create(path: PathBuf, out: PathBuf, trackers: Vec<String>) -> Result<()> {
    ensure!(
        path.is_file() || path.is_dir(),
        "Choose a file or directory"
    );
    for t in &trackers {
        ensure!(
            matches!(url::Url::parse(t)?.scheme(), "http" | "https" | "udp"),
            "Invalid tracker"
        )
    }
    let meta = create_torrent(
        &path,
        CreateTorrentOptions {
            trackers,
            ..Default::default()
        },
        &BlockingSpawner::new(2),
    )
    .await?;
    let mut tmp = tempfile::NamedTempFile::new_in(out.parent().context("Missing output folder")?)?;
    tmp.write_all(&meta.as_bytes()?)?;
    tmp.persist_noclobber(out)?;
    Ok(())
}
pub fn magnet(h: &ManagedTorrent) -> String {
    let mut url = url::Url::parse(&format!(
        "magnet:?xt=urn:btih:{}",
        h.info_hash().as_string()
    ))
    .unwrap();
    if let Some(n) = h.name() {
        url.query_pairs_mut().append_pair("dn", &n);
    }
    for t in &h.shared().trackers {
        url.query_pairs_mut().append_pair("tr", t.as_str());
    }
    url.into()
}
pub fn size(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if v < 1024.0 {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{v:.1} {unit}")
            };
        }
        v /= 1024.;
    }
    format!("{v:.1} EiB")
}
pub fn eta(bytes: u64, speed: u64) -> String {
    if speed == 0 {
        return "—".into();
    }
    let t = bytes.div_ceil(speed);
    if t >= 86_400 {
        format!("{}d {}h", t / 86_400, t / 3600 % 24)
    } else if t >= 3600 {
        format!("{}h {}m", t / 3600, t / 60 % 60)
    } else if t >= 60 {
        format!("{}m {}s", t / 60, t % 60)
    } else {
        format!("{t}s")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_remaining_uses_the_two_largest_units() {
        assert_eq!(eta(1024, 0), "—");
        assert_eq!(eta(61, 2), "31s");
        assert_eq!(eta(123, 2), "1m 2s");
        assert_eq!(eta(3660, 1), "1h 1m");
        assert_eq!(eta(90_000, 1), "1d 1h");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn selective_download_and_existing_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("Source");
        fs::create_dir(&source)?;
        for name in ["one.bin", "two.bin"] {
            fs::write(source.join(name), vec![42u8; 2 * 1024 * 1024])?;
        }
        let torrent = dir.path().join("sample.torrent");
        create(
            source.clone(),
            torrent.clone(),
            vec!["https://example.invalid/announce".into()],
        )
        .await?;
        assert!(
            create(source.clone(), torrent.clone(), vec![])
                .await
                .is_err()
        );
        let client = Session::new_with_opts(
            dir.path().into(),
            SessionOptions {
                disable_trackers: true,
                disable_local_service_discovery: true,
                dht: None,
                ..Default::default()
            },
        )
        .await?;
        let r = Arc::new(inspect(client.clone(), torrent.display().to_string()).await?);
        assert_eq!(r.info.iter_file_details().count(), 2);
        let dest = dir.path().join("test");
        fs::create_dir(&dest)?;
        let file = dest.join("one.bin");
        fs::write(&file, b"existing data")?;
        assert!(
            add(
                client.clone(),
                r.clone(),
                dest.clone(),
                vec![0],
                true,
                false
            )
            .await
            .is_err()
        );
        assert_eq!(fs::read(file)?, b"existing data");
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(source.join("two.bin"), dest.join("two.bin"))?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(source.join("two.bin"), dest.join("two.bin"))?;
        let err = prepare_destination(&client, &r, &dest, true, None).unwrap_err();
        assert!(err.to_string().contains("symlink"));
        fs::remove_file(dest.join("two.bin"))?;
        fs::create_dir(dest.join("two.bin"))?;
        let err = prepare_destination(&client, &r, &dest, true, None).unwrap_err();
        assert!(err.to_string().contains("regular file"));
        fs::remove_dir(dest.join("two.bin"))?;
        fs::hard_link(dest.join("one.bin"), dest.join("two.bin"))?;
        let err = prepare_destination(&client, &r, &dest, true, None).unwrap_err();
        assert!(err.to_string().contains("Duplicate file"));
        let h = add(client.clone(), r, source.clone(), vec![0], true, true).await?;
        h.wait_until_initialized().await?;
        assert_eq!(h.only_files(), Some(vec![0]));
        assert_summary_matches(&h);
        client
            .update_only_files(&h, &[1].into_iter().collect())
            .await?;
        assert_eq!(h.only_files(), Some(vec![1]));
        assert_summary_matches(&h);
        client.unpause(&h).await?;
        assert!(h.live().is_some());
        assert_summary_matches(&h);
        client.pause(&h).await?;
        assert!(h.is_paused());
        assert_summary_matches(&h);
        let single = dir.path().join("single.torrent");
        create(source.join("one.bin"), single.clone(), vec![]).await?;
        let single = inspect(client.clone(), single.display().to_string()).await?;
        let err = prepare_destination(&client, &single, &source, true, None).unwrap_err();
        assert!(err.to_string().contains("Another transfer"));
        let other = dir.path().join("other");
        prepare_destination(&client, &single, &other, false, None)?;
        fs::hard_link(source.join("two.bin"), other.join("one.bin"))?;
        let err = prepare_destination(&client, &single, &other, true, None).unwrap_err();
        assert!(err.to_string().contains("Another transfer"));
        let link = magnet(&h);
        assert!(link.contains(&h.info_hash().as_string()));
        assert!(link.contains("example.invalid"));
        Ok(())
    }

    fn assert_summary_matches(h: &ManagedTorrent) {
        let full = h.stats();
        let summary = summary_stats(h);
        assert!(!full.file_progress.is_empty());
        assert_eq!(
            serde_json::to_value(summary.state).unwrap(),
            serde_json::to_value(full.state).unwrap()
        );
        assert_eq!(summary.error, full.error);
        assert!(summary.file_progress.is_empty());
        assert_eq!(summary.live.is_some(), full.live.is_some());
        assert_eq!(summary.progress_bytes, full.progress_bytes);
        assert_eq!(summary.total_bytes, full.total_bytes);
        assert_eq!(summary.finished, full.finished);
        assert_eq!(summary.uploaded_bytes, full.uploaded_bytes);
    }

    async fn persistent_session(root: &Path, folder: &Path) -> Result<Arc<Session>> {
        Session::new_with_opts(
            folder.to_owned(),
            SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                disable_trackers: true,
                persistence: Some(SessionPersistenceConfig::Json {
                    folder: Some(root.join("session")),
                }),
                fastresume: true,
                ..Default::default()
            },
        )
        .await
    }

    async fn seed_saved_job(client: &Arc<Session>, folder: &Path, name: &str) -> Result<Job> {
        let path = folder.join(name);
        fs::write(&path, name)?;
        let file = path.with_extension("torrent");
        create(path, file.clone(), vec![]).await?;
        let meta = inspect(client.clone(), file.display().to_string()).await?;
        let job = add(
            client.clone(),
            Arc::new(meta),
            folder.to_owned(),
            vec![0],
            true,
            true,
        )
        .await?;
        job.wait_until_initialized().await?;
        Ok(job)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn json_duplicate_removal_preserves_shared_cache() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let db = dir.join("session");
        let json = db.join("session.json");
        let client = persistent_session(dir, dir).await?;
        let h = seed_saved_job(&client, dir, "shared").await?;
        let cache = db.join(format!("{}.torrent", h.info_hash().as_string()));
        let bits = cache.with_extension("bitv");
        let original = fs::read(&cache)?;
        let bitfield = fs::read(&bits)?;
        let id = h.id();
        client.stop().await;
        drop(h);
        drop(client);

        let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&json)?)?;
        saved["torrents"]["99"] = saved["torrents"][id.to_string()].clone();
        fs::write(&json, serde_json::to_vec(&saved)?)?;
        let client = persistent_session(dir, dir).await?;
        let h = jobs(&client).pop().context("missing shared job")?;
        h.wait_until_initialized().await?;
        let remaining = if h.id() == id { 99 } else { id };
        client.delete(h.id().into(), false).await?;
        assert!(cache.exists() && bits.exists(), "deleted shared metadata");
        assert_eq!(fs::read(&cache)?, original);
        assert_eq!(fs::read(&bits)?, bitfield);
        client.stop().await;
        drop(h);
        drop(client);

        let client = persistent_session(dir, dir).await?;
        let h = client.get(remaining.into()).context("lost surviving row")?;
        h.wait_until_initialized().await?;
        assert!(h.stats().finished);
        client.delete(remaining.into(), false).await?;
        assert!(!cache.exists() && !bits.exists());
        assert_eq!(fs::read(dir.join("shared"))?, b"shared");
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn json_failed_delete_keeps_payload_and_saved_job() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let client = persistent_session(dir, dir).await?;
        let h = seed_saved_job(&client, dir, "keep").await?;
        let other = seed_saved_job(&client, dir, "other").await?;
        let tmp = dir.join("session/session.json.tmp");
        fs::create_dir(&tmp)?;
        let result = client.delete(h.id().into(), true).await;
        fs::remove_dir(tmp)?;
        assert!(result.is_err());
        assert!(client.get(h.id().into()).is_some());
        assert_eq!(fs::read(dir.join("keep"))?, b"keep");
        client.unpause(&other).await?;
        client.stop().await;
        drop(client);
        let client = persistent_session(dir, dir).await?;
        let restored = client
            .get(h.id().into())
            .context("lost job after failed delete")?;
        restored.wait_until_initialized().await?;
        assert_eq!(fs::read(dir.join("keep"))?, b"keep");
        client.delete(restored.info_hash().into(), true).await?;
        assert!(!dir.join("keep").exists());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn json_failed_repair_does_not_replace_saved_settings() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let client = persistent_session(dir, dir).await?;
        let h = seed_saved_job(&client, dir, "repair").await?;
        let cache = dir
            .join("session")
            .join(format!("{}.torrent", h.info_hash().as_string()));
        let id = h.id().to_string();
        seed_saved_job(&client, dir, "other").await?;
        client.stop().await;
        drop(h);
        drop(client);

        fs::write(&cache, b"broken")?;
        let client = persistent_session(dir, dir).await?;
        let json = dir.join("session/session.json");
        let saved = || -> Result<serde_json::Value> {
            let rows: serde_json::Value = serde_json::from_slice(&fs::read(&json)?)?;
            Ok(rows["torrents"][&id].clone())
        };
        let before = saved()?;
        let file = dir.join("repair.torrent");
        let meta = inspect(client.clone(), file.display().to_string()).await?;
        let tmp = json.with_extension("json.tmp");
        fs::create_dir(&tmp)?;
        assert!(
            add(
                client.clone(),
                Arc::new(meta),
                dir.join("new"),
                vec![0],
                true,
                false
            )
            .await
            .is_err()
        );
        fs::remove_dir(tmp)?;
        let other = jobs(&client).pop().context("missing other job")?;
        other.wait_until_initialized().await?;
        client.unpause(&other).await?;
        assert_eq!(saved()?, before);
        assert_eq!(fs::read(cache)?, b"broken");
        client.stop().await;
        drop(client);
        let client = persistent_session(dir, dir).await?;
        assert_eq!(jobs(&client).len(), 1);
        assert!(client.get(other.id().into()).is_some());
        assert_eq!(fs::read(dir.join("repair"))?, b"repair");
        Ok(())
    }

    #[tokio::test]
    async fn relay_announces_new_pieces_to_idle_clients() -> Result<()> {
        const PIECE: usize = 16 * 1024;
        let root = tempfile::tempdir()?;
        let source = root.path().join("seed/sample.bin");
        let payload = [vec![1; PIECE], vec![2; PIECE]].concat();
        for name in ["seed", "relay", "partial"] {
            fs::create_dir(root.path().join(name))?;
        }
        fs::write(&source, &payload)?;
        for name in ["relay", "partial"] {
            fs::write(root.path().join(name).join("sample.bin"), &payload[..PIECE])?;
        }
        let torrent = create_torrent(
            &source,
            CreateTorrentOptions {
                piece_length: Some(PIECE as u32),
                ..Default::default()
            },
            &BlockingSpawner::new(2),
        )
        .await?
        .as_bytes()?;

        let start = async |name: &str, peer: Option<std::net::SocketAddr>| {
            let session = Session::new_with_opts(
                root.path().join(name),
                SessionOptions {
                    dht: None,
                    disable_trackers: true,
                    disable_local_service_discovery: true,
                    listen: (name == "relay").then(|| ListenerOptions {
                        listen_addr: "127.0.0.1:0".parse().unwrap(),
                        ipv4_only: true,
                        mode: ListenerMode::TcpOnly,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
            .await?;
            let job = session
                .add_torrent(
                    AddTorrent::from_bytes(torrent.clone()),
                    Some(AddTorrentOptions {
                        initial_peers: peer.map(|addr| vec![addr]),
                        overwrite: true,
                        ..Default::default()
                    }),
                )
                .await?
                .into_handle()
                .unwrap();
            job.wait_until_initialized().await?;
            Ok::<_, anyhow::Error>((session, job))
        };

        // Only the relay listens. One client sends a bitfield, the other omits it.
        let (relay, relay_job) = start("relay", None).await?;
        let addr = relay.listen_addr();
        let (_partial, partial) = start("partial", addr).await?;
        let (_empty, empty) = start("empty", addr).await?;
        tokio::time::timeout(Duration::from_secs(3), async {
            while empty.stats().progress_bytes != PIECE as u64
                || relay_job.live().unwrap().stats_snapshot().peer_stats.live != 2
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("clients did not connect and share the first piece")?;

        // Both clients now need a HAVE from the relay before the 5s retry.
        let (_seed, _seed_job) = start("seed", addr).await?;
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::try_join!(
                relay_job.wait_until_completed(),
                partial.wait_until_completed(),
                empty.wait_until_completed()
            )
        })
        .await
        .context("relay did not deliver the newly available piece promptly")??;
        for name in ["partial", "empty"] {
            assert_eq!(
                fs::read(root.path().join(name).join("sample.bin"))?,
                payload
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_untouched_idle_sessions_exit_immediately() -> Result<()> {
        // Check the first poll, without timing the scheduler or the grace period.
        async fn immediate(ui: UiSession) -> bool {
            let ready = tokio::select! {
                biased;
                () = ui.stop_for_exit() => true,
                () = std::future::ready(()) => false,
            };
            assert!(ui.cancellation_token().is_cancelled());
            ready
        }

        let root = tempfile::tempdir()?;
        let folder = root.path().join("payload");
        let open = || persistent_session(root.path(), &folder);
        assert!(immediate(UiSession::new(open().await?, false)).await);
        assert!(!immediate(UiSession::new(open().await?, true)).await);
        let path = root.path().join("sample");
        let torrent = path.with_extension("torrent");
        fs::write(&path, b"example")?;
        create(path, torrent.clone(), vec![]).await?;
        let client = open().await?;
        let meta = inspect(client.clone(), torrent.display().to_string()).await?;
        let job = add(
            client.clone(),
            Arc::new(meta),
            folder.clone(),
            vec![0],
            true,
            false,
        )
        .await?;
        job.wait_until_initialized().await?;
        assert!(immediate(UiSession::new(client, false)).await);
        drop(job);

        let client = open().await?;
        let restored = jobs(&client).pop().context("missing paused job")?;
        restored.wait_until_initialized().await?;
        assert!(restored.is_paused());

        // A queued operation must keep its grace even before the first poll.
        let ui = UiSession::new(client, false);
        let worker = ui.for_task();
        let resume = tokio::spawn(async move { worker.unpause(&restored).await });
        ui.stop_for_exit().await;
        assert!(resume.is_finished());
        resume.await??;

        let client = open().await?;
        let restored = jobs(&client).pop().context("missing live job")?;
        restored.wait_until_initialized().await?;
        assert!(restored.live().is_some());
        assert!(!immediate(UiSession::new(client, false)).await);
        assert!(restored.is_paused());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_adds_survive_restart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dest = root.path().join("client");
        let client = persistent_session(root.path(), &dest).await?;
        let mut batch = Vec::new();
        for i in 0..64u8 {
            let path = root.path().join(format!("sample-{i}"));
            fs::write(&path, [i])?;
            let torrent = path.with_extension("torrent");
            create(path, torrent.clone(), vec![]).await?;
            batch.push(Arc::new(
                inspect(client.clone(), torrent.display().to_string()).await?,
            ));
        }
        let mut adds = tokio::task::JoinSet::new();
        for meta in &batch {
            adds.spawn(add(
                client.clone(),
                meta.clone(),
                dest.clone(),
                vec![0],
                true,
                false,
            ));
        }
        while let Some(result) = adds.join_next().await {
            result??.wait_until_initialized().await?;
        }
        assert_eq!(jobs(&client).len(), batch.len());
        client.stop().await;
        drop(client);

        let restored = persistent_session(root.path(), &dest).await?;
        assert_eq!(jobs(&restored).len(), batch.len());
        for meta in batch {
            let job = restored
                .get(meta.info_hash.into())
                .context("missing torrent")?;
            job.wait_until_initialized().await?;
            assert!(job.is_paused());
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_adds_recheck_hash_and_destination() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dest = root.path().join("client");
        let client = persistent_session(root.path(), &dest).await?;
        let source = root.path().join("same-name");
        let make = async |i: u8| {
            let torrent = root.path().join(format!("{i}.torrent"));
            fs::write(&source, [i])?;
            create(source.clone(), torrent.clone(), vec![]).await?;
            inspect(client.clone(), torrent.display().to_string())
                .await
                .map(Arc::new)
        };
        let first = make(1).await?;
        let second = make(2).await?;
        let submit = |meta, folder| add(client.clone(), meta, folder, vec![0], true, true);
        // A queued commit must not block read-only validation. Cancelling it
        // should leave no transfer or destination behind.
        let guard = client.add_lock.lock().await;
        let existing = add(
            client.clone(),
            first.clone(),
            root.path().to_owned(),
            vec![0],
            true,
            false,
        );
        tokio::select! {
            biased;
            _ = submit(first.clone(), dest.clone()) => panic!("add bypassed the session lock"),
            result = tokio::time::timeout(Duration::from_secs(5), existing) => {
                assert!(result?.err().unwrap().to_string().contains("already exists"));
            }
        }
        drop(guard);
        assert!(jobs(&client).is_empty());
        assert!(!dest.exists());
        // A queued add may find an existing file through a different directory name.
        let alias = root.path().join("alias");
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&dest, &alias)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&dest, &alias)?;
        let (one, duplicate, conflict, aliased) = tokio::join!(
            biased;
            submit(first.clone(), dest.clone()),
            submit(first, dest.clone()),
            submit(second.clone(), dest),
            submit(second.clone(), alias),
        );
        one?.wait_until_initialized().await?;
        assert_eq!(
            duplicate.err().unwrap().to_string(),
            "Torrent already added"
        );
        for rejected in [conflict, aliased] {
            assert_eq!(
                rejected.err().unwrap().to_string(),
                "Another transfer uses this path"
            );
        }
        assert_eq!(jobs(&client).len(), 1);
        let other = root.path().join("other");
        fs::create_dir(&other)?;
        fs::write(other.join("same-name"), [2])?;
        submit(second, other)
            .await?
            .wait_until_initialized()
            .await?;
        assert_eq!(jobs(&client).len(), 2);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn explicit_file_selection_survives_initialization_and_restart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("files");
        fs::create_dir(&source)?;
        for i in 0..5 {
            fs::write(source.join(i.to_string()), vec![42; 8192])?;
        }
        let torrent = create_torrent(
            &source,
            CreateTorrentOptions {
                piece_length: Some(16384),
                ..Default::default()
            },
            &BlockingSpawner::new(2),
        )
        .await?
        .as_bytes()?;

        // Use librqbit directly because Flow rejects empty selections before add.
        for (ids, selected_bytes) in [(vec![], 0), (vec![3, 0, 1, 3], 32768)] {
            let dir = tempfile::tempdir()?;
            let session = || {
                Session::new_with_opts(
                    dir.path().to_owned(),
                    SessionOptions {
                        dht: None,
                        listen: None,
                        disable_trackers: true,
                        disable_local_service_discovery: true,
                        persistence: Some(SessionPersistenceConfig::Json {
                            folder: Some(dir.path().join("session")),
                        }),
                        fastresume: true,
                        ..Default::default()
                    },
                )
            };
            let client = session().await?;
            let add_files = |files| {
                client.add_torrent(
                    AddTorrent::from_bytes(torrent.clone()),
                    Some(AddTorrentOptions {
                        only_files: Some(files),
                        paused: true,
                        ..Default::default()
                    }),
                )
            };
            assert!(add_files(vec![5]).await.is_err());
            let job = add_files(ids.clone()).await?.into_handle().unwrap();
            let hash = job.info_hash();
            let check = |job: &ManagedTorrent| -> Result<()> {
                assert_eq!(job.only_files().as_ref(), Some(&ids));
                // Files 2 and 3 share a piece. Only file 3 should be extended.
                assert_eq!(job.stats().total_bytes, selected_bytes);
                assert_summary_matches(job);
                let metadata = job.metadata.load();
                for (i, file) in metadata.as_ref().unwrap().file_infos.iter().enumerate() {
                    let path = job.output_folder().join(&file.relative_filename);
                    let expected = if ids.contains(&i) { 8192 } else { 0 };
                    assert_eq!(fs::metadata(path)?.len(), expected);
                }
                Ok(())
            };
            job.wait_until_initialized().await?;
            check(&job)?;
            client.stop().await;
            drop(job);
            drop(client);

            let client = session().await?;
            let restored = client.get(hash.into()).context("missing torrent")?;
            restored.wait_until_initialized().await?;
            check(&restored)?;
            client.stop().await;
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fastresume_rejects_same_size_corruption() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("payload");
        fs::create_dir(&folder)?;
        let file = folder.join("file");
        // A single piece is always checked, regardless of random sampling.
        fs::write(&file, [42; 16384])?;
        let torrent = root.path().join("file.torrent");
        create(file.clone(), torrent.clone(), vec![]).await?;
        let client = persistent_session(root.path(), &folder).await?;
        let meta = inspect(client.clone(), torrent.display().to_string()).await?;
        let hash = meta.info_hash;
        let job = add(
            client.clone(),
            Arc::new(meta),
            folder.clone(),
            vec![0],
            true,
            true,
        )
        .await?;
        job.wait_until_initialized().await?;
        assert!(job.stats().finished);
        client.stop().await;
        drop(job);
        drop(client);

        fs::write(&file, [17; 16384])?;
        let client = persistent_session(root.path(), &folder).await?;
        let restored = client.get(hash.into()).context("missing torrent")?;
        restored.wait_until_initialized().await?;
        let stats = restored.stats();
        assert_eq!(stats.total_bytes, 16384);
        assert_eq!(stats.progress_bytes, 0);
        assert!(!stats.finished);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn full_selection_survives_restart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("files");
        fs::create_dir(&source)?;
        for name in ["one", "two", "three"] {
            fs::write(source.join(name), vec![42; 65536])?;
        }
        let torrent = root.path().join("all.torrent");
        create(source.clone(), torrent.clone(), vec![]).await?;
        let session = || persistent_session(root.path(), &source);
        let client = session().await?;
        let meta = inspect(client.clone(), torrent.display().to_string()).await?;
        let hash = meta.info_hash;
        let h = add(
            client.clone(),
            Arc::new(meta),
            source.clone(),
            vec![0, 1, 2],
            true,
            true,
        )
        .await?;
        let check = |job: &ManagedTorrent| {
            assert_eq!(job.only_files(), None);
            let stats = job.stats();
            assert!(stats.finished);
            assert_eq!(stats.total_bytes, 3 * 65536);
            assert_eq!(stats.file_progress, [65536; 3]);
        };
        h.wait_until_initialized().await?;
        check(&h);
        client.stop().await;
        drop(h);
        drop(client);
        let client = session().await?;
        let restored = client.get(hash.into()).context("missing torrent")?;
        restored.wait_until_initialized().await?;
        check(&restored);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bulk_pause_checkpoints_and_restores_the_successful_prefix() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("payload");
        fs::create_dir(&folder)?;
        let db = root.path().join("session");
        let json = db.join("session.json");
        let session = || {
            Session::new_with_opts(
                folder.clone(),
                SessionOptions {
                    dht: None,
                    disable_local_service_discovery: true,
                    disable_trackers: true,
                    persistence: Some(SessionPersistenceConfig::Json {
                        folder: Some(db.clone()),
                    }),
                    fastresume: true,
                    ..Default::default()
                },
            )
        };
        let client = session().await?;
        client.set_paused_many(&[], true).await?;
        assert!(!json.exists());
        let mut handles = Vec::new();
        for i in 0..36 {
            let path = folder.join(format!("job-{i}"));
            fs::write(&path, [i; 8])?;
            let file = root.path().join(format!("{i}.torrent"));
            create(path, file.clone(), vec![]).await?;
            let meta = inspect(client.clone(), file.display().to_string()).await?;
            let h = add(
                client.clone(),
                Arc::new(meta),
                folder.clone(),
                vec![0],
                i % 2 == 0,
                true,
            )
            .await?;
            h.wait_until_initialized().await?;
            handles.push(h);
        }

        client.set_paused_many(&handles, true).await?;
        assert!(handles.iter().all(|h| h.is_paused()));
        fs::File::open(&json)?.set_modified(std::time::UNIX_EPOCH)?;
        client.set_paused_many(&handles, true).await?;
        assert_eq!(fs::metadata(&json)?.modified()?, std::time::UNIX_EPOCH);

        let saved_paused = || -> Result<usize> {
            let db: serde_json::Value = serde_json::from_slice(&fs::read(&json)?)?;
            Ok(db["torrents"]
                .as_object()
                .unwrap()
                .values()
                .filter(|row| row["is_paused"] == true)
                .count())
        };

        // Overlapping commands can visit the same jobs in different orders.
        // The second must not leave the tail of the first command running.
        let mut reversed = handles.clone();
        reversed.reverse();
        tokio::try_join!(
            biased;
            client.set_paused_many(&handles, false),
            client.set_paused_many(&reversed, true),
        )?;
        assert!(handles.iter().all(|h| h.is_paused()));
        assert_eq!(saved_paused()?, handles.len());

        // A persistence failure is still best-effort. The previous checkpoint
        // stays readable, and subsequent updates must be able to flush again.
        let tmp = db.join("session.json.tmp");
        let before = fs::read(&json)?;
        fs::create_dir(&tmp)?;
        client.set_paused_many(&handles, false).await?;
        assert!(handles.iter().all(|h| h.live().is_some()));
        assert_eq!(fs::read(&json)?, before);
        fs::remove_dir(&tmp)?;
        // Retrying the same command must save even without new transitions.
        client.set_paused_many(&handles, false).await?;
        assert_eq!(saved_paused()?, 0);
        let selected = HashSet::from([0]);
        tokio::try_join!(
            client.set_paused_many(&handles, true),
            client.update_only_files(&handles[0], &selected),
        )?;

        // A deletion after the snapshot leaves a handle that cannot restart.
        // The second checkpoint must save jobs 32 and 33 before returning.
        let removed = &handles[34];
        client.delete(removed.id().into(), false).await?;
        let err = client.set_paused_many(&handles, false).await.unwrap_err();
        let single = client.unpause(removed).await.unwrap_err();
        assert_eq!(err.to_string(), single.to_string());
        assert!(handles[..34].iter().all(|h| h.live().is_some()));
        assert!(handles[35].is_paused());
        client.stop().await;
        drop(client);

        let client = session().await?;
        assert_eq!(jobs(&client).len(), 35);
        for (i, old) in handles.iter().enumerate() {
            let h = client.get(old.id().into());
            if i == 34 {
                assert!(h.is_none());
                continue;
            }
            let h = h.context("lost job")?;
            h.wait_until_initialized().await?;
            assert_eq!(h.is_paused(), i == 35);
            if i == 0 {
                assert_eq!(h.only_files(), Some(vec![0]));
            }
            assert!(h.stats().finished);
            assert_eq!(h.stats().file_progress, [8]);
        }

        // Retry before shutdown's transient pauses can obscure the user's choice.
        let last = client.get(handles[35].id().into()).unwrap();
        fs::create_dir(&tmp)?;
        client.set_paused_many(&[last], false).await?;
        assert_eq!(saved_paused()?, 1);
        fs::remove_dir(&tmp)?;
        client.stop().await;
        assert_eq!(saved_paused()?, 0);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn json_restore_reuses_only_matching_torrent_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("payload");
        fs::create_dir(&folder)?;
        let db = root.path().join("session");
        let session = || {
            Session::new_with_opts(
                folder.clone(),
                SessionOptions {
                    dht: None,
                    disable_local_service_discovery: true,
                    disable_trackers: true,
                    persistence: Some(SessionPersistenceConfig::Json {
                        folder: Some(db.clone()),
                    }),
                    fastresume: true,
                    ..Default::default()
                },
            )
        };
        let client = session().await?;
        let seed = async |name: &str| -> Result<_> {
            let path = folder.join(name);
            fs::write(&path, name)?;
            let file = root.path().join(format!("{name}.torrent"));
            create(path, file.clone(), vec![]).await?;
            let meta = inspect(client.clone(), file.display().to_string()).await?;
            let cache = db.join(format!("{}.torrent", meta.info_hash.as_string()));
            let h = add(
                client.clone(),
                Arc::new(meta),
                folder.clone(),
                vec![0],
                name != "live",
                true,
            )
            .await?;
            h.wait_until_initialized().await?;
            assert_eq!(fs::read(&cache)?, fs::read(file)?);
            Ok((h.id(), h.info_hash(), cache))
        };
        let paused = seed("paused").await?;
        let live = seed("live").await?;
        let (invalid_id, _, invalid) = seed("invalid").await?;
        let (mismatch_id, _, mismatch) = seed("mismatch").await?;
        let (missing_id, _, missing) = seed("missing").await?;
        client.stop().await;
        drop(client);

        fs::remove_file(&missing)?;
        fs::write(&invalid, b"invalid")?;
        let other = root.path().join("other");
        fs::write(&other, "wrong torrent")?;
        fs::remove_file(&mismatch)?;
        create(other, mismatch.clone(), vec![]).await?;

        // Even a byte-identical rewrite would change these timestamps.
        let json = db.join("session.json");
        let before = fs::read(&json)?;
        let files = [&json, &paused.2, &live.2, &invalid, &mismatch];
        for file in files {
            fs::File::open(file)?.set_modified(std::time::UNIX_EPOCH)?;
        }
        let client = session().await?;
        assert_eq!(jobs(&client).len(), 2);
        for (id, hash, _) in [&paused, &live] {
            let h = client.get((*id).into()).context("missing restored job")?;
            h.wait_until_initialized().await?;
            assert_eq!(h.info_hash(), *hash);
            assert_eq!(h.is_paused(), *id == paused.0);
            assert!(h.stats().finished);
        }
        assert!(!folder.join("other").exists());
        assert_eq!(fs::read(&json)?, before);
        for file in files {
            assert_eq!(fs::metadata(file)?.modified()?, std::time::UNIX_EPOCH);
        }

        // With no peers available, re-adding the original file should repair
        // the saved entry, even when its cache held a different torrent.
        assert!(!missing.exists());
        let repairs = [
            ("invalid", invalid_id, &invalid),
            ("mismatch", mismatch_id, &mismatch),
            ("missing", missing_id, &missing),
        ];
        for (name, id, cache) in repairs {
            let file = root.path().join(format!("{name}.torrent"));
            let meta = inspect(client.clone(), file.display().to_string()).await?;
            let h = add(
                client.clone(),
                Arc::new(meta),
                folder.clone(),
                vec![0],
                true,
                true,
            )
            .await?;
            h.wait_until_initialized().await?;
            assert_eq!(h.id(), id);
            assert_eq!(fs::read(cache)?, fs::read(file)?);
        }

        client.delete(paused.0.into(), false).await?;
        assert!(!paused.2.exists());
        let h = client.get(live.0.into()).unwrap();
        client.pause(&h).await?;
        client.stop().await;
        drop(h);
        drop(client);
        let client = session().await?;
        for (_, id, cache) in repairs {
            let h = client.get(id.into()).context("missing repaired job")?;
            h.wait_until_initialized().await?;
            assert!(h.is_paused() && h.stats().finished);
            client.delete(id.into(), false).await?;
            assert!(!cache.exists());
        }
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(json)?)?;
        assert_eq!(saved["torrents"].as_object().unwrap().len(), 1);
        assert_eq!(jobs(&client).len(), 1);
        assert!(client.get(live.0.into()).unwrap().is_paused());
        Ok(())
    }

    #[test]
    fn schedule_crosses_midnight() {
        let c = Config {
            scheduled: true,
            start: 22,
            end: 7,
            ..Default::default()
        };
        for h in [22, 23, 0, 6] {
            assert!(c.limits_at(h).download_bps.is_some());
        }
        for h in [7, 15, 21] {
            assert!(c.limits_at(h).download_bps.is_none());
        }
    }

    enum Lookup {
        Deep,
        EmptyBootstrap,
        Disconnect,
        CancelRetry,
    }

    // Each loopback DHT node knows only the next one. Only the last
    // get_peers response contains a seeder, beyond the old four-hop limit.
    #[tokio::test]
    async fn trackerless_magnet_follows_deep_referrals() -> Result<()> {
        resolve_chain(Lookup::Deep).await
    }

    #[tokio::test]
    async fn trackerless_magnet_recovers_without_cached_contacts() -> Result<()> {
        resolve_chain(Lookup::EmptyBootstrap).await
    }

    #[tokio::test]
    async fn trackerless_magnet_retries_a_rediscovered_disconnected_peer() -> Result<()> {
        resolve_chain(Lookup::Disconnect).await
    }

    #[tokio::test]
    async fn metadata_retry_skips_invalid_peers_and_stops_on_cancel() -> Result<()> {
        resolve_chain(Lookup::CancelRetry).await
    }

    async fn resolve_chain(case: Lookup) -> Result<()> {
        use tokio::net::UdpSocket;
        let empty_bootstrap = matches!(case, Lookup::EmptyBootstrap);
        let disconnect = matches!(case, Lookup::Disconnect);
        let root = tempfile::tempdir()?;
        let path = root.path().join("sample.bin");
        fs::write(&path, vec![42; 65536])?;
        let torrent = root.path().join("sample.torrent");
        create(path, torrent.clone(), vec![]).await?;
        let mut sockets = vec![];
        for _ in 0..9 {
            sockets.push(UdpSocket::bind("127.0.0.1:0").await?);
        }
        let bootstrap = sockets[0].local_addr()?;
        let session = |dir: PathBuf, dht| {
            Session::new_with_opts(
                dir,
                SessionOptions {
                    disable_local_service_discovery: true,
                    disable_trackers: true,
                    dht,
                    ipv4_only: true,
                    listen: Some(ListenerOptions {
                        listen_addr: "127.0.0.1:0".parse().unwrap(),
                        ipv4_only: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
        };
        let seed = session(root.path().to_owned(), None).await?;
        let meta = inspect(seed.clone(), torrent.display().to_string()).await?;
        let job = add(
            seed.clone(),
            Arc::new(meta),
            root.path().to_owned(),
            vec![0],
            false,
            true,
        )
        .await?;
        job.wait_until_initialized().await?;
        let mut servers = tokio::task::JoinSet::new();
        let seeder = seed.listen_addr().unwrap();
        let peer = if disconnect {
            // Close the first handshake. Only a second connection to the
            // same advertised address can reach the real seeder.
            let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let addr = proxy.local_addr()?;
            servers.spawn(async move {
                drop(proxy.accept().await?);
                let (mut client, _) = proxy.accept().await?;
                let mut backend = tokio::net::TcpStream::connect(seeder).await?;
                tokio::io::copy_bidirectional(&mut client, &mut backend).await?;
                Ok::<_, anyhow::Error>(())
            });
            addr
        } else {
            seeder
        };
        let mut listeners = Vec::new();
        let mut ports = vec![peer.port()];
        if matches!(case, Lookup::CancelRetry) {
            ports.clear();
            for _ in 0..3 {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
                ports.push(listener.local_addr()?.port());
                listeners.push(listener);
            }
        }
        let repeat = disconnect || !listeners.is_empty();
        let mut next = None;
        for (index, socket) in sockets.into_iter().enumerate().rev() {
            let ports = ports.clone();
            let referral = next;
            next = Some(socket.local_addr()?.port().to_be_bytes());
            servers.spawn(async move {
                let mut buf = [0; 1024];
                let mut withhold = empty_bootstrap && index == 0;
                loop {
                    let (len, from) = socket.recv_from(&mut buf).await?;
                    let packet = &buf[..len];
                    let Some(t) = packet.windows(5).rposition(|w| w == b"1:t2:") else {
                        continue;
                    };
                    let mut reply = b"d1:rd2:id20:".to_vec();
                    reply.extend([index as u8; 20]);
                    if withhold {
                        // A valid but empty initial response must not strand the lookup.
                        reply.extend(b"5:nodes0:");
                        withhold = false;
                    } else if let Some(next_port) = referral {
                        reply.extend(b"5:nodes26:");
                        reply.extend([index as u8 + 1; 20]);
                        reply.extend([127, 0, 0, 1]);
                        reply.extend(next_port);
                    } else if packet.windows(9).any(|w| w == b"get_peers") {
                        reply.extend(b"6:valuesl");
                        for port in &ports {
                            reply.extend(b"6:");
                            reply.extend([127, 0, 0, 1]);
                            reply.extend(port.to_be_bytes());
                        }
                        reply.push(b'e');
                    }
                    reply.extend(b"e1:t2:");
                    reply.extend(&packet[t + 5..t + 7]);
                    reply.extend(b"1:y1:re");
                    socket.send_to(&reply, from).await?;
                    if referral.is_none() && !repeat {
                        return Ok::<_, anyhow::Error>(());
                    }
                }
            });
        }
        let client = session(
            root.path().join("client"),
            Some(DhtSessionConfig {
                bootstrap_addrs: Some(vec![bootstrap.to_string()]),
                port: None,
                persistence: None,
            }),
        )
        .await?;
        let progress = client.get_dht().unwrap().watch_lookup(job.info_hash());
        if let [invalid, first, second] = listeners.as_slice() {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            // Advertise the malformed peer first on both rounds. Only the two
            // clean disconnects qualify, and they share a single retry.
            let peers = async {
                let mut hello = [0; 68];
                let (mut bad, _) = invalid.accept().await?;
                bad.read_exact(&mut hello).await?;
                bad.write_all(&[0; 68]).await?;
                drop(bad);
                for listener in [first, second] {
                    let (mut stream, _) = listener.accept().await?;
                    stream.read_exact(&mut hello).await?;
                }
                let (mut retry, _) = tokio::select! {
                    r = first.accept() => r?,
                    r = second.accept() => r?,
                    _ = invalid.accept() => bail!("retried malformed handshake"),
                };
                retry.read_exact(&mut hello).await?;
                Ok::<_, anyhow::Error>(retry)
            };
            let mut retry = tokio::select! {
                _ = inspect(client.clone(), magnet(&job)) => bail!("unexpected lookup result"),
                result = tokio::time::timeout(Duration::from_secs(18), peers) => result??,
            };
            // Dropping inspect must close the in-flight retry without stopping the session.
            let eof = tokio::time::timeout(Duration::from_secs(1), retry.read_u8()).await?;
            assert_eq!(eof.unwrap_err().kind(), ErrorKind::UnexpectedEof);
            for listener in listeners {
                assert_eq!(
                    listener.into_std()?.accept().unwrap_err().kind(),
                    ErrorKind::WouldBlock
                );
            }
            client.stop().await;
            seed.stop().await;
            return Ok(());
        }
        let resolved = tokio::time::timeout(
            Duration::from_secs(18),
            inspect(client.clone(), magnet(&job)),
        )
        .await??;
        let (replies, peers, refreshes) = progress.counts();
        assert!(replies >= 7);
        assert_eq!(peers, 1);
        assert_eq!(refreshes, usize::from(empty_bootstrap));
        assert_eq!(resolved.info_hash, job.info_hash());
        assert_eq!(resolved.seen_peers, vec![peer]);
        client.stop().await;
        seed.stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_download_retries_promptly_only_once() -> Result<()> {
        use tokio::io::{AsyncReadExt, copy};
        use tokio::net::{TcpListener, TcpStream};
        use tokio::time::timeout;

        let root = tempfile::tempdir()?;
        let src = root.path().to_owned();
        let file = src.join("sample.bin");
        fs::write(&file, vec![42; 256 * 1024])?;
        let torrent = src.join("sample.torrent");
        create(file, torrent.clone(), vec![]).await?;
        let seed = Session::new_with_opts(
            src.clone(),
            SessionOptions {
                dht: None,
                disable_trackers: true,
                disable_local_service_discovery: true,
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpOnly,
                    listen_addr: "127.0.0.1:0".parse()?,
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await?;
        let inspect_file = |s| inspect(s, torrent.display().to_string());
        let meta = Arc::new(inspect_file(seed.clone()).await?);
        let seeder = add(seed.clone(), meta, src, vec![0], false, true).await?;
        seeder.wait_until_initialized().await?;
        assert!(seeder.stats().finished);

        let proxy = TcpListener::bind("127.0.0.1:0").await?;
        let dest = root.path().join("client");
        let client = persistent_session(root.path(), &dest).await?;
        let mut meta = inspect_file(client.clone()).await?;
        meta.seen_peers.push(proxy.local_addr()?);
        let job = add(client.clone(), Arc::new(meta), dest, vec![0], false, false).await?;

        // Cut the same piece twice after several requested chunks. Normal
        // backoff starts at ten seconds, well outside both test windows.
        for _ in 0..2 {
            timeout(Duration::from_secs(5), async {
                let (mut downstream, _) = proxy.accept().await?;
                let mut upstream = TcpStream::connect(seed.listen_addr().unwrap()).await?;
                let (mut cr, mut cw) = downstream.split();
                let (sr, mut sw) = upstream.split();
                let mut partial = sr.take(128 * 1024);
                tokio::select! {
                    result = copy(&mut partial, &mut cw) => assert_eq!(result?, 128 * 1024),
                    _ = copy(&mut cr, &mut sw) => bail!("client disconnected early"),
                }
                Ok::<_, anyhow::Error>(())
            })
            .await??;
        }
        assert!(
            timeout(Duration::from_secs(1), proxy.accept())
                .await
                .is_err()
        );
        assert_eq!(job.live().unwrap().stats_snapshot().peer_stats.dead, 1);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn local_swarm() -> Result<()> {
        transfer_from(ListenerMode::TcpOnly).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn falls_back_to_utp_when_tcp_is_unavailable() -> Result<()> {
        transfer_from(ListenerMode::UtpOnly).await
    }

    async fn transfer_from(seed_mode: ListenerMode) -> Result<()> {
        let root = tempfile::tempdir()?;
        let src = root.path().join("seed");
        fs::create_dir(&src)?;
        let file = src.join("sample.bin");
        let bytes = (0..8 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(&file, &bytes)?;
        let meta = root.path().join("sample.torrent");
        create(file, meta.clone(), vec![]).await?;
        let session = |folder: PathBuf, persist: bool| {
            Session::new_with_opts(
                folder,
                SessionOptions {
                    dht: None,
                    disable_local_service_discovery: true,
                    disable_trackers: false,
                    connect: Some(Config::connections()),
                    listen: Some(ListenerOptions {
                        mode: if persist {
                            ListenerMode::TcpAndUtp
                        } else {
                            seed_mode
                        },
                        listen_addr: "127.0.0.1:0".parse().unwrap(),
                        ipv4_only: true,
                        ..Default::default()
                    }),
                    persistence: persist.then(|| SessionPersistenceConfig::Json {
                        folder: Some(root.path().join("session")),
                    }),
                    fastresume: persist,
                    ..Default::default()
                },
            )
        };
        let seed = session(src.clone(), false).await?;
        let inspect_file = |s| inspect(s, meta.display().to_string());
        let seed_job = add(
            seed.clone(),
            Arc::new(inspect_file(seed.clone()).await?),
            src,
            vec![0],
            false,
            true,
        )
        .await?;
        seed_job.wait_until_initialized().await?;
        assert!(seed_job.stats().finished);
        let dest = root.path().join("leecher");
        let client = session(dest.clone(), true).await?;
        // A tracker is the only discovery source. No peer is supplied to the
        // downloader, either for metadata exchange or for the file transfer.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tracker = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = tracker.local_addr()?;
        let mut link = url::Url::parse(&magnet(&seed_job))?;
        link.query_pairs_mut()
            .append_pair("tr", &format!("http://{addr}/announce"));
        let peer = seed.listen_addr().unwrap();
        let serve = |tracker: tokio::net::TcpListener| async move {
            let (mut stream, _) = tracker.accept().await?;
            let mut request = [0; 4096];
            let len = stream.read(&mut request).await?;
            assert!(String::from_utf8_lossy(&request[..len]).contains("info_hash="));
            let mut body = b"d8:intervali600e5:peers6:".to_vec();
            body.extend([127, 0, 0, 1]);
            body.extend(peer.port().to_be_bytes());
            body.push(b'e');
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(headers.as_bytes()).await?;
            stream.write_all(&body).await?;
            Ok::<_, anyhow::Error>(())
        };
        let (_, resolved) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::try_join!(serve(tracker), inspect(client.clone(), link.to_string()))
        })
        .await??;
        assert_eq!(resolved.info_hash, seed_job.info_hash());
        assert!(resolved.seen_peers.contains(&peer));
        let info = Arc::new(resolved);
        let h = add(
            client.clone(),
            info.clone(),
            dest.clone(),
            vec![0],
            true,
            false,
        )
        .await?;
        h.wait_until_initialized().await?;
        assert!(h.is_paused());
        assert!(
            add(client.clone(), info, dest.clone(), vec![0], false, true)
                .await
                .is_err()
        );
        let start = std::time::Instant::now();
        client.unpause(&h).await?;
        tokio::time::timeout(Duration::from_secs(20), h.wait_until_completed()).await??;
        let received = seed.stats_snapshot().counters;
        if seed_mode.tcp_enabled() {
            assert!(received.incoming_tcp > 0);
        } else {
            assert!(received.incoming_utp > 0);
        }
        eprintln!("8 MiB loopback {:?}", start.elapsed());
        assert_eq!(fs::read(dest.join("sample.bin"))?, bytes);
        client.pause(&h).await?;
        client.stop().await;
        drop(h);
        drop(client);
        let cache = root
            .path()
            .join("session")
            .join(format!("{}.torrent", seed_job.info_hash().as_string()));
        let client = if matches!(seed_mode, ListenerMode::TcpOnly) {
            // Recover a missing cache via the local tracker and persist the resolved bytes.
            fs::remove_file(&cache)?;
            let tracker = tokio::net::TcpListener::bind(addr).await?;
            let (_, client) = tokio::time::timeout(Duration::from_secs(8), async {
                tokio::try_join!(serve(tracker), session(dest.clone(), true))
            })
            .await??;
            let meta = inspect(client.clone(), cache.display().to_string()).await?;
            assert_eq!(meta.info_hash, seed_job.info_hash());
            client
        } else {
            session(dest.clone(), true).await?
        };
        let restored = jobs(&client).pop().context("missing persisted torrent")?;
        restored.wait_until_initialized().await?;
        assert!(restored.is_paused() && restored.stats().finished);
        client.delete(restored.id().into(), false).await?;
        assert!(dest.join("sample.bin").exists());
        Ok(())
    }
}

#[cfg(test)]
mod download_test;
