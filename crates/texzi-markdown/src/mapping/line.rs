//! A literal paragraph has the same scalar sequence in source and view.
//! Share the immutable run already held by the view. A checkpoint only stores
//! offsets, never a second editable string or a chain of previous revisions.
use super::{Unit, verbatim_units};
use std::sync::{Arc, OnceLock};

const STEP: usize = 128;

#[derive(Clone, Debug)]
pub(super) struct LineIndex {
    text: Arc<str>,
    starts: Vec<(usize, usize)>,
    count: usize,
    dense: OnceLock<Vec<Unit>>,
}

impl LineIndex {
    pub(super) fn new(text: Arc<str>) -> Self {
        let count = text.chars().count();
        let mut starts = Vec::with_capacity(count.div_ceil(STEP));
        let mut rich = 1;
        for (i, (byte, ch)) in text.char_indices().enumerate() {
            if i % STEP == 0 {
                starts.push((byte, rich));
            }
            rich += ch.len_utf16();
        }
        Self {
            text,
            starts,
            count,
            dense: OnceLock::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.count
    }

    pub(super) fn checkpoint_count(&self) -> Option<usize> {
        self.dense.get().is_none().then_some(self.starts.len())
    }

    pub(super) fn units(&self) -> &[Unit] {
        self.dense.get_or_init(|| {
            let mut units = Vec::with_capacity(self.count);
            units.extend(verbatim_units(&self.text, 0, 1));
            units
        })
    }

    // At an interior text edge either neighbour gives the same answer.
    // Keep the final edge as well, including the end of a full last chunk.
    fn chunk(&self, at: usize, rich_axis: bool) -> impl Iterator<Item = Unit> + '_ {
        let i = self
            .starts
            .partition_point(|&(byte, rich)| (if rich_axis { rich } else { byte }) <= at);
        let (byte, rich) = self.starts[i.saturating_sub(1)];
        verbatim_units(&self.text[byte..], byte, rich).take(STEP)
    }

    pub(super) fn edge(&self, at: usize, rich_axis: bool) -> Option<Unit> {
        self.chunk(at, rich_axis)
            .find(|u| (if rich_axis { u.rich.end } else { u.source.end }) >= at)
    }

    pub(super) fn unit_at(&self, at: usize) -> Option<Unit> {
        self.chunk(at, true).find(|unit| unit.rich.contains(&at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::{DecodedLeaf, SharedUnits, bind_text};

    #[test]
    fn sampled_coordinates_match_dense_edges_across_checkpoints_and_surrogates() {
        let raw = "a中𠀀e\u{301}👩‍💻".repeat(50);
        for n in [1, STEP - 1, STEP, STEP + 1, 2 * STEP, 2 * STEP + 3] {
            let text = raw.chars().take(n).collect::<String>();
            let leaf = DecodedLeaf::prose(&text, &text, 0).unwrap();
            let mut reference: SharedUnits = bind_text(&[(1, &text)], vec![leaf]).unwrap().into();
            let mut index = SharedUnits::literal_line(Arc::from(text.as_str()));
            for (a, b) in [(0, 0), (0, 9), (9, 2)] {
                index.shift_source_between(a, b).unwrap();
                reference.shift_source_between(a, b).unwrap();
                for pos in 0..=text.encode_utf16().count() + 2 {
                    assert_eq!(index.to_source(n, pos), reference.to_source(n, pos));
                    assert_eq!(index.unit_at(n, pos), reference.unit_at(n, pos));
                }
                for byte in 0..=text.len() + b + 1 {
                    assert_eq!(index.to_rich(n, byte), reference.to_rich(n, byte));
                }
                assert_eq!(index.sparse_checkpoints(), Some(n.div_ceil(STEP)));
            }
            let detached = index.clone();
            assert!(index.endpoints().eq(reference.endpoints()));
            assert_eq!(index.sparse_checkpoints(), None);
            assert_eq!(index, reference);
            index.edit(Vec::clear);
            assert!(index.is_empty());
            assert_eq!(detached, reference);
        }
    }
}
