//! Which block behind an edit is the one from before it. The picture of a
//! diagram outlives its text while the author writes, and must never appear
//! beside another diagram that came to the same place.
use super::{Projection, local_parse::Change};
use nsh_base::editor::ExternalSelections;
use std::{
    cell::RefCell,
    ops::Range,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

/// The blocks that something refers to.
#[derive(Default)]
pub(crate) struct Identities(RefCell<Vec<Known>>);

struct Known {
    id: u64,
    source: Range<usize>,
    /// The next edit is made over all of it.
    selected: bool,
}

impl Identities {
    /// The same blocks after a change. One that goes, or whose first or last
    /// character does, is no longer known. What is written over a selected
    /// block is another one, however much the two have in common.
    fn followed(&self, old: &str, new: &str) -> Self {
        let known = self.0.borrow();
        if known.is_empty() {
            return Self::default();
        }
        let change = Change::between(old, new);
        let kept = known.iter().filter_map(|block| {
            let (source, inside) = change.followed(&block.source)?;
            (!(inside && block.selected)).then_some(Known {
                id: block.id,
                source,
                selected: false,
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
            selected: false,
        });
        id
    }

    /// Before an edit of this text with these selections.
    pub(crate) fn note_selected(&self, selections: &ExternalSelections) {
        for known in self.identities.0.borrow_mut().iter_mut() {
            let block = &known.source;
            let covers = |&(anchor, head): &(usize, usize)| {
                anchor.min(head) <= block.start && block.end <= anchor.max(head)
            };
            known.selected = selections.ranges.iter().any(covers);
        }
    }

    /// What a view knows of the text before goes on in this one: what is open
    /// as source, and which block is which.
    pub(crate) fn keep_places(&mut self, before: &Self) {
        self.keep_opened(before);
        self.identities = before.identities.followed(&before.source, &self.source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_projection::manager;

    const A: &str = "~~~mermaid\nflowchart LR\n A --> B\n~~~";
    const B: &str = "~~~mermaid\nflowchart LR\n C -->\n~~~";

    fn place(p: &Projection, text: &str) -> Range<usize> {
        let start = p
            .source
            .find(text)
            .unwrap_or_else(|| panic!("{:?}", p.source));
        start..start + text.len()
    }

    #[test]
    fn a_block_is_itself_after_edits_on_every_side_of_it() {
        let manager = manager();
        let text = format!("甲\n\n{A}\n\n乙\n\n{B}");
        let first = Projection::parse(manager.schema(), text.clone()).unwrap();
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
        ] {
            let next = text.replacen(from, to, 1);
            let next = first.follow(next, Vec::new(), None).unwrap();
            assert_eq!(next.identity(&place(&next, now)), a, "{to:?}");
            assert_eq!(next.identity(&place(&next, B)), b, "{to:?}");
        }
    }

    #[test]
    fn a_block_that_goes_is_not_the_one_that_comes_to_its_place() {
        let manager = manager();
        let text = format!("甲\n\n{A}\n\n乙");
        let first = Projection::parse(manager.schema(), text.clone()).unwrap();
        let a = first.identity(&place(&first, A));
        // Deleted, and another one written there.
        let gone = first.follow("甲\n\n乙".into(), Vec::new(), None).unwrap();
        let other = gone.follow(text.replace(A, B), Vec::new(), None).unwrap();
        assert_ne!(other.identity(&place(&other, B)), a);
        let back = gone.follow(text.clone(), Vec::new(), None).unwrap();
        assert_ne!(back.identity(&place(&back, A)), a);
        // Selected as a whole, and written over in one step. An edit of other
        // selected text leaves it what it is.
        let all = ExternalSelections {
            primary: 0,
            ranges: vec![(text.len(), 0)],
        };
        first.note_selected(&all);
        let bold = text.replacen("甲", "**甲**", 1);
        let bold = first.follow(bold, Vec::new(), None).unwrap();
        assert_eq!(bold.identity(&place(&bold, A)), a);
        let over = first.follow(text.replace(A, B), Vec::new(), None).unwrap();
        assert_ne!(over.identity(&place(&over, B)), a);
        // The first of two goes, and nobody can say which one is left.
        let two = Projection::parse(manager.schema(), format!("{A}\n\n{B}")).unwrap();
        let (a, b) = (two.identity(&place(&two, A)), two.identity(&place(&two, B)));
        let one = two.follow(B.into(), Vec::new(), None).unwrap();
        assert_ne!(one.identity(&place(&one, B)), a);
        assert_ne!(a, b);
    }
}
