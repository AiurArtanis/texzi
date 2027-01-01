//! Which block behind an edit is the one from before it. The picture of a
//! diagram outlives its text while the author writes, and must never appear
//! beside another diagram that came to the same place.
use super::{Projection, focus::Opened};
use crate::editor_owner::Rewritten;
use std::{
    cell::RefCell,
    ops::Range,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

/// The blocks that something refers to.
#[derive(Default, PartialEq)]
pub(crate) struct Identities(RefCell<Vec<Known>>);

#[derive(PartialEq)]
struct Known {
    id: u64,
    source: Range<usize>,
}

/// What is between the fences of a block, without the blanks around it.
fn inside(text: &str, block: &Range<usize>) -> Option<Range<usize>> {
    let raw = text.get(block.clone())?;
    let (start, end) = (raw.find('\n')? + 1, raw.rfind('\n')? + 1);
    let code = raw.get(start..end)?;
    let front = code.len() - code.trim_start().len();
    let start = block.start + start + front;
    Some(start..start + code.trim().len())
}

impl Identities {
    /// The same blocks after edits that are known one by one. A block that goes,
    /// or whose first or last character does, is no longer known. What is written
    /// over all of a block, or over all that it says, is another one, however
    /// much the two have in common.
    fn followed(&self, old: &str, new: &str, by: &Rewritten) -> Self {
        let known = self.0.borrow();
        let kept = known.iter().filter_map(|block| {
            let (source, changed) = by.followed(&block.source, old, new)?;
            let another = changed && by.replaces(&inside(old, &block.source)?);
            (!another).then_some(Known {
                id: block.id,
                source,
            })
        });
        Self(RefCell::new(kept.collect()))
    }
}

impl Projection {
    /// A number for the block with this source. It stays through every edit in
    /// the block, above it and below it, and goes with the block.
    pub(crate) fn identity(&self, block: &Range<usize>) -> u64 {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let mut known = self.identities.0.borrow_mut();
        if let Some(known) = known.iter().find(|known| known.source == *block) {
            return known.id;
        }
        let id = 1 + LAST.fetch_add(1, Relaxed);
        // One place has one block.
        let apart = |other: &Range<usize>| other.end <= block.start || block.end <= other.start;
        known.retain(|known| apart(&known.source));
        known.push(Known {
            id,
            source: block.clone(),
        });
        id
    }

    /// What a view knows of the text before goes on in this one: what is open
    /// as source, and which block is which. Nothing does if the edits between
    /// the two are not known.
    pub(crate) fn keep_places(&mut self, before: &Self, by: Option<Rewritten>) {
        let Some(by) = by else { return };
        let (old, new) = (before.source.as_str(), self.source.as_str());
        self.opened = before.opened.followed(old, new, &by);
        self.identities = before.identities.followed(old, new, &by);
    }

    /// Whether edits that led back to the same text left all of that in its place.
    pub(crate) fn places_stay(&self, by: Option<Rewritten>) -> bool {
        let Some(by) = by else {
            return self.opened == Opened::Nothing && self.identities.0.borrow().is_empty();
        };
        let text = self.source.as_str();
        self.opened.followed(text, text, &by) == self.opened
            && self.identities.followed(text, text, &by) == self.identities
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{editor_owner::Rewrite, rich_projection::manager};
    use nsh_base::editor::ExternalSelections;

    const A: &str = "~~~mermaid\nflowchart LR\n A --> B\n~~~";
    const B: &str = "~~~mermaid\nflowchart LR\n C -->\n~~~";

    fn place(p: &Projection, text: &str) -> Range<usize> {
        let start = p
            .source
            .find(text)
            .unwrap_or_else(|| panic!("{:?}", p.source));
        start..start + text.len()
    }

    /// The display after one edit, made where `selected` was selected.
    fn edited(
        p: &Projection,
        range: Range<usize>,
        text: &str,
        selected: Range<usize>,
    ) -> Projection {
        edited_at(p, &[(range, text)], selected)
    }

    /// The same for several edits of one step.
    fn edited_at(
        p: &Projection,
        edits: &[(Range<usize>, &str)],
        selected: Range<usize>,
    ) -> Projection {
        let edits = edits
            .iter()
            .map(|(at, text)| (at.clone(), text.to_string()));
        let edits: Vec<_> = edits.collect();
        let mut source = p.source.clone();
        for (range, text) in edits.iter().rev() {
            source.replace_range(range.clone(), text);
        }
        let selections = ExternalSelections {
            primary: 0,
            ranges: vec![(selected.end, selected.start)],
        };
        let steps = [Rewrite::new(&p.source, &edits, &selections)];
        let by = Rewritten {
            steps: &steps,
            own: false,
        };
        let mut next = p.follow(source, Vec::new(), None).unwrap();
        next.keep_places(p, Some(by));
        next
    }

    #[test]
    fn a_block_is_itself_after_edits_on_every_side_of_it() {
        let manager = manager();
        let text = format!("甲\n\n{A}\n\n乙\n\n{B}");
        let first = Projection::parse(manager.schema(), text).unwrap();
        let (a, b) = (
            first.identity(&place(&first, A)),
            first.identity(&place(&first, B)),
        );
        assert_ne!(a, b);
        assert_eq!(first.identity(&place(&first, A)), a);
        for (from, to, now) in [
            ("甲", "甲甲", A),
            ("甲\n\n", "", A),
            ("乙", "丙丁", A),
            ("A --> B", "A -->", "~~~mermaid\nflowchart LR\n A -->\n~~~"),
            (
                "A --> B",
                "A --> B\n B --> C",
                "~~~mermaid\nflowchart LR\n A --> B\n B --> C\n~~~",
            ),
            (
                "flowchart LR\n A",
                "flowchart TD\n D",
                "~~~mermaid\nflowchart TD\n D --> B\n~~~",
            ),
        ] {
            let range = place(&first, from);
            let next = edited(&first, range.clone(), to, range);
            assert_eq!(next.identity(&place(&next, now)), a, "{to:?}");
            assert_eq!(next.identity(&place(&next, B)), b, "{to:?}");
        }
    }

    /// C11. The picture of a diagram goes on as long as somebody edits it. What
    /// is written in its place is another one, whoever does that and however
    /// much the two texts have in common.
    #[test]
    fn a_block_that_goes_is_not_the_one_that_comes_to_its_place() {
        let manager = manager();
        let text = format!("甲\n\n{A}\n\n乙");
        let first = Projection::parse(manager.schema(), text.clone()).unwrap();
        let whole = place(&first, A);
        let a = first.identity(&whole);
        // Deleted, and another one written there.
        let gone = edited(&first, whole.start..whole.end + 2, "", 0..0);
        let at = gone.source.find('乙').unwrap();
        for new in [A, B] {
            let other = edited(&gone, at..at, &format!("{new}\n\n"), 0..0);
            assert_ne!(other.identity(&place(&other, new)), a);
        }
        // In one step: as a whole, as a whole that was cut down to what differs,
        // and all that is between the fences.
        let end = A.find("B\n").unwrap();
        let part = whole.start + A.find("A -->").unwrap()..whole.start + end + 1;
        let (new, code) = (place(&first, "A --> B"), "flowchart LR\n A --> B");
        assert_eq!(new, part);
        for (range, text, selected, same) in [
            (whole.clone(), B, 0..0, false),
            (part.clone(), "C -->", whole.clone(), false),
            (part.clone(), "C -->", 0..text.len(), false),
            (place(&first, code), &B[11..B.len() - 4], 0..0, false),
            (part.clone(), "C -->", place(&first, code), false),
            (part.clone(), "C -->", part, true),
        ] {
            let next = edited(&first, range.clone(), text, selected.clone());
            assert_eq!(next.source, first.source.replace(A, B));
            let now = next.identity(&place(&next, B));
            assert_eq!(now == a, same, "{range:?} {selected:?}");
        }
        // The same in several parts, side by side or a blank apart. Any word that
        // is left makes it an edit of the same diagram.
        let word = |text: &str| {
            let at = whole.start + A.find(text).unwrap();
            at..at + text.len()
        };
        for (parts, same) in [
            (vec!["flowchart LR\n", " A --> B"], false),
            (vec!["flowchart LR", "A --> B"], false),
            (vec!["flowchart", "LR", "A", "-->", "B"], false),
            (vec!["flowchart LR\n A", " --> B\n"], false),
            (vec!["LR", "A --> B"], true),
            (vec!["flowchart LR\n", "A", "B"], true),
        ] {
            let edits = parts.iter().map(|part| {
                let text = part.replace("LR", "TD").replace('A', "C").replace('B', "D");
                (word(part), text)
            });
            let edits: Vec<_> = edits.collect();
            let edits: Vec<_> = edits
                .iter()
                .map(|(at, text)| (at.clone(), &**text))
                .collect();
            let next = edited_at(&first, &edits, 0..0);
            let start = next.source.find("~~~").unwrap();
            let end = next.source.rfind("~~~").unwrap() + 3;
            assert_eq!(next.identity(&(start..end)) == a, same, "{parts:?}");
        }
        // An edit of other selected text leaves it what it is.
        let bold = edited(&first, 0..3, "**甲**", 0..text.len());
        assert_eq!(bold.identity(&place(&bold, A)), a);
        // Nobody knows what happened.
        let mut next = first.follow(text, Vec::new(), None).unwrap();
        next.keep_places(&first, None);
        assert_ne!(next.identity(&whole), a);
        // The first of two goes, and the other one is not it.
        let two = Projection::parse(manager.schema(), format!("{A}\n\n{B}")).unwrap();
        let (a, b) = (two.identity(&place(&two, A)), two.identity(&place(&two, B)));
        let one = edited(&two, 0..A.len() + 2, "", 0..0);
        assert_eq!(one.identity(&place(&one, B)), b);
        assert_ne!(a, b);
    }
}
