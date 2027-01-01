//! What the last edits wrote over. A view that follows the text of another one
//! has that text before and after them. The two do not say which line or block
//! went, since the next one can read the same.
use super::{NativeView, doc};
use doc::Affinity::{After, Before};
use nsh_base::editor::ExternalSelections;
use std::{cell::RefCell, collections::VecDeque, ops::Range};

/// More revisions than a view is ever behind, also while an input method holds
/// it back. What is older is not known.
const KEPT: usize = 64;
/// More places than this are not followed, so that little is held here.
const PLACES: usize = 256;

/// One edit, as places of the text before it.
#[derive(Clone, Debug)]
pub(crate) enum Rewrite {
    Edits {
        /// From the front, each with the length of what is there now.
        edits: Vec<(Range<usize>, usize)>,
        /// What went, from the front. All that was selected where an edit was
        /// made is new, also where the edit itself only names what differs. Parts
        /// with nothing but blanks between them are one.
        gone: Vec<Range<usize>>,
    },
    /// Many places in one go, or blocks that changed places.
    Bulk(doc::BulkMap),
}

/// How the text of one display became that of the next one.
#[derive(Clone, Copy)]
pub(crate) struct Rewritten<'a> {
    pub(crate) steps: &'a [Rewrite],
    /// The user of this very view did it, where its caret is.
    pub(crate) own: bool,
}

pub(super) type History = RefCell<VecDeque<(doc::DocId, u64, Option<Rewrite>)>>;

impl Rewrite {
    /// Edits of the text `old`, made with these selections.
    pub(crate) fn new(
        old: &str,
        edits: &[(Range<usize>, String)],
        selections: &ExternalSelections,
    ) -> Self {
        let edits = edits.iter().map(|(at, text)| (at.clone(), text.len()));
        let selected = selections.ranges.iter().map(|&(a, h)| a.min(h)..a.max(h));
        Self::edits(edits.collect(), selected, |gap| {
            let gap = old.get(gap);
            gap.is_some_and(|text| text.chars().all(char::is_whitespace))
        })
    }

    fn of(receipt: &doc::Receipt) -> Option<Self> {
        if let Some(map) = &receipt.bulk {
            let small = map.run_count() <= PLACES && map.spill_bytes() == 0;
            return small.then(|| Self::Bulk(map.clone()));
        }
        if receipt.forward.len() > PLACES {
            return None;
        }
        let edits = receipt.forward.iter();
        let edits = edits.map(|d| (d.range.clone(), d.text.len()));
        let old = receipt.previous_body.source();
        let selected = receipt.selected.iter().cloned();
        Some(Self::edits(edits.collect(), selected, |gap| {
            let gap = old.get_byte_slice(gap);
            gap.is_some_and(|text| text.chars().all(char::is_whitespace))
        }))
    }

    fn edits(
        edits: Vec<(Range<usize>, usize)>,
        selected: impl Iterator<Item = Range<usize>>,
        blank: impl Fn(Range<usize>) -> bool,
    ) -> Self {
        let written = |all: &Range<usize>| {
            let first = edits.partition_point(|(range, _)| range.end <= all.start);
            let first = edits.get(first);
            !all.is_empty() && first.is_some_and(|(range, _)| range.start < all.end)
        };
        let own = edits.iter().map(|(range, _)| range.clone());
        let parts = own
            .filter(|range| !range.is_empty())
            .chain(selected.filter(written));
        let mut parts: Vec<_> = parts.collect();
        parts.sort_unstable_by_key(|range| range.start);
        let mut gone: Vec<Range<usize>> = Vec::new();
        for part in parts {
            match gone.last_mut() {
                Some(last) if part.start <= last.end || blank(last.end..part.start) => {
                    last.end = last.end.max(part.end);
                }
                _ => gone.push(part),
            }
        }
        Self::Edits { edits, gone }
    }

