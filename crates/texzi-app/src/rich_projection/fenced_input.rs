//! Keep a pasted closing-fence line inside its original top-level code block.
use super::{Projection, SourceEdit};
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use std::ops::Range;

/// Byte range of a CommonMark fence run relative to its physical source line.
fn delimiter(line: &str) -> Option<(u8, Range<usize>)> {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    let marker = *trimmed.as_bytes().first()?;
    if indent > 3 || !matches!(marker, b'`' | b'~') {
        return None;
    }
    let length = trimmed.bytes().take_while(|b| *b == marker).count();
    (length >= 3).then_some((marker, indent..indent + length))
}

fn closing_run(line: &str, marker: u8) -> Option<Range<usize>> {
    let (kind, run) = delimiter(line)?;
    (kind == marker && line[run.end..].trim_matches([' ', '\t']).is_empty()).then_some(run)
}

pub(super) fn is_pair(open: &str, close: &str) -> bool {
    delimiter(open).is_some_and(|(marker, run)| {
        closing_run(close, marker).is_some_and(|end| end.len() >= run.len())
    })
}

/// The plain replacement already failed its model round-trip. Only the touched
/// lines can introduce a new closer in an originally valid fenced body.
pub(super) fn widen(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
    span: Range<usize>,
    text: &str,
) -> Option<(Vec<SourceEdit>, Projection)> {
    let from = p.doc.resolve(step.from).ok()?;
    let to = p.doc.resolve(step.to).ok()?;
    if from.depth != 1 || !from.same_parent(&to) || from.parent().ty().name() != "codeBlock" {
        return None;
    }
    let block = p.blocks.get(from.index(0))?;
    if block.opaque {
        return None;
    }
    let raw = p.source.get(block.source.clone())?;
    let (opening, rest) = raw.split_once('\n')?;
    let (body, closing) = rest.rsplit_once('\n')?;
    let (marker, open) = delimiter(opening)?;
    let close = closing_run(closing, marker)?;
    if close.len() < open.len() {
        return None;
    }
    let body_start = block.source.start + opening.len() + 1;
    let body_end = body_start + body.len();
    let prefix = p.source.get(body_start..span.start)?.rsplit('\n').next()?;
    let suffix = p.source.get(span.end..body_end)?.split('\n').next()?;
    let touched = format!("{prefix}{text}{suffix}");
    let longest = touched
        .split('\n')
        .filter_map(|s| closing_run(s, marker))
        .map(|r| r.len())
        .max()?;
    if longest < open.len() {
        return None;
    }

    let width = longest.checked_add(1)?;
    let fence = char::from(marker).to_string();
    let open_end = block.source.start + open.end;
    let mut edits = vec![
        (open_end..open_end, fence.repeat(width - open.len())),
        (span, text.to_owned()),
    ];
    if width > close.len() {
        let close_end = body_end + 1 + close.end;
        edits.push((close_end..close_end, fence.repeat(width - close.len())));
    }
    let mut candidate = p.source.clone();
    for (range, inserted) in edits.iter().rev() {
        candidate.replace_range(range.clone(), inserted);
    }
    let checked = Projection::parse(next.ty().schema(), candidate).ok()?;
    (&checked.doc == next).then_some((edits, checked))
}
