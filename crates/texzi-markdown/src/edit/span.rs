//! A selection from the text of one block into that of another. What is
//! between goes, and the rest of the last block goes on in the first.
use super::{
    Decline, Draft, Outcome, Place, Reply, item, rows,
    rows::{Row, StepKind},
    settle,
    tree::{Dialect, Document, Kind, Spot, column, is_blank, line_end, line_start},
};
use markdown::mdast::Node;
use std::{
    mem::{Discriminant, discriminant},
    ops::Range,
};

const OBJECT: &str = "选区有一端在表格、代码、图表或原样块里，不能和其他内容一起修改；原文未变";

/// The text blocks at both ends of a selection over several blocks. One that
/// begins in front of the first text or has a complete object at an end is a
/// selection of blocks instead.
fn ends(doc: &Document, range: &Range<usize>) -> Result<(usize, usize), Decline> {
    let leaf = |at| match doc.spot(at) {
        Some(Spot::Leaf(leaf)) => Ok(leaf),
        _ => Err(Decline::NotMine),
    };
    let (first, last) = (leaf(range.start)?, leaf(range.end)?);
    if first == last {
        return Err(Decline::NotMine);
    }
    let text = |leaf: usize| {
        matches!(
            doc.blocks[leaf].kind,
            Kind::Paragraph | Kind::Heading { .. }
        )
    };
    let start = doc.region(first).first().map(|line| line.start);
    if start.is_none_or(|start| range.start < start)
        || !text(first) && range.start <= doc.blocks[first].span.start
        || !text(last) && range.end >= doc.last_line_end(last)
    {
        return Err(Decline::NotMine);
    }
    if text(first) && text(last) {
        Ok((first, last))
    } else {
        Err(Decline::Refused(OBJECT))
    }
}

/// Whether both ends are one line of text in the same kinds of containers. The
/// rendered text has a rule of its own for these.
pub(super) fn alike(doc: &Document, range: &Range<usize>) -> Result<bool, Decline> {
    let (first, last) = ends(doc, range)?;
    let short = |leaf: usize| {
        doc.region(leaf).len() == 1
            && !matches!(doc.blocks[leaf].kind, Kind::Heading { setext: true, .. })
    };
    if !short(first) || !short(last) {
        return Ok(false);
    }
    let kinds = |leaf| rows::path(doc, leaf).into_iter().map(|step| step.kind);
    let plain = |kind: StepKind| match kind {
        StepKind::Item { ordered, task } => (1 + usize::from(ordered), task.is_some()),
        StepKind::Quote => (0, false),
        StepKind::Footnote => (3, false),
    };
    Ok(kinds(first).map(plain).eq(kinds(last).map(plain)))
}

/// Whether one of the ends is in a list or a quote.
pub(super) fn contained(doc: &Document, range: &Range<usize>) -> Result<bool, Decline> {
    let (first, last) = ends(doc, range)?;
    Ok([first, last]
        .into_iter()
        .any(|leaf| doc.blocks[leaf].parent != Some(0)))
}

/// A place in text, moved out of marks that begin or end there, and the
/// delimiters of the marks that it cuts, from the outermost.
fn cut<'a>(
    doc: &Document<'a>,
    leaf: usize,
    mut at: usize,
    before: bool,
) -> Option<(usize, Vec<&'a str>)> {
    loop {
        let marks = doc.inline_wrappers(leaf, at)?;
        let edge = marks.iter().find_map(|(outer, inner)| {
            (at <= inner.start)
                .then_some(outer.start)
                .or((at >= inner.end).then_some(outer.end))
        });
        if let Some(edge) = edge {
            at = edge;
            continue;
        }
        let delimiters = marks.into_iter().map(|(outer, inner)| {
            if before {
                &doc.source[inner.end..outer.end]
            } else {
                &doc.source[outer.start..inner.start]
            }
        });
        return Some((at, delimiters.collect()));
    }
}

/// What is not plain text and lies completely in a part of a leaf, as it is
/// written.
fn objects(doc: &Document, leaf: usize, part: Range<usize>) -> Vec<(Discriminant<Node>, String)> {
    let mut found = Vec::new();
    let mut nodes: Vec<_> = doc.node(leaf).into_iter().collect();
    while let Some(node) = nodes.pop() {
        for child in node.children().into_iter().flatten() {
            nodes.push(child);
            let Some(span) = child.position() else {
                continue;
            };
            let span = span.start.offset..span.end.offset;
            if matches!(child, Node::Text(_)) || span.start < part.start || span.end > part.end {
                continue;
            }
            // The prefixes of further lines can change.
            let lines = doc.source[span].split('\n');
            let lines: Vec<_> = lines
                .map(|line| line.trim_start_matches([' ', '\t', '>']))
                .collect();
            found.push((discriminant(child), lines.join("\n")));
        }
    }
    found
}

