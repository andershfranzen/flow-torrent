use std::{ops::Range, path::PathBuf};

use crate::type_aliases::BS;
use librqbit_core::torrent_metainfo::FileDetailsAttrs;

#[derive(Debug, Clone)]
pub struct FileInfo {
    pub relative_filename: PathBuf,
    pub offset_in_torrent: u64,
    pub piece_range: std::ops::Range<u32>,
    pub attrs: FileDetailsAttrs,
    pub len: u64,
}

// Flow: preserve the first/last priority even when one or both are already reserved.
fn split_priorities(mut range: Range<usize>) -> (impl Iterator<Item = usize>, Range<usize>) {
    let ends = range.next().into_iter().chain(range.next_back());
    (ends, range)
}

impl FileInfo {
    pub fn piece_range_usize(&self) -> std::ops::Range<usize> {
        self.piece_range.start as usize..self.piece_range.end as usize
    }

    pub fn iter_piece_priorities(&self) -> impl Iterator<Item = usize> {
        let (ends, middle) = split_priorities(self.piece_range_usize());
        ends.chain(middle)
    }

    pub(crate) fn queued_pieces<'a>(&self, queue: &'a BS) -> impl Iterator<Item = usize> + 'a {
        let (ends, middle) = split_priorities(self.piece_range_usize());
        let start = middle.start;
        ends.filter(move |&i| queue[i])
            .chain(queue[middle].iter_ones().map(move |i| start + i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(range: Range<u32>) -> FileInfo {
        FileInfo {
            relative_filename: "test".into(),
            offset_in_torrent: 0,
            len: 0,
            piece_range: range,
            attrs: Default::default(),
        }
    }

    #[test]
    fn test_iter_piece_priorities() {
        let it = |r| file(r).iter_piece_priorities().collect::<Vec<_>>();
        assert_eq!(it(0..0), Vec::<usize>::new());

        assert_eq!(it(0..1), vec![0]);
        assert_eq!(it(0..2), vec![0, 1]);
        assert_eq!(it(0..3), vec![0, 2, 1]);
        assert_eq!(it(0..4), vec![0, 3, 1, 2]);
    }

    #[test]
    fn queued_pieces_preserve_priorities_at_unaligned_offsets() {
        // Include empty and single-piece files and ranges spanning two bytes.
        for len in 0..=8 {
            let file = file(5..5 + len);
            for mask in 0..=u8::MAX {
                let bytes = [mask, mask];
                let queue = BS::from_slice(&bytes);
                let expected = file.iter_piece_priorities().filter(|&i| queue[i]);
                assert!(file.queued_pieces(queue).eq(expected));
            }
        }
    }
}
