use std::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

use anyhow::{Context, bail};
use buffers::{ByteBuf, ByteBufOwned};
use librqbit_core::{
    lengths::{ChunkInfo, ValidPieceIndex},
    torrent_metainfo::ValidatedTorrentMetaV1Info,
};
use peer_binary_protocol::{DoubleBufHelper, Piece};
use sha1w::{ISha1, Sha1};
use tracing::{debug, trace, warn};

use crate::{
    file_info::FileInfo,
    storage::TorrentStorage,
    type_aliases::{BF, FileInfos, PeerHandle},
};

// Flow modification: use the ordered file offsets to start each block or
// piece at its containing file. Skip empty files but preserve padding and
// original indices, which are also used by the storage backend.
pub(crate) fn files_from_offset(
    files: &[FileInfo],
    offset: u64,
) -> impl Iterator<Item = (usize, &FileInfo, u64)> {
    let first = if files.first().is_some_and(|file| offset < file.len) {
        0
    } else {
        files.partition_point(|f| f.offset_in_torrent.saturating_add(f.len) <= offset)
    };
    files
        .iter()
        .enumerate()
        .skip(first)
        .filter(|(_, file)| file.len != 0)
        .map(move |(idx, file)| (idx, file, offset.saturating_sub(file.offset_in_torrent)))
}

pub fn update_hash_from_file<Sha1: ISha1>(
    file_id: usize,
    file_info: &FileInfo,
    mut pos: u64,
    files: &dyn TorrentStorage,
    hash: &mut Sha1,
    buf: &mut [u8],
    mut bytes_to_read: usize,
) -> anyhow::Result<()> {
    let mut read = 0;
    while bytes_to_read > 0 {
        let chunk = std::cmp::min(buf.len(), bytes_to_read);
        if file_info.attrs.padding {
            buf[..chunk].fill(0);
        } else {
            files
                .pread_exact(file_id, pos, &mut buf[..chunk])
                .with_context(|| {
                    format!("failed reading chunk of size {chunk}, read so far {read}")
                })?;
        }
        bytes_to_read -= chunk;
        read += chunk;
        pos += chunk as u64;
        hash.update(&buf[..chunk]);
    }
    Ok(())
}

pub(crate) struct FileOps<'a> {
    torrent: &'a ValidatedTorrentMetaV1Info<ByteBufOwned>,
    files: &'a dyn TorrentStorage,
    file_infos: &'a FileInfos,
    phantom_data: PhantomData<Sha1>,
}

impl<'a> FileOps<'a> {
    pub fn new(
        torrent: &'a ValidatedTorrentMetaV1Info<ByteBufOwned>,
        files: &'a dyn TorrentStorage,
        file_infos: &'a FileInfos,
    ) -> Self {
        Self {
            torrent,
            files,
            file_infos,
            phantom_data: PhantomData,
        }
    }

