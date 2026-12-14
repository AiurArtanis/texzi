//! Navigation in the rendered search subject. Its UTF-8 bytes are not source
//! bytes. Only the editor adapter may translate a hit back to a document.
use ropey::{Rope, RopeBuilder};
use std::ops::Range;

struct Run {
    bytes: Range<usize>,
    rich: Range<usize>,
    units: usize,
    text: bool,
}

/// A revision-local view of rendered words. One mapping per leaf/separator;
/// UTF-16 positions within a leaf come from the Rope's measured tree.
pub struct RenderedText {
    rope: Rope,
    runs: Vec<Run>,
}

/// Build a read-only index from the adapter's visible leaves. Separators such
/// as block breaks and table tabs cover a structural gap, not editable text.
pub struct RenderedBuilder {
    rope: RopeBuilder,
    runs: Vec<Run>,
    bytes: usize,
    units: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BuildError {
    Cancelled,
    InvalidRange,
}

impl Default for RenderedBuilder {
    fn default() -> Self {
        Self {
            rope: RopeBuilder::new(),
            runs: Vec::new(),
            bytes: 0,
            units: 0,
        }
    }
}

impl RenderedBuilder {
    pub fn separator(
        &mut self,
        separator: char,
        fallback: usize,
        end: usize,
    ) -> Result<(), BuildError> {
        let previous = self.runs.last().map_or(fallback, |run| run.rich.end);
        if !matches!(separator, '\n' | '\t') || previous > end {
            return Err(BuildError::InvalidRange);
        }
        self.rope
            .append(if separator == '\n' { "\n" } else { "\t" });
        self.runs.push(Run {
            bytes: self.bytes..self.bytes + 1,
            rich: previous..end,
            units: self.units,
            text: false,
        });
        self.units += 1;
        self.bytes += 1;
        Ok(())
    }

