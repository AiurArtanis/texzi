//! Text in one cell of a table. The bars beside it belong to its row, and the
//! backslashes in front of a bar decide whether it is one. Typing, replacing,
//! deleting, an input method and a paste all come through here, so that none
//! of them takes a bar away from the row or makes another one.
use super::{
    Caret, Plan, joined,
    tree::{Document, Kind, is_blank},
};
use std::ops::Range;

/// The lines that decide how a row is read, without the markers of what holds
/// the table: its heading, the alignments below it, and the row. No other row
/// has a say in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lines {
    pub head: Range<usize>,
    pub marks: Range<usize>,
    pub row: Range<usize>,
}

/// Text as it is written into a cell behind `before`. A bar would end the cell.
pub fn escape_bars(before: &str, text: &str) -> String {
    let mut slashes = slashes(before);
    let mut written = String::with_capacity(text.len() + 2);
    for ch in text.chars() {
        if ch == '|' && slashes.is_multiple_of(2) {
            written.push('\\');
        }
        slashes = if ch == '\\' { slashes + 1 } else { 0 };
        written.push(ch);
    }
    written
}

/// Writes `text` over a part of one cell. A blank keeps a backslash at the end
/// from the bar behind it. A row without a bar at one of its ends gets it there
/// if the cell at that end needs it. Without an answer the range is not in one
/// cell, or the text cannot stand there without moving the border of a cell.
pub fn write(source: &str, lines: &Lines, range: Range<usize>, text: &str) -> Option<Plan> {
    let row = source.get(lines.row.clone())?;
    let start = lines.row.start;
    let (from, to) = (
        range.start.checked_sub(start)?,
        range.end.checked_sub(start)?,
    );
    let (front, behind) = (row.get(..from)?, row.get(to..)?);
    let old = bars(row);
    if text.contains(['\n', '\r'])
        || lines.row == lines.marks
        || old.iter().any(|bar| (from..to).contains(bar))
        || old.first().is_some_and(|&bar| to <= bar) && opens_with_a_bar(row)
    {
        return None;
    }
    // Behind the last bar there is a cell only if the row has too few of them.
    let closed = |bar: usize| from > bar && is_blank(&row[bar + 1..]);
    if old.last().is_some_and(|&bar| closed(bar))
        && cells(row) >= cells(source.get(lines.marks.clone())?)
    {
        return None;
    }
    let body = escape_bars(front, text);
    // Behind the text of the cell, in front of the bar that ends it.
    let end = old.iter().copied().find(|&bar| bar >= to);
    let rest = end.map_or(behind, |end| &row[to..end]);
    let leads: &[&str] = if opens_with_a_bar(row) {
        &[""]
    } else {
        &["", "|"]
    };
    // In front of the bar that ends the cell, or the bar itself.
    let gaps = ["", if end.is_some() { " " } else { "|" }];
    let ways = leads.iter().flat_map(|&lead| gaps.map(|gap| (lead, gap)));
    for (lead, gap) in ways {
        let tail = &behind[rest.len()..];
        let new = [lead, front, &body, rest, gap, tail].concat();
        let grown = |bar: usize| match bar >= to {
            true => lead.len() + bar - (to - from) + body.len() + gap.len(),
            false => lead.len() + bar,
        };
        let first = (!lead.is_empty()).then_some(0);
        let last = (gap == "|").then(|| new.len() - 1);
        let own = first.into_iter().chain(old.iter().copied().map(grown));
        if !own.chain(last).eq(bars(&new))
            || lead.is_empty() && opens_with_a_bar(&new) && !opens_with_a_bar(row)
            || !is_row(source, lines, &new)
        {
            continue;
        }
        let edits = vec![
            (start..start, lead.to_owned()),
            (range.clone(), body.clone()),
            (range.end + rest.len()..range.end + rest.len(), gap.into()),
        ];
        let edits = edits.into_iter().filter(|(range, text)| {
            // Nothing is written in its place.
            !range.is_empty() || !text.is_empty()
        });
        return Some(Plan {
            edits: joined(edits.collect()),
            caret: Caret::at(range.start + lead.len() + body.len()),
        });
    }
    None
}

/// What a deletion key takes in a cell, with the caret at one end of `range`. A
/// bar in its text is one character that is written as two. In front of it and
/// behind it they go together.
pub fn erased(source: &str, range: Range<usize>, caret: usize) -> Range<usize> {
    let escaped =
        |bar: usize| source[bar..].starts_with('|') && !slashes(&source[..bar]).is_multiple_of(2);
    if range.is_empty() || source.get(range.clone()).is_none() {
        range
    } else if caret == range.end && escaped(range.start) {
        range.start - 1..range.end
    } else if caret == range.start && escaped(range.end) && source[range.clone()].ends_with('\\') {
        range.start..range.end + 1
    } else {
        range
    }
}

/// How many backslashes are at the end of a text.
fn slashes(text: &str) -> usize {
    text.bytes().rev().take_while(|&byte| byte == b'\\').count()
}

/// The bars that divide a row.
pub fn bars(row: &str) -> Vec<usize> {
    let mut escaped = false;
    let mut bars = Vec::new();
    for (i, byte) in row.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'|' => bars.push(i),
            _ => {}
        }
    }
    bars
}

/// How many cells a row spells out. The bars at its ends hold none.
fn cells(row: &str) -> usize {
    let bars = bars(row);
    let last = bars.last().map_or(0, |&bar| bar + 1);
    let ends = [
        opens_with_a_bar(row),
        !bars.is_empty() && is_blank(&row[last..]),
    ];
    let outside = ends.into_iter().filter(|&end| end).count();
    (bars.len() + 1).saturating_sub(outside)
}

/// Without a bar at its start a row begins with the text of its first cell. If
/// that text goes, the next bar opens the row, and each cell moves to the left.
fn opens_with_a_bar(row: &str) -> bool {
    let first = bars(row).first().copied();
    is_blank(&row[..first.unwrap_or(row.len())])
}

/// Whether the new text is still this row of its table.
fn is_row(source: &str, lines: &Lines, new: &str) -> bool {
    let (Some(head), Some(marks)) = (
        source.get(lines.head.clone()),
        source.get(lines.marks.clone()),
    ) else {
        return false;
    };
    let text = if lines.row == lines.head {
        format!("{new}\n{marks}")
    } else {
        format!("{head}\n{marks}\n{new}")
    };
    let Ok(doc) = Document::fragment(&text) else {
        return false;
    };
    let mut leaves = doc.leaves();
    leaves.next().is_some_and(|leaf| {
        doc.blocks[leaf].kind == Kind::Table
            && doc.region(leaf).len() == text.split('\n').count()
            && leaves.next().is_none()
    })
}
