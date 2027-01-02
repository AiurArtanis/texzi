//! Moving list items between levels, and leaving a list.
use super::{
    Caret, Decline, Draft, Place, Reply, Settings, rows,
    rows::{Step, StepKind},
    settle,
    tree::{Document, Item, Kind, Spot, advance, column, line_end},
};

const NOT_ONE_LIST: &str = "请先把光标或选区放在同一列表内";
const NO_SIBLING: &str = "所选列表项前面没有同级项，无法增加缩进；原文未变";
const OUTERMOST: &str = "所选列表项已在最外层，无法减少缩进；原文未变";
const LEVEL: &str = "调整层级会改变相邻内容的 Markdown 结构，原文未变";

/// The marker of a new item below this one. Authors who number every item
/// alike keep doing so; later items keep their own numbers.
pub(super) fn following_marker(doc: &Document, item: usize) -> Option<String> {
    let head = doc.head(item)?;
    let text = &doc.source[head.marker.clone()];
    let Some(number) = head.number else {
        return Some(text.to_owned());
    };
    let list = doc.blocks[item].parent?;
    let above = doc.children(list).take_while(|&i| i < item).last();
    let repeated = above.and_then(|i| doc.head(i)?.number) == Some(number);
    let next = if repeated {
        number
    } else {
        number.checked_add(1)?
    };
    Some(format!("{next}{}", &text[text.len() - 1..]))
}

/// What a sibling's line starts with, up to its marker.
pub(super) fn line_prefix(doc: &Document, item: usize) -> String {
    let Some(head) = doc.head(item) else {
        return String::new();
    };
    let written = &doc.source[head.line..head.marker.start];
    if written.bytes().all(|b| matches!(b, b' ' | b'\t' | b'>')) {
        written.to_owned()
    } else {
        doc.continuation(item, head.line)
    }
}

/// The physical lines of `item` from `from` on that carry its indentation,
/// as the start of the whitespace inside the containers around `level`, and
/// its end. Blank lines and lazy paragraph lines own none.
fn indented_lines(doc: &Document, item: usize, level: usize, from: usize) -> Vec<(usize, usize)> {
    let Some(head) = doc.head(item) else {
        return Vec::new();
    };
    let last = doc.last_line_end(item);
    let mut lines = Vec::new();
    let mut line = from;
    while line < last {
        let end = line_end(doc.source, line);
        if !doc.blank_line(line) {
            let start = doc.prefix_end(level, line);
            let space = doc.source[start..end].len()
                - doc.source[start..end].trim_start_matches([' ', '\t']).len();
            if column(doc.source, start + space) >= head.content_column {
                lines.push((start, start + space));
            }
        }
        line = end + 1;
    }
    lines
}

/// Adds or removes columns at the front of one line's indentation.
fn shift_line(doc: &Document, (start, end): (usize, usize), shift: isize, draft: &mut Draft) {
    let space = &doc.source[start..end];
    if shift > 0 {
        let at = if space.contains('\t') { end } else { start };
        draft.replace(at..at, " ".repeat(shift as usize));
    } else if shift < 0 {
        let removed = shift.unsigned_abs();
        if space.len() >= removed && space[..removed].bytes().all(|b| b == b' ') {
            draft.replace(start..start + removed, "");
        } else {
            let width = column(doc.source, end) - column(doc.source, start);
            draft.replace(start..end, " ".repeat(width.saturating_sub(removed)));
        }
    }
}

/// Moves the lines of `item` from `from` on when its marker changes width.
pub(super) fn shift_lines(
    doc: &Document,
    item: usize,
    from: usize,
    shift: isize,
    draft: &mut Draft,
) {
    if shift != 0 {
        for line in indented_lines(doc, item, item, from) {
            shift_line(doc, line, shift, draft);
        }
    }
}

/// The same for lines that leave the item, inside the containers around the
/// list at `level`.
pub(super) fn move_lines(
    doc: &Document,
    (item, level): (usize, usize),
    from: usize,
    shift: isize,
    draft: &mut Draft,
) {
    for line in indented_lines(doc, item, level, from) {
        shift_line(doc, line, shift, draft);
    }
}

/// Rewrites one item's indentation and marker, and moves its lines along.
/// `level` is a list whose outer containers stay in front.
struct Move<'a> {
    item: usize,
    level: usize,
    indent: &'a str,
    marker: &'a str,
    /// Repeat the marker line's own whitespace change on the other lines, so
    /// a tab-indented list stays tab-indented.
    verbatim: bool,
}

