//! Bounded edit plans for isolated blocks and independent table rows.
//! The adapter must import the entire chosen scope, verify source ownership
//! and compare the resulting document to the actual editor transaction.
use std::ops::Range;

mod table_row;
pub use table_row::TableRow;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fallback {
    InvalidRange,
    SharedBoundary,
    Syntax,
    Whitespace,
    Unchanged,
}

/// Containers may contain their own block delimiters. Require a word interior
/// and keep reference labels, escapes, HTML, code fences and math on the full path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockKind {
    Paragraph,
    List,
    Quote,
    Table,
}

impl BlockKind {
    fn allows(self, ch: char) -> bool {
        ch == ' '
            || literal(ch)
            || match self {
                Self::Paragraph => false,
                Self::List => matches!(ch, '-' | '+' | '*' | '.' | ')'),
                Self::Quote => ch == '>',
                Self::Table => matches!(ch, '|' | ':' | '-'),
            }
    }
}

/// A candidate, never an authorization. Its byte offsets refer to the input
/// snapshot. No whole-source allocation occurs until import has succeeded.
pub struct BlockEdit<'a> {
    source: &'a str,
    block: Range<usize>,
    replacement: String,
    caret: usize,
    literal_paragraph: bool,
}

fn strip_eol(text: &str) -> Option<&str> {
    text.strip_prefix("\r\n")
        .or_else(|| text.strip_prefix('\n'))
}

fn literal(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || (!ch.is_ascii() && !ch.is_control())
}

fn diacritic(ch: char) -> bool {
    matches!(ch, '\u{0300}'..='\u{034e}' | '\u{0350}'..='\u{036f}')
}

// Keep the existing word run (including the empty side of an edit). Also
// admit one decomposed Latin letter with combining diacritics, excluding
// the combining grapheme joiner. Never normalize the author's spelling.
// The adapter must check the old and new grapheme boundaries before import.
fn container_word(text: &str) -> bool {
    if text.chars().all(char::is_alphanumeric) {
        return true;
    }
    let mut chars = text.chars();
    chars.next().is_some_and(|ch| ch.is_ascii_alphabetic()) && chars.all(diacritic)
}

// An isolated line cannot gain a delimiter row from a word-interior edit.
// For erasure, keep a letter on both sides and never remove a delimiter,
// whitespace or part of an unverified non-ASCII cluster.
fn literal_pipe_edit(raw: &str, left: &str, removed: &str, right: &str, inserted: &str) -> bool {
    let inside_word = if removed.is_empty() {
        container_word(inserted)
            && left
                .trim_end_matches(diacritic)
                .ends_with(char::is_alphanumeric)
            && right.starts_with(char::is_alphanumeric)
    } else {
        inserted.is_empty()
            && matches!(removed.as_bytes(), [c] if c.is_ascii_alphabetic())
            && left.as_bytes().last().is_some_and(u8::is_ascii_alphabetic)
            && right
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
    };
    inside_word
        && raw.contains(" | ")
        && raw.split(" | ").all(|part| {
            !part.trim().is_empty() && part.chars().all(|ch| BlockKind::Paragraph.allows(ch))
        })
}

/// Prove a word edit in the only visible line, without reparsing the line.
/// The adapter must validate the paragraph, the immutable source including
/// any trailing spaces/EOL, both grapheme seams and the actual rich target.
/// No punctuation that can introduce Markdown is admitted. A literal pipe
/// cannot introduce a table without a second line.
pub fn literal_line_edit(
    previous: &str,
    range: Range<usize>,
    inserted: &str,
    target: &std::sync::Arc<str>,
) -> Option<crate::mapping::SharedUnits> {
    let left = previous.get(..range.start)?;
    let right = previous.get(range.end..)?;
    let removed = previous.get(range)?;
    if removed.is_empty() == inserted.is_empty()
        || !left
            .trim_end_matches(diacritic)
            .ends_with(char::is_alphabetic)
        || !right.starts_with(char::is_alphabetic)
        || !container_word(inserted)
        || !container_word(removed)
        || target.strip_prefix(left)?.strip_prefix(inserted)? != right
    {
        return None;
    }
    if previous.contains('|') {
        if !literal_pipe_edit(previous, left, removed, right, inserted) {
            return None;
        }
    } else if !previous.chars().all(|c| BlockKind::Paragraph.allows(c)) {
        return None;
    }
    Some(crate::mapping::SharedUnits::literal_line(target.clone()))
}

