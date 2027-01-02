//! Enter and Shift+Enter inside a paragraph.
use super::{
    Decline, Draft, Place, Reply, rows,
    rows::{NEW, Row, Step, StepKind},
    settle,
    tree::{Document, Kind, Spot, column, is_blank, line_end, line_start},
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

pub(super) fn run(doc: &Document, leaf: usize, at: usize) -> Reply {
    let cut = cut(doc, leaf, at)?;
    match doc.blocks[leaf].parent {
        Some(item) if doc.blocks[item].kind == Kind::Item => split_item(doc, leaf, item, &cut, at),
        _ => split_paragraph(doc, leaf, &cut),
    }
}

/// Enter in a heading, as the rendered text has it at the top level: both
/// halves are headings of its level, and behind the text a paragraph begins.
pub(super) fn heading(doc: &Document, at: usize) -> Reply {
    let Some(Spot::Leaf(leaf)) = doc.spot(at) else {
        return Err(Decline::NotMine);
    };
    let Kind::Heading { setext, .. } = doc.blocks[leaf].kind else {
        return Err(Decline::NotMine);
    };
    let source = doc.source;
    let region = doc.region(leaf);
    let line = line_start(source, region.first().ok_or(Decline::NotMine)?.start);
    let parent = doc.blocks[leaf].parent.and_then(|item| doc.head(item));
    if parent.is_some_and(|head| head.line == line) {
        // The next line of the item would need a marker instead.
        return Err(Decline::NotMine);
    }
    let prefix = doc.continuation(leaf, line);
    let empty = prefix.trim_end_matches([' ', '\t']);
    let mut expected = rows::of(doc);
    let i = expected
        .iter()
        .position(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let mut draft = Draft::new(Place::Kept { at, after: true });
    if at >= doc.text_end(leaf).unwrap_or(region[0].start) {
        // Closing hashes and an underline stay with the text.
        let end = doc.last_line_end(leaf);
        draft.replace(end..end, format!("\n{empty}\n{prefix}"));
        let caret = Place::Kept {
            at: end,
            after: true,
        };
        (draft.anchor, draft.head) = (caret, caret);
        return settle(doc, &expected, [draft], None);
    }
    let cut = cut(doc, leaf, at)?;
    let (left, right) = halves(doc, leaf, &cut);
    if left.iter().all(|line| is_blank(line)) {
        let start = doc.prefix_end(leaf, line);
        draft.replace(start..start, format!("\n{empty}\n{prefix}"));
        return settle(doc, &expected, [draft], None);
    }
    let marker = &source[doc.prefix_end(leaf, line)..region[0].start];
    let mut separator = String::new();
    if setext {
        let below = line_start(source, doc.last_line_end(leaf));
        let underline = &source[doc.prefix_end(leaf, below)..doc.last_line_end(leaf)];
        separator = format!("\n{prefix}{underline}");
    }
    let mut second = expected[i].clone();
    expected[i].lines = left;
    second.lines = right;
    expected.insert(i + 1, second);
    write(
        &mut draft,
        doc,
        &cut,
        &format!("{separator}\n{empty}\n{prefix}{marker}"),
    );
    settle(doc, &expected, [draft], None)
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

/// One line break where the caret is. At the end of a line the new one has no
/// text yet; `Settings::open_line` tells what belongs to it later.
pub(super) fn soft_break(doc: &Document, leaf: usize, at: usize) -> Reply {
    let source = doc.source;
    let region = doc.region(leaf);
    let line = region
        .iter()
        .position(|r| at <= line_end(source, r.start))
        .ok_or(Decline::NotMine)?;
    let text = region[line].clone();
    let mut at = at.clamp(text.start, text.end);
    // At the inner edge of a mark, the whole mark stays on one side.
    if let Some(marks) = doc.inline_wrappers(leaf, at) {
        for (outer, inner) in marks.into_iter().rev() {
            if at <= inner.start {
                at = outer.start;
            } else if at >= inner.end {
                at = outer.end;
            }
        }
    }
    let (left, right) = (&source[text.start..at], &source[at..text.end]);
    let last = line + 1 == region.len();
    let mut expected = rows::of(doc);
    let i = expected
        .iter()
        .position(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let start = line_start(source, at);
    let prefix = doc.continuation(leaf, start);
    let mut parted = None;
    let (place, written);
    if is_blank(right) || right == "\\" && !last {
        // Authored trailing spaces stay with the text they follow.
        (place, written) = (text.end, format!("\n{prefix}"));
        parted = (!last).then_some(line + 1);
    } else if is_blank(left) {
        let parent = doc.blocks[leaf].parent;
        if line == 0 && parent.is_some_and(|i| doc.first_paragraph(i) == Some(leaf)) {
            // Its marker would stay behind alone.
            return Err(Decline::NotMine);
        }
        let empty = prefix.trim_end_matches([' ', '\t']);
        (place, written) = (start, format!("{empty}\n"));
        parted = (line > 0).then_some(line);
    } else {
        let halves = [left, right.trim_start_matches([' ', '\t'])];
        expected[i]
            .lines
            .splice(line..=line, halves.map(str::to_owned));
        (place, written) = (at, format!("\n{prefix}"));
    }
    if let Some(line) = parted {
        let mut second = expected[i].clone();
        second.lines.drain(..line);
        second.absorbed = false;
        expected[i].lines.truncate(line);
        expected.insert(i + 1, second);
    }
    let mut draft = Draft::new(Place::Kept {
        at: at.max(place),
        after: true,
    });
    draft.replace(place..place, written);
    settle(doc, &expected, [draft], None)
}
