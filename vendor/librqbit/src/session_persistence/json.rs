use std::{any::TypeId, collections::HashMap, path::PathBuf, sync::Arc};

use crate::{
    api::TorrentIdOrHash,
    bitv::{BitV, DiskBackedBitV},
    bitv_factory::BitVFactory,
    session::TorrentId,
    spawn_utils::BlockingSpawner,
    storage::filesystem::FilesystemStorageFactory,
    torrent_state::ManagedTorrentHandle,
    type_aliases::BF,
};
use anyhow::{Context, bail};
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use itertools::Itertools;
use librqbit_core::Id20;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{debug, trace, warn};

use super::{SerializedTorrent, SessionPersistenceStore};

#[derive(Serialize, Deserialize, Default)]
struct SerializedSessionDatabase {
    torrents: HashMap<usize, SerializedTorrent>,
}

pub struct JsonSessionPersistenceStore {
    output_folder: PathBuf,
    db_filename: PathBuf,
    db_content: Arc<tokio::sync::RwLock<SerializedSessionDatabase>>,
    spawner: BlockingSpawner,
}

impl std::fmt::Debug for JsonSessionPersistenceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JSON database: {:?}", self.output_folder)
    }
}

impl JsonSessionPersistenceStore {
    pub async fn new(output_folder: PathBuf, spawner: BlockingSpawner) -> anyhow::Result<Self> {
        let db_filename = output_folder.join("session.json");
        tokio::fs::create_dir_all(&output_folder)
            .await
            .with_context(|| {
                format!("couldn't create directory {output_folder:?} for session storage")
            })?;

        let db = match tokio::fs::File::open(&db_filename).await {
            Ok(f) => {
                let mut buf = Vec::new();
                let mut rdr = tokio::io::BufReader::new(f);
                rdr.read_to_end(&mut buf).await?;

                serde_json::from_reader(&buf[..]).context("error deserializing session database")?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => {
                return Err(e).context(format!("error opening session file {db_filename:?}"));
            }
        };

        Ok(Self {
            db_filename,
            output_folder,
            db_content: Arc::new(tokio::sync::RwLock::new(db)),
            spawner,
        })
    }

    async fn to_hash(&self, id: TorrentIdOrHash) -> anyhow::Result<Id20> {
        match id {
            TorrentIdOrHash::Id(id) => self
                .db_content
                .read()
                .await
                .torrents
                .get(&id)
                .map(|v| *v.info_hash())
                .context("not found"),
            TorrentIdOrHash::Hash(h) => Ok(h),
        }
    }

    // Keep the lock through rename and rollback, even if the async caller
    // is cancelled while the blocking filesystem operation is in flight.
    async fn flush(
        &self,
        db: tokio::sync::OwnedRwLockWriteGuard<SerializedSessionDatabase>,
        rollback: impl FnOnce(&mut SerializedSessionDatabase) + Send + 'static,
    ) -> anyhow::Result<tokio::sync::OwnedRwLockWriteGuard<SerializedSessionDatabase>> {
        let filename = self.db_filename.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = db;
            let write = || -> anyhow::Result<()> {
                let tmp = filename.with_extension("json.tmp");
                let buf = serde_json::to_vec(&*db).context("error serializing")?;
                std::fs::write(&tmp, buf).with_context(|| format!("error writing {tmp:?}"))?;
                std::fs::rename(&tmp, &filename).context("error renaming persistence file")?;
                trace!(?filename, "wrote persistence");
                Ok(())
            };
            if let Err(e) = write() {
                rollback(&mut db);
                return Err(e);
            }
            Ok(db)
        })
        .await?
    }

    fn torrent_bytes_filename(&self, info_hash: &Id20) -> PathBuf {
        self.output_folder.join(format!("{info_hash:?}.torrent"))
    }

    fn bitv_filename(&self, info_hash: &Id20) -> PathBuf {
        self.output_folder.join(format!("{info_hash:?}.bitv"))
    }

    // A queued update must not resurrect a removed job or change its replacement.
    fn still_managed(torrent: &ManagedTorrentHandle) -> bool {
        torrent
            .shared
            .session
            .upgrade()
            .and_then(|session| session.get(torrent.id().into()))
            .is_some_and(|current| Arc::ptr_eq(&current, torrent))
    }

    async fn write_cached_torrent(&self, torrent: &ManagedTorrentHandle) {
        let Some(metadata) = torrent.metadata.load_full() else {
            return;
        };
        if !metadata.torrent_bytes.is_empty() {
            let path = self.torrent_bytes_filename(&torrent.info_hash());
            let write = async {
                let mut file = tokio::fs::File::create(&path).await?;
                file.write_all(&metadata.torrent_bytes).await?;
                file.flush().await
            };
            if let Err(e) = write.await {
                warn!(error=?e, file=?path, "error writing torrent bytes");
            }
        }
    }

    async fn update_db(
        &self,
        id: TorrentId,
        torrent: &ManagedTorrentHandle,
        write_torrent_file: bool,
    ) -> anyhow::Result<()> {
        if !torrent
            .shared
            .storage_factory
            .is_type_id(TypeId::of::<FilesystemStorageFactory>())
        {
            bail!("storages other than FilesystemStorageFactory are not supported");
        }

        // Take the snapshot after waiting for any concurrent checkpoint.
        let mut db = self.db_content.clone().write_owned().await;
        if !write_torrent_file && (!db.torrents.contains_key(&id) || !Self::still_managed(torrent))
        {
            return Ok(());
        }
        let st = SerializedTorrent {
            trackers: torrent
                .shared()
                .trackers
                .iter()
                .map(|u| u.to_string())
                .collect(),
            info_hash: torrent.info_hash(),
            // we don't serialize this here, but to a file instead.
            torrent_bytes: Default::default(),
            only_files: torrent.only_files(),
            is_paused: torrent.is_paused(),
            output_folder: torrent.shared().options.output_folder.clone(),
        };

        if !write_torrent_file {
            // Keep pending metadata changes for the next checkpoint on error.
            db.torrents.insert(id, st);
            return self.flush(db, |_| {}).await.map(drop);
        }

        // Preserve the usual cache-first order for new jobs. For repairs,
        // don't make a skipped row loadable with its old settings on failure.
        let repairing = db.torrents.contains_key(&id);
        if !repairing {
            self.write_cached_torrent(torrent).await;
        }
        let previous = db.torrents.insert(id, st);
        let _guard = self
            .flush(db, move |db| {
                if let Some(old) = previous {
                    db.torrents.insert(id, old);
                } else {
                    db.torrents.remove(&id);
                }
            })
            .await?;
        if repairing {
            self.write_cached_torrent(torrent).await;
        }

        Ok(())
    }
}

