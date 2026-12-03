//! A structural move retains original byte aliases and line endings. The only
//! replacement text allowed by this plan is the structural indentation.
#[cfg(test)]
mod tests;
use super::{BulkPart, PreparedBulk, PreparedBulkBuilder};
use crate::{Affinity, Error, Snapshot, SourceByte};
use std::{
    ops::Range,
    sync::{Arc, atomic::AtomicBool},
};

/// Start of one line in the source, after rotation, and after reindentation.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Line {
    input: usize,
    rotated: usize,
    output: usize,
}
#[derive(Clone, Debug, Eq, PartialEq)]
/// Reorder original spans, optionally shifting physical line prefixes in the moved span.
/// The inverse applies the prefix mapping before the inverse rotation.
pub struct SourceSwap {
    moving: Range<usize>,
    neighbor: Range<usize>,
    lines: Arc<[Line]>,
    indent: isize,
    reverse: bool,
}
impl SourceSwap {
    /// Positive indentation inserts ASCII spaces. Negative indentation removes
    /// exactly that many existing spaces. The Store verifies each line start and
    /// removed byte against the snapshot before publication.
    pub fn reindent(
        moving: Range<usize>,
        neighbor: Range<usize>,
        line_starts: &[usize],
        indent: isize,
    ) -> Result<Self, Error> {
        if moving.is_empty()
            || moving.end > crate::MAX_EDIT_BYTES as usize
            || neighbor.end > crate::MAX_EDIT_BYTES as usize
            || neighbor.end < neighbor.start
            || !(neighbor.end <= moving.start || moving.end <= neighbor.start)
            || (neighbor.is_empty() && (neighbor.start != moving.end || indent == 0))
            || indent.unsigned_abs() > crate::MAX_EDIT_BYTES as usize
            || (line_starts.is_empty() != (indent == 0))
        {
            return Err(Error::InvalidOverlap);
        }
        let added = indent.max(0) as usize;
        if added
            .checked_mul(line_starts.len())
            .and_then(|extra| extra.checked_add(moving.len()))
            .is_none_or(|n| n > crate::MAX_EDIT_BYTES as usize)
        {
            return Err(Error::InvalidBoundary);
        }
        let to = if moving.start < neighbor.start {
            neighbor.end - moving.len()
        } else {
            neighbor.start
        };
        let mut lines = Vec::with_capacity(line_starts.len());
        let mut previous = None;
        for (i, &at) in line_starts.iter().enumerate() {
            let removed = if indent < 0 { indent.unsigned_abs() } else { 0 };
            if at < moving.start
                || at >= moving.end
                || removed > moving.end - at
                || previous.is_some_and(|p: usize| p >= at || removed > at - p)
            {
                return Err(Error::InvalidBoundary);
            }
            let rotated = to + (at - moving.start);
            let shift = indent
                .checked_mul(i as isize)
                .ok_or(Error::InvalidBoundary)?;
            let output = rotated
                .checked_add_signed(shift)
                .ok_or(Error::InvalidBoundary)?;
            lines.push(Line {
                input: at,
                rotated,
                output,
            });
            previous = Some(at);
        }
        Ok(Self {
            moving,
            neighbor,
            lines: lines.into(),
            indent,
            reverse: false,
        })
    }
    pub(crate) fn inverse(&self) -> Self {
        Self {
            reverse: !self.reverse,
            ..self.clone()
        }
    }
    fn ranges(&self) -> (&Range<usize>, &Range<usize>) {
        if self.moving.start < self.neighbor.start {
            (&self.moving, &self.neighbor)
        } else {
            (&self.neighbor, &self.moving)
        }
    }
    fn rotate(&self, byte: usize, a: Affinity) -> usize {
        let (l, r) = self.ranges();
        let (l, r) = if self.reverse {
            (l.start..l.start + r.len(), r.end - l.len()..r.end)
        } else {
            (l.clone(), r.clone())
        };
        let owns = |r: &Range<usize>| {
            !r.is_empty()
                && (r.start < byte && byte < r.end
                    || byte == r.start && a == Affinity::After
                    || byte == r.end && a == Affinity::Before)
        };
        if owns(&l) {
            r.end - l.len() + (byte - l.start)
        } else if owns(&r) {
            l.start + (byte - r.start)
        } else if owns(&(l.end..r.start)) {
            l.start + r.len() + (byte - l.end)
        } else {
            byte
        }
    }
    fn prefix_position(&self, byte: usize, affinity: Affinity) -> usize {
        let at = |l: &Line| if self.reverse { l.output } else { l.rotated };
        let i = self.lines.partition_point(|l| at(l) <= byte);
        if i == 0 {
            return byte;
        }
        let l = &self.lines[i - 1];
        let (source, dest, delta) = if self.reverse {
            (l.output, l.rotated, -self.indent)
        } else {
            (l.rotated, l.output, self.indent)
        };
        let incoming = if delta < 0 { delta.unsigned_abs() } else { 0 };
        let outgoing = if delta > 0 { delta as usize } else { 0 };
        let inside = byte - source;
        if inside < incoming || (inside == 0 && incoming == 0 && affinity == Affinity::Before) {
            dest + if affinity == Affinity::After {
                outgoing
            } else {
                0
            }
        } else {
            dest + outgoing + (inside - incoming)
        }
    }
    pub fn map_offset(&self, byte: usize, a: Affinity) -> usize {
        if self.reverse {
            self.rotate(self.prefix_position(byte, a), a)
        } else {
            self.prefix_position(self.rotate(byte, a), a)
        }
    }
    /// A selected block includes its new indentation at its opening edge.
    pub fn selected_offset(&self, byte: usize) -> Option<usize> {
        if !(self.moving.start..=self.moving.end).contains(&byte) {
            return None;
        }
        let a = if byte == self.moving.end {
            Affinity::Before
        } else {
            Affinity::After
        };
        let rotated = self.rotate(byte, a);
        let affinity = if self.lines.first().is_some_and(|l| l.input == byte) {
            Affinity::Before
        } else {
            a
        };
        Some(self.prefix_position(rotated, affinity))
    }
    fn pieces<'a>(&self, spaces: &'a str) -> Vec<BulkPart<'a>> {
        let (l, r) = self.ranges();
        let mut pieces = Vec::new();
        for range in [r.clone(), l.end..r.start, l.clone()] {
            let mut start = range.start;
            if range == self.moving {
                for line in self.lines.iter() {
                    pieces.push(BulkPart::Original(start..line.input));
                    if self.indent > 0 {
                        pieces.push(BulkPart::Literal(spaces));
                    }
                    start = line.input
                        + if self.indent < 0 {
                            self.indent.unsigned_abs()
                        } else {
                            0
                        };
                }
            }
            pieces.push(BulkPart::Original(start..range.end));
        }
        pieces
    }
    pub fn preview(&self, source: &str) -> Option<String> {
        let (l, r) = self.ranges();
        let mut out = source.get(..l.start)?.to_owned();
        let spaces = " ".repeat(self.indent.max(0) as usize);
        for part in self.pieces(&spaces) {
            out.push_str(match part {
                BulkPart::Original(range) => source.get(range)?,
                BulkPart::Literal(s) => s,
            });
        }
        out.push_str(source.get(r.end..)?);
        Some(out)
    }
    pub(crate) fn prepare(self, snapshot: Snapshot) -> Result<PreparedBulk, Error> {
        let (l, r) = self.ranges();
        for offset in [l.start, l.end, r.start, r.end] {
            if !snapshot.is_grapheme_boundary(SourceByte::at(&snapshot, offset))? {
                return Err(Error::InsideGrapheme);
            }
        }
        let rope = snapshot.body.source();
        for line in self.lines.iter() {
            if (line.input > 0 && rope.get_byte(line.input - 1) != Some(b'\n'))
                || (self.indent < 0
                    && (line.input..line.input + self.indent.unsigned_abs())
                        .any(|at| rope.get_byte(at) != Some(b' ')))
            {
                return Err(Error::InvalidBoundary);
            }
        }
        let spaces = " ".repeat(self.indent.max(0) as usize);
        let mut plan = PreparedBulkBuilder::new(snapshot, Arc::new(AtomicBool::new(false)));
        plan.write_pieces(l.start..r.end, &self.pieces(&spaces))?;
        let mut prepared = plan.finish_preserving_moved_origins(true)?;
        if let Some(c) = &mut prepared.change {
            c.charge = c
                .charge
                .saturating_add(std::mem::size_of_val(self.lines.as_ref()));
            c.positions.swap = Some(self);
        }
        Ok(prepared)
    }
}