/// Whether a line of a paragraph lacks some of the markers around it.
fn lazy(doc: &Document, leaf: usize, line: usize) -> bool {
    doc.source[line..doc.prefix_end(leaf, line)] != doc.continuation(leaf, line)
}

/// Where the text of a heading ends, before any closing hashes.
fn text_end(doc: &Document, leaf: usize) -> Option<usize> {
    let children = doc.node(leaf)?.children()?;
    Some(children.last()?.position()?.end.offset)
}

/// Replaces the selection by `text`, which has no line breaks.
pub(super) fn replace(doc: &Document, range: Range<usize>, text: &str) -> Reply {
    let source = doc.source;
    let (first, last) = ends(doc, &range)?;
    let (a, b) = (doc.region(first), doc.region(last));
    let line_of = |region: &[Range<usize>], at: usize| {
        region
            .iter()
            .position(|line| at <= line_end(source, line.start))
            .ok_or(Decline::NotMine)
    };
    let (la, lb) = (line_of(&a, range.start)?, line_of(&b, range.end)?);
    let clamp = |line: &Range<usize>, at: usize| at.clamp(line.start, line.end);
    let (mut left, mut close) =
        cut(doc, first, clamp(&a[la], range.start), true).ok_or(Decline::NotMine)?;
    let (mut right, mut open) =
        cut(doc, last, clamp(&b[lb], range.end), false).ok_or(Decline::NotMine)?;
    let marks = (close.len(), open.len());
    let mut kept = objects(doc, first, 0..left);
    kept.extend(objects(doc, last, right..source.len()));
    // The same mark on both sides goes on as one.
    let same = close.iter().zip(&open).take_while(|(a, b)| a == b).count();
    close.drain(..same);
    open.drain(..same);
    close.reverse();
    let (close, open) = (close.concat(), open.concat());
    let mut end = match doc.blocks[last].kind {
        // Closing hashes would be text behind this one.
        Kind::Heading { setext: false, .. } => {
            text_end(doc, last).ok_or(Decline::NotMine)?.max(right)
        }
        _ => b[lb].end,
    };
    // Delimiters cannot stand beside a blank on their inner side.
    let blanks = |text: &str| text.len() - text.trim_end_matches([' ', '\t']).len();
    let mut joint = String::new();
    let caret;
    if text.is_empty() || is_blank(text) && !close.is_empty() {
        let kept = if close.is_empty() {
            0
        } else {
            blanks(&source[a[la].start..left])
        };
        left -= kept;
        joint.push_str(&close);
        joint.push_str(&source[left..left + kept]);
        joint.push_str(text);
        caret = joint.len();
    } else {
        joint.push_str(text);
        caret = joint.len();
        joint.push_str(&close);
    }
    if !open.is_empty() {
        let rest = &source[right..end];
        let ahead = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        joint.push_str(&rest[..ahead]);
        right += ahead;
        joint.push_str(&open);
    }

    // The lines of the joined text. One that is left without any goes.
    let line = |range: &Range<usize>| source[range.clone()].to_owned();
    let mut lines: Vec<_> = a[..la].iter().map(line).collect();
    let joined = format!(
        "{}{joint}{}",
        &source[a[la].start..left],
        &source[right..end]
    );
    let mut from = lb + 1;
    let mut caret = caret;
    if !is_blank(&joined) {
        lines.push(joined);
    } else {
        joint.clear();
        caret = 0;
        left = a[la].start;
        right = end;
        if let Some(next) = b.get(from) {
            (right, end) = (next.start, next.end);
            from += 1;
            lines.push(line(next));
        } else if la > 0 {
            left = a[la - 1].end;
        } else {
            lines.push(String::new());
        }
    }
    let rest = b.get(from..).unwrap_or_default();
    lines.extend(rest.iter().map(line));
    if matches!(doc.blocks[first].kind, Kind::Heading { setext: false, .. })
        && lines[0].trim_end().ends_with('#')
    {
        return Err(Decline::NotMine);
    }

    let gone = lines.iter().all(|line| is_blank(line));
    let expected = joined_rows(doc, first, last, lines)?;
    let start = |line: &Range<usize>| line_start(source, line.start);
    let authored = rest.iter().any(|line| lazy(doc, last, start(line)));
    let mut drafts = Vec::new();
    for (below, respell) in [Below::Emptied, Below::Kept, Below::Apart]
        .into_iter()
        .flat_map(|below| [(below, false), (below, true)])
    {
        if below == Below::Emptied && emptied(doc, first, last).is_none() || respell && !authored {
            continue;
        }
        let mut draft = Draft::new(Place::Written {
            edit: 0,
            offset: caret,
        });
        draft.replace(left..right, joint.clone());
        for line in rest {
            let start = start(line);
            if respell || !lazy(doc, last, start) {
                respelled(doc, (first, last), start, &mut draft);
            }
        }
        let text = rest.last().map_or(end, |line| line.end);
        finish(doc, first, last, text, below, &mut draft).ok_or(Decline::NotMine)?;
        drafts.push(draft);
    }
    // The text on both sides is in the marks that it was in, and has the same
    // ones, links and code inside.
    let hold = |reply: &Outcome| {
        let Outcome::Edit(plan) = reply else {
            return false;
        };
        let after = plan.apply(source);
        let joined = left + joint.len();
        let Ok(doc) = Document::parse(&after, Dialect::Editor) else {
            return false;
        };
        let Some(Spot::Leaf(leaf)) = doc.spot(left) else {
            return gone;
        };
        let mut now = objects(&doc, leaf, 0..left);
        now.extend(objects(&doc, leaf, joined..after.len()));
        let around = |at, count| {
            doc.inline_wrappers(leaf, at)
                .is_some_and(|marks| marks.len() == count)
        };
        now == kept && around(left, marks.0) && around(joined, marks.1)
    };
    for expected in &expected {
        match settle(doc, expected, drafts.iter().cloned(), None) {
            Err(Decline::NotMine) => {}
            Ok(reply) if !hold(&reply) => {}
            reply => return reply,
        }
    }
    Err(Decline::NotMine)
}

