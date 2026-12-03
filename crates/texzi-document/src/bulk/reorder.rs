//! A structural move keeps the original text, byte aliases and line-ending runs.
#[cfg(test)]
mod tests;
use super::{BulkPart, PreparedBulk, PreparedBulkBuilder};
use crate::{Affinity, Error, Snapshot, SourceByte};
use std::{
    ops::Range,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SourceSwap {
    left: Range<usize>,
    right: Range<usize>,
}

impl SourceSwap {
    pub(crate) fn new(s: &Snapshot, a: Range<usize>, b: Range<usize>) -> Result<Self, Error> {
        let (left, right) = if a.start <= b.start { (a, b) } else { (b, a) };
        if left.is_empty() || right.is_empty() || left.end > right.start {
            return Err(Error::InvalidOverlap);
        }
        for offset in [left.start, left.end, right.start, right.end] {
            if !s.is_grapheme_boundary(SourceByte::at(s, offset))? {
                return Err(Error::InsideGrapheme);
            }
        }
        Ok(Self { left, right })
    }

    pub(crate) fn inverse(&self) -> Self {
        Self {
            left: self.left.start..self.left.start + self.right.len(),
            right: self.right.end - self.left.len()..self.right.end,
        }
    }

    pub(crate) fn map_offset(&self, byte: usize, affinity: Affinity) -> usize {
        let l = &self.left;
        let r = &self.right;
        let owns = |a: usize, b: usize| {
            a < b
                && ((a < byte && byte < b)
                    || (byte == a && affinity == Affinity::After)
                    || (byte == b && affinity == Affinity::Before))
        };
        if owns(l.start, l.end) {
            r.end - l.len() + (byte - l.start)
        } else if owns(r.start, r.end) {
            l.start + (byte - r.start)
        } else if owns(l.end, r.start) {
            l.start + r.len() + (byte - l.end)
        } else {
            byte
        }
    }

    pub(crate) fn prepare(self, snapshot: Snapshot) -> Result<PreparedBulk, Error> {
        let mut plan = PreparedBulkBuilder::new(snapshot, Arc::new(AtomicBool::new(false)));
        let l = &self.left;
        let r = &self.right;
        // Equal-looking blocks can still have distinct source identity and carets.
        plan.write_pieces(
            l.start..r.end,
            &[
                BulkPart::Original(r.clone()),
                BulkPart::Original(l.end..r.start),
                BulkPart::Original(l.clone()),
            ],
        )?;
        let mut prepared = plan.finish_preserving_moved_origins(true)?;
        if let Some(change) = &mut prepared.change {
            change.positions.swap = Some(self);
        }
        Ok(prepared)
    }
}
