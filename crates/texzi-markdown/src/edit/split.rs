//! Enter and Shift+Enter inside a paragraph.
use super::{
    Command, Decline, Draft, Place, Reply, rows,
    rows::{NEW, Row, Step, StepKind},
    settle,
    tree::{Document, Kind, column, is_blank, line_end, line_start},
};

/// Where a paragraph is divided. The text between `left` and `right` is an
/// existing soft or hard break that the new boundary replaces.
struct Cut {
    left: usize,
    right: usize,
    /// Closing and opening delimiters for marks around the caret.
    close: String,
    open: String,
    /// Index of the region line that holds `left`, and of the one with `right`.
    lines: (usize, usize),
}

pub(super) fn run(doc: &Document, leaf: usize, at: usize, command: Command) -> Reply {
    if command == Command::SoftBreak {
        return soft_break(doc, leaf, at);
    }
    let cut = cut(doc, leaf, at)?;
    match doc.blocks[leaf].parent {
        Some(item) if doc.blocks[item].kind == Kind::Item => split_item(doc, leaf, item, &cut, at),
        _ => split_paragraph(doc, leaf, &cut),
    }
}

/// Enter on a rule, which has no text to divide: a blank line above it, or
/// one below for the caret.
pub(super) fn beside_rule(doc: &Document, leaf: usize, at: usize) -> Reply {
    let region = doc.region(leaf);
    let line = region.first().ok_or(Decline::NotMine)?;
    let at = if at <= line.start {
        line.start
    } else {
        line.end
    };
    let prefix = doc.continuation(leaf, line_start(doc.source, line.start));
    let empty = prefix.trim_end_matches([' ', '\t']);
    let mut draft = Draft::new(Place::Kept { at, after: true });
    draft.replace(at..at, format!("\n{empty}\n{prefix}"));
    settle(doc, &rows::of(doc), [draft], None)
}

fn cut(doc: &Document, leaf: usize, at: usize) -> Result<Cut, Decline> {
    let region = doc.region(leaf);
    let line = region
        .iter()
        .position(|r| at <= line_end(doc.source, r.start))
        .ok_or(Decline::NotMine)?;
    let mut at = at.clamp(region[line].start, region[line].end);
    // At the inner edge of a mark, the whole mark stays on one side.
    let marks = loop {
        let marks = doc.inline_wrappers(leaf, at).ok_or(Decline::NotMine)?;
        let edge = marks.iter().find_map(|(outer, inner)| {
            (at <= inner.start)
                .then_some(outer.start)
                .or((at >= inner.end).then_some(outer.end))
        });
        match edge {
            Some(edge) => at = edge,
            None => break marks,
        }
    };
    let line = region
        .iter()
        .position(|r| at <= line_end(doc.source, r.start))
        .ok_or(Decline::NotMine)?;
    let rest = &doc.source[at..region[line].end];
    let blank_left = is_blank(&doc.source[region[line].start..at]);
    let last = line + 1 == region.len();
    let (mut left, mut right, mut lines) = (at, at, (line, line));
    if !last && (is_blank(rest) || rest == "\\") {
        // The caret touches the break at the end of this line.
        (left, right, lines) = (
            region[line].end - usize::from(rest == "\\"),
            region[line + 1].start,
            (line, line + 1),
        );
    } else if line > 0 && blank_left {
        let above = &region[line - 1];
        let slashes = doc.source[above.clone()]
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count();
        (left, right, lines) = (
            above.end - slashes % 2,
            region[line].start,
            (line - 1, line),
        );
    } else if is_blank(rest) {
        // Authored trailing spaces stay with the text they follow.
        (left, right) = (region[line].end, region[line].end);
    }
    let mut close = String::new();
    let mut open = String::new();
    for (outer, inner) in marks {
        close.insert_str(0, &doc.source[inner.end..outer.end]);
        open.push_str(&doc.source[outer.start..inner.start]);
    }
    // Code without spaces inside its delimiters cannot end beside a backtick.
    if close.starts_with('`') && doc.source[..left].ends_with('`')
        || open.ends_with('`') && doc.source[right..].starts_with('`')
    {
        return Err(Decline::NotMine);
    }
    if !close.is_empty() {
        // Closing delimiters cannot follow a space, opening ones cannot
        // precede it. The spaces stay, outside the marks.
        left -= doc.source[region[lines.0].start..left]
            .bytes()
            .rev()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
    }
    Ok(Cut {
        left,
        right,
        close,
        open,
        lines,
    })
}