impl Move<'_> {
    fn write(&self, doc: &Document, draft: &mut Draft) -> Option<()> {
        let head = doc.head(self.item)?;
        let start = doc.prefix_end(self.level, head.line);
        let old = doc.source.get(start..head.marker.start)?;
        if !old.bytes().all(|b| matches!(b, b' ' | b'\t')) {
            return None;
        }
        draft.replace(
            start..head.marker.end,
            format!("{}{}", self.indent, self.marker),
        );
        let shift = self.content_column(doc, head, start) as isize - head.content_column as isize;
        let added = self.indent.strip_suffix(old).filter(|s| !s.is_empty());
        let removed = old.strip_suffix(self.indent).filter(|s| !s.is_empty());
        for line in indented_lines(
            doc,
            self.item,
            self.level,
            line_end(doc.source, head.line) + 1,
        ) {
            if self.verbatim
                && let Some(added) = added
            {
                draft.replace(line.0..line.0, added);
            } else if self.verbatim
                && let Some(removed) = removed
                && doc.source[line.0..line.1].starts_with(removed)
            {
                draft.replace(line.0..line.0 + removed.len(), "");
            } else {
                shift_line(doc, line, shift, draft);
            }
        }
        Some(())
    }

    fn content_column(&self, doc: &Document, head: &Item, start: usize) -> usize {
        let after = advance(advance(column(doc.source, start), self.indent), self.marker);
        let padding = &doc.source[head.marker.end..head.checkbox.map_or(head.body, |at| at - 1)];
        let text = advance(after, padding);
        let empty = matches!(doc.source.as_bytes().get(head.body), None | Some(b'\n'))
            && head.checkbox.is_none();
        if empty || padding.is_empty() || text - after > 4 {
            after + 1
        } else {
            text
        }
    }
}

/// The items a selection moves, as siblings of one list. Outside a list, and
/// inside a code block or table that has its own use for Tab, it is not ours.
fn selected(doc: &Document, caret: Caret) -> Result<(usize, Vec<usize>), Decline> {
    let range = caret.range();
    let spots = [range.start, range.end].map(|at| doc.spot(at));
    if let [Some(Spot::Leaf(first)), Some(Spot::Leaf(last))] = spots
        && first == last
        && !matches!(
            doc.blocks[first].kind,
            Kind::Paragraph | Kind::Heading { .. }
        )
    {
        return Err(Decline::NotMine);
    }
    let item = |spot| match spot? {
        Spot::Leaf(leaf) => doc.item_of(leaf),
        Spot::EmptyItem(item) => Some(item),
        Spot::Blank(container) => doc.item_of(container),
    };
    let (first, mut last) = match spots.map(item) {
        [Some(first), Some(last)] => (first, last),
        [None, None] => return Err(Decline::NotMine),
        _ => return Err(Decline::Refused(NOT_ONE_LIST)),
    };
    // Nothing of an item is selected if the selection ends before its text.
    if !range.is_empty()
        && last != first
        && let Some(head) = doc.head(last).filter(|head| range.end <= head.body)
        && let Some(before) = head.line.checked_sub(1)
    {
        last = item(doc.spot(before)).unwrap_or(last);
    }
    let last: Vec<_> = doc.ancestors(last).collect();
    let mut from = first;
    loop {
        let list = doc.blocks[from].parent.ok_or(Decline::NotMine)?;
        if let Some(i) = last.iter().position(|&i| i == list) {
            let to = last[i - 1];
            return Ok((
                list,
                doc.children(list)
                    .filter(|&i| (from..=to).contains(&i))
                    .collect(),
            ));
        }
        from = doc.item_of(list).ok_or(Decline::Refused(NOT_ONE_LIST))?;
    }
}

fn is_task(doc: &Document, item: usize) -> bool {
    doc.head(item).is_some_and(|head| head.checkbox.is_some())
}

fn other_marker(marker: &str) -> &'static str {
    match marker {
        "." => ")",
        ")" => ".",
        "*" => "-",
        _ => "*",
    }
}

fn ordered(doc: &Document, list: usize) -> bool {
    doc.blocks[list].kind == Kind::List { ordered: true }
}

/// The item's own whitespace, inside its list's containers.
fn own_indent<'a>(doc: &Document<'a>, item: usize) -> Option<&'a str> {
    let head = doc.head(item)?;
    doc.source
        .get(doc.prefix_end(item, head.line)..head.marker.start)
}

