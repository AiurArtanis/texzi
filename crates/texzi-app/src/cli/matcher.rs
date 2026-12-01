use std::{
    iter::Peekable,
    ops::{ControlFlow, Range},
    path::Path,
    str::Split,
    sync::atomic::AtomicBool,
};

use serde_json::{Value, json};
use texzi_search::{
    Literal, Options, Rope, Scope,
    pcre::{Budget, PrefixFailure, RegexError, RegexQuery, RegexSubject, validate_pattern},
};
use unicode_segmentation::{GraphemeIndices, UnicodeSegmentation};

use super::output::path_text;

#[derive(Debug)]
pub(super) struct MatchError {
    pub(super) code: u8,
    pub(super) message: String,
}

impl MatchError {
    fn empty_query() -> Self {
        Self {
            code: 2,
            message: "查找文字不能为空".to_owned(),
        }
    }
}

impl From<RegexError> for MatchError {
    fn from(error: RegexError) -> Self {
        Self {
            code: if matches!(error, RegexError::Syntax { .. }) {
                2
            } else {
                4
            },
            message: error.to_string(),
        }
    }
}

pub(super) enum Matcher {
    Literal(Literal),
    Regex { pattern: String, options: Options },
}

impl Matcher {
    pub(super) fn new(
        pattern: &str,
        regex: bool,
        case_sensitive: bool,
        whole_word: bool,
    ) -> Result<Self, MatchError> {
        let options = Options {
            case_sensitive,
            whole_word,
        };
        if !regex {
            return Literal::new(pattern, options)
                .map(Self::Literal)
                .ok_or_else(MatchError::empty_query);
        }
        if pattern.is_empty() {
            return Err(MatchError::empty_query());
        }
        validate_pattern(pattern, options, &Budget::new(&AtomicBool::new(false)))?;
        Ok(Self::Regex {
            pattern: pattern.to_owned(),
            options,
        })
    }

    /// `path` is the canonical file path resolved by the CLI traversal. All byte
    /// ranges and both column units refer to `text` after decoding and LF normalization.
    pub(super) fn hits(
        &self,
        text: &str,
        path: &Path,
        relative_path: &str,
        remaining: usize,
        hits: &mut Vec<Value>,
    ) -> Result<bool, MatchError> {
        let rope = Rope::from_str(text);
        let prefix = match self {
            Self::Literal(literal) => {
                let mut ranges = Vec::new();
                let stop = literal
                    .scan(
                        &rope,
                        0,
                        &Scope::Document,
                        || false,
                        |range| {
                            if ranges.len() == remaining {
                                return ControlFlow::Break(());
                            }
                            ranges.push(range);
                            ControlFlow::Continue(())
                        },
                    )
                    .map_err(|_| RegexError::Cancelled)?;
                Ok((ranges, stop.is_break()))
            }
            Self::Regex { pattern, options } => {
                let cancel = AtomicBool::new(false);
                let budget = Budget::new(&cancel);
                let subject = RegexSubject::stage(&rope, &budget)?;
                subject.prefix_ranges(
                    RegexQuery {
                        pattern,
                        options: *options,
                        scope: &Scope::Document,
                    },
                    remaining,
                    &budget,
                )
            }
        };
        drop(rope);
        publish_prefix(text, path, relative_path, prefix, hits)
    }
}

fn publish_prefix(
    text: &str,
    path: &Path,
    relative_path: &str,
    prefix: Result<(Vec<Range<usize>>, bool), PrefixFailure>,
    hits: &mut Vec<Value>,
) -> Result<bool, MatchError> {
    let (ranges, outcome) = match prefix {
        Ok((ranges, more)) => (ranges, Ok(more)),
        Err(failure) => (failure.ranges, Err(MatchError::from(failure.error))),
    };
    if ranges.is_empty() {
        return outcome;
    }
    let path = path_text(path);
    let mut cursor = LineCursor::new(text);
    hits.try_reserve(ranges.len())
        .map_err(|_| RegexError::Resource)?;
    for range in ranges {
        let matched = text.get(range.clone()).ok_or(RegexError::Worker)?;
        cursor.seek(range.start)?;
        hits.push(json!({
            "path": path,
            "relativePath": relative_path,
            "line": cursor.line_number,
            "column": cursor.column,
            "utf16Column": cursor.utf16_column,
            "normalizedByteRange": [range.start, range.end],
            "matchText": matched,
            "preview": cursor.preview(&range),
        }));
    }
    outcome
}

/// Matches arrive in source order. Segment only lines with hits and advance both
/// column counters from their previous positions even for repeated hits on one line.
struct LineCursor<'a> {
    following: Split<'a, char>,
    line: &'a str,
    line_start: usize,
    line_number: usize,
    clusters: Peekable<GraphemeIndices<'a>>,
    column: usize,
    utf16_column: usize,
    previous_byte: usize,
}

impl<'a> LineCursor<'a> {
    fn new(text: &'a str) -> Self {
        let mut following = text.split('\n');
        let line = following.next().unwrap_or_default();
        Self {
            following,
            line,
            line_start: 0,
            line_number: 1,
            clusters: line.grapheme_indices(true).peekable(),
            column: 1,
            utf16_column: 1,
            previous_byte: 0,
        }
    }