impl<'a> BlockEdit<'a> {
    pub fn plan(
        kind: BlockKind,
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
        // Imported delimiters may survive. No edit may add a new delimiter.
        if inserted != " "
            && !inserted
                .chars()
                .all(|ch| literal(ch) && !ch.is_whitespace())
        {
            return Err(Fallback::Syntax);
        }
        let left = &source[block.start..range.start];
        let right = &source[range.end..block.end];
        let ordinary = raw.split('\n').all(|line| {
            line.strip_suffix('\r')
                .unwrap_or(line)
                .chars()
                .all(|ch| kind.allows(ch))
        });
        if !ordinary
            && (kind != BlockKind::Paragraph
                || !literal_pipe_edit(raw, left, removed, right, inserted)
                // Projected blank paragraphs alone are no saving over a full import.
                || (before.trim().is_empty() && after.trim().is_empty()))
        {
            return Err(Fallback::Syntax);
        }
        if kind != BlockKind::Paragraph
            && (!container_word(inserted)
                || !container_word(removed)
                || !left.chars().next_back().is_some_and(char::is_alphabetic)
                || !right.chars().next().is_some_and(char::is_alphabetic))
        {
            return Err(Fallback::SharedBoundary);
        }
        // For replacement/deletion require both unchanged neighbours on this
        // same line. Never remove a soft break or a paragraph or word boundary.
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
        let mut replacement = String::with_capacity(raw.len() - removed.len() + inserted.len());
        replacement.push_str(left);
        replacement.push_str(inserted);
        let caret = replacement.len();
        replacement.push_str(right);
        Ok(Self {
            source,
            block,
            replacement,
            caret,
            literal_paragraph: !ordinary,
        })
    }

