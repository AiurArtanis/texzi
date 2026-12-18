//! Authored Markdown list prefixes. Call only at a list item identified by
//! the parser, with the ordered/task flags from that same parse. No search
//! for similar items, no assumptions about canonical punctuation or spacing.
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub struct ItemHead {
    pub prefix: Range<usize>,
    pub body: Range<usize>,
    pub indent: usize,
    pub marker: Range<usize>,
    pub checked: Option<usize>,
    pub content_column: usize,
}

impl ItemHead {
    pub fn read(source: &str, at: usize, ordered: bool, task: bool) -> Option<Self> {
        let start = source.get(..at)?.rfind('\n').map_or(0, |n| n + 1);
        let end = source
            .get(at..)?
            .find('\n')
            .map_or(source.len(), |n| at + n);
        let end = end - usize::from(source.get(..end)?.ends_with('\r'));
        let line = source.get(start..end)?;
        let indent = line.bytes().take_while(|b| *b == b' ').count();
        if at > start + indent {
            return None;
        }
        let mut marker_end = indent;
        if ordered {
            while line
                .as_bytes()
                .get(marker_end)
                .is_some_and(u8::is_ascii_digit)
            {
                marker_end += 1;
            }
            if marker_end == indent || !matches!(line.as_bytes().get(marker_end), Some(b'.' | b')'))
            {
                return None;
            }
            marker_end += 1;
        } else if matches!(line.as_bytes().get(marker_end), Some(b'-' | b'+' | b'*')) {
            marker_end += 1;
        } else {
            return None;
        }
        // Marker-only imports deliberately have no editable source boundary.
        if !matches!(line.as_bytes().get(marker_end), Some(b' ' | b'\t')) {
            return None;
        }
        let mut body = marker_end;
        while matches!(line.as_bytes().get(body), Some(b' ' | b'\t')) {
            body += 1;
        }
        let checked = if task {
            if !matches!(line.get(body..body + 3), Some("[ ]" | "[x]" | "[X]")) {
                return None;
            }
            let at = start + body + 1;
            body += 3;
            while matches!(line.as_bytes().get(body), Some(b' ' | b'\t')) {
                body += 1;
            }
            Some(at)
        } else {
            None
        };
        // A task checkbox occupies inline content, not marker padding.
        // Tab stops advance to the next multiple of four.
        let padding_end = checked.map_or(body, |check| check - start - 1);
        let marker_column = marker_end;
        let column = line[marker_end..padding_end]
            .bytes()
            .fold(marker_column, |column, byte| match byte {
                b'\t' => column + (4 - column % 4),
                _ => column + 1,
            });
        let content_column = if column - marker_column > 4 {
            marker_column + 1
        } else {
            column
        };
        Some(Self {
            prefix: start..start + body,
            body: start + body..end,
            indent,
            marker: start + indent..start + marker_end,
            checked,
            content_column,
        })
    }

    pub fn hard_break(&self, source: &str) -> Option<String> {
        let padding_end = match self.checked {
            Some(at) => at.checked_sub(1)?,
            None => self.body.start,
        };
        let padding = source.get(self.marker.end..padding_end)?;
        let spaces = " ".repeat(source.get(self.prefix.start..self.marker.end)?.len());
        Some(format!("\\\n{spaces}{padding}"))
    }

    pub fn continuation(&self, source: &str) -> Option<String> {
        let mut prefix = source.get(self.prefix.clone())?.to_owned();
        if let Some(at) = self.checked {
            let at = at.checked_sub(self.prefix.start)?;
            if !matches!(prefix.as_bytes().get(at), Some(b'x' | b'X' | b' ')) {
                return None;
            }
            prefix.replace_range(at..at + 1, " ");
        }
        let marker = source.get(self.marker.clone())?;
        if marker.as_bytes().first()?.is_ascii_digit() {
            let number: u64 = marker.get(..marker.len() - 1)?.parse().ok()?;
            let at = self.marker.start.checked_sub(self.prefix.start)?;
            prefix.get(at..at.checked_add(marker.len())?)?;
            prefix.replace_range(
                at..at + marker.len() - 1,
                &number.checked_add(1)?.to_string(),
            );
        }
        Some(prefix)
    }
}