    fn seek(&mut self, byte: usize) -> Result<(), RegexError> {
        while byte > self.line_start + self.line.len() {
            let next = self.following.next().ok_or(RegexError::Worker)?;
            self.line_start += self.line.len() + 1;
            self.line_number += 1;
            self.line = next;
            self.clusters = next.grapheme_indices(true).peekable();
            self.column = 1;
            self.utf16_column = 1;
            self.previous_byte = 0;
        }
        let offset = byte
            .checked_sub(self.line_start)
            .ok_or(RegexError::Worker)?;
        let advance = self
            .line
            .get(self.previous_byte..offset)
            .ok_or(RegexError::Worker)?;
        self.utf16_column += advance.encode_utf16().count();
        self.previous_byte = offset;
        while self
            .clusters
            .next_if(|(start, g)| *start + g.len() <= offset)
            .is_some()
        {
            self.column += 1;
        }
        Ok(())
    }

    fn preview(&self, matched: &Range<usize>) -> String {
        // Match the sidebar's 40-scalar lookbehind and 160-scalar snippet, but
        // retain the CLI's LF-only lines, including a literal U+2028 inside a line.
        let before = &self.line[..self.previous_byte];
        let start = before.char_indices().rev().nth(39).map_or(0, |(at, _)| at);
        let end = self.line[start..]
            .char_indices()
            .nth(160)
            .map_or(self.line.len(), |(at, _)| start + at);
        let mut snippet = String::new();
        if start > 0 {
            snippet.push('…');
        }
        snippet.push_str(&self.line[start..end]);
        if end < self.line.len() || matched.end > self.line_start + end {
            snippet.push('…');
        }
        snippet
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn path() -> PathBuf {
        std::env::current_dir().unwrap().join("中文 空格.txt")
    }

    fn hits(pattern: &str, text: &str, limit: usize) -> (Vec<Value>, bool) {
        let mut rows = Vec::new();
        let more = Matcher::new(pattern, false, true, false)
            .unwrap()
            .hits(text, &path(), "子目录/中文 空格.txt", limit, &mut rows)
            .unwrap();
        (rows, more)
    }

    #[test]
    fn timeout_keeps_current_file_rows_and_the_runtime_diagnostic() {
        let previous = json!({"relativePath": "earlier.txt"});
        let mut rows = vec![previous.clone()];
        let error = publish_prefix(
            "猫\nx",
            &path(),
            "中断.txt",
            Err(PrefixFailure {
                ranges: vec![0..3, 4..4],
                error: RegexError::Timeout,
            }),
            &mut rows,
        )
        .unwrap_err();
        assert_eq!(error.code, 4);
        assert_eq!(error.message, RegexError::Timeout.to_string());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], previous);
        assert_eq!(rows[1]["matchText"], "猫");
        assert_eq!(rows[1]["relativePath"], "中断.txt");
        assert_eq!(rows[2]["line"], 2);
        assert_eq!(rows[2]["normalizedByteRange"], json!([4, 4]));
    }

    #[test]
    fn lf_lines_grapheme_goto_and_exact_utf16_and_byte_offsets() {
        let text = "a\u{2028}b\n\t😀e\u{301}👩\u{200d}💻!";
        for (pattern, line, column, utf16, start, end) in [
            ("b", 1, 3, 3, 4, 5),
            ("\n", 1, 4, 4, 5, 6),
            ("\u{301}", 2, 3, 5, 12, 14),
            ("💻", 2, 4, 9, 21, 25),
            ("!", 2, 5, 11, 25, 26),
        ] {
            let (rows, more) = hits(pattern, text, 1);
            assert!(!more);
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert_eq!(row["path"].as_str(), path_text(&path()));
            assert_eq!(row["relativePath"], "子目录/中文 空格.txt");
            assert_eq!(row["line"], line);
            assert_eq!(row["column"], column);
            assert_eq!(row["utf16Column"], utf16);
            assert_eq!(row["normalizedByteRange"], json!([start, end]));
            assert_eq!(row["matchText"], pattern);
        }
        let (rows, _) = hits("\u{301}", "e\u{301}\u{301}", 2);
        assert_eq!(rows[0]["column"], 1);
        assert_eq!(rows[1]["column"], 1);
        assert_eq!(rows[1]["utf16Column"], 3);
    }

    #[test]
    fn only_a_real_extra_match_truncates_and_long_line_previews_stay_bounded() {
        assert!(hits("x", "xxxx", 0).1);
        assert!(!hits("x", "yyyy", 0).1);
        assert!(hits("x", "xxxx", 3).1);
        assert!(!hits("x", "xxxx", 4).1);
        for regex in [true, false] {
            assert_eq!(Matcher::new("", regex, true, false).err().unwrap().code, 2);
        }
        let text = format!("{}针{}", "字".repeat(3000), "字".repeat(3000));
        let (rows, more) = hits("针", &text, usize::MAX);
        assert!(!more);
        assert_eq!(
            rows[0]["preview"],
            format!("…{}针{}…", "字".repeat(40), "字".repeat(119))
        );
        assert_eq!(rows[0]["matchText"], "针");
        assert_eq!(
            hits("b\r\n尾", "a\u{2028}b\n尾", 1).0[0]["preview"],
            "a\u{2028}b…"
        );
    }

    #[test]
    fn zero_width_at_line_end_and_trailing_empty_line_have_insertion_columns() {
        let mut cursor = LineCursor::new("👩\u{200d}💻\n\n");
        for (at, logical, grapheme, utf16) in
            [(0, 1, 1, 1), (11, 1, 2, 6), (12, 2, 1, 1), (13, 3, 1, 1)]
        {
            cursor.seek(at).unwrap();
            assert_eq!(
                (cursor.line_number, cursor.column, cursor.utf16_column),
                (logical, grapheme, utf16)
            );
        }
    }
}
