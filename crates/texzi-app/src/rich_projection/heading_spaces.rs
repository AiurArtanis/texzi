//! An outer visible space in an ATX heading can need an entity to survive a
//! CommonMark parse. Remember only entities written by this rich projection.
//! When further typing makes that space interior, the next verified edit can
//! spell it literally. An unrecognized Store state starts with none.
use super::{Projection, SourceEdit};
use std::{ops::Range, sync::Arc};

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

    /// Counts of consecutive witnessed entities touching either end of an edit.
    pub(super) fn adjacent(&self, edit: Range<usize>) -> (usize, usize) {
        let offsets = self.offsets();
        let left = offsets.partition_point(|&p| p < edit.start);
        let mut start = edit.start;
        for &p in offsets[..left].iter().rev() {
            if p + ENTITY.len() != start {
                break;
            }
            start = p;
        }
        let right = left + offsets[left..].partition_point(|&p| p < edit.end);
        let mut end = edit.end;
        for &p in &offsets[right..] {
            if p != end {
                break;
            }
            end += ENTITY.len();
        }
        (
            (edit.start - start) / ENTITY.len(),
            (end - edit.end) / ENTITY.len(),
        )
    }

    pub(super) fn record_inserted(&mut self, at: usize, offsets: &[usize]) {
        let offsets: Vec<_> = offsets.iter().map(|offset| at + offset).collect();
        self.0 = (!offsets.is_empty()).then(|| offsets.into());
    }

    /// Edits use ordered byte ranges in the previous source. Both the entire
    /// original interval and its spelling at the new offset must survive.
    fn remap<'a>(
        &self,
        new_spaces: &Self,
        edits: impl Iterator<Item = (&'a Range<usize>, usize)>,
        matches_at: impl Fn(Range<usize>) -> bool,
    ) -> Self {
        if self.is_empty() {
            return new_spaces.clone();
        }
        let mut merged = new_spaces.offsets().to_vec();
        let mut edits = edits.peekable();
        let (mut removed, mut inserted) = (0, 0);
        for &start in self.offsets() {
            while edits.peek().is_some_and(|(range, _)| range.end <= start) {
                let (range, len) = edits.next().unwrap();
                removed += range.len();
                inserted += len;
            }
            if edits
                .peek()
                .is_some_and(|(range, _)| range.start < start + ENTITY.len())
            {
                continue;
            }
            let mapped = start - removed + inserted;
            if matches_at(mapped..mapped + ENTITY.len()) {
                merged.push(mapped);
            }
        }
        if !new_spaces.is_empty() {
            merged.sort_unstable();
            merged.dedup();
        }
        if merged == self.offsets() {
            self.clone()
        } else {
            Self((!merged.is_empty()).then(|| merged.into()))
        }
    }

    pub(crate) fn after_block_move(&self, receipt: &texzi_document::Receipt) -> Self {
        let Some(map) = &receipt.bulk else {
            return self.clone();
        };
        let mut offsets: Vec<_> = self
            .offsets()
            .iter()
            .map(|&offset| map.map_offset(offset, texzi_document::Affinity::After))
            .collect();

        offsets.sort_unstable();
        Self((!offsets.is_empty()).then(|| offsets.into()))
    }

    pub(crate) fn after_source_edit(&self, receipt: &texzi_document::Receipt) -> Self {
        let rope = receipt.snapshot.body.source();
        self.remap(
            &Self::default(),
            receipt.forward.iter().map(|d| (&d.range, d.text.len())),
            |range| rope.get_byte_slice(range).is_some_and(|s| s == ENTITY),
        )
    }
}

impl Projection {
    pub(crate) fn carry_generated_spaces(&mut self, old: &Self, edits: &[SourceEdit]) {
        self.generated_spaces = old.generated_spaces.remap(
            &self.generated_spaces,
            edits.iter().map(|(r, text)| (r, text.len())),
            |range| self.source.get(range) == Some(ENTITY),
        );
    }
}