fn uses_tabs(doc: &Document, list: usize) -> bool {
    let outer = doc
        .ancestors(list)
        .filter(|&i| matches!(doc.blocks[i].kind, Kind::List { .. }))
        .last()
        .unwrap_or(list);
    doc.blocks.iter().enumerate().any(|(i, block)| {
        block
            .item
            .as_ref()
            .is_some_and(|head| doc.source[head.line..head.marker.start].contains('\t'))
            && doc.within(i, outer)
    })
}

/// How each selected caret end survives a change in front of its text.
fn keep(caret: Caret) -> (Place, Place) {
    let place = |at| Place::Kept { at, after: true };
    (place(caret.anchor), place(caret.head))
}

pub(super) fn indent(doc: &Document, caret: Caret, settings: Settings) -> Reply {
    let (list, items) = selected(doc, caret)?;
    let first = items[0];
    let Some(parent) = doc.children(list).take_while(|&i| i < first).last() else {
        return Err(if items.len() == 1 {
            Decline::NotMine
        } else {
            Decline::Refused(NO_SIBLING)
        });
    };
    let above = doc.head(parent).ok_or(Decline::NotMine)?;
    let start = doc.prefix_end(list, doc.head(first).ok_or(Decline::NotMine)?.line);
    let base = column(doc.source, start);
    let legal = above.content_column..=above.content_column + 3;
    // An existing sublist decides the spelling; the items join it if they are
    // of its kind.
    let sublist = doc
        .children(parent)
        .last()
        .filter(|&i| matches!(doc.blocks[i].kind, Kind::List { .. }));
    let sibling = sublist.and_then(|list| doc.children(list).last());
    let joined = sublist.is_some_and(|sublist| {
        ordered(doc, sublist) == ordered(doc, list)
            && sibling.is_some_and(|i| is_task(doc, i) == is_task(doc, first))
    });
    let mut indents = Vec::new();
    if let Some(head) = sibling.and_then(|i| doc.head(i)) {
        let written = &doc.source[doc.prefix_end(list, head.line)..head.marker.start];
        if written.bytes().all(|b| matches!(b, b' ' | b'\t')) {
            indents.push(written.to_owned());
        }
        indents.push(" ".repeat(head.marker_column.saturating_sub(base)));
    } else {
        if uses_tabs(doc, list) {
            indents.push(format!("{}\t", own_indent(doc, parent).unwrap_or_default()));
        }
        let wanted = above.marker_column + settings.tab_width;
        let column = wanted.clamp(*legal.start(), *legal.end());
        indents.push(" ".repeat(column.saturating_sub(base)));
    }
    indents.retain(|indent| legal.contains(&advance(base, indent)));
    indents.dedup();

    let mut expected = rows::of(doc);
    let parent_step = *rows::path(doc, parent).last().ok_or(Decline::NotMine)?;
    let kind = ordered(doc, list);
    let depth = rows::path(doc, parent).len() - 1;
    for row in &mut expected {
        if row
            .path
            .get(depth)
            .is_some_and(|step| items.contains(&step.id))
        {
            row.path.insert(depth, parent_step);
            row.absorbed = false;
        }
    }

    let mut drafts = Vec::new();
    for indent in &indents {
        for (verbatim, gap) in [(true, false), (false, false), (true, true)] {
            let (anchor, head) = keep(caret);
            let mut draft = Draft::new(anchor);
            draft.head = head;
            if gap {
                blank_line_before(doc, first, &mut draft);
            }
            let mut number = match sibling.and_then(|i| doc.head(i)?.number) {
                Some(last) if joined => last + 1,
                _ => 1,
            };
            for &item in &items {
                let head = doc.head(item).ok_or(Decline::NotMine)?;
                let own = &doc.source[head.marker.clone()];
                let near = sibling
                    .and_then(|i| doc.head(i))
                    .map(|sibling| &doc.source[sibling.marker.clone()]);
                let own = &own[own.len() - 1..];
                let style = match near.map(|near| &near[near.len() - 1..]) {
                    Some(near) if joined => near,
                    // Another marker keeps two kinds of items two lists.
                    Some(near) if near == own => other_marker(own),
                    _ => own,
                };
                let marker = if kind {
                    format!("{number}{style}")
                } else {
                    style.to_owned()
                };
                number += 1;
                Move {
                    item,
                    level: list,
                    indent,
                    marker: &marker,
                    verbatim,
                }
                .write(doc, &mut draft)
                .ok_or(Decline::NotMine)?;
            }
            drafts.push(draft);
        }
    }
    settle(doc, &expected, drafts, Some(LEVEL))
}