#[async_trait::async_trait]
impl BitVFactory for JsonSessionPersistenceStore {
    async fn load(&self, id: TorrentIdOrHash) -> anyhow::Result<Option<Box<dyn BitV>>> {
        let h = self.to_hash(id).await?;
        let filename = self.bitv_filename(&h);
        match DiskBackedBitV::new(filename, self.spawner.clone()).await {
            Ok(bitv) => Ok(Some(bitv.into_dyn())),
            Err(e) => {
                if let Some(e) = e.downcast_ref::<std::io::Error>()
                    && matches!(e.kind(), std::io::ErrorKind::NotFound)
                {
                    return Ok(None);
                }
                return Err(e);
            }
        }
    }

    async fn clear(&self, id: TorrentIdOrHash) -> anyhow::Result<()> {
        let h = self.to_hash(id).await?;
        let filename = self.bitv_filename(&h);
        tokio::fs::remove_file(&filename)
            .await
            .with_context(|| format!("error removing {filename:?}"))
    }

    async fn store_initial_check(
        &self,
        id: TorrentIdOrHash,
        b: BF,
    ) -> anyhow::Result<Box<dyn BitV>> {
        let h = self.to_hash(id).await?;
        let filename = self.bitv_filename(&h);
        let tmp_filename = format!("{}.tmp", filename.to_str().context("bug")?);
        let mut dst = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_filename)
            .await
            .with_context(|| format!("error opening {filename:?}"))?;
        tokio::io::copy(&mut b.as_raw_slice(), &mut dst)
            .await
            .context("error writing bitslice to {filename:?}")?;
        tokio::fs::rename(&tmp_filename, &filename)
            .await
            .with_context(|| format!("error renaming {tmp_filename:?} to {filename:?}"))?;
        trace!(?filename, "stored initial check bitfield");
        Ok(DiskBackedBitV::new(filename.clone(), self.spawner.clone())
            .await
            .with_context(|| format!("error constructing MmapBitV from file {filename:?}"))?
            .into_dyn())
    }
}