    /// A failed build consumes its unfinished builder. A partially scanned
    /// leaf can never be published, even when cancelled halfway through.
    pub fn leaf(
        mut self,
        text: &str,
        positions: Range<usize>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, BuildError> {
        let width = positions
            .end
            .checked_sub(positions.start)
            .ok_or(BuildError::InvalidRange)?;
        if text.is_empty() {
            return (width == 0).then_some(self).ok_or(BuildError::InvalidRange);
        }
        if let Some(last) = self.runs.last_mut() {
            // A separator's end is provisional until the next leaf arrives.
            let earliest = if last.text {
                last.rich.end
            } else {
                last.rich.start
            };
            if positions.start < earliest {
                return Err(BuildError::InvalidRange);
            }
            if !last.text {
                last.rich.end = positions.start;
            }
        }
        let bytes = self.bytes;
        let units = self.units;
        let mut from = 0;
        while from < text.len() {
            if cancelled() {
                return Err(BuildError::Cancelled);
            }
            let mut to = (from + 16 * 1024).min(text.len());
            while !text.is_char_boundary(to) {
                to -= 1;
            }
            let part = &text[from..to];
            self.rope.append(part);
            self.units += part.encode_utf16().count();
            from = to;
        }
        if self.units - units != width {
            return Err(BuildError::InvalidRange);
        }
        self.bytes += text.len();
        self.runs.push(Run {
            bytes: bytes..self.bytes,
            rich: positions,
            units,
            text: true,
        });
        Ok(self)
    }

    pub fn finish(self) -> RenderedText {
        RenderedText {
            rope: self.rope.finish(),
            runs: self.runs,
        }
    }
}

impl RenderedText {
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn rich_at(&self, byte: usize, end: bool) -> Option<usize> {
        if byte > self.rope.len_bytes()
            || self.rope.get_byte(byte).is_some_and(|b| b & 0xc0 == 0x80)
        {
            return None;
        }
        let index = self.runs.partition_point(|run| {
            if end {
                run.bytes.end < byte
            } else {
                run.bytes.end <= byte
            }
        });
        let run = self.runs.get(index).or_else(|| self.runs.last())?;
        if byte <= run.bytes.start {
            return Some(run.rich.start);
        }
        if byte >= run.bytes.end {
            return Some(run.rich.end);
        }
        if !run.text {
            return None;
        }
        let units = self.rope.char_to_utf16_cu(self.rope.byte_to_char(byte));
        Some(run.rich.start + units - run.units)
    }
    pub fn byte_at(&self, rich: usize, end: bool) -> usize {
        let index = self.runs.partition_point(|run| {
            if end {
                run.rich.end < rich
            } else {
                run.rich.end <= rich
            }
        });
        let Some(run) = self.runs.get(index) else {
            return self.rope.len_bytes();
        };
        if rich <= run.rich.start {
            return run.bytes.start;
        }
        if rich >= run.rich.end {
            return run.bytes.end;
        }
        if !run.text {
            return if end { run.bytes.start } else { run.bytes.end };
        }
        let units = run.units + rich - run.rich.start;
        self.rope.char_to_byte(self.rope.utf16_cu_to_char(units))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_cell_boundaries_use_the_neighbour_not_a_source_byte() {
        let mut b = RenderedBuilder::default()
            .leaf("甲😀", 2..5, || false)
            .unwrap();
        b.separator('\t', 1, 8).unwrap();
        let v = b.leaf("B", 10..11, || false).unwrap().finish();
        assert_eq!(v.rope(), "甲😀\tB");
        assert_eq!(v.rich_at(1, false), None);
        assert_eq!(v.rich_at(3, false), Some(3));
        assert_eq!(v.rich_at(7, true), Some(5));
        assert_eq!(v.rich_at(8, false), Some(10));
        assert_eq!((v.byte_at(6, true), v.byte_at(6, false)), (7, 8));
        assert_eq!(v.byte_at(11, true), 9);
    }

    #[test]
    fn leaf_order_preserves_atom_gaps_and_reanchors_provisional_separators() {
        let first = || {
            RenderedBuilder::default()
                .leaf("A", 1..2, || false)
                .unwrap()
        };
        for range in [0..1, 1..2] {
            assert!(matches!(
                first().leaf("B", range, || false),
                Err(BuildError::InvalidRange)
            ));
        }

        let mut bad_separator = first();
        bad_separator.separator('\t', 0, 8).unwrap();
        assert!(matches!(
            bad_separator.leaf("B", 1..2, || false),
            Err(BuildError::InvalidRange)
        ));

        let mut b = first()
            .leaf("B", 4..5, || false)
            .unwrap()
            .leaf("C", 5..6, || false)
            .unwrap();
        b.separator('\t', 0, 10).unwrap();
        let v = b.leaf("D", 8..9, || false).unwrap().finish();
        assert_eq!(v.rope(), "ABC\tD");
        assert_eq!(
            (v.rich_at(1, true), v.rich_at(1, false)),
            (Some(2), Some(4))
        );
        assert_eq!(
            (v.rich_at(2, true), v.rich_at(2, false)),
            (Some(5), Some(5))
        );
        // A reversed selection keeps its anchor on D and its head after the atom.
        assert_eq!([v.byte_at(9, true), v.byte_at(4, false)], [5, 1]);
        assert_eq!(
            [v.rich_at(5, true), v.rich_at(1, false)],
            [Some(9), Some(4)]
        );
        assert_eq!((v.byte_at(7, true), v.byte_at(7, false)), (3, 4));
    }

    #[test]
    fn reject_invalid_leaf_extent_and_cancel_between_unicode_chunks() {
        assert!(matches!(
            RenderedBuilder::default().leaf("😀", 1..2, || false),
            Err(BuildError::InvalidRange)
        ));
        let visits = std::cell::Cell::new(0);
        let text = "表".repeat(16_384);
        assert!(matches!(
            RenderedBuilder::default().leaf(&text, 0..16_384, || {
                visits.set(visits.get() + 1);
                visits.get() == 2
            }),
            Err(BuildError::Cancelled)
        ));
        assert_eq!(visits.get(), 2);
    }
}