    // Returns the bitvector with pieces we have.
    pub fn initial_check(
        &self,
        progress: &AtomicU64,
        pause_requested: &AtomicBool,
    ) -> anyhow::Result<BF> {
        let mut have_pieces =
            BF::from_boxed_slice(vec![0u8; self.torrent.lengths().piece_bitfield_bytes()].into());
        let mut piece_files = Vec::<usize>::new();

        #[derive(Debug)]
        struct CurrentFile<'a> {
            index: usize,
            fi: &'a FileInfo,
            processed_bytes: u64,
            is_broken: bool,
        }
        impl CurrentFile<'_> {
            fn remaining(&self) -> u64 {
                self.fi.len - self.processed_bytes
            }
            fn mark_processed_bytes(&mut self, bytes: u64) {
                self.processed_bytes += bytes
            }
        }
        let mut file_iterator = self
            .file_infos
            .iter()
            .enumerate()
            .map(|(idx, fi)| CurrentFile {
                index: idx,
                fi,
                processed_bytes: 0,
                is_broken: false,
            });

        let mut current_file = file_iterator.next().context("empty input file list")?;

        let mut read_buffer = vec![0u8; 65536];

        for piece_info in self.torrent.lengths().iter_piece_infos() {
            if pause_requested.load(Ordering::Relaxed) {
                bail!("initial check paused");
            }

            piece_files.clear();
            let mut computed_hash = Sha1::new();
            let mut piece_remaining = piece_info.len as usize;
            let mut some_files_broken = false;
            progress.fetch_add(piece_info.len as u64, Ordering::Relaxed);

            while piece_remaining > 0 {
                let mut to_read_in_file: usize =
                    std::cmp::min(current_file.remaining(), piece_remaining as u64).try_into()?;

                // Keep changing the current file to next until we find a file that has greater than 0 length.
                while to_read_in_file == 0 {
                    current_file = file_iterator.next().context("broken torrent metadata")?;

                    to_read_in_file =
                        std::cmp::min(current_file.remaining(), piece_remaining as u64)
                            .try_into()?;
                }

                piece_files.push(current_file.index);

                let pos = current_file.processed_bytes;
                piece_remaining -= to_read_in_file;
                current_file.mark_processed_bytes(to_read_in_file as u64);

                if current_file.is_broken {
                    // no need to read.
                    continue;
                }

                if let Err(err) = update_hash_from_file(
                    current_file.index,
                    current_file.fi,
                    pos,
                    self.files,
                    &mut computed_hash,
                    &mut read_buffer,
                    to_read_in_file,
                ) {
                    debug!(
                        "error reading from file {} ({:?}) at {}: {:#}",
                        current_file.index, current_file.fi.relative_filename, pos, &err
                    );
                    current_file.is_broken = true;
                    some_files_broken = true;
                }
            }

            if some_files_broken {
                trace!(
                    "piece {} had errors, marking as needed",
                    piece_info.piece_index
                );
                continue;
            }

            if self
                .torrent
                .info()
                .compare_hash(piece_info.piece_index.get(), computed_hash.finish())
                .context("bug: either torrent info broken or we have a bug - piece index invalid")?
            {
                have_pieces.set(piece_info.piece_index.get() as usize, true);
            }
        }

        Ok(have_pieces)
    }

    pub fn check_piece(&self, piece_index: ValidPieceIndex) -> anyhow::Result<bool> {
        if cfg!(feature = "_disable_disk_write_net_benchmark") {
            return Ok(true);
        }

        let mut h = Sha1::new();
        let piece_length = self.torrent.lengths().piece_length(piece_index);
        let absolute_offset = self.torrent.lengths().piece_offset(piece_index);
        let mut buf = vec![0u8; std::cmp::min(65536, piece_length as usize)];

        let mut piece_remaining_bytes = piece_length as usize;

        for (file_idx, fi, offset) in files_from_offset(self.file_infos, absolute_offset) {
            let file_remaining_len = fi.len - offset;

            let to_read_in_file: usize =
                std::cmp::min(file_remaining_len, piece_remaining_bytes as u64).try_into()?;
            trace!(
                "piece={}, file_idx={}, seeking to {}",
                piece_index, file_idx, offset,
            );
            update_hash_from_file(
                file_idx,
                fi,
                offset,
                self.files,
                &mut h,
                &mut buf,
                to_read_in_file,
            )
            .with_context(|| {
                format!(
                    "error reading {to_read_in_file} bytes, file_id: {file_idx} (\"{:?}\")",
                    fi.relative_filename
                )
            })?;

            piece_remaining_bytes -= to_read_in_file;

            if piece_remaining_bytes == 0 {
                break;
            }
        }
        anyhow::ensure!(
            piece_remaining_bytes == 0,
            "piece extends beyond torrent files"
        );

        match self
            .torrent
            .info()
            .compare_hash(piece_index.get(), h.finish())
        {
            Some(true) => {
                trace!("piece={} hash matches", piece_index);
                Ok(true)
            }
            Some(false) => {
                warn!(
                    piece_length,
                    absolute_offset, "the piece={} hash does not match", piece_index
                );
                Ok(false)
            }
            None => {
                // this is probably a bug?
                warn!("compare_hash() did not find the piece");
                anyhow::bail!("compare_hash() did not find the piece");
            }
        }
    }

    pub fn read_chunk(
        &self,
        who_sent: PeerHandle,
        chunk_info: &ChunkInfo,
        result_buf: &mut [u8],
    ) -> anyhow::Result<()> {
        if result_buf.len() < chunk_info.size as usize {
            anyhow::bail!("read_chunk(): not enough capacity in the provided buffer")
        }
        let absolute_offset = self.torrent.lengths().chunk_absolute_offset(chunk_info);
        let mut buf = &mut result_buf[..chunk_info.size as usize];

        for (file_idx, file_info, offset) in files_from_offset(self.file_infos, absolute_offset) {
            let file_remaining_len = file_info.len - offset;
            let to_read_in_file = std::cmp::min(file_remaining_len, buf.len() as u64).try_into()?;

            trace!(
                "piece={}, handle={}, file_idx={}, seeking to {}. To read chunk: {:?}",
                chunk_info.piece_index, who_sent, file_idx, offset, &chunk_info
            );
            if file_info.attrs.padding {
                buf[..to_read_in_file].fill(0);
            } else {
                self.files
                    .pread_exact(file_idx, offset, &mut buf[..to_read_in_file])
                    .with_context(|| {
                        format!("error reading {to_read_in_file} bytes, file_id: {file_idx}")
                    })?;
            }

            buf = &mut buf[to_read_in_file..];

            if buf.is_empty() {
                return Ok(());
            }
        }

        bail!("read extends beyond torrent files")
    }

    pub fn write_chunk(
        &self,
        who_sent: PeerHandle,
        data: &Piece<ByteBuf<'a>>,
        chunk_info: &ChunkInfo,
    ) -> anyhow::Result<()> {
        let absolute_offset = self.torrent.lengths().chunk_absolute_offset(chunk_info);
        let mut data = DoubleBufHelper::new(data.data().0, data.data().1);

        for (file_idx, file_info, mut offset) in files_from_offset(self.file_infos, absolute_offset)
        {
            let remaining_len = file_info.len - offset;
            let mut to_write: usize = std::cmp::min(data.len() as u64, remaining_len).try_into()?;

            trace!(
                "piece={}, chunk={:?}, handle={}, begin={}, file={}, writing {} bytes at {}",
                chunk_info.piece_index,
                chunk_info,
                who_sent,
                chunk_info.offset,
                file_idx,
                to_write,
                offset
            );
            if file_info.attrs.padding {
                data.advance(to_write);
            } else {
                // A positioned vectored write can complete only part of the block.
                while to_write > 0 {
                    let written = self
                        .files
                        .pwrite_all_vectored(file_idx, offset, data.as_ioslices(to_write))
                        .with_context(|| {
                            format!(
                                "error writing to file {file_idx} (\"{:?}\")",
                                file_info.relative_filename
                            )
                        })?;
                    anyhow::ensure!(
                        (1..=to_write).contains(&written),
                        "invalid write length {written} for file {file_idx}"
                    );
                    data.advance(written);
                    offset += written as u64;
                    to_write -= written;
                }
            }
            if data.is_empty() {
                return Ok(());
            }
        }

        bail!("write extends beyond torrent files")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_lookup_preserves_indices_and_padding() {
        let mut offset = 0;
        let files = [0, 3, 0, 0, 2, 0, 5, 0]
            .into_iter()
            .enumerate()
            .map(|(i, len)| {
                let mut file = FileInfo {
                    relative_filename: Default::default(),
                    offset_in_torrent: offset,
                    piece_range: 0..1,
                    len,
                    attrs: Default::default(),
                };
                offset += len;
                file.attrs.padding = i == 4;
                file
            })
            .collect::<Vec<_>>();
        let lookup = |offset| {
            files_from_offset(&files, offset)
                .map(|(i, f, pos)| (i, f.attrs.padding, pos))
                .collect::<Vec<_>>()
        };
        assert_eq!(lookup(0), [(1, false, 0), (4, true, 0), (6, false, 0)]);
        assert_eq!(lookup(2), [(1, false, 2), (4, true, 0), (6, false, 0)]);
        assert_eq!(lookup(3), [(4, true, 0), (6, false, 0)]);
        assert_eq!(lookup(4), [(4, true, 1), (6, false, 0)]);
        assert_eq!(lookup(5), [(6, false, 0)]);
        assert_eq!(lookup(9), [(6, false, 4)]);
        assert!(lookup(10).is_empty());
    }

    fn file(offset_in_torrent: u64, len: u64) -> FileInfo {
        FileInfo {
            relative_filename: Default::default(),
            offset_in_torrent,
            piece_range: 0..1,
            attrs: Default::default(),
            len,
        }
    }

    #[test]
    fn offsets_preserve_storage_indices_across_empty_files_and_padding() {
        let mut pad = file(3, 2);
        pad.attrs.padding = true;
        let files = [
            file(0, 0),
            file(0, 3),
            file(3, 0),
            file(3, 0),
            pad,
            file(5, 0),
            file(5, 4),
            file(9, 0),
        ];
        let positions = |offset| {
            files_from_offset(&files, offset)
                .map(|(idx, _, pos)| (idx, pos))
                .collect::<Vec<_>>()
        };
        assert_eq!(positions(0), [(1, 0), (4, 0), (6, 0)]);
        assert_eq!(positions(2), [(1, 2), (4, 0), (6, 0)]);
        assert_eq!(positions(3), [(4, 0), (6, 0)]);
        assert_eq!(positions(4), [(4, 1), (6, 0)]);
        assert_eq!(positions(5), [(6, 0)]);
        assert_eq!(positions(8), [(6, 3)]);
        assert!(positions(9).is_empty());
    }

    #[test]
    fn offsets_remain_64_bit_in_first_and_later_files() {
        let end = (1u64 << 32) + 10;
        let files = [file(0, end), file(end, 3)];
        let first = |files: &[FileInfo], offset| {
            files_from_offset(files, offset)
                .next()
                .map(|(idx, _, pos)| (idx, pos))
        };
        assert_eq!(first(&files[..1], end - 1), Some((0, end - 1)));
        assert_eq!(first(&files[..1], end), None);
        assert_eq!(first(&files, end), Some((1, 0)));
        assert_eq!(first(&files, end + 1), Some((1, 1)));
    }
}
