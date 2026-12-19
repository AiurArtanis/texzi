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
