use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

pub(super) struct Diff {
    lines: [Vec<String>; 2],
    pub rows: Vec<[Option<usize>; 2]>,
    pub changes: Vec<Range<usize>>,
}

fn visible(source: &str) -> Option<String> {
    crate::rich_projection::comparison_text(source)
}
fn lines(source: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut iter = source.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if c == '\n' || c == '\r' {
            let end = if c == '\r' && iter.peek().is_some_and(|(_, c)| *c == '\n') {
                iter.next();
                i + 2
            } else {
                i + 1
            };
            result.push(source[start..end].to_owned());
            start = end;
        }
    }
    if start < source.len() {
        result.push(source[start..].to_owned());
    }
    result
}

fn hunks<'a>(
    a: impl Iterator<Item = &'a str>,
    b: impl Iterator<Item = &'a str>,
) -> Vec<[Range<usize>; 2]> {
    let mut input = imara_diff::InternedInput::<&str>::default();
    input.update_before(a);
    input.update_after(b);
    let diff = imara_diff::Diff::compute(imara_diff::Algorithm::Histogram, &input);
    diff.hunks()
        .map(|h| {
            [
                h.before.start as usize..h.before.end as usize,
                h.after.start as usize..h.after.end as usize,
            ]
        })
        .collect()
}

impl Diff {
    pub fn new(text: [&str; 2], visible_only: bool) -> Option<Self> {
        let parse = |s: &str| {
            if visible_only {
                visible(s).map(|v| lines(&v))
            } else {
                Some(lines(s))
            }
        };
        let [a, b] = [parse(text[0])?, parse(text[1])?];
        let mut rows = Vec::new();
        let mut changes = Vec::new();
        let (mut l, mut r) = (0, 0);
        for [x, y] in hunks(a.iter().map(String::as_str), b.iter().map(String::as_str)) {
            rows.extend(
                (l..x.start)
                    .zip(r..y.start)
                    .map(|(i, j)| [Some(i), Some(j)]),
            );
            let start = rows.len();
            for i in 0..x.len().max(y.len()) {
                rows.push([
                    (i < x.len()).then_some(x.start + i),
                    (i < y.len()).then_some(y.start + i),
                ]);
            }
            changes.push(start..rows.len());
            (l, r) = (x.end, y.end);
        }
        rows.extend(
            (l..a.len())
                .zip(r..b.len())
                .map(|(i, j)| [Some(i), Some(j)]),
        );
        Some(Self {
            lines: [a, b],
            rows,
            changes,
        })
    }
    pub fn parts(&self, row: usize) -> [Vec<(String, bool)>; 2] {
        let s: [&str; 2] =
            std::array::from_fn(|i| self.rows[row][i].map_or("", |k| self.lines[i][k].as_str()));
        if s[0] == s[1] {
            return s.map(|v| vec![(v.to_owned(), false)]);
        }
        let edits = hunks(s[0].graphemes(true), s[1].graphemes(true));
        std::array::from_fn(|i| {
            let mut parts = Vec::new();
            let mut start = 0;
            let offsets: Vec<_> = s[i]
                .grapheme_indices(true)
                .map(|(p, _)| p)
                .chain([s[i].len()])
                .collect();
            for e in &edits {
                let a = offsets[e[i].start];
                let b = offsets[e[i].end];
                if a > start {
                    parts.push((s[i][start..a].to_owned(), false));
                }
                if b > a {
                    parts.push((s[i][a..b].to_owned(), true));
                }
                start = b;
            }
            if start < s[i].len() {
                parts.push((s[i][start..].to_owned(), false));
            }
            parts
        })
    }
}

pub fn display(s: &str, spaces: bool) -> String {
    let body = s.trim_end_matches(['\r', '\n']);
    if !spaces {
        return body.to_owned();
    }
    let ending = match &s[body.len()..] {
        "\r\n" => "↵ CRLF",
        "\r" => "↵ CR",
        "\n" => "↵ LF",
        _ => "",
    };
    body.replace(' ', "·").replace('\t', "⇥") + ending
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligned_hunks_keep_unchanged_rows_and_authored_endings() {
        let d = Diff::new(["甲\n乙\n丙", "新\n甲\n乙\n丙\r\n"], false).unwrap();
        assert_eq!(d.changes, [0..1, 3..4]);
        assert_eq!(d.rows[0], [None, Some(0)]);
        assert_eq!(d.rows[2], [Some(1), Some(2)]);
        assert_eq!(d.parts(3)[1].last().unwrap(), &("\r\n".into(), true));
        assert_eq!(display(" \t\r\n", true), "·⇥↵ CRLF");
        assert!(Diff::new(["", ""], false).unwrap().changes.is_empty());
    }
    #[test]
    fn highlights_do_not_split_combining_characters_or_emoji() {
        let d = Diff::new(["甲e\u{301}👨‍👦乙", "甲é👨‍👧乙"], false).unwrap();
        assert_eq!(d.parts(0)[0][1], ("e\u{301}👨‍👦".into(), true));
        assert_eq!(d.parts(0)[1][1], ("é👨‍👧".into(), true));
    }
    #[test]
    fn markup_and_link_destinations_only_differ_in_source() {
        let pair = ["**甲**[乙](a)", "甲乙"];
        assert!(Diff::new(pair, true).unwrap().changes.is_empty());
        assert!(!Diff::new(pair, false).unwrap().changes.is_empty());
    }
}
