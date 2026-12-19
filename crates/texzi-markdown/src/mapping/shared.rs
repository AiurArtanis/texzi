//! Reuse an unchanged block's mappings as edits move its absolute source
//! position. Rich coordinates remain local to the same block.
use super::{Position, Unit, UnitEdges, Unmapped, line::LineIndex, shifted_range};
use std::{
    ops::{Deref, Range},
    slice,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug)]
enum Buffer {
    Dense(Vec<Unit>),
    Line(Box<LineIndex>),
}

impl Default for Buffer {
    fn default() -> Self {
        Self::Dense(Vec::new())
    }
}

impl Deref for Buffer {
    type Target = [Unit];

    fn deref(&self) -> &[Unit] {
        match self {
            Self::Dense(units) => units,
            Self::Line(line) => line.units(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SharedUnits {
    original: Arc<Buffer>,
    original_start: usize,
    current: Range<usize>,
    absolute: OnceLock<Arc<Buffer>>,
}

impl From<Vec<Unit>> for SharedUnits {
    fn from(units: Vec<Unit>) -> Self {
        let current = extent(&units);
        Self {
            original: Arc::new(Buffer::Dense(units)),
            original_start: current.start,
            current,
            absolute: OnceLock::new(),
        }
    }
}

fn extent(units: &[Unit]) -> Range<usize> {
    let Some(first) = units.first() else {
        return 0..0;
    };
    units
        .iter()
        .skip(1)
        .fold(first.source.clone(), |span, unit| {
            span.start.min(unit.source.start)..span.end.max(unit.source.end)
        })
}

impl SharedUnits {
    /// Only for one verified, nonempty, unmarked paragraph at byte zero.
    pub(crate) fn literal_line(text: Arc<str>) -> Self {
        debug_assert!(!text.is_empty());
        Self {
            original_start: 0,
            current: 0..text.len(),
            original: Arc::new(Buffer::Line(Box::new(LineIndex::new(text)))),
            absolute: OnceLock::new(),
        }
    }

    fn line(&self, split: usize) -> Option<&LineIndex> {
        match &*self.original {
            Buffer::Line(line) if split == line.len() => Some(line),
            _ => None,
        }
    }

    /// Number of sparse offset pairs while no complete unit array is cached.
    pub fn sparse_checkpoints(&self) -> Option<usize> {
        self.line(self.len())?.checkpoint_count()
    }

    /// Both extrema are known when a block is built. The complete result fits
    /// if and only if both bounds do, even across repeated changes of direction.
    pub fn shift_source_between(&mut self, old: usize, new: usize) -> Option<()> {
        if old != new && !self.is_empty() {
            let next = shifted_range(&self.current, old, new)?;
            self.current = next;
            self.absolute.take();
        }
        Some(())
    }

    fn edges(&self, split: usize) -> UnitEdges<'_> {
        let (text, objects) = self.original.split_at(split);
        UnitEdges::new(text, objects)
    }

    fn absolute_byte(&self, original: usize) -> usize {
        self.current.start + (original - self.original_start)
    }

    fn original_byte(&self, absolute: usize) -> usize {
        self.original_start + (absolute - self.current.start)
    }

    /// Each unit's start and end, as (absolute source byte, block-local UTF-16).
    /// Preserve storage order and shared edges for nearest-position tie breaking.
    pub fn endpoints(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.original.iter().flat_map(|unit| {
            [
                (self.absolute_byte(unit.source.start), unit.rich.start),
                (self.absolute_byte(unit.source.end), unit.rich.end),
            ]
        })
    }

    pub fn to_source(&self, split: usize, rich: usize) -> Position {
        let position = if let Some(line) = self.line(split) {
            let Some(unit) = line.edge(rich, true) else {
                return Position::Unmappable(Unmapped::NoOwnedBoundary);
            };
            UnitEdges::new(&[unit], &[]).to_source(rich)
        } else {
            self.edges(split).to_source(rich)
        };
        match position {
            Position::Exact(byte) => Position::Exact(self.absolute_byte(byte)),
            Position::BoundaryOnly(mut bytes) => {
                for byte in &mut bytes {
                    *byte = self.absolute_byte(*byte);
                }
                Position::BoundaryOnly(bytes)
            }
            missing => missing,
        }
    }

    pub fn to_rich(&self, split: usize, absolute: usize) -> Position {
        if absolute < self.current.start || absolute > self.current.end {
            return Position::Unmappable(Unmapped::NoOwnedBoundary);
        }
        let byte = self.original_byte(absolute);
        if let Some(line) = self.line(split) {
            let Some(unit) = line.edge(byte, false) else {
                return Position::Unmappable(Unmapped::NoOwnedBoundary);
            };
            return UnitEdges::new(&[unit], &[]).to_rich(byte);
        }
        self.edges(split).to_rich(byte)
    }

    fn absolute_unit(&self, unit: &Unit) -> Unit {
        Unit {
            source: self.absolute_byte(unit.source.start)..self.absolute_byte(unit.source.end),
            rich: unit.rich.clone(),
        }
    }

    pub fn unit_at(&self, split: usize, rich: usize) -> Option<Unit> {
        if let Some(line) = self.line(split) {
            return Some(self.absolute_unit(&line.unit_at(rich)?));
        }
        self.edges(split)
            .unit_at(rich)
            .map(|unit| self.absolute_unit(unit))
    }

    pub fn covered_rich_span(&self, split: usize, absolute: &Range<usize>) -> Option<Range<usize>> {
        let start = absolute.start.max(self.current.start);
        let end = absolute.end.min(self.current.end);
        if start >= end {
            return None;
        }
        self.edges(split)
            .covered_rich_span(&(self.original_byte(start)..self.original_byte(end)))
    }

    pub fn len(&self) -> usize {
        match &*self.original {
            Buffer::Dense(units) => units.len(),
            Buffer::Line(line) => line.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Shape-changing import operations (e.g. a displayed wiki alias) edit
    /// only this block, even if a previously built projection still holds it.
    pub fn edit(&mut self, update: impl FnOnce(&mut Vec<Unit>)) {
        if self.current.start != self.original_start || matches!(&*self.original, Buffer::Line(_)) {
            self.original = self.absolute.take().unwrap_or_else(|| self.translated());
        }
        let Buffer::Dense(units) = Arc::make_mut(&mut self.original) else {
            unreachable!("translated edit buffer must be dense");
        };
        update(units);
        self.current = extent(&self.original);
        self.original_start = self.current.start;
    }

    fn translated(&self) -> Arc<Buffer> {
        Arc::new(Buffer::Dense(
            self.original
                .iter()
                .map(|unit| self.absolute_unit(unit))
                .collect(),
        ))
    }
}

impl Deref for SharedUnits {
    type Target = [Unit];
    fn deref(&self) -> &[Unit] {
        if self.current.start == self.original_start {
            &self.original
        } else {
            self.absolute.get_or_init(|| self.translated())
        }
    }
}

impl<'a> IntoIterator for &'a SharedUnits {
    type Item = &'a Unit;
    type IntoIter = slice::Iter<'a, Unit>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl PartialEq for SharedUnits {
    fn eq(&self, other: &Self) -> bool {
        self[..] == other[..]
    }
}
impl Eq for SharedUnits {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_scan_after_cache_invalidation_preserves_order_without_materializing() {
        let mut units = SharedUnits::from(vec![
            Unit {
                rich: 1..3,
                source: 10..14,
            },
            Unit {
                rich: 4..5,
                source: 18..19,
            },
            Unit {
                rich: 3..4,
                source: 14..18,
            },
        ]);
        units.shift_source_between(10, 12).unwrap();
        let mut current = 12;
        for next in [16, 7] {
            assert_eq!(units[0].source.start, current);
            assert!(units.absolute.get().is_some());
            units.shift_source_between(current, next).unwrap();
            assert!(units.absolute.get().is_none());
            assert!(units.endpoints().eq([
                (next, 1),
                (next + 4, 3),
                (next + 8, 4),
                (next + 9, 5),
                (next + 4, 3),
                (next + 8, 4),
            ]));
            assert!(units.absolute.get().is_none());
            current = next;
        }
    }

    #[test]
    fn reusing_a_follower_across_forward_and_reverse_edits_needs_no_new_units() {
        let base = SharedUnits::from(vec![
            Unit {
                rich: 1..2,
                source: 100..101,
            },
            Unit {
                rich: 3..4,
                source: 115..120,
            },
            Unit {
                rich: 2..3,
                source: 101..115,
            },
        ]);
        let mut follower = base.clone();
        let mut previous = 100;
        for next in [106, 109, 104, 95, 100] {
            follower = follower.clone();
            assert_eq!(follower.shift_source_between(previous, next), Some(()));
            assert_eq!(follower.to_source(2, 3).sole_boundary(), Some(next + 15));
            assert_eq!(follower.to_rich(2, next + 1).sole_boundary(), Some(2));
            assert_eq!(
                follower.to_rich(2, next + 7),
                Position::Unmappable(Unmapped::InsideUnit)
            );
            assert_eq!(follower.unit_at(2, 2).unwrap().source, next + 1..next + 15);
            assert_eq!(follower.covered_rich_span(2, &(0..usize::MAX)), Some(1..4));
            assert!(Arc::ptr_eq(&base.original, &follower.original));
            assert!(follower.absolute.get().is_none());
            previous = next;
        }
        assert_eq!(base.as_ptr(), follower.as_ptr());
        follower.shift_source_between(100, 102).unwrap();
        assert_eq!(follower[1].source, 117..122);
        assert!(follower.absolute.get().is_some());
        let old = follower.clone();
        assert_eq!(old.as_ptr(), follower.as_ptr());
        follower.shift_source_between(102, 103).unwrap();
        assert!(follower.absolute.get().is_none());
        assert_eq!(old[1].source, 117..122);
        assert_eq!(base[1].source, 115..120);
        // Editing one displayed shape detaches it, including after a shift.
        follower.edit(|units| units.truncate(1));
        assert!(!Arc::ptr_eq(&base.original, &follower.original));
        assert_eq!(follower[0].source, 103..104);
        assert_eq!(base.len(), 3);
    }
}