/// Shift only lines whose original prefix belongs to this item. Lazy
/// continuation text and unowned whitespace must keep their byte spelling.
pub fn indentation(
    span: Range<usize>,
    source: &str,
    amount: usize,
    add: bool,
    required_indent: &str,
    lazy_lines: Option<Range<usize>>,
) -> Option<Vec<crate::change::SourceEdit>> {
    source.get(span.clone())?;
    let mut edits = Vec::new();
    let mut at = span.start;
    let padding = " ".repeat(amount);
    loop {
        let line = source.get(at..span.end)?.split('\n').next()?;
        if line.starts_with(required_indent) && !line.trim_matches([' ', '\t']).is_empty() {
            if add {
                edits.push((at..at, padding.clone()));
            } else if line.starts_with(&padding) {
                edits.push((at..at + amount, String::new()));
            } else if line.trim_start_matches(' ').starts_with('\t')
                || !lazy_lines.as_ref().is_some_and(|lines| lines.contains(&at))
            {
                // Only a continuation inside the item's first Markdown paragraph
                // may keep fewer spaces than the lift. Never guess tab columns.
                return None;
            }
        }
        at += line.len() + 1;
        if at >= span.end {
            break;
        }
    }
    Some(edits)
}

/// A literal quote or ATX prefix may need an escape after a hard break.
/// The adapter still verifies the exact text unit and reparsed result.
pub fn starts_literal_block_marker(text: &str) -> bool {
    starts_atx_heading(text) || text.starts_with('>')
}

fn starts_atx_heading(text: &str) -> bool {
    let count = text.bytes().take(7).take_while(|&b| b == b'#').count();
    (1..=6).contains(&count)
        && matches!(
            text.as_bytes().get(count),
            None | Some(b' ' | b'\t' | b'\n' | b'\r')
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn continuation_owns_padding_but_not_the_checkbox_or_body() {
        for (source, ordered, task, at, column, split, newline) in [
            (
                "汉\n  09)  hi\r\nnext",
                true,
                false,
                6,
                7,
                "  10)  ",
                "\\\n       ",
            ),
            ("+ [X]\t字", false, true, 0, 2, "+ [ ]\t", "\\\n  "),
            ("-\tentry", false, false, 0, 4, "-\t", "\\\n \t"),
            ("*  ", false, false, 0, 3, "*  ", "\\\n   "),
        ] {
            let head = ItemHead::read(source, at, ordered, task).unwrap();
            assert_eq!(head.content_column, column);
            assert_eq!(head.continuation(source).as_deref(), Some(split));
            assert_eq!(head.hard_break(source).as_deref(), Some(newline));
            assert!(!source[head.body].contains(['\r', '\n']));
        }
        for (source, at, ordered, task) in [
            ("-", 0, false, false),
            ("+ [y] x", 0, false, true),
            ("1: x", 0, true, false),
            ("- hi", 2, false, false),
            ("中- txt", 1, false, false),
            ("+ x", 0, true, false),
        ] {
            assert!(ItemHead::read(source, at, ordered, task).is_none());
        }
    }

    #[test]
    fn lifting_an_item_respects_lazy_lines_and_blank_padding() {
        let source = "  * here\n x\n  \n  more";
        assert_eq!(
            indentation(0..source.len(), source, 2, false, "", Some(9..12)).unwrap(),
            vec![(0..2, String::new()), (15..17, String::new())]
        );
        assert!(indentation(0..source.len(), source, 2, false, "", None).is_none());
        assert!(indentation(0..6, "  *\n\tx", 2, false, "", Some(4..6)).is_none());
    }

    #[test]
    fn only_literal_quote_or_atx_markers_need_the_extra_candidate() {
        for marker in ["> ordinary", ">", "#", "###### t", "##\ttext"] {
            assert!(starts_literal_block_marker(marker));
        }
        for marker in ["####### x", "##tag", "1. item", "* x", "    >"] {
            assert!(!starts_literal_block_marker(marker));
        }
    }
}