/// The containers of the last block that do not hold the first one, from the
/// innermost.
fn opened(doc: &Document, first: usize, last: usize) -> Vec<usize> {
    let around: Vec<_> = doc.ancestors(first).collect();
    doc.ancestors(last)
        .skip(1)
        .take_while(|i| !around.contains(i))
        .collect()
}

/// The items that take in what was in the `gone` items of the last block, from
/// the innermost: that one's content follows the text into the item of the
/// first block, and what is left of the others stays on its level.
fn homes(doc: &Document, first: usize, last: usize, gone: &[usize]) -> Option<Vec<usize>> {
    let around: Vec<_> = doc.ancestors(last).collect();
    let item = doc.blocks[first].parent?;
    if doc.blocks[item].kind != Kind::Item {
        return None;
    }
    let mut levels = Vec::new();
    for block in doc.ancestors(first).skip(1) {
        match doc.blocks[block].kind {
            _ if around.contains(&block) => break,
            Kind::Item => levels.insert(0, block),
            Kind::List { .. } => {}
            _ => return None,
        }
    }
    let home = |at: usize| match levels.get(gone.len() - 1 - at) {
        Some(&level) if at > 0 => level,
        _ => item,
    };
    Some((0..gone.len()).map(home).collect())
}

/// The structure afterwards. Quotes on both sides can become one.
fn joined_rows(
    doc: &Document,
    first: usize,
    last: usize,
    lines: Vec<String>,
) -> Result<Vec<Vec<Row>>, Decline> {
    let mut rows = rows::of(doc);
    let find = |rows: &[Row], leaf| rows.iter().position(|row| row.block == leaf);
    let (from, to) = find(&rows, first)
        .zip(find(&rows, last))
        .ok_or(Decline::NotMine)?;
    let opened = opened(doc, first, last);
    let consumed: Vec<_> = opened
        .iter()
        .copied()
        .filter(|&i| doc.blocks[i].kind == Kind::Item)
        .collect();
    let quoted = opened.iter().any(|&i| doc.blocks[i].kind == Kind::Quote);
    let homes = homes(doc, first, last, &consumed);
    for row in &mut rows[to + 1..] {
        let inside = row
            .path
            .iter()
            .rposition(|step| consumed.contains(&step.id));
        let Some(inside) = inside else { continue };
        row.absorbed = false;
        match &homes {
            Some(homes) => {
                let own = consumed.iter().position(|&i| i == row.path[inside].id);
                let home = own.filter(|_| !quoted).ok_or(Decline::NotMine)?;
                row.path.splice(..=inside, rows::path(doc, homes[home]));
            }
            None => row.path.retain(|step| !consumed.contains(&step.id)),
        }
    }
    let gone = lines.iter().all(|line| is_blank(line));
    let row = &mut rows[from];
    let bare = row.kind == Kind::Paragraph && gone;
    row.lines = lines;
    if bare {
        let item = doc.blocks[first]
            .parent
            .filter(|&item| doc.first_paragraph(item) == Some(first));
        match item {
            Some(item) => {
                row.kind = Kind::Item;
                row.lines = Vec::new();
                row.block = item;
            }
            None => row.block = usize::MAX,
        }
    }
    let path = rows[from].path.clone();
    rows.drain(from + 1..=to);
    if matches!(rows[from].kind, Kind::Heading { setext: false, .. }) && rows[from].lines.len() > 1
    {
        // Only one line fits. The others are a paragraph below.
        let mut below = rows[from].clone();
        below.kind = Kind::Paragraph;
        below.lines.remove(0);
        rows[from].lines.truncate(1);
        rows.insert(from + 1, below);
    }
    let mut merged = rows.clone();
    for row in &mut merged[from + 1..] {
        for (depth, step) in row.path.iter_mut().enumerate() {
            match path.get(depth) {
                Some(own) if own.id == step.id => {}
                Some(own)
                    if own.kind == StepKind::Quote
                        && step.kind == StepKind::Quote
                        && opened.contains(&step.id) =>
                {
                    step.id = own.id;
                }
                _ => break,
            }
        }
    }
    let mut variants = vec![merged, rows];
    if bare {
        for rows in &mut variants {
            rows.retain(|row| row.block != usize::MAX);
        }
    }
    Ok(variants)
}

