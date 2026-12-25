use anyhow::{Context, Result, bail, ensure};
use librqbit::{limits::LimitsConfig, spawn_utils::BlockingSpawner, *};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub type Job = Arc<ManagedTorrent>;
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub folder: PathBuf,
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
            down: 0,
            up: 0,
            port: 0,
            peers: 250,
            dht: true,
            lan: true,
            utp: false,
            upnp: false,
            interface: String::new(),
            tags: Default::default(),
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
        fs::create_dir_all(data())?;
        let f = tempfile::NamedTempFile::new_in(data())?;
        serde_json::to_writer_pretty(f.as_file(), self)?;
        f.as_file().sync_all()?;
        f.persist(data().join("settings.json"))?;
        Ok(())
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
    pub async fn start(&self) -> Result<Arc<Session>> {
        let mut listen = ListenerOptions::default();
        listen.listen_addr.set_port(self.port);
        listen.enable_upnp_port_forwarding = self.upnp;
        if self.utp {
            listen.mode = ListenerMode::TcpAndUtp
        }
        Session::new_with_opts(
            self.folder.clone(),
            SessionOptions {
                persistence: Some(SessionPersistenceConfig::Json {
                    folder: Some(data().join("session")),
                }),
                fastresume: true,
                listen: Some(listen),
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
        .await
    }
}
/// The engine includes unverified contacts in the routing table. Its status
/// enum is serializable but its module is private in librqbit 9.1.
pub fn responsive_nodes(session: &Session) -> Option<(usize, usize)> {
    session.get_dht().map(|dht| {
        dht.with_routing_tables(|v4, v6| {
            let now = std::time::Instant::now();
            let mut good = 0;
            for node in v4.iter().chain(v6.iter()) {
                if serde_json::to_value(node.status(now)).is_ok_and(|s| s == "Good") {
                    good += 1
                }
            }
            (good, v4.len() + v6.len())
        })
    })
}
pub fn jobs(s: &Session) -> Vec<Job> {
    s.with_torrents(|it| it.map(|(_, h)| h.clone()).collect())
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
        ensure!(
            Path::new(&source).is_file(),
            "Select a torrent file or enter a magnet link"
        );
        AddTorrent::from_bytes(tokio::fs::read(source).await?)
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
    let mut paths = std::collections::HashSet::new();
    for f in r.info.iter_file_details() {
        let path = f.filename.to_pathbuf();
        ensure!(
            path.components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Invalid file path"
        );
        let mut p = folder.clone();
        for c in path.components() {
            p.push(c);
            ensure!(!p.is_symlink(), "Refusing to write through a symlink");
        }
        ensure!(
            reuse || !p.exists(),
            "{} already exists. Enable rechecking to reuse existing data.",
            p.display()
        );
        ensure!(paths.insert(p), "Duplicate file path");
    }
    for h in jobs(&s) {
        ensure!(h.info_hash() != r.info_hash, "Torrent already added");
        if let Some(m) = h.metadata.load_full() {
            ensure!(
                !m.file_infos
                    .iter()
                    .any(|f| paths.contains(&h.output_folder().join(&f.relative_filename))),
                "Another transfer uses this path"
            )
        }
    }
    fs::create_dir_all(&folder)?;
    let opts = AddTorrentOptions {
        output_folder: Some(folder.to_str().context("Invalid folder")?.into()),
        only_files: Some(files),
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
    std::io::Write::write_all(&mut tmp, &meta.as_bytes()?)?;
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
    if t >= 3600 {
        format!("{}h {}m", t / 3600, t / 60 % 60)
    } else {
        format!("{}m {}s", t / 60, t % 60)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
            add(client.clone(), r.clone(), dest, vec![0], true, false)
                .await
                .is_err()
        );
        assert_eq!(fs::read(file)?, b"existing data");
        let h = add(client.clone(), r, source, vec![0], true, true).await?;
        h.wait_until_initialized().await?;
        assert_eq!(h.only_files(), Some(vec![0]));
        client
            .update_only_files(&h, &[1].into_iter().collect())
            .await?;
        assert_eq!(h.only_files(), Some(vec![1]));
        let link = magnet(&h);
        assert!(link.contains(&h.info_hash().as_string()));
        assert!(link.contains("example.invalid"));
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
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn local_swarm() -> Result<()> {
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
                    listen: Some(ListenerOptions {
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
        let mut link = url::Url::parse(&magnet(&seed_job))?;
        link.query_pairs_mut()
            .append_pair("tr", &format!("http://{}/announce", tracker.local_addr()?));
        let peer = seed.listen_addr().unwrap();
        let server = tokio::spawn(async move {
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
        });
        let resolved = tokio::time::timeout(
            Duration::from_secs(8),
            inspect(client.clone(), link.to_string()),
        )
        .await??;
        server.await??;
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
        eprintln!("8 MiB loopback {:?}", start.elapsed());
        assert_eq!(fs::read(dest.join("sample.bin"))?, bytes);
        client.pause(&h).await?;
        client.stop().await;
        drop(h);
        drop(client);
        let client = session(dest.clone(), true).await?;
        let restored = jobs(&client).pop().context("missing persisted torrent")?;
        restored.wait_until_initialized().await?;
        assert!(restored.is_paused() && restored.stats().finished);
        client.delete(restored.id().into(), false).await?;
        assert!(dest.join("sample.bin").exists());
        Ok(())
    }
}