/// One blank line above the item's line, inside the same quotes.
fn blank_line_before(doc: &Document, item: usize, draft: &mut Draft) {
    if let Some(head) = doc.head(item) {
        let prefix = &doc.source[head.line..doc.prefix_end(item, head.line)];
        draft.replace(
            head.line..head.line,
            format!("{}\n", prefix.trim_end_matches([' ', '\t'])),
        );
    }
}

pub(super) fn outdent(doc: &Document, caret: Caret) -> Reply {
    let (list, items) = selected(doc, caret)?;
    outdent_items(doc, list, &items, caret)
}

fn outdent_items(doc: &Document, list: usize, items: &[usize], caret: Caret) -> Reply {
    let parent = match doc.blocks[list].parent {
        Some(parent) if doc.blocks[parent].kind == Kind::Item => parent,
        _ if items.len() == 1 => return Err(Decline::NotMine),
        _ => return Err(Decline::Refused(OUTERMOST)),
    };
    let above = doc.head(parent).ok_or(Decline::NotMine)?;
    let level = doc.blocks[parent].parent.ok_or(Decline::NotMine)?;
    let first = doc.head(items[0]).ok_or(Decline::NotMine)?;
    if first.line == above.line {
        return Err(Decline::NotMine);
    }
    let indent = own_indent(doc, parent).ok_or(Decline::NotMine)?;
    let kind = ordered(doc, level);
    let last = items[items.len() - 1];

    let mut expected = rows::of(doc);
    let depth = rows::path(doc, parent).len() - 1;
    let mut last_step = *rows::path(doc, last).last().ok_or(Decline::NotMine)?;
    set_ordered(&mut last_step, kind);
    let end = doc.last_line_end(last);
    for row in &mut expected {
        if row.path.get(depth).is_none_or(|step| step.id != parent) {
            continue;
        }
        if row
            .path
            .get(depth + 1)
            .is_some_and(|step| items.contains(&step.id))
        {
            row.path.remove(depth);
            set_ordered(&mut row.path[depth], kind);
        } else if doc.blocks[row.block].span.start > end {
            // What followed in the old parent now belongs to the moved item.
            row.path[depth] = last_step;
        }
    }

    // Items after the moved ones, and other content of the old parent.
    let siblings: Vec<_> = doc.children(list).filter(|&i| i > last).collect();
    let rest: Vec<_> = doc.children(parent).filter(|&i| i > list).collect();
    let mut drafts = Vec::new();
    for (verbatim, renumber, gap) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (false, true, false),
        (true, false, true),
        (false, false, true),
    ] {
        let (anchor, head) = keep(caret);
        let mut draft = Draft::new(anchor);
        draft.head = head;
        let mut number = above.number.map_or(1, |n| n + 1);
        let mut content = 0;
        for &item in items {
            let own = &doc.source[above.marker.clone()];
            let marker = if kind {
                format!("{number}{}", &own[own.len() - 1..])
            } else {
                own.to_owned()
            };
            number += 1;
            let step = Move {
                item,
                level,
                indent,
                marker: &marker,
                verbatim,
            };
            step.write(doc, &mut draft).ok_or(Decline::NotMine)?;
            let head = doc.head(item).ok_or(Decline::NotMine)?;
            content = step.content_column(doc, head, doc.prefix_end(level, head.line));
        }
        if gap && let Some(&next) = siblings.first() {
            blank_line_before(doc, next, &mut draft);
        }
        follow(doc, level, &siblings, content, renumber, &mut draft).ok_or(Decline::NotMine)?;
        for &block in &rest {
            reach(doc, level, block, content, &mut draft);
        }
        drafts.push(draft);
    }
    settle(doc, &expected, drafts, Some(LEVEL))
}

fn set_ordered(step: &mut Step, value: bool) {
    if let StepKind::Item { ordered, .. } = &mut step.kind {
        *ordered = value;
    }
}

/// Siblings that become a list inside the item above them. They only move if
/// its marker needs more room, and restart at one only if they must.
fn follow(
    doc: &Document,
    level: usize,
    siblings: &[usize],
    content: usize,
    renumber: bool,
    draft: &mut Draft,
) -> Option<()> {
    let offset = siblings
        .first()
        .and_then(|&i| doc.head(i)?.number)
        .map_or(0, |n| n.saturating_sub(1));
    for &item in siblings {
        let head = doc.head(item)?;
        let start = doc.prefix_end(level, head.line);
        let own = doc.source.get(start..head.marker.start)?;
        let missing = content.saturating_sub(head.marker_column);
        let text = &doc.source[head.marker.clone()];
        let marker = match head.number {
            Some(n) if renumber => {
                format!("{}{}", n.saturating_sub(offset), &text[text.len() - 1..])
            }
            _ => text.to_owned(),
        };
        if missing == 0 && marker == text {
            continue;
        }
        Move {
            item,
            level,
            indent: &format!("{own}{}", " ".repeat(missing)),
            marker: &marker,
            verbatim: false,
        }
        .write(doc, draft)?;
    }
    Some(())
}

