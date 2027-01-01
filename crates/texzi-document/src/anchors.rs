use crate::{Delta, Error, Receipt, SourceByte};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Before,
    After,
}

impl Receipt {
    /// Maps a logical anchor independently of any active view. No UI ownership.
    pub fn map_anchor(&self, p: SourceByte, affinity: Affinity) -> Result<SourceByte, Error> {
        if p.doc != self.snapshot.doc {
            return Err(Error::InvalidDoc);
        }
        if p.revision != self.previous {
            return Err(Error::StaleRevision);
        }
        self.previous_body.scalar(p.offset)?;
        if let Some(map) = &self.bulk {
            return Ok(SourceByte::at(
                &self.snapshot,
                map.map_offset(p.offset, affinity),
            ));
        }
        let at = Mapper::new(&self.forward, affinity).at(p.offset);
        Ok(SourceByte::at(
            &self.snapshot,
            at.ok_or(Error::InvalidBoundary)?,
        ))
    }
}

/// Where offsets are behind ordered edits of their text. Those that are asked
/// for from the front take one pass over the edits together.
pub(crate) struct Mapper<'a> {
    edits: &'a [Delta],
    affinity: Affinity,
    /// How many edits the last offset has in front of it, and their shift.
    passed: usize,
    shift: isize,
    last: usize,
}

impl<'a> Mapper<'a> {
    pub(crate) fn new(edits: &'a [Delta], affinity: Affinity) -> Self {
        Self {
            edits,
            affinity,
            passed: 0,
            shift: 0,
            last: 0,
        }
    }

    pub(crate) fn at(&mut self, at: usize) -> Option<usize> {
        if at < self.last {
            (self.passed, self.shift) = (0, 0);
        }
        self.last = at;
        while let Some(d) = self.edits.get(self.passed) {
            #[cfg(test)]
            LOOKED_AT.set(LOOKED_AT.get() + 1);
            if at < d.range.start {
                break;
            }
            // A deletion's right endpoint is outside its half-open interval.
            if at < d.range.end {
                let start = d.range.start.checked_add_signed(self.shift)?;
                return Some(match self.affinity {
                    Affinity::After => start + d.text.len(),
                    Affinity::Before => start,
                });
            }
            // What is inserted here, and all that begins here, is behind it.
            if at == d.range.start && self.affinity == Affinity::Before {
                break;
            }
            self.shift += d.text.len() as isize - (d.range.end - d.range.start) as isize;
            self.passed += 1;
        }
        at.checked_add_signed(self.shift)
    }
}

#[cfg(test)]
thread_local! {
    /// Edits that were looked at, over all offsets.
    static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Anchor, HistoryBudget, InputKind, ModeTag, Profile, Selection, SelectionSet, Snapshot,
        Store,
    };
    use std::ops::Range;

    fn delta(range: Range<usize>, len: usize) -> Delta {
        Delta {
            range,
            text: "x".repeat(len),
            eols: vec![],
        }
    }

    /// Each offset by itself, in the words of the rule.
    fn alone(edits: &[Delta], at: usize, affinity: Affinity) -> usize {
        let moved = |d: &&Delta| {
            let inserted = d.range.is_empty() && d.range.start == at;
            d.range.end <= at && !(inserted && affinity == Affinity::Before)
        };
        let less: usize = edits.iter().filter(moved).map(|d| d.range.len()).sum();
        let more: usize = edits.iter().filter(moved).map(|d| d.text.len()).sum();
        let over = edits
            .iter()
            .find(|d| d.range.start <= at && at < d.range.end);
        match over {
            Some(d) if affinity == Affinity::After => d.range.start + d.text.len() + more - less,
            Some(d) => d.range.start + more - less,
            None => at + more - less,
        }
    }

    #[test]
    fn offsets_in_any_order_are_where_each_one_is_by_itself() {
        let mut seed = 7u64;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        for _ in 0..3_000 {
            // Next to each other, and several insertions at one place.
            let (mut edits, mut at) = (Vec::new(), 0);
            for _ in 0..below(7) {
                let start = at + below(3);
                at = start + below(4);
                edits.push(delta(start..at, below(4)));
            }
            let mut offsets: Vec<usize> = (0..=at + 2).flat_map(|at| [at, at]).collect();
            for affinity in [Affinity::Before, Affinity::After] {
                for _ in 0..2 {
                    let mut mapper = Mapper::new(&edits, affinity);
                    for &at in &offsets {
                        let there = alone(&edits, at, affinity);
                        assert_eq!(mapper.at(at), Some(there), "{at} {affinity:?} {edits:?}");
                    }
                    for i in 1..offsets.len() {
                        offsets.swap(i, below(i + 1));
                    }
                }
                offsets.sort_unstable();
            }
        }
    }

    /// N05. One column over all rows is as many selections as edits. To take that
    /// back looked at each edit for each selection.
    #[test]
    fn to_take_back_an_edit_at_many_selections_takes_one_pass() {
        const ROWS: usize = 20_000;
        let mut store = Store::new(HistoryBudget::default());
        let raw = "ab\n".repeat(ROWS);
        let first = store.open_utf8(&raw, Profile::default(), false).unwrap();
        let place = |now: &Snapshot, offset| Anchor {
            position: SourceByte::at(now, offset),
            affinity: Affinity::Before,
        };
        let column = SelectionSet {
            selections: (0..ROWS)
                .map(|row| Selection {
                    ends_at_wrap: false,
                    anchor: place(&first, row * 3),
                    head: place(&first, row * 3 + 1),
                })
                .collect(),
            primary: 0,
            rectangular: true,
        };
        let top = place(&first, 0);
        let view = store
            .open_view(first.doc, ModeTag::Source, column, top, 0)
            .unwrap();
        let plan = store
            .plan_view_edits(
                view.id,
                first.revision,
                view.epoch,
                (0..ROWS)
                    .map(|row| (row * 3..row * 3 + 1, "xyz".into()))
                    .collect(),
                (0..ROWS).map(|row| (row * 5 + 3, row * 5 + 3)).collect(),
                0,
                InputKind::Structural,
                0,
            )
            .unwrap();
        let done = store.submit_view(plan).unwrap();
        assert!(!done.is_bulk());
        assert_eq!(done.selected.len(), ROWS);
        for redo in [false, true] {
            LOOKED_AT.set(0);
            let epoch = store.view(view.id).unwrap().epoch;
            let receipt = match redo {
                false => store.undo_view(view.id, epoch).unwrap(),
                true => store.redo_view(view.id, epoch).unwrap(),
            };
            let (step, len) = if redo { (3, 1) } else { (5, 3) };
            let column = (0..ROWS).map(|row| row * step..row * step + len);
            assert!(receipt.selected.iter().cloned().eq(column), "{redo}");
            // Both ends of each selection, and each edit for both of them.
            assert!(LOOKED_AT.get() <= 4 * ROWS + 8, "{}", LOOKED_AT.get());
        }
    }
}