#[async_trait]
impl SessionPersistenceStore for JsonSessionPersistenceStore {
    async fn id_for_add(&self, info_hash: Id20) -> anyhow::Result<TorrentId> {
        // A failed restore leaves its row in session.json. Re-adding valid
        // metadata must replace that row, or both IDs will share one cache.
        let existing = self
            .db_content
            .read()
            .await
            .torrents
            .iter()
            .find_map(|(&id, entry)| (entry.info_hash == info_hash).then_some(id));
        if let Some(id) = existing {
            return Ok(id);
        }
        self.next_id().await
    }

    async fn next_id(&self) -> anyhow::Result<TorrentId> {
        Ok(self
            .db_content
            .read()
            .await
            .torrents
            .keys()
            .copied()
            .max()
            .map(|max| max + 1)
            .unwrap_or(0))
    }

    async fn delete(&self, id: TorrentId) -> anyhow::Result<()> {
        debug!(?id, "attempting to delete");
        let mut db = self.db_content.clone().write_owned().await;
        if let Some(t) = db.torrents.remove(&id) {
            let info_hash = t.info_hash;
            let db = self
                .flush(db, move |db| {
                    db.torrents.insert(id, t);
                })
                .await?;
            // Older sessions can have multiple IDs sharing one hash's files.
            if db.torrents.values().any(|row| row.info_hash == info_hash) {
                return Ok(());
            }
            for tf in [
                self.torrent_bytes_filename(&info_hash),
                self.bitv_filename(&info_hash),
            ] {
                if let Err(e) = tokio::fs::remove_file(&tf).await {
                    warn!(error=?e, filename=?tf, "error removing");
                } else {
                    debug!(filename=?tf, "removed");
                }
            }
        } else {
            bail!("error deleting: didn't find torrent id={id}")
        }

        Ok(())
    }

    async fn get(&self, id: TorrentId) -> anyhow::Result<SerializedTorrent> {
        let mut st = self
            .db_content
            .read()
            .await
            .torrents
            .get(&id)
            .cloned()
            .context("no torrent found")?;
        let mut buf = Vec::new();
        let torrent_bytes_filename = self.torrent_bytes_filename(&st.info_hash);
        let mut torrent_bytes_file = match tokio::fs::File::open(&torrent_bytes_filename).await {
            Ok(f) => f,
            Err(e) => {
                warn!(error=?e, filename=?torrent_bytes_filename, "error opening torrent bytes file");
                return Ok(st);
            }
        };
        if let Err(e) = torrent_bytes_file.read_to_end(&mut buf).await {
            warn!(error=?e, filename=?torrent_bytes_filename, "error reading torrent bytes file");
        } else {
            st.torrent_bytes = buf.into();
        }
        return Ok(st);
    }

    async fn stream_all(
        &self,
    ) -> anyhow::Result<BoxStream<'_, anyhow::Result<(TorrentId, SerializedTorrent)>>> {
        let all_ids = self
            .db_content
            .read()
            .await
            .torrents
            .keys()
            .copied()
            .collect_vec();
        Ok(futures::stream::iter(all_ids)
            .then(move |id| async move { self.get(id).await.map(move |st| (id, st)) })
            .boxed())
    }

    async fn store(&self, id: TorrentId, torrent: &ManagedTorrentHandle) -> anyhow::Result<()> {
        self.update_db(id, torrent, true).await
    }

    async fn update_paused_batch(&self, torrents: &[ManagedTorrentHandle]) -> anyhow::Result<()> {
        let mut db = self.db_content.clone().write_owned().await;
        for torrent in torrents {
            // Merge only the current pause flag, never a delayed copy of the row.
            if let Some(row) = db.torrents.get_mut(&torrent.id())
                && row.info_hash == torrent.info_hash()
                && Self::still_managed(torrent)
            {
                row.is_paused = torrent.is_paused();
            }
        }
        self.flush(db, |_| {}).await.map(drop)
    }

    async fn update_metadata(
        &self,
        id: TorrentId,
        torrent: &ManagedTorrentHandle,
    ) -> anyhow::Result<()> {
        self.update_db(id, torrent, false).await
    }
}