    /// Require a single unmarked leaf matching the old source verbatim, and
    /// grapheme boundaries at both the old and the new edit seams.
    pub fn requires_literal_paragraph(&self) -> bool {
        self.literal_paragraph
    }

    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    /// Byte in the edited block, before rebasing it into the document.
    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn materialize(self) -> String {
        if self.block == (0..self.source.len()) {
            return self.replacement;
        }
        let mut next =
            String::with_capacity(self.source.len() - self.block.len() + self.replacement.len());
        next.push_str(&self.source[..self.block.start]);
        next.push_str(&self.replacement);
        next.push_str(&self.source[self.block.end..]);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_pipes_require_an_isolated_unchanged_line_and_a_word_insertion() {
        for s in ["ab | cd", "ab | cd | ef", "中文 😃 | ab"] {
            let source = format!("pre\r\n\r\n{s}\r\n\r\nnext");
            let start = source.find(s).unwrap();
            let at = source.find("ab").unwrap() + 1;
            let block = start..start + s.len();
            let plan = BlockEdit::plan(BlockKind::Paragraph, &source, block.clone(), at..at, "中")
                .unwrap();
            assert!(plan.requires_literal_paragraph());
            assert_eq!(plan.materialize(), source.replace("ab", "a中b"));
            let pipe = source.find('|').unwrap();
            for (cut, add) in [
                (at..at, " "),
                (at..at, "|"),
                (at..at, "\n"),
                (at..at, "\u{301}"),
                (pipe..pipe, "x"),
                (pipe + 1..pipe + 1, "x"),
                (pipe..pipe + 1, ""),
                (pipe - 1..pipe, "x"),
                (at..at + 1, "x"),
            ] {
                assert!(
                    BlockEdit::plan(BlockKind::Paragraph, &source, block.clone(), cut, add)
                        .is_err()
                );
            }
        }
        for s in [
            "ab|cd",
            "ab | ",
            "ab \\| cd",
            "ab | cd\nnext",
            "ab | cd\r\n---|---",
            "ab | [id]",
            "ab | **bold**",
            "ab | `code`",
            "ab | &amp;",
            "ab | #",
        ] {
            let source = format!("{s}\n\ntail");
            assert!(
                BlockEdit::plan(BlockKind::Paragraph, &source, 0..s.len(), 1..1, "z").is_err(),
                "{s:?}"
            );
        }
        let plan = |s: &str| BlockEdit::plan(BlockKind::Paragraph, s, 0..7, 1..1, "x").err();
        assert_eq!(plan("ab | cd\n---|---"), Some(Fallback::SharedBoundary));
        assert_eq!(plan("ab | cd"), Some(Fallback::Syntax));
        for pad in ["\n\n", "\r\n\r\n", "\r\n\n  \n\n"] {
            let raw = format!("{pad}ab | cd{pad}");
            let start = pad.len();
            let at = start + 1;
            assert_eq!(
                BlockEdit::plan(BlockKind::Paragraph, &raw, start..start + 7, at..at, "x").err(),
                Some(Fallback::Syntax)
            );
        }
    }

    #[test]
    fn container_changes_need_isolated_word_interiors_and_known_syntax() {
        for (kind, source) in [
            (BlockKind::List, "09) alphabet\n10) next"),
            (BlockKind::Quote, "> alphabet\n> next"),
            (BlockKind::Table, "| alphabet |\n| --- |\n| next |"),
        ] {
            let start = source.find("alphabet").unwrap();
            let plan =
                BlockEdit::plan(kind, source, 0..source.len(), start + 1..start + 4, "中").unwrap();
            assert_eq!(plan.materialize(), source.replacen("alph", "a中", 1));
            for text in ["\n", "*", " ", "x|y", "[ref]"] {
                assert!(
                    BlockEdit::plan(kind, source, 0..source.len(), start + 1..start + 4, text)
                        .is_err()
                );
            }
            assert!(BlockEdit::plan(kind, source, 0..source.len(), start..start, "x").is_err());
        }
        for source in [
            "- abc [x][label]",
            "- abc\n  ~~~",
            "- abc &amp;",
            "- abc $x$",
            "- abc <em>z</em>",
        ] {
            assert!(BlockEdit::plan(BlockKind::List, source, 0..source.len(), 3..4, "x").is_err());
        }
    }

    #[test]
    fn decomposed_letters_preserve_container_markers_and_both_word_edges() {
        for (kind, raw) in [
            (BlockKind::List, "09) 甲乙\n10) Next"),
            (BlockKind::Quote, "> 甲乙"),
            (BlockKind::Table, "| 甲乙 |\n| --- |\n| next |"),
        ] {
            let at = raw.find('乙').unwrap();
            for letter in ["n\u{303}", "a\u{308}\u{301}"] {
                let source = BlockEdit::plan(kind, raw, 0..raw.len(), at..at, letter)
                    .unwrap()
                    .materialize();
                assert_eq!(source, raw.replace('乙', &format!("{letter}乙")));
                let cut = at..at + letter.len();
                let remove = BlockEdit::plan(kind, &source, 0..source.len(), cut, "").unwrap();
                assert_eq!(remove.caret(), at);
                assert_eq!(remove.materialize(), raw);
            }
            for text in [
                "\u{301}",
                "a\u{34f}",
                "a\u{200d}",
                "a\u{fe0f}",
                "🧭",
                "1\u{301}",
                "a\u{301}b",
            ] {
                assert_eq!(
                    BlockEdit::plan(kind, raw, 0..raw.len(), at..at, text).err(),
                    Some(Fallback::SharedBoundary),
                    "{kind:?} {text:?}"
                );
            }
            let edge = raw.find('甲').unwrap();
            assert!(BlockEdit::plan(kind, raw, 0..raw.len(), edge..edge, "e\u{301}").is_err());
        }
    }

    #[test]
    fn replacement_changes_only_the_requested_logical_bytes() {
        let before = "[ref]: ./A\r\n\r\n";
        let after = "\n\n- __unrelated__\n";
        for removed in ["😀", "ZWJ", "中", "a\u{301}"] {
            let s = format!("{before}X{removed}Y{after}");
            let start = before.len() + 1;
            let block = before.len()..s.len() - after.len();
            for insert in ["", "字", "好🙂", " "] {
                let plan = BlockEdit::plan(
                    BlockKind::Paragraph,
                    &s,
                    block.clone(),
                    start..start + removed.len(),
                    insert,
                )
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
                BlockEdit::plan(BlockKind::Paragraph, source, block, range, replacement).err(),
                Some(reason)
            );
        }
    }
}

#[test]
fn literal_word_proof_excludes_structure_and_nonlocal_changes() {
    let prove = |s: &str, range: Range<usize>, text: &str, target: &str| {
        literal_line_edit(s, range, text, &target.into()).is_some()
    };
    assert!(prove("中文", 3..3, "𠀀", "中𠀀文"));
    assert!(prove("甲𠀀乙", 3..7, "", "甲乙"));
    assert!(prove("ab | cd", 1..1, "e\u{301}", "ae\u{301}b | cd"));
    for s in [
        "ab|cd",
        "ab | cd\n",
        "ab\\*",
        "ab &amp;",
        "ab __cd__",
        "ab | [id]",
        "ab $x$",
        "ab🙂\t",
    ] {
        assert!(!prove(s, 1..1, "Z", &s.replacen("ab", "aZb", 1)), "{s:?}");
    }
    for inserted in ["", " ", "|", ">", "?", "\n", "[link]", "\u{301}"] {
        assert!(!prove("ab", 1..1, inserted, &format!("a{inserted}b")));
    }
    assert!(!prove("aKb", 1..2, "X", "aXb"));
    assert!(!prove("ab | cd", 1..1, "K", "aKb | cx"));
    assert!(!prove("a中b | cd", 1..4, "", "ab | cd"));
}
