//! A trailing visible space in an ATX heading needs an entity to survive a
//! CommonMark parse. Remember only entities written by this rich projection.
//! When further typing makes that space interior, the next verified edit can
//! spell it literally. An unrecognized Store state starts with none.
use super::{Projection, SourceEdit};
use std::sync::Arc;

pub(super) const ENTITY: &str = "&#32;";

/// Shield only a heading's exposed whitespace. An entity at its outermost
/// edge lets the other (now interior) spaces stay literal, including when a
/// single paste contains several words.
pub(super) fn edge_spelling(
    text: &str,
    (leading, trailing): (bool, bool),
    escape_punctuation: bool,
) -> Option<(String, Vec<usize>)> {
    if !(leading && text.starts_with([' ', '\t']) || trailing && text.ends_with([' ', '\t'])) {
        return None;
    }
    let mut spelling = String::new();
    let mut spaces = Vec::new();
    for (i, ch) in text.char_indices() {
        if (leading && i == 0 || trailing && i + ch.len_utf8() == text.len())
            && matches!(ch, ' ' | '\t')
        {
            if ch == ' ' {
                spaces.push(spelling.len());
                spelling.push_str(ENTITY);
            } else {
                spelling.push_str("&#9;");
            }
        } else {
            if escape_punctuation && ch.is_ascii_punctuation() {
                spelling.push('\\');
            }
            spelling.push(ch);
        }
    }
    Some((spelling, spaces))
}

#[derive(Clone, Default)]
pub(crate) struct GeneratedSpaces(Option<Arc<[usize]>>);

impl GeneratedSpaces {
    fn offsets(&self) -> &[usize] {
        self.0.as_deref().unwrap_or_default()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub(super) fn adjacent(&self, end: usize) -> Option<(usize, usize)> {
        let offsets = self.offsets();
        let mut index = offsets
            .binary_search(&end.checked_sub(ENTITY.len())?)
            .ok()?;
        let mut start = offsets[index];
        while index > 0 && offsets[index - 1] + ENTITY.len() == start {
            index -= 1;
            start = offsets[index];
        }
        Some((start, (end - start) / ENTITY.len()))
    }

    pub(super) fn record_inserted(&mut self, at: usize, offsets: &[usize]) {
        let offsets: Vec<_> = offsets.iter().map(|offset| at + offset).collect();
        self.0 = (!offsets.is_empty()).then(|| offsets.into());
    }
}

impl Projection {
    /// Source edits are ordered and refer to the old revision. Retain a
    /// witness only when the complete token survives at the mapped offset.
    pub(crate) fn carry_generated_spaces(&mut self, old: &Self, edits: &[SourceEdit]) {
        if old.generated_spaces.is_empty() {
            return;
        }
        let mut merged = self.generated_spaces.offsets().to_vec();
        let mut edits = edits.iter().peekable();
        let (mut removed, mut inserted) = (0, 0);
        for &start in old.generated_spaces.offsets() {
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
                merged.push(mapped);
            }
        }
        merged.sort_unstable();
        merged.dedup();
        self.generated_spaces = if merged == old.generated_spaces.offsets() {
            old.generated_spaces.clone()
        } else {
            GeneratedSpaces((!merged.is_empty()).then(|| merged.into()))
        };
    }
}
