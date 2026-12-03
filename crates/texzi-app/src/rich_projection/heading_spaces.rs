//! A trailing visible space in an ATX heading needs an entity to survive a
//! CommonMark parse. Remember only entities written by this rich projection.
//! When further typing makes that space interior, the next verified edit can
//! spell it literally. Opening or reparsing external source starts with none.
use super::{Projection, SourceEdit};

pub(super) const ENTITY: &str = "&#32;";

#[derive(Default)]
pub(super) struct GeneratedSpaces(Vec<usize>);

impl GeneratedSpaces {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn adjacent(&self, end: usize) -> Option<(usize, usize)> {
        let mut index = self.0.binary_search(&end.checked_sub(ENTITY.len())?).ok()?;
        let mut start = self.0[index];
        while index > 0 && self.0[index - 1] + ENTITY.len() == start {
            index -= 1;
            start = self.0[index];
        }
        Some((start, (end - start) / ENTITY.len()))
    }

    /// The encoder backslash-escapes all literal ASCII punctuation. These
    /// tokens in its own output can only stand for typed ASCII spaces.
    pub(super) fn record_encoded(&mut self, at: usize, spelling: &str) {
        self.0
            .extend(spelling.match_indices(ENTITY).map(|(i, _)| at + i));
    }
}

impl Projection {
    /// Source edits are ordered and refer to the old revision. Retain a
    /// witness only when the complete token survives at the mapped offset.
    pub(crate) fn carry_generated_spaces(&mut self, old: &Self, edits: &[SourceEdit]) {
        if old.generated_spaces.is_empty() {
            return;
        }
        let mut edits = edits.iter().peekable();
        let (mut removed, mut inserted) = (0, 0);
        for &start in &old.generated_spaces.0 {
            while edits.peek().is_some_and(|(range, _)| range.end <= start) {
                let (range, text) = edits.next().unwrap();
                removed += range.len();
                inserted += text.len();
            }
            if edits
                .peek()
                .is_some_and(|(range, _)| range.start < start + ENTITY.len())
            {
                continue;
            }
            let mapped = start - removed + inserted;
            if self.source.get(mapped..mapped + ENTITY.len()) == Some(ENTITY) {
                self.generated_spaces.0.push(mapped);
            }
        }
        self.generated_spaces.0.sort_unstable();
        self.generated_spaces.0.dedup();
    }
}