/// The two halves as region lines.
fn halves(doc: &Document, leaf: usize, cut: &Cut) -> (Vec<String>, Vec<String>) {
    let region = doc.region(leaf);
    let mut left: Vec<_> = region[..cut.lines.0]
        .iter()
        .map(|r| doc.source[r.clone()].to_owned())
        .collect();
    let spaces = if cut.close.is_empty() {
        0
    } else {
        doc.source[cut.left..cut.right.min(region[cut.lines.0].end)]
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count()
    };
    left.push(format!(
        "{}{}{}",
        &doc.source[region[cut.lines.0].start..cut.left],
        cut.close,
        &doc.source[cut.left..cut.left + spaces]
    ));
    let mut right = vec![format!(
        "{}{}",
        cut.open,
        doc.source[cut.right..region[cut.lines.1].end].trim_start_matches([' ', '\t'])
    )];
    right.extend(
        region[cut.lines.1 + 1..]
            .iter()
            .map(|r| doc.source[r.clone()].to_owned()),
    );
    (left, right)
}

/// Replaces the cut with `separator`. The caret goes to the right half's text.
fn write(draft: &mut Draft, doc: &Document, cut: &Cut, separator: &str) {
    let tail = &doc.source[cut.left..cut.right];
    let spaces = if cut.close.is_empty() {
        ""
    } else {
        &tail[..tail.len() - tail.trim_start_matches([' ', '\t']).len()]
    };
    let text = format!("{}{spaces}{separator}{}", cut.close, cut.open);
    let caret = Place::Written {
        edit: draft.edits.len(),
        offset: text.len(),
    };
    draft.replace(cut.left..cut.right, text);
    (draft.anchor, draft.head) = (caret, caret);
}

