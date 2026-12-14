//! Bounded edit plans for isolated paragraphs. The adapter must still import
//! the entire replacement paragraph, prove that it occupies the whole span,
//! and compare the resulting document to the actual editor transaction.
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fallback {
    InvalidRange,
    SharedBoundary,
    Syntax,
    Whitespace,
    Unchanged,
}

/// A candidate, never an authorization. Its byte offsets refer to the input
/// snapshot. No whole-source allocation occurs until import has succeeded.
pub struct ParagraphEdit<'a> {
    source: &'a str,
    block: Range<usize>,
    paragraph: String,
    caret: usize,
}

fn strip_eol(text: &str) -> Option<&str> {
    text.strip_prefix("\r\n")
        .or_else(|| text.strip_prefix('\n'))
}

fn literal(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || (!ch.is_ascii() && !ch.is_control())
}

impl<'a> ParagraphEdit<'a> {
    pub fn plan(
        source: &'a str,
        block: Range<usize>,
        range: Range<usize>,
        inserted: &str,
    ) -> Result<Self, Fallback> {
        let raw = source.get(block.clone()).ok_or(Fallback::InvalidRange)?;
        let removed = source.get(range.clone()).ok_or(Fallback::InvalidRange)?;
        if range.start < block.start || range.end > block.end {
            return Err(Fallback::InvalidRange);
        }
        if inserted == removed {
            return Err(Fallback::Unchanged);
        }
        let before = &source[..block.start];
        let after = &source[block.end..];
        if !(before.is_empty() || before.ends_with("\n\n") || before.ends_with("\n\r\n"))
            || !(after.is_empty()
                || strip_eol(after)
                    .is_some_and(|tail| tail.is_empty() || strip_eol(tail).is_some()))
        {
            return Err(Fallback::SharedBoundary);
        }
        // ASCII punctuation can open a reference, fence, URL or another block.
        if inserted != " "
            && !inserted
                .chars()
                .all(|ch| literal(ch) && !ch.is_whitespace())
            || !raw.split('\n').all(|line| {
                line.strip_suffix('\r')
                    .unwrap_or(line)
                    .chars()
                    .all(|ch| ch == ' ' || literal(ch))
            })
        {
            return Err(Fallback::Syntax);
        }
        let left = &source[block.start..range.start];
        let right = &source[range.end..block.end];
        // For replacement/deletion require both unchanged neighbours on this
        // same line. Never remove a soft break or a paragraph/word boundary.
        if !removed.is_empty()
            && (!removed.chars().all(|ch| literal(ch) && !ch.is_whitespace())
                || !left.chars().next_back().is_some_and(char::is_alphanumeric)
                || !right.chars().next().is_some_and(char::is_alphanumeric))
        {
            return Err(Fallback::SharedBoundary);
        }
        if inserted == " "
            && (!left
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
                || !right
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric))
        {
            return Err(Fallback::Whitespace);
        }
        let mut paragraph = String::with_capacity(raw.len() - removed.len() + inserted.len());
        paragraph.push_str(left);
        paragraph.push_str(inserted);
        let caret = paragraph.len();
        paragraph.push_str(right);
        Ok(Self {
            source,
            block,
            paragraph,
            caret,
        })
    }

    pub fn paragraph(&self) -> &str {
        &self.paragraph
    }

    /// Byte in the new paragraph, before rebasing it into the document.
    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn materialize(self) -> String {
        if self.block == (0..self.source.len()) {
            return self.paragraph;
        }
        let mut next =
            String::with_capacity(self.source.len() - self.block.len() + self.paragraph.len());
        next.push_str(&self.source[..self.block.start]);
        next.push_str(&self.paragraph);
        next.push_str(&self.source[self.block.end..]);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_changes_only_the_requested_logical_bytes() {
        let before = "[ref]: ./A\r\n\r\n";
        let after = "\n\n- __unrelated__\n";
        for removed in ["😀", "ZWJ", "中", "a\u{301}"] {
            let s = format!("{before}X{removed}Y{after}");
            let start = before.len() + 1;
            let block = before.len()..s.len() - after.len();
            for insert in ["", "字", "好🙂", " "] {
                let plan =
                    ParagraphEdit::plan(&s, block.clone(), start..start + removed.len(), insert)
                        .unwrap();
                assert_eq!(plan.caret(), 1 + insert.len());
                assert_eq!(plan.materialize(), format!("{before}X{insert}Y{after}"));
            }
        }
    }

    #[test]
    fn syntax_bad_offsets_and_nonlocal_edits_require_the_existing_full_path() {
        for (source, block, range, replacement, reason) in [
            ("a字b", 0..5, 1..2, "q", Fallback::InvalidRange),
            ("ab\nc", 0..2, 1..1, "x", Fallback::SharedBoundary),
            ("ab\nc", 0..4, 2..3, "", Fallback::SharedBoundary),
            ("- abc", 0..5, 3..4, "q", Fallback::Syntax),
            ("a&b", 0..3, 1..1, "q", Fallback::Syntax),
            ("abc", 0..3, 1..2, "[r]", Fallback::Syntax),
            ("abc", 0..3, 0..1, "", Fallback::SharedBoundary),
            ("abc", 0..3, 1..2, "b", Fallback::Unchanged),
            ("ab", 0..2, 0..0, " ", Fallback::Whitespace),
        ] {
            assert_eq!(
                ParagraphEdit::plan(source, block, range, replacement).err(),
                Some(reason)
            );
        }
    }
}