/// Moves another block's lines so that they reach a wider content column.
fn reach(doc: &Document, level: usize, block: usize, content: usize, draft: &mut Draft) {
    let mut line = super::tree::line_start(doc.source, doc.blocks[block].span.start);
    let last = doc.last_line_end(block);
    let first = doc.prefix_end(level, line);
    let space = |start: usize| {
        let rest = &doc.source[start..line_end(doc.source, start)];
        start + rest.len() - rest.trim_start_matches([' ', '\t']).len()
    };
    let missing = content.saturating_sub(column(doc.source, space(first)));
    while missing > 0 && line <= last {
        if !doc.blank_line(line) {
            let start = doc.prefix_end(level, line);
            shift_line(doc, (start, space(start)), missing as isize, draft);
        }
        line = line_end(doc.source, line) + 1;
    }
}

/// Enter or Backspace on an item without text.
pub(super) fn leave_empty(doc: &Document, item: usize, enter: bool) -> Reply {
    let list = doc.blocks[item].parent.ok_or(Decline::NotMine)?;
    let head = doc.head(item).ok_or(Decline::NotMine)?;
    let caret = Caret::at(head.body);
    let nested = doc.blocks[list]
        .parent
        .is_some_and(|i| doc.blocks[i].kind == Kind::Item);
    let last = doc.children(list).last() == Some(item);
    if nested && (enter || last) {
        return outdent_items(doc, list, &[item], caret);
    }
    if doc.children(item).next().is_some() {
        return lift(doc, item, caret);
    }
    let mut expected = rows::of(doc);
    expected.retain(|row| row.block != item);
    let line = head.line;
    // The line stays, without the marker. Quote markers still hold it.
    let quoted = doc.source[line..head.marker.start].contains('>');
    let start = if quoted {
        doc.prefix_end(item, line)
    } else {
        line
    };
    if doc.source[line..head.marker.start]
        .bytes()
        .any(|b| !matches!(b, b' ' | b'\t' | b'>'))
    {
        return Err(Decline::NotMine);
    }
    let mut draft = Draft::new(Place::Written { edit: 0, offset: 0 });
    draft.replace(start..line_end(doc.source, line), "");
    settle(doc, &expected, [draft], None)
}

/// Turns an item back into the blocks it contains, in place.
pub(super) fn lift(doc: &Document, item: usize, caret: Caret) -> Reply {
    let list = doc.blocks[item].parent.ok_or(Decline::NotMine)?;
    let head = doc.head(item).ok_or(Decline::NotMine)?;
    let mut expected = rows::of(doc);
    let depth = rows::path(doc, item).len() - 1;
    expected.retain(|row| row.block != item);
    for row in &mut expected {
        if row.path.get(depth).is_some_and(|step| step.id == item) {
            row.path.remove(depth);
            row.absorbed = false;
        }
    }
    let start = doc.prefix_end(item, head.line);
    let base = column(doc.source, start);
    let below = line_end(doc.source, head.line) + 1;
    let last = doc.last_line_end(item);
    let prefix = doc.source[head.line..start].trim_end_matches([' ', '\t']);
    if !prefix.bytes().all(|b| matches!(b, b' ' | b'\t' | b'>')) {
        return Err(Decline::NotMine);
    }
    let mut drafts = Vec::new();
    for (before, after) in [(false, false), (false, true), (true, false), (true, true)] {
        let (anchor, place) = keep(caret);
        let mut draft = Draft::new(anchor);
        draft.head = place;
        if before {
            draft.replace(head.line..head.line, format!("{prefix}\n"));
        }
        draft.replace(start..head.body, "");
        for line in indented_lines(doc, item, list, below) {
            shift_line(
                doc,
                line,
                base as isize - head.content_column as isize,
                &mut draft,
            );
        }
        if after {
            draft.replace(last..last, format!("\n{prefix}"));
        }
        drafts.push(draft);
    }
    settle(doc, &expected, drafts, None)
}

pub(super) fn is_simple(doc: &Document, item: usize) -> bool {
    doc.first_paragraph(item).is_some() && doc.children(item).count() == 1
}