fn split_paragraph(doc: &Document, leaf: usize, cut: &Cut) -> Reply {
    let (left, right) = halves(doc, leaf, cut);
    let mut expected = rows::of(doc);
    let i = expected
        .iter()
        .position(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let blank = |lines: &[String]| lines.iter().all(|line| is_blank(line));
    let row = expected[i].clone();
    let halves: Vec<_> = [left, right]
        .into_iter()
        .filter(|lines| !blank(lines))
        .map(|lines| Row {
            lines,
            ..row.clone()
        })
        .collect();
    expected.splice(i..=i, halves);
    let line = line_start(doc.source, cut.left);
    let prefix = doc.continuation(leaf, line);
    let empty = prefix.trim_end_matches([' ', '\t']);
    let mut draft = Draft::new(Place::Kept {
        at: cut.left,
        after: true,
    });
    write(&mut draft, doc, cut, &format!("\n{empty}\n{prefix}"));
    settle(doc, &expected, [draft], None)
}

fn split_item(doc: &Document, leaf: usize, item: usize, cut: &Cut, at: usize) -> Reply {
    let head = doc.head(item).ok_or(Decline::NotMine)?;
    let (left, right) = halves(doc, leaf, cut);
    let blank = |lines: &[String]| lines.iter().all(|line| is_blank(line));
    let first = doc.first_paragraph(item) == Some(leaf);
    if blank(&left) && !first {
        return Err(Decline::NotMine);
    }
    let mut expected = rows::of(doc);
    let i = expected
        .iter()
        .position(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let depth = expected[i].path.len() - 1;
    let halve = |lines: Vec<String>, path: Vec<Step>| {
        let empty = blank(&lines);
        Row {
            kind: if empty { Kind::Item } else { Kind::Paragraph },
            lines: if empty { Vec::new() } else { lines },
            path,
            absorbed: false,
            block: leaf,
        }
    };
    let mut path = expected[i].path.clone();
    path[depth].id = NEW;
    if let StepKind::Item {
        task: Some(done), ..
    } = &mut path[depth].kind
    {
        // The finished half keeps its state; the new item is open.
        *done = false;
    }
    let absorbed = expected[i].absorbed;
    let mut halves = [
        halve(left, expected[i].path.clone()),
        halve(right, path.clone()),
    ];
    halves[0].absorbed = absorbed;
    for row in &mut expected[i + 1..] {
        if row.path.get(depth).is_some_and(|step| step.id == item) {
            row.path[depth] = path[depth];
        }
    }
    expected.splice(i..=i, halves);

    let marker = super::item::following_marker(doc, item).ok_or(Decline::NotMine)?;
    let prefix = super::item::line_prefix(doc, item);
    let mut opening = format!("{prefix}{marker}");
    let padding_end = head.checkbox.map_or(head.body, |at| at - 1);
    let padding = &doc.source[head.marker.end..padding_end];
    opening.push_str(if padding.is_empty() { " " } else { padding });
    let content = column(&opening, opening.len());
    if let Some(at) = head.checkbox {
        opening.push_str("[ ]");
        let after = &doc.source[at + 2..head.body];
        opening.push_str(if after.is_empty() { " " } else { after });
    }

    // Everything below the caret moves into the new item. Its marker can be
    // wider than the old one, for example after 9.
    let shift = content as isize - head.content_column as isize;
    let below = line_end(doc.source, cut.right) + 1;
    let mut drafts = Vec::new();
    if expected[i + 1].kind == Kind::Item
        && let Some(child) = expected[i + 2..]
            .iter()
            .find(|row| row.path.get(depth).is_some_and(|step| step.id == NEW))
        && doc.source[below.min(doc.source.len())..].starts_with(['\n', ' ', '\t', '>'])
        && doc.blank_line(below)
    {
        // An empty item takes children only from the very next line. Keep the
        // authored blank lines above the new item instead of dropping them.
        let line = line_start(doc.source, doc.blocks[child.block].span.start);
        let mut draft = Draft::new(Place::Written {
            edit: 0,
            offset: opening.len(),
        });
        draft.replace(line..line, format!("{opening}\n"));
        super::item::shift_lines(doc, item, line, shift, &mut draft);
        drafts.push(draft);
    }
    for gap in [false, true] {
        // An empty first child needs one blank line below its parent's text.
        if gap && expected[i].kind != Kind::Item {
            break;
        }
        let mut draft = Draft::new(Place::Kept { at, after: true });
        if gap {
            let empty = prefix.trim_end_matches([' ', '\t']);
            draft.replace(head.line..head.line, format!("{empty}\n"));
        }
        write(&mut draft, doc, cut, &format!("\n{opening}"));
        super::item::shift_lines(doc, item, below, shift, &mut draft);
        drafts.push(draft);
    }
    settle(doc, &expected, drafts, None)
}

fn soft_break(doc: &Document, leaf: usize, at: usize) -> Reply {
    let region = doc.region(leaf);
    let line = region
        .iter()
        .position(|r| at <= line_end(doc.source, r.start))
        .ok_or(Decline::NotMine)?;
    let at = at.clamp(region[line].start, region[line].end);
    let mut expected = rows::of(doc);
    let row = expected
        .iter_mut()
        .find(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let (left, right) = (
        doc.source[region[line].start..at].to_owned(),
        doc.source[at..region[line].end]
            .trim_start_matches([' ', '\t'])
            .to_owned(),
    );
    if is_blank(&left) || is_blank(&right) {
        // A break beside an edge is not paragraph text yet. The caller keeps
        // it as an unfinished line until something is typed.
        return Err(Decline::NotMine);
    }
    row.lines.splice(line..=line, [left, right]);
    let prefix = doc.continuation(leaf, line_start(doc.source, at));
    let mut draft = Draft::new(Place::Kept { at, after: true });
    draft.replace(at..at, format!("\n{prefix}"));
    settle(doc, &expected, [draft], None)
}