    /// Where a part of the text is afterwards, and whether some of it is new.
    /// `None` if one of its ends went, or if it was written over as a whole.
    fn followed(&self, part: &Range<usize>) -> Option<(Range<usize>, bool)> {
        let Self::Edits { edits, .. } = self else {
            let there = self.at(part.start, After)..self.at(part.end, Before);
            return (there.start + part.len() == there.end).then_some((there, false));
        };
        let (mut start, mut end, mut inside) = (part.start, part.end, false);
        for (range, len) in edits {
            if range.end <= part.start {
                start = start + len - range.len();
            } else if part.end <= range.start {
                break;
            } else if part.start < range.start && range.end < part.end {
                inside = true;
            } else {
                return None;
            }
            end = end + len - range.len();
        }
        (!inside || !self.replaces(part)).then_some((start..end, inside))
    }

    /// Whether nothing is left of a part of the text that has no blanks around
    /// it, whoever wrote how much of it.
    pub(crate) fn replaces(&self, part: &Range<usize>) -> bool {
        let Self::Edits { edits, gone } = self else {
            return false;
        };
        let covers = |all: &Range<usize>| all.start <= part.start && part.end <= all.end;
        let touches = |range: &Range<usize>| range.start < part.end && part.start < range.end;
        gone.iter().any(covers) && edits.iter().any(|(range, _)| touches(range))
    }

    /// Where an offset is afterwards.
    pub(crate) fn at(&self, offset: usize, affinity: doc::Affinity) -> usize {
        let edits = match self {
            Self::Bulk(map) => return map.map_offset(offset, affinity),
            Self::Edits { edits, .. } => edits,
        };
        let mut at = offset;
        for (range, len) in edits {
            if offset < range.start || offset == range.start && affinity == Before {
                break;
            }
            if offset < range.end {
                let start = at - (offset - range.start);
                return if affinity == After {
                    start + len
                } else {
                    start
                };
            }
            at = at + len - range.len();
        }
        at
    }
}

impl Rewritten<'_> {
    /// The same over all edits, for a part of the text `old` that became `new`.
    pub(crate) fn followed(
        &self,
        part: &Range<usize>,
        old: &str,
        new: &str,
    ) -> Option<(Range<usize>, bool)> {
        let (mut at, mut changed) = (part.clone(), false);
        for step in self.steps {
            let (next, inside) = step.followed(&at)?;
            (at, changed) = (next, changed || inside);
        }
        let bulk = self
            .steps
            .iter()
            .any(|step| matches!(step, Rewrite::Bulk(_)));
        let same = old.get(part.clone())? == new.get(at.clone())?;
        // What is said to be untouched has to read as it did. A change of many
        // places does not say what it did to this one.
        (same || changed && !bulk).then_some((at, changed))
    }

    /// Whether one of the edits left nothing of a part of the text.
    pub(crate) fn replaces(&self, part: &Range<usize>) -> bool {
        let mut at = part.clone();
        self.steps.iter().any(|step| {
            let gone = step.replaces(&at);
            at = step.at(at.start, Before)..step.at(at.end, After);
            gone
        })
    }

    /// Where a line goes on that the user of this view wrote in, or wrote anew.
    /// `top` is the start of the line with its markers.
    pub(crate) fn written_in(&self, line: &Range<usize>, top: usize) -> Option<usize> {
        let (true, [Rewrite::Edits { edits, .. }]) = (self.own, self.steps) else {
            return None;
        };
        let mut at = line.start;
        for (range, len) in edits {
            let inside = line.start <= range.start && range.end <= line.end;
            if !inside && range.end <= top {
                at = at + len - range.len();
            } else if !inside && range.start < line.end {
                return None;
            }
        }
        Some(at)
    }
}

impl NativeView {
    pub(super) fn note_rewrite(&self, receipt: &doc::Receipt) {
        let mut last = self.owner.rewrites.borrow_mut();
        if last.len() == KEPT {
            last.pop_front();
        }
        let made = &receipt.snapshot;
        last.push_back((made.doc, made.revision.0, Rewrite::of(receipt)));
    }

