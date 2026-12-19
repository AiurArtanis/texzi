//! Adapt generated heading-space witnesses to Store history and projection edits.
use super::{Projection, SourceEdit};
use std::ops::Range;
use texzi_markdown::spelling::{GeneratedSpaces as Witnesses, SPACE_ENTITY};

#[derive(Clone, Default)]
pub(crate) struct GeneratedSpaces(Witnesses);

impl GeneratedSpaces {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn adjacent(&self, edit: Range<usize>) -> (usize, usize) {
        self.0.adjacent(edit)
    }

    pub(super) fn record_inserted(&mut self, at: usize, offsets: &[usize]) {
        self.0 = Witnesses::inserted(at, offsets);
    }

    pub(crate) fn after_block_move(&self, receipt: &texzi_document::Receipt) -> Self {
        let Some(map) = &receipt.bulk else {
            return self.clone();
        };
        Self(
            self.0
                .moved(|at| map.map_offset(at, texzi_document::Affinity::After)),
        )
    }

    pub(crate) fn after_source_edit(&self, receipt: &texzi_document::Receipt) -> Self {
        let rope = receipt.snapshot.body.source();
        Self(self.0.remap(
            &Witnesses::default(),
            receipt.forward.iter().map(|d| (&d.range, d.text.len())),
            |range| {
                rope.get_byte_slice(range)
                    .is_some_and(|s| s == SPACE_ENTITY)
            },
        ))
    }
}

impl Projection {
    pub(crate) fn carry_generated_spaces(&mut self, old: &Self, edits: &[SourceEdit]) {
        self.generated_spaces = GeneratedSpaces(old.generated_spaces.0.remap(
            &self.generated_spaces.0,
            edits.iter().map(|(r, text)| (r, text.len())),
            |range| self.source.get(range) == Some(SPACE_ENTITY),
        ));
    }
}
