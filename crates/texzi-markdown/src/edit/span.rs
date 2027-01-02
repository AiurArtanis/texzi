//! A selection from the text of one block into that of another. What is
//! between goes, and the rest of the last block goes on in the first.
use super::{
    Caret, Decline, Draft, Outcome, Place, Plan, Reply, gap, item, rows,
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

/// The reason against a selection with an end inside an object, or `other`.
pub(super) fn object_or(doc: &Document, range: &Range<usize>, other: Decline) -> Decline {
    match ends(doc, range) {
        Err(reason @ Decline::Refused(_)) if other == Decline::NotMine => reason,
        _ => other,
    }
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
            doc.text_end(last).ok_or(Decline::NotMine)?.max(right)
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

/// Backspace at the start of a text and Delete at its end, where no marker goes
/// first: the text and the one beside it become one. Blanks at the end of the
/// upper one stay.
pub(super) fn join(doc: &Document, leaf: usize, at: usize, backward: bool) -> Reply {
    let source = doc.source;
    let beside = beside(doc, leaf, backward)?;
    let at = outside(doc, leaf, at, backward).ok_or(Decline::NotMine)?;
    if doc.blocks[beside].kind == Kind::Item {
        // An item without text above takes this one.
        let (body, start) = doc
            .head(beside)
            .zip(doc.region(leaf).first().cloned())
            .map(|(head, line)| (head.body, line.start))
            .ok_or(Decline::NotMine)?;
        if !backward || at > start {
            return Err(Decline::NotMine);
        }
        return beside_blank(doc, body..start);
    }
    let (upper, lower) = if backward {
        (beside, leaf)
    } else {
        (leaf, beside)
    };
    let line = doc.region(upper).last().ok_or(Decline::NotMine)?.clone();
    let start = doc.region(lower).first().ok_or(Decline::NotMine)?.start;
    let text = match doc.blocks[upper].kind {
        Kind::Heading { setext: false, .. } => doc.text_end(upper).ok_or(Decline::NotMine)?,
        _ => line.end,
    };
    let mut end = if backward { line.end } else { at };
    if backward && at > start || end < line.start || !is_blank(&source[end.min(text)..text]) {
        return Err(Decline::NotMine);
    }
    if source.get(text..end).is_some_and(|rest| !is_blank(rest)) {
        // What closes a heading would become text.
        end = text;
    }
    replace(doc, end..start, "")
}

/// The visible caret at an edge of a text can stand inside of a mark or a link
/// that has no more text on that side. This is the place outside of it.
fn outside(doc: &Document, leaf: usize, at: usize, backward: bool) -> Option<usize> {
    let span = |node: &Node| node.position().map(|p| p.start.offset..p.end.offset);
    let children = doc.node(leaf)?.children()?;
    let around = children.iter().find_map(|child| {
        span(child)
            .filter(|span| span.start < at && at < span.end)
            .map(|span| (child, span))
    });
    let Some((mark, outer)) = around else {
        return Some(at);
    };
    let mut goes_on = false;
    let mut nodes = vec![mark];
    while let Some(node) = nodes.pop() {
        let mut own = span(node)?;
        if let Some(children) = node.children() {
            nodes.extend(children);
            continue;
        }
        if let Node::InlineCode(_) = node {
            let raw = &doc.source[own.clone()];
            let ticks = raw.len() - raw.trim_start_matches('`').len();
            own = own.start + ticks..own.end - ticks;
        }
        goes_on |= if backward {
            own.start < at
        } else {
            own.end > at
        };
    }
    Some(match (goes_on, backward) {
        (true, _) => at,
        (false, true) => outer.start,
        (false, false) => outer.end,
    })
}

/// The same where the rendered text joins as well, but knows nothing of the
/// blanks at the end of the upper one and would lose them. Those of a heading
/// it puts behind the joined text.
pub(super) fn join_behind_blanks(doc: &Document, leaf: usize, at: usize, backward: bool) -> Reply {
    let spaced = |at: usize| doc.source[..at].ends_with([' ', '\t']);
    let joins = if backward {
        let upper = beside(doc, leaf, true)?;
        let around = doc.blocks[leaf].parent;
        let line = doc.region(upper).last().map_or(0, |line| line.end);
        spaced(line)
            && !matches!(doc.blocks[upper].kind, Kind::Heading { .. })
            && doc
                .ancestors(upper)
                .skip(1)
                .take_while(|&i| Some(i) != around)
                .all(|i| matches!(doc.blocks[i].kind, Kind::Item | Kind::List { .. }))
    } else {
        spaced(at) && at == line_end(doc.source, at)
    };
    if joins {
        join(doc, leaf, at, backward)
    } else {
        Err(Decline::NotMine)
    }
}

/// The text directly above or below, whatever holds it, or an item without one.
fn beside(doc: &Document, leaf: usize, above: bool) -> Result<usize, Decline> {
    let text = |leaf: usize| {
        matches!(
            doc.blocks[leaf].kind,
            Kind::Paragraph | Kind::Heading { .. }
        )
    };
    let empty = |&block: &usize| doc.is_empty_item(block);
    let mut places: Vec<_> = doc.leaves().collect();
    places.extend((1..doc.blocks.len()).filter(empty));
    let beside = if above {
        places.into_iter().filter(|&i| i < leaf).max()
    } else {
        places.into_iter().filter(|&i| i > leaf).min()
    };
    beside
        .filter(|&beside| text(leaf) && (text(beside) || doc.blocks[beside].kind == Kind::Item))
        .ok_or(Decline::NotMine)
}

/// Several items whose complete text is selected go with their markers, if
/// their list keeps another one.
pub(super) fn whole_items(doc: &Document, range: &Range<usize>) -> Reply {
    let source = doc.source;
    let own = |at: usize| match doc.spot(at) {
        Some(Spot::EmptyItem(item)) => Some((item, None)),
        Some(Spot::Leaf(leaf)) => {
            let item = doc.blocks[leaf].parent?;
            (doc.first_paragraph(item) == Some(leaf)).then_some((item, Some(leaf)))
        }
        _ => None,
    };
    let ((first, text), (last, end)) = own(range.start)
        .zip(own(range.end))
        .ok_or(Decline::NotMine)?;
    let list = doc.blocks[first].parent.ok_or(Decline::NotMine)?;
    let items: Vec<_> = doc.children(list).collect();
    let place = |item: usize| items.iter().position(|&i| i == item);
    let (a, b) = place(first).zip(place(last)).ok_or(Decline::NotMine)?;
    let begins = text.is_none_or(|leaf| range.start <= doc.region(leaf)[0].start);
    let ends = end.is_none_or(|leaf| {
        let region = doc.region(leaf);
        region.last().is_some_and(|line| line.end <= range.end)
    });
    let children = doc.children(last).count();
    let line = doc.head(first).ok_or(Decline::NotMine)?.line;
    if a >= b
        || !begins
        || !ends
        || children > usize::from(end.is_some())
        || (a, b + 1) == (0, items.len())
        || !gap::markers_only(&source[line..doc.head(first).ok_or(Decline::NotMine)?.marker.start])
    {
        return Err(Decline::NotMine);
    }
    let mut expected = rows::of(doc);
    let bottom = doc.last_line_end(last);
    expected.retain(|row| !(line..=bottom).contains(&doc.blocks[row.block].span.start));
    let mut draft;
    if let Some(next) = items.get(b + 1) {
        let next = doc.head(*next).ok_or(Decline::NotMine)?;
        draft = Draft::new(Place::Kept {
            at: next.body,
            after: true,
        });
        draft.replace(line..next.line, "");
    } else {
        let above = doc.last_line_end(items[a - 1]);
        draft = Draft::new(Place::Kept {
            at: above,
            after: false,
        });
        draft.replace(above..bottom, "");
    }
    settle(doc, &expected, [draft], None)
}

/// Deletes a selection with an end on a line or in an item without text, which
/// the rendered text only does beside plain paragraphs.
pub(super) fn beside_blank(doc: &Document, range: Range<usize>) -> Reply {
    if matches!(doc.spot(range.end), Some(Spot::Blank(_))) {
        return below(doc, range);
    }
    let edited = |reply: Reply| match reply? {
        Outcome::Edit(plan) => Ok(plan),
        Outcome::Select(_) => Err(Decline::NotMine),
    };
    // A letter holds each place without text until both ends are joined.
    let (mut before, mut behind) = (0, 0);
    let mut whole = Plan {
        edits: Vec::new(),
        caret: Caret::at(range.start),
    };
    let (mut from, mut to) = (range.start, range.end);
    let mut text = doc.source.to_owned();
    if let Some(held) = held(doc, to)? {
        text = held.apply(&text);
        (to, behind) = (held.caret.head - 1, 1);
        whole = held;
    }
    if let Some(held) = held(&read(&text)?, from)? {
        let next = held.apply(&text);
        (from, before) = (held.caret.head, 1);
        // Blanks on the line can go for it.
        to = to + next.len() - text.len();
        text = next;
        whole = whole.then(doc.source, held);
    }
    if before + behind == 0 {
        return Err(Decline::NotMine);
    }
    let joined = edited(replace(&read(&text)?, from..to, ""))?;
    text = joined.apply(&text);
    let at = joined.caret.head;
    whole = whole.then(doc.source, joined);
    // The letters go again, and maybe the text with them.
    let free = at - before..at + behind;
    let last = read(&text)?;
    let Some(Spot::Leaf(leaf)) = last.spot(at) else {
        return Err(Decline::NotMine);
    };
    let mut expected = rows::of(&last);
    let row = expected.iter().position(|row| row.block == leaf);
    let row = row.ok_or(Decline::NotMine)?;
    let region = last.region(leaf);
    let line = region.iter().position(|line| free.end <= line.end);
    let line = line.ok_or(Decline::NotMine)?;
    let rest = [
        &text[region[line].start..free.start],
        &text[free.end..region[line].end],
    ]
    .concat();
    if !is_blank(&rest) {
        expected[row].lines[line] = rest;
    } else if region.len() > 1 {
        return Err(Decline::NotMine);
    } else if !emptied_item(&last, leaf, &mut expected[row]) {
        expected.remove(row);
    }
    let mut draft = Draft::new(Place::Written { edit: 0, offset: 0 });
    draft.replace(free, "");
    let freed = edited(settle(&last, &expected, [draft], None))?;
    Ok(Outcome::Edit(whole.then(doc.source, freed)))
}

fn read(text: &str) -> Result<Document<'_>, Decline> {
    Document::parse(text, Dialect::Editor).map_err(|_| Decline::NotMine)
}

/// Writes a letter where there is no text, with the caret behind it.
fn held(doc: &Document, at: usize) -> Result<Option<Plan>, Decline> {
    match doc.spot(at) {
        Some(Spot::Leaf(_)) => Ok(None),
        Some(Spot::Blank(_)) => match gap::type_text(doc, at, "x")? {
            Outcome::Edit(plan) => Ok(Some(plan)),
            Outcome::Select(_) => Err(Decline::NotMine),
        },
        Some(Spot::EmptyItem(item)) => {
            let body = doc.head(item).ok_or(Decline::NotMine)?.body;
            let blank = doc.source[..body].ends_with([' ', '\t']);
            let text = if blank { "x" } else { " x" };
            Ok(Some(Plan {
                edits: vec![(body..body, text.into())],
                caret: Caret::at(body + text.len()),
            }))
        }
        None => Err(Decline::NotMine),
    }
}

/// The same with the last end on such a line: all lines down to it go.
fn below(doc: &Document, range: Range<usize>) -> Reply {
    let source = doc.source;
    let bottom = line_end(source, range.end);
    let mut expected = rows::of(doc);
    let mut left;
    let mut close = String::new();
    if let Some(Spot::Leaf(first)) = doc.spot(range.start) {
        if !matches!(doc.blocks[first].kind, Kind::Paragraph) {
            return Err(Decline::NotMine);
        }
        let region = doc.region(first);
        let line = region
            .iter()
            .position(|line| range.start <= line_end(source, line.start))
            .ok_or(Decline::NotMine)?;
        let at = range.start.clamp(region[line].start, region[line].end);
        let (at, mut marks) = cut(doc, first, at, true).ok_or(Decline::NotMine)?;
        marks.reverse();
        (left, close) = (at, marks.concat());
        if !close.is_empty() && source[..left].ends_with([' ', '\t']) {
            // Delimiters cannot close behind a blank.
            return Err(Decline::NotMine);
        }
        let row = expected.iter().position(|row| row.block == first);
        let row = row.ok_or(Decline::NotMine)?;
        expected[row].lines.truncate(line);
        let text = format!("{}{close}", &source[region[line].start..left]);
        if !is_blank(&text) {
            expected[row].lines.push(text);
        } else if line > 0 {
            left = region[line - 1].end;
        }
        let gone =
            |block: usize| block != first && (left..bottom).contains(&doc.blocks[block].span.start);
        let bare = expected[row].lines.is_empty() && !emptied_item(doc, first, &mut expected[row]);
        expected.retain(|row| !(gone(row.block) || bare && row.block == first));
    } else {
        left = match doc.spot(range.start) {
            Some(Spot::EmptyItem(item)) => doc.head(item).ok_or(Decline::NotMine)?.body,
            _ => gap::content(source, line_start(source, range.start)).start,
        };
        expected.retain(|row| !(left..bottom).contains(&doc.blocks[row.block].span.start));
    }
    let drafts = ["", "\n"].map(|separator| {
        let mut draft = Draft::new(Place::Written {
            edit: 0,
            offset: close.len(),
        });
        draft.replace(left..bottom, format!("{close}{separator}"));
        draft
    });
    settle(doc, &expected, drafts, None)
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

/// Makes the row of an item's first paragraph that of the empty item.
fn emptied_item(doc: &Document, first: usize, row: &mut Row) -> bool {
    let parent = doc.blocks[first].parent;
    let Some(item) = parent.filter(|&item| doc.first_paragraph(item) == Some(first)) else {
        return false;
    };
    row.kind = Kind::Item;
    row.lines = Vec::new();
    row.block = item;
    true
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
    if bare && !emptied_item(doc, first, row) {
        row.block = usize::MAX;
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