    /// All edits from one revision to another. `None` if they are not known.
    pub(crate) fn rewrites(&self, from: u64, to: u64) -> Option<Vec<Rewrite>> {
        let doc = self.inspect(|store, view| store.view(view).ok().map(|view| view.doc))?;
        let last = self.owner.rewrites.borrow();
        let wanted = |made: u64| from < made && made <= to;
        let steps = last
            .iter()
            .filter(|(of, made, _)| *of == doc && wanted(*made));
        let steps = steps
            .map(|(_, _, step)| step.clone())
            .collect::<Option<Vec<_>>>()?;
        (steps.len() as u64 == to.checked_sub(from)?).then_some(steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::editor::ExternalDocument;

    fn write(view: &NativeView, edits: Vec<(Range<usize>, String)>, after: usize) {
        let now = view.snapshot().unwrap();
        let after = ExternalSelections {
            primary: 0,
            ranges: vec![(after, after)],
        };
        let kind = doc::InputKind::Structural;
        view.edit_scoped(now.revision, now.view_epoch, edits, after, kind)
            .unwrap();
    }

    fn select(view: &NativeView, range: Range<usize>) {
        let now = view.snapshot().unwrap();
        let ranges = vec![(range.end, range.start)];
        let selections = ExternalSelections { primary: 0, ranges };
        view.select(now.revision, now.view_epoch, selections)
            .unwrap();
    }

    /// The same text can come about in many ways, and only the Store says which
    /// one it was.
    #[test]
    fn a_line_is_followed_through_what_was_written_and_not_through_what_differs() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let raw = "|a|b|\n|a|b|\n|c|d|";
        let view = NativeView::fixture(raw);
        let text = |view: &NativeView| view.snapshot().unwrap().rope.to_string();
        let follow = |from: u64, old: &str, part: Range<usize>| {
            let now = view.snapshot().unwrap();
            let steps = view.rewrites(from, now.revision)?;
            let by = Rewritten {
                steps: &steps,
                own: false,
            };
            by.followed(&part, old, &now.rope.to_string())
        };
        // The first of two equal lines goes, then it comes back.
        write(&view, vec![(0..6, String::new())], 0);
        assert_eq!(follow(0, raw, 0..5), None);
        assert_eq!(follow(0, raw, 6..11), Some((0..5, false)));
        let less = text(&view);
        view.undo_redo(true).unwrap();
        assert_eq!(follow(1, &less, 0..5), Some((6..11, false)));
        assert_eq!(follow(0, raw, 0..5), None, "it was gone for a while");
        assert_eq!(follow(0, raw, 12..17), Some((12..17, false)));
        // Cut down to what differs, for a line that was selected as a whole.
        select(&view, 6..11);
        write(&view, vec![(7..10, "x|y".into())], 0);
        assert_eq!(follow(2, raw, 6..11), None);
        assert_eq!(follow(2, raw, 0..5), Some((0..5, false)));
        // To take it back is the same the other way round, and so is Redo.
        let new = text(&view);
        view.undo_redo(true).unwrap();
        assert_eq!(text(&view), raw);
        assert_eq!(follow(3, &new, 6..11), None);
        select(&view, 0..0);
        view.undo_redo(false).unwrap();
        assert_eq!(follow(4, raw, 6..11), None);
        assert_eq!(follow(4, raw, 12..17), Some((12..17, false)));
        // An edit of a part leaves the line what it is.
        write(&view, vec![(7..8, "z".into())], 0);
        assert_eq!(follow(5, &new, 6..11), Some((6..11, true)));
        // Two lines change places in one go.
        let before = text(&view);
        view.sibling()
            .unwrap()
            .transpose_source_blocks(6, 0, 0..5, 6..11)
            .unwrap();
        assert_eq!(text(&view), "|z|y|\n|a|b|\n|c|d|");
        assert_eq!(follow(6, &before, 0..5), Some((6..11, false)));
        assert_eq!(follow(6, &before, 6..11), Some((0..5, false)));
        assert_eq!(follow(5, &new, 6..11), None, "changed, and then moved");
        // Too long ago.
        for _ in 0..KEPT {
            write(&view, vec![(0..0, "x".into())], 0);
        }
        let now = view.snapshot().unwrap().revision;
        assert!(view.rewrites(now - KEPT as u64, now).is_some());
        assert!(view.rewrites(now - KEPT as u64 - 1, now).is_none());
        assert!(view.rewrites(now, now - 1).is_none());
        assert_eq!(view.rewrites(now, now).map(|steps| steps.len()), Some(0));
    }

    /// C11. Several edits of one step can leave nothing of a text together, each
    /// with a part of it.
    #[test]
    fn what_several_edits_write_over_together_is_gone() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let raw = "甲\nab cd\n  ef\n乙";
        let code = "ab cd\n  ef";
        let place = |text: &str, part: &str| {
            let at = text.find(part).unwrap();
            at..at + part.len()
        };
        for (edits, selected, gone) in [
            // Side by side, and with only blanks between them.
            (vec![("ab ", "x"), ("cd\n  ef", "y z")], "", true),
            (vec![("ab", "x"), ("cd", "y"), ("ef", "z")], "", true),
            // One letter is left of it.
            (vec![("ab ", "x"), ("d\n  ef", "y")], "", false),
            (vec![("a", "x"), ("cd\n  ef", "y")], "", false),
            (vec![("ab", "x"), ("ef", "z")], "", false),
            // The other part was selected, and an edit is in that as well.
            (vec![("ab", "x"), ("c", "y")], "cd\n  ef", true),
            (vec![("ab", "x")], "cd\n  ef", false),
            (vec![("甲", "x")], raw, false),
            // Text between its letters leaves all of them.
            (vec![("b cd", "b x cd")], "", false),
        ] {
            let view = NativeView::fixture(raw);
            if !selected.is_empty() {
                select(&view, place(raw, selected));
            }
            let new = edits.iter().map(|(from, to)| {
                let at = place(raw, from);
                match to.strip_prefix(from.split(' ').next().unwrap()) {
                    Some(text) if text.ends_with("cd") => (at.start + 1..at.start + 1, " x".into()),
                    _ => (at, (*to).to_owned()),
                }
            });
            write(&view, new.collect(), 0);
            let replaced = |from: u64, part: Range<usize>| {
                let now = view.snapshot().unwrap().revision;
                let steps = view.rewrites(from, now).unwrap();
                let by = Rewritten {
                    steps: &steps,
                    own: false,
                };
                by.replaces(&part)
            };
            assert_eq!(replaced(0, place(raw, code)), gone, "{edits:?}");
            // The same way back, and once more.
            let text = view.snapshot().unwrap().rope.to_string();
            let new = place(raw, code).start..text.find("\n乙").unwrap();
            view.undo_redo(true).unwrap();
            assert_eq!(replaced(1, new), gone, "undo {edits:?}");
            view.undo_redo(false).unwrap();
            assert_eq!(replaced(2, place(raw, code)), gone, "redo {edits:?}");
        }
    }

    /// N05. Little is kept of an edit, however much was selected for it.
    #[test]
    fn a_column_of_many_rows_is_kept_by_what_was_written() {
        let rows = 5_000;
        let old = "ab\n".repeat(rows);
        let ranges = (0..rows).map(|row| (row * 3, row * 3 + 1)).collect();
        let selections = ExternalSelections { primary: 0, ranges };
        let edits = [(3..4, "x".to_owned()), (9..13, String::new())];
        let Rewrite::Edits { gone, .. } = Rewrite::new(&old, &edits, &selections) else {
            panic!("edits are edits");
        };
        assert_eq!(gone, [3..4, 9..13]);
    }
}