/// The line below the joined text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Below {
    /// It loses the markers of a quote that only begins behind it now.
    Emptied,
    /// It stays as it is.
    Kept,
    /// It gets a blank one in front.
    Apart,
}

/// The markers on a line without text between the last block and the rest of
/// its quote.
fn emptied(doc: &Document, first: usize, last: usize) -> Option<Range<usize>> {
    let opened = opened(doc, first, last);
    let &outside = opened.last()?;
    let line = doc.last_line_end(last) + 1;
    let quoted = opened.iter().any(|&i| doc.blocks[i].kind == Kind::Quote);
    if !quoted || line > doc.last_line_end(outside) || !doc.blank_line(line) {
        return None;
    }
    let prefix = &doc.source[line..doc.prefix_end(outside, line)];
    let kept = prefix.trim_end_matches([' ', '\t']).len();
    Some(line + kept..line_end(doc.source, line))
}

/// The prefix of a further line of the first block.
fn prefix(doc: &Document, first: usize) -> String {
    let at = doc.region(first)[0].start;
    doc.continuation(first, line_start(doc.source, at))
}

/// Gives the line of the last block at `line` the markers of the first one.
fn respelled(doc: &Document, (first, last): (usize, usize), line: usize, draft: &mut Draft) {
    let (own, wanted) = (line..doc.prefix_end(last, line), prefix(doc, first));
    if doc.source[own.clone()] != wanted {
        draft.replace(own, wanted);
    }
}

/// What follows the joined text, which ends at `text`: an underline, and what
/// was in the items of the last block.
fn finish(
    doc: &Document,
    first: usize,
    last: usize,
    text: usize,
    below: Below,
    draft: &mut Draft,
) -> Option<()> {
    let source = doc.source;
    let bottom = doc.last_line_end(last);
    // An underline belongs to the heading that it was written for.
    let mut tail = String::new();
    if let Kind::Heading { setext: true, .. } = doc.blocks[first].kind {
        let underline = line_start(source, doc.last_line_end(first));
        let underline = &source[doc.prefix_end(first, underline)..doc.last_line_end(first)];
        tail = format!("\n{}{underline}", prefix(doc, first));
    }
    let opened = opened(doc, first, last);
    if below == Below::Apart {
        let outside = opened.last().map_or(last, |&i| i);
        let line = line_start(source, doc.blocks[outside].span.start);
        let empty = &source[line..doc.prefix_end(outside, line)];
        tail.push('\n');
        tail.push_str(empty.trim_end_matches([' ', '\t']));
    }
    if text < bottom || !tail.is_empty() {
        draft.replace(text..bottom, tail);
    }
    if below == Below::Emptied {
        draft.replace(emptied(doc, first, last)?, "");
    }
    // Inside of the items that go, everything moves to the level of the
    // outermost one, or into the item that takes the text.
    let items: Vec<_> = opened
        .iter()
        .copied()
        .filter(|&i| doc.blocks[i].kind == Kind::Item)
        .collect();
    let Some(&outer) = items.last() else {
        return Some(());
    };
    let head = doc.head(outer)?;
    let level = doc.blocks[outer].parent?;
    let homes = homes(doc, first, last, &items);
    let mut from = bottom + 1;
    for (at, &item) in items.iter().enumerate() {
        let base = match &homes {
            Some(homes) => doc.head(homes[at])?.content_column,
            None => column(source, doc.prefix_end(outer, head.line)),
        };
        let content = doc.head(item)?.content_column;
        item::move_lines(
            doc,
            (item, level),
            from,
            base as isize - content as isize,
            draft,
        );
        from = from.max(doc.last_line_end(item) + 1);
    }
    Some(())
}
