//! List key bindings expressed as AST-bound source-prefix edits.
//! Every candidate must reproduce the complete projected tree.
use super::{Block, Projection};
use markdown::mdast;
use nsh_base::rich_editor::{
    formats::DocFormat,
    model::{Fragment, Node, ResolvedPos, Schema},
    state::Transaction,
    transform::{ReplaceAroundStep, ReplaceStep, Step},
};
use std::ops::Range;

type Edit = (Range<usize>, String);
const EMPTY_TASK_IMPORT: &str = "\u{e000}";

// GFM requires non-whitespace after a checkbox. The editor also needs its
// transient, source-spelled empty task item. Bind that extension to one AST
// paragraph and an exact unescaped checkbox prefix, never to decoded text alone.
pub(super) fn recognize_empty_tasks(node: &mut mdast::Node, source: &str) {
    fn value(item: &mdast::ListItem, source: &str) -> Option<bool> {
        if item.checked.is_some() || item.children.len() != 1 {
            return None;
        }
        let mdast::Node::Paragraph(p) = &item.children[0] else {
            return None;
        };
        let [mdast::Node::Text(text)] = p.children.as_slice() else {
            return None;
        };
        let checked = match text.value.as_str() {
            "[ ]" => false,
            "[x]" | "[X]" => true,
            _ => return None,
        };
        let start = p.position.as_ref()?.start.offset;
        let tail = source.get(start..)?;
        let line = &tail[..tail.find(['\r', '\n']).unwrap_or(tail.len())];
        let spaces = line.strip_prefix(text.value.as_str())?;
        (!spaces.is_empty() && spaces.bytes().all(|b| matches!(b, b' ' | b'\t'))).then_some(checked)
    }
    fn visit(node: &mut mdast::Node, source: &str, list_ancestry: bool) {
        if let mdast::Node::List(list) = node
            && !list.ordered
        {
            let has_task_syntax = |child: &mdast::Node| {
                matches!(child,
                    mdast::Node::ListItem(item) if item.checked.is_some() || value(item, source).is_some())
            };
            let all_tasks = list.children.iter().all(has_task_syntax);
            for run in list
                .children
                .chunk_by_mut(|a, b| has_task_syntax(a) && has_task_syntax(b))
            {
                // In an editable list, a new empty item can extend a run
                // with an actual GFM task. Other containers keep their
                // existing empty-task recognition and protection.
                if !(all_tasks || list_ancestry && run.iter().any(is_task)) {
                    continue;
                }
                for child in run {
                    let mdast::Node::ListItem(item) = child else {
                        continue;
                    };
                    let Some(checked) = value(item, source) else {
                        continue;
                    };
                    let mdast::Node::Paragraph(p) = &mut item.children[0] else {
                        continue;
                    };
                    item.checked = Some(checked);
                    p.children.clear();
                }
            }
        }
        let list_ancestry = list_ancestry
            && matches!(
                node,
                mdast::Node::Root(_) | mdast::Node::List(_) | mdast::Node::ListItem(_)
            );
        if let Some(children) = node.children_mut() {
            for child in children {
                visit(child, source, list_ancestry);
            }
        }
    }
    visit(node, source, true);
}

fn is_task(node: &mdast::Node) -> bool {
    matches!(node, mdast::Node::ListItem(item) if item.checked.is_some())
}

/// The rich importer already splits a GFM list when the checkbox kind
/// changes. Give each of those rich nodes its own original-source AST span.
pub(super) fn align_list_families(node: &mut mdast::Node, source: &str) {
    fn mixed(list: &mdast::List) -> bool {
        !list.ordered
            && list.children.iter().all(|item| item.position().is_some())
            && list
                .children
                .windows(2)
                .any(|pair| is_task(&pair[0]) != is_task(&pair[1]))
    }

    fn split(node: &mut mdast::Node) {
        let Some(children) = node.children_mut() else {
            return;
        };
        for child in children.iter_mut() {
            split(child);
        }
        if !children
            .iter()
            .any(|child| matches!(child, mdast::Node::List(list) if mixed(list)))
        {
            return;
        }
        for child in std::mem::take(children) {
            let list = match child {
                mdast::Node::List(list) if mixed(&list) => list,
                original => {
                    children.push(original);
                    continue;
                }
            };
            let mut items = list.children.into_iter().peekable();
            while let Some(first) = items.next() {
                let task = is_task(&first);
                let mut run = vec![first];
                while let Some(item) = items.next_if(|item| is_task(item) == task) {
                    run.push(item);
                }
                let mut position = run[0].position().unwrap().clone();
                position.end = run.last().unwrap().position().unwrap().end.clone();
                children.push(mdast::Node::List(mdast::List {
                    children: run,
                    position: Some(position),
                    ..list
                }));
            }
        }
    }

    recognize_empty_tasks(node, source);
    split(node);
}

pub(super) fn has_empty_tasks(node: &mdast::Node) -> bool {
    matches!(node, mdast::Node::ListItem(item) if item.checked.is_some()
        && matches!(item.children.as_slice(), [mdast::Node::Paragraph(p)] if p.children.is_empty()))
        || node
            .children()
            .is_some_and(|children| children.iter().any(has_empty_tasks))
}

// The placeholder exists only in a disposable importer input. Remove it only
// from the exact AST-empty paragraph at the same list-item path afterwards.
pub(super) fn import_empty_tasks(
    schema: &Schema,
    ast: &mdast::Node,
    source: &str,
    definitions: &super::references::Definitions<'_>,
) -> Option<Node> {
    const PLACEHOLDER: &str = "\u{e000}";
    fn positions(node: &mdast::Node, source: &str, out: &mut Vec<usize>) -> Option<()> {
        if let mdast::Node::ListItem(item) = node
            && item.checked.is_some()
            && matches!(item.children.as_slice(), [mdast::Node::Paragraph(p)] if p.children.is_empty())
        {
            let start = item.position.as_ref()?.start.offset;
            let tail = source.get(start..)?;
            out.push(start + tail.find(['\r', '\n']).unwrap_or(tail.len()));
        }
        if let Some(children) = node.children() {
            for child in children {
                positions(child, source, out)?;
            }
        }
        Some(())
    }
    fn restore(ast: &mdast::Node, node: &Node, removed: &mut usize) -> Option<Node> {
        match ast {
            mdast::Node::List(_) | mdast::Node::ListItem(_) => {
                let children = ast.children()?;
                if children.len() != node.child_count() {
                    return None;
                }
                let children = children
                    .iter()
                    .enumerate()
                    .map(|(i, ast)| restore(ast, node.child(i), removed))
                    .collect::<Option<Vec<_>>>()?;
                Some(node.copy(Fragment::from(children)))
            }
            mdast::Node::Paragraph(p) if p.children.is_empty() => {
                if node.ty().name() != "paragraph"
                    || node.child_count() != 1
                    || node.child(0).text() != Some(EMPTY_TASK_IMPORT)
                    || !node.child(0).marks().is_empty()
                {
                    return None;
                }
                *removed += 1;
                Some(node.copy(Fragment::empty()))
            }
            // An unhandled container may contain an injected item. Refuse
            // the whole shim instead of cloning a derived placeholder out.
            _ if has_empty_tasks(ast) => None,
            _ => Some(node.clone()),
        }
    }
    if !matches!(ast, mdast::Node::List(_)) {
        return None;
    }
    let mut empty = Vec::new();
    positions(ast, source, &mut empty)?;
    if empty.is_empty() {
        return None;
    }
    let span = ast.position()?;
    let mut input = source.get(span.start.offset..span.end.offset)?.to_owned();
    empty.sort_unstable();
    empty.dedup();
    let expected = empty.len();
    for at in empty.into_iter().rev() {
        let relative = at.checked_sub(span.start.offset)?;
        input.get(relative..relative)?;
        input.insert_str(relative, EMPTY_TASK_IMPORT);
    }
    let tree = super::import_format()
        .parse_mdast(&input, &super::parse_options())
        .ok()?;
    let [import_ast] = tree.children()?.as_slice() else {
        return None;
    };
    let input = super::references::import_source(import_ast, &input, definitions)?;
    let imported = super::import_format().parse(schema, &input).ok()?;
    if imported.child_count() != 1 {
        return None;
    }
    let mut removed = 0;
    let node = restore(ast, imported.child(0), &mut removed)?;
    if removed != expected {
        return None;
    }
    Some(imported.copy(Fragment::from(vec![node])))
}

struct ItemSource {
    prefix: Range<usize>,
    body: Range<usize>,
    paragraph_source_end: usize,
    first_code: Option<Range<usize>>,
    last_code: Option<Range<usize>>,
    span: Range<usize>,
    rich: Range<usize>,
    paragraph: Range<usize>,
    indent: usize,
    marker: Range<usize>,
    checked: Option<usize>,
    parent: Option<usize>,
    previous: Option<usize>,
    movable: bool,
}

fn inline_code_span(node: &mdast::Node) -> Option<Range<usize>> {
    let mdast::Node::InlineCode(code) = node else {
        return None;
    };
    let span = code.position.as_ref()?;
    Some(span.start.offset..span.end.offset)
}

fn list_name(node: &Node) -> bool {
    matches!(node.ty().name(), "bulletList" | "orderedList" | "taskList")
}

#[derive(Clone, Copy)]
enum LaterParagraphs {
    Reject,
    Allow,
    MapMovableItems,
}

fn collect(
    ast: &mdast::List,
    list: &Node,
    base: usize,
    parent: Option<usize>,
    source: &str,
    later_paragraphs: LaterParagraphs,
    out: &mut Vec<ItemSource>,
) -> Option<()> {
    if !list_name(list) || ast.children.len() != list.child_count() {
        return None;
    }
    let mut before = base + 1;
    let mut previous = None;
    for (i, child) in ast.children.iter().enumerate() {
        let mdast::Node::ListItem(item) = child else {
            return None;
        };
        let node = list.child(i);
        if !matches!(node.ty().name(), "listItem" | "taskItem") || node.child_count() == 0 {
            return None;
        }
        let p = node.child(0);
        if p.ty().name() != "paragraph"
            || (!item.children.is_empty()
                && (!matches!(item.children[0], mdast::Node::Paragraph(_))
                    || item.children.len() != node.child_count()))
        {
            return None;
        }
        let position = item.position.as_ref()?;
        let at = position.start.offset;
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
        if ast.ordered {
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
        let checked = if item.checked.is_some() {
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
        let index = out.len();
        let paragraph_source_end = item
            .children
            .first()
            .and_then(mdast::Node::position)
            .map_or(end, |position| end.max(position.end.offset));
        let (first_code, last_code) = match item.children.first() {
            Some(mdast::Node::Paragraph(paragraph)) => (
                paragraph.children.first().and_then(inline_code_span),
                paragraph.children.last().and_then(inline_code_span),
            ),
            _ => (None, None),
        };
        out.push(ItemSource {
            prefix: start..start + body,
            body: start + body..end,
            paragraph_source_end,
            first_code,
            last_code,
            span: start..position.end.offset,
            rich: before..before + node.node_size(),
            paragraph: before + 2..before + 2 + p.content().size(),
            indent,
            marker: start + indent..start + marker_end,
            checked,
            parent,
            previous,
            movable: true,
        });
        let mut child_base = before + 1 + p.node_size();
        for (j, child) in item.children.iter().enumerate().skip(1) {
            let rich_child = node.child(j);
            match child {
                mdast::Node::List(nested) => {
                    collect(
                        nested,
                        rich_child,
                        child_base,
                        Some(index),
                        source,
                        later_paragraphs,
                        out,
                    )?;
                }
                mdast::Node::Paragraph(_)
                    if !matches!(later_paragraphs, LaterParagraphs::Reject)
                        && rich_child.ty().name() == "paragraph" => {}
                _ if matches!(later_paragraphs, LaterParagraphs::MapMovableItems) => {
                    // Keep the rich child's width so later siblings stay addressable.
                    // Reindenting this subtree or any enclosing item is still protected.
                    let mut containing = Some(index);
                    while let Some(item) = containing {
                        out[item].movable = false;
                        containing = out[item].parent;
                    }
                }
                _ => return None,
            }
            child_base += rich_child.node_size();
        }
        previous = Some(index);
        before += node.node_size();
    }
    Some(())
}

#[cfg(test)]
thread_local! {
    pub(super) static ITEM_SOURCE_INPUT: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

fn source_lists(source: &str) -> Option<mdast::Node> {
    #[cfg(test)]
    ITEM_SOURCE_INPUT.set({
        let (calls, bytes) = ITEM_SOURCE_INPUT.get();
        (calls + 1, bytes + source.len())
    });
    let mut tree = super::parse_import_gfm(source).ok()?;
    align_list_families(&mut tree, source);
    Some(tree)
}

fn item_sources(
    block: &Block,
    source: &str,
    later_paragraphs: LaterParagraphs,
) -> Option<Vec<ItemSource>> {
    if block.opaque || !list_name(&block.node) {
        return None;
    }
    let tree = source_lists(source)?;
    let ast = tree.children()?.iter().find(|n| {
        n.position()
            .is_some_and(|p| p.start.offset == block.source.start)
    })?;
    let mdast::Node::List(list) = ast else {
        return None;
    };
    collect_item_sources(block, source, list, later_paragraphs)
}

fn collect_item_sources(
    block: &Block,
    source: &str,
    list: &mdast::List,
    later_paragraphs: LaterParagraphs,
) -> Option<Vec<ItemSource>> {
    let mut result = Vec::new();
    collect(
        list,
        &block.node,
        0,
        None,
        source,
        later_paragraphs,
        &mut result,
    )?;
    Some(result)
}

/// A source revision has a single GFM interpretation for list structure.
/// Retain just the exact empty-item boundaries, dropping the parser tree.
/// Strict edit planning still asks for the structural witnesses it needs.
pub(super) type EmptyItems = std::collections::BTreeMap<usize, Vec<(usize, usize)>>;

fn index_empty_items(projection: &Projection) -> Option<EmptyItems> {
    let tree = source_lists(&projection.source)?;
    let mut entries = EmptyItems::new();
    let mut blocks = projection.blocks.iter().peekable();
    for node in tree.children()? {
        let mdast::Node::List(list) = node else {
            continue;
        };
        let Some(position) = &list.position else {
            continue;
        };
        let start = position.start.offset;
        while blocks.peek().is_some_and(|b| b.source.start < start) {
            blocks.next();
        }
        let Some(block) = blocks
            .peek()
            .filter(|b| b.source.start == start && !b.opaque && list_name(&b.node))
        else {
            continue;
        };
        if let Some(items) =
            collect_item_sources(block, &projection.source, list, LaterParagraphs::Reject)
        {
            let empty: Vec<_> = items
                .into_iter()
                .filter(|item| item.paragraph.is_empty() && item.body.is_empty())
                .map(|item| (item.paragraph.start, item.body.start))
                .collect();
            if !empty.is_empty() {
                entries.insert(start, empty);
            }
        }
    }
    Some(entries)
}

pub(super) fn empty_positions<'p>(
    projection: &'p Projection,
    block: &Block,
) -> impl Iterator<Item = (usize, usize)> + 'p {
    let positions = (!block.opaque && list_name(&block.node))
        .then(|| {
            projection
                .empty_items
                .get_or_init(|| index_empty_items(projection).unwrap_or_default())
                .get(&block.source.start)
        })
        .flatten();
    positions.into_iter().flatten().copied()
}

fn verified(projection: &Projection, next: &Node, mut edits: Vec<Edit>) -> Option<Vec<Edit>> {
    edits.sort_by_key(|(range, _)| range.start);
    if edits.windows(2).any(|pair| pair[0].0.end > pair[1].0.start) {
        return None;
    }
    let mut raw = projection.source.clone();
    for (range, text) in edits.iter().rev() {
        raw.get(range.clone())?;
        raw.replace_range(range.clone(), text);
    }
    Projection::parse_live(next, raw)
        .ok()
        .filter(|p| &p.doc == next)
        .map(|_| edits)
}

fn continuation(item: &ItemSource, source: &str) -> Option<String> {
    let mut prefix = source.get(item.prefix.clone())?.to_owned();
    if let Some(at) = item.checked {
        prefix.replace_range(at - item.prefix.start..at - item.prefix.start + 1, " ");
    }
    let marker = source.get(item.marker.clone())?;
    if marker.as_bytes().first()?.is_ascii_digit() {
        let number: u64 = marker.get(..marker.len() - 1)?.parse().ok()?;
        let at = item.marker.start - item.prefix.start;
        prefix.replace_range(
            at..at + marker.len() - 1,
            &number.checked_add(1)?.to_string(),
        );
    }
    Some(prefix)
}

fn starts_atx_heading(text: &str) -> bool {
    let count = text.bytes().take(7).take_while(|&b| b == b'#').count();
    (1..=6).contains(&count)
        && matches!(
            text.as_bytes().get(count),
            None | Some(b' ' | b'\t' | b'\n' | b'\r')
        )
}

fn selected_break_source(
    projection: &Projection,
    block: &Block,
    from: &ResolvedPos,
    to: usize,
) -> Option<(Range<usize>, bool)> {
    let depth = from.depth;
    let end = projection.doc.resolve(to).ok()?;
    if from.parent().ty().name() != "paragraph"
        || end.depth != depth
        || end.start(depth) != from.start(depth)
    {
        return None;
    }
    let index = from.index(depth);
    let leaf = from.parent().maybe_child(index)?;
    if !leaf.is_text() || to > from.pos_at_index(index, depth) + leaf.node_size() {
        return None;
    }

    // Use the selected sides of both endpoints. An adjacent hard break or
    // other inline atom can share a rich position but own other source bytes.
    let base = from.before(1);
    let mut rich = from.pos - base;
    let end = to - base;
    let units = &block.text_map.units[..block.text_map.inline_start];
    let first = units.partition_point(|unit| unit.rich.end <= rich);
    let start = units.get(first)?.source.start;
    let mut byte = start;
    for unit in &units[first..] {
        if unit.rich.start != rich || unit.rich.end > end || unit.source.start != byte {
            return None;
        }
        rich = unit.rich.end;
        byte = unit.source.end;
        if rich == end {
            return (!projection.source.get(start..byte)?.contains('\n'))
                .then_some((start..byte, !leaf.marks().is_empty()));
        }
    }
    None
}

fn paragraph_break(
    projection: &Projection,
    next: &Node,
    positions: Range<usize>,
    split_item: bool,
) -> Option<Edit> {
    let caret = projection.doc.resolve(positions.start).ok()?;
    if caret.depth == 0 {
        return None;
    }
    let block = projection.blocks.get(caret.index(0))?;
    let base = caret.before(1);
    let position = positions.start - base;
    let end_position = positions.end - base;
    let item = item_sources(block, &projection.source, LaterParagraphs::Allow)?
        .into_iter()
        .find(|item| item.paragraph.start <= position && end_position <= item.paragraph.end)?;
    // A continued paragraph can span several source lines. Its end excludes
    // nested lists and other children of the same item.
    let (range, selected_marked) = if positions.is_empty() {
        let at = projection.source_position(positions.start)?;
        (at..at, false)
    } else {
        selected_break_source(projection, block, &caret, positions.end)?
    };
    if range.start < item.body.start || range.end > item.paragraph_source_end {
        return None;
    }
    let mut insertion = if !split_item {
        // A hard break stays in this item. Replace the ASCII list marker with
        // its width in spaces; preserve its padding and omit any task checkbox.
        let padding_end = item.checked.map_or(item.body.start, |at| at - 1);
        let padding = projection.source.get(item.marker.end..padding_end)?;
        let spaces = " ".repeat(item.marker.end - item.prefix.start);
        format!("\\\n{spaces}{padding}")
    } else {
        format!("\n{}", continuation(&item, &projection.source)?)
    };
    let verify = |text| verified(projection, next, vec![(range.clone(), text)])?.pop();
    let with_mark_edges = |insertion: &str| {
        // Both cuts must be inside one source text run and the same authored
        // emphasis or strong delimiters. Keep those delimiters on both sides.
        if item.body.end != item.paragraph_source_end
            || caret.text_offset() == 0
            || !caret
                .marks()
                .iter()
                .any(|mark| matches!(mark.ty.name(), "bold" | "italic"))
        {
            return None;
        }
        let raw = projection.source.get(item.body.clone())?;
        let local = range.start - item.body.start..range.end - item.body.start;
        let (close, open) = super::paragraph_mark_edges(raw, local)?;
        verify(format!("{close}{insertion}{open}"))
    };
    if split_item {
        if selected_marked {
            return with_mark_edges(&insertion);
        }
        return verify(insertion.clone()).or_else(|| with_mark_edges(&insertion));
    }
    let at = range.end;
    let suffix = projection.source.get(at..)?;
    if starts_atx_heading(suffix) || suffix.starts_with('>') {
        if selected_marked {
            return None;
        }
        if let Some(edit) = verify(insertion.clone()) {
            return Some(edit);
        }
        // Moving literal text to the next line can start a heading or quote.
        // Only escape a single unmarked source character at the caret.
        let unit = block.text_map.unit_at(end_position)?;
        let before_suffix = projection.doc.resolve(positions.end).ok()?;
        let right = before_suffix
            .parent()
            .maybe_child(before_suffix.index(before_suffix.depth))?;
        if unit.source != (at..at + 1) || !right.is_text() || !right.marks().is_empty() {
            return None;
        }
        insertion.push('\\');
    } else if let Some(edit) = with_mark_edges(&insertion) {
        return Some(edit);
    } else if selected_marked {
        return None;
    }
    verify(insertion)
}

fn split_candidate(projection: &Projection, next: &Node, step: &ReplaceStep) -> Option<Edit> {
    let split_item = step.structure && step.slice.open_start == 2 && step.slice.open_end == 2;
    let hard_break = !step.structure
        && step.slice.open_start == 0
        && step.slice.open_end == 0
        && step.slice.content.child_count() == 1
        && step.slice.content.child(0).ty().name() == "hardBreak";
    if !(hard_break || split_item && step.from == step.to) {
        return None;
    }
    paragraph_break(projection, next, step.from..step.to, split_item)
}

fn split_selected_item(projection: &Projection, next: &Node, tr: &Transaction) -> Option<Edit> {
    let [deletion, split] = tr.steps.as_slice() else {
        return None;
    };
    let deletion = deletion.as_any().downcast_ref::<ReplaceStep>()?;
    let split = split.as_any().downcast_ref::<ReplaceStep>()?;
    // Enter deletes the selected text, then splits its list item at the
    // same position in the intermediate document.
    if deletion.structure
        || deletion.from >= deletion.to
        || deletion.slice.open_start != 0
        || deletion.slice.open_end != 0
        || deletion.slice.content.size() != 0
        || !split.structure
        || split.from != deletion.from
        || split.to != deletion.from
        || split.slice.open_start != 2
        || split.slice.open_end != 2
    {
        return None;
    }
    let [left, right] = split.slice.content.children() else {
        return None;
    };
    let caret = projection.doc.resolve(deletion.from).ok()?;
    let item = caret.node(caret.depth.checked_sub(1)?);
    let empty_wrapper = |node: &Node| {
        node.ty() == item.ty()
            && node.child_count() == 1
            && node.child(0).ty().name() == "paragraph"
            && node.child(0).child_count() == 0
    };
    if !empty_wrapper(left) || !empty_wrapper(right) || left.attrs() != item.attrs() {
        return None;
    }
    match item.ty().name() {
        "listItem" => {}
        "taskItem" if right.attrs().get("checked") == Some(&serde_json::Value::Bool(false)) => {}
        _ => return None,
    }
    paragraph_break(projection, next, deletion.from..deletion.to, true)
}

// Compatibility with the older flat-list entry point; same full-tree check.
pub(super) fn split_edit(projection: &Projection, next: &Node, step: &ReplaceStep) -> Option<Edit> {
    split_candidate(projection, next, step)
}

fn indentation(
    span: Range<usize>,
    source: &str,
    amount: usize,
    add: bool,
    required_indent: &str,
    lazy_lines: Option<Range<usize>>,
) -> Option<Vec<Edit>> {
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

/// The continuation column includes the actual marker padding; the task
/// checkbox, when present, is inline content. Markdown tab stops are four.
fn content_column(source: &str, item: &ItemSource) -> usize {
    let padding_end = item.checked.map_or(item.body.start, |at| at - 1);
    let marker_column = item.marker.end - item.prefix.start;
    let column = source[item.marker.end..padding_end].bytes().fold(
        marker_column,
        |column, byte| match byte {
            b'\t' => column + (4 - column % 4),
            _ => column + 1,
        },
    );
    if column - marker_column > 4 {
        marker_column + 1
    } else {
        column
    }
}

/// Try preserving the original marker before changing it to join an existing
/// destination list, or to start a new nested ordered list at one.
fn indent_candidates(
    source: &str,
    item: &ItemSource,
    edits: Vec<Edit>,
    destination: Option<&ItemSource>,
    candidates: &mut Vec<Vec<Edit>>,
) {
    let original = &source[item.marker.clone()];
    let target = destination.map_or(original, |d| &source[d.marker.clone()]);
    let delimiter = &target[target.len() - 1..];
    let marker = if matches!(delimiter, "." | ")") {
        let number = if destination.is_some() {
            original.strip_suffix(['.', ')']).unwrap_or("1")
        } else {
            "1"
        };
        format!("{number}{delimiter}")
    } else {
        delimiter.to_owned()
    };
    if marker == original {
        candidates.push(edits);
        return;
    }
    let adapted = with_indented_marker(source, item, edits.clone(), &marker);
    candidates.extend([edits, adapted]);
}

fn with_indented_marker(
    source: &str,
    item: &ItemSource,
    mut edits: Vec<Edit>,
    marker: &str,
) -> Vec<Edit> {
    // Keep indentation and marker in one edit if they share an offset.
    let (prefix, replacement) = &mut edits[0];
    replacement.push_str(&source[prefix.end..item.marker.start]);
    replacement.push_str(marker);
    prefix.end = item.marker.end;
    edits
}

fn separate_empty_task_marker(
    source: &str,
    item: &ItemSource,
    last_child: &ItemSource,
) -> Option<&'static str> {
    let marker = source.get(item.marker.clone())?;
    if !item.paragraph.is_empty()
        || !item.body.is_empty()
        || item.paragraph.end + 2 != item.rich.end
        || source.as_bytes().get(item.checked?) != Some(&b' ')
        || last_child.checked.is_some()
        || source.get(last_child.marker.clone())? != marker
    {
        return None;
    }
    match marker {
        "-" => Some("*"),
        "+" | "*" => Some("-"),
        _ => None,
    }
}

fn hoist_branching_list(
    projection: &Projection,
    next: &Node,
    tr: &Transaction,
) -> Option<Vec<Edit>> {
    let [remove, insert] = tr.steps.as_slice() else {
        return None;
    };
    let remove = remove.as_any().downcast_ref::<ReplaceStep>()?;
    let insert = insert.as_any().downcast_ref::<ReplaceStep>()?;
    if remove.structure
        || insert.structure
        || remove.slice.content.size() != 0
        || remove.slice.open_start != 0
        || remove.slice.open_end != 0
        || insert.slice.open_start != 0
        || insert.slice.open_end != 0
        || insert.from != insert.to
        || !tr.selection_set()
        || tr.docs.first() != Some(&projection.doc)
    {
        return None;
    }
    // NSH explicitly keeps the caret before the moved wrapper. Resolve it
    // against the source tree to identify the exact top-level host item.
    let selection = tr.selection();
    let caret = projection.doc.resolve(selection.from()).ok()?;
    if !selection.empty()
        || caret.depth != 3
        || !list_name(caret.node(1))
        || caret.parent().ty().name() != "paragraph"
        || caret.pos != caret.end(3)
        || caret.index(2) != 0
    {
        return None;
    }
    let host = caret.node(2);
    if host.child_count() != 2 {
        // Following host content would require moving source across it.
        return None;
    }
    let nested = host.child(1);
    if nested.ty() != caret.node(1).ty()
        || !nested.content().iter().any(|item| item.child_count() > 1)
        || remove.from != caret.after(3)
        || remove.to != remove.from + nested.node_size()
        || insert.from != remove.get_map().map(caret.after(2), 1)
        || &insert.slice.content != nested.content()
    {
        return None;
    }

    // The AST bounds each item and preserves its authored marker and the
    // line endings of its descendant blocks. Change only the nesting indent.
    let block = projection.blocks.get(caret.index(0))?;
    let items = item_sources(block, &projection.source, LaterParagraphs::MapMovableItems)?;
    let host_start = caret.before(2) - caret.before(1);
    let index = items
        .iter()
        .position(|item| item.parent.is_none() && item.rich.start == host_start)?;
    let amount = content_column(&projection.source, &items[index]) - items[index].indent;
    let mut edits = Vec::new();
    for item in items.iter().filter(|item| item.parent == Some(index)) {
        if !item.movable {
            return None;
        }
        edits.extend(indentation(
            item.span.clone(),
            &projection.source,
            amount,
            false,
            "",
            None,
        )?);
    }
    verified(projection, next, edits)
}

fn join_adjacent_items(
    projection: &Projection,
    next: &Node,
    items: &[ItemSource],
    base: usize,
    step: &ReplaceStep,
) -> Option<Vec<Edit>> {
    if !step.structure
        || step.slice.content.size() != 0
        || step.slice.open_start != 0
        || step.slice.open_end != 0
    {
        return None;
    }
    let right = items.iter().find(|item| {
        item.parent.is_none()
            && item.movable
            && !item.paragraph.is_empty()
            && base + item.paragraph.start == step.to
    })?;
    let left = items.get(right.previous?)?;
    if left.paragraph.is_empty()
        || left.rich.end != right.rich.start
        || left.paragraph.end + 2 != left.rich.end
        || base + left.paragraph.end != step.from
    {
        return None;
    }
    // The empty structural step joins the two paragraphs and their items.
    // Keep the right text and descendants verbatim; only consume the gap and
    // now-redundant right list prefix, after the left author's closing marks.
    let gap = projection
        .source
        .get(left.paragraph_source_end..right.prefix.start)?;
    if !gap.contains('\n') || !gap.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n')) {
        return None;
    }
    let mut edits = vec![(left.paragraph_source_end..right.body.start, String::new())];
    if let Some(edits) = verified(projection, next, edits.clone()) {
        return Some(edits);
    }
    if let Some(seam) = code_join_seam(projection, left, right, step)
        && let Some(edits) = verified(projection, next, vec![(seam, String::new())])
    {
        return Some(edits);
    }

    // Reparenting the remainder of the right item can change the Markdown
    // column its explicitly indented lines are relative to. Leave lazy
    // continuations and empty lines at their original source indentation.
    let source = &projection.source;
    let left_column = content_column(source, left);
    let right_column = content_column(source, right);
    let remainder = right.body.end + 1..right.span.end;
    if left_column == right_column || remainder.is_empty() {
        return None;
    }
    edits.extend(indentation(
        remainder,
        source,
        left_column.abs_diff(right_column),
        left_column > right_column,
        &" ".repeat(right_column),
        None,
    )?);
    verified(projection, next, edits)
}

/// Two adjacent code runs coalesce after a structural join. For exact
/// same-width source fences, use the two interior boundaries and keep both
/// outer fences and both payloads as the author wrote them.
fn code_join_seam(
    projection: &Projection,
    left: &ItemSource,
    right: &ItemSource,
    step: &ReplaceStep,
) -> Option<Range<usize>> {
    let left_span = left.last_code.as_ref()?;
    let right_span = right.first_code.as_ref()?;
    if left_span.end != left.paragraph_source_end
        || left_span.start < left.body.start
        || left_span.end != left.body.end
        || right_span.start != right.body.start
        || right_span.end > right.body.end
    {
        return None;
    }
    let before = projection.doc.resolve(step.from).ok()?;
    let after = projection.doc.resolve(step.to).ok()?;
    let left_text = before.parent().last_child()?;
    let right_text = after.parent().first_child()?;
    if !matches!(left_text.marks(), [mark] if mark.ty.name() == "code")
        || !left_text.same_markup(right_text)
    {
        return None;
    }

    let exact_fence_len = |span: &Range<usize>, text: &str| {
        let raw = projection.source.get(span.clone())?;
        let open = raw.bytes().take_while(|&byte| byte == b'`').count();
        let close = raw.len().checked_sub(open)?;
        (open != 0
            && raw.get(open..close)? == text
            && raw.get(close..)?.bytes().all(|byte| byte == b'`'))
        .then_some(open)
    };
    let width = exact_fence_len(left_span, left_text.text()?)?;
    (width == exact_fence_len(right_span, right_text.text()?)?)
        .then_some(left_span.end - width..right_span.start + width)
}

pub(super) fn transaction_edits(
    projection: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<Vec<Edit>>, String> {
    if &projection.doc == next {
        return Ok(None);
    }
    let steps: Vec<_> = applied.iter().flat_map(|tr| tr.steps.iter()).collect();
    let [step] = steps.as_slice() else {
        if let [tr] = applied {
            if let Some(edit) = split_selected_item(projection, next, tr) {
                return Ok(Some(vec![edit]));
            }
            if let Some(edits) = hoist_branching_list(projection, next, tr) {
                return Ok(Some(edits));
            }
        }
        let structural = steps.iter().any(|step| {
            step.as_any().is::<ReplaceAroundStep>()
                || step
                    .as_any()
                    .downcast_ref::<ReplaceStep>()
                    .is_some_and(|s| {
                        s.structure
                            || s.slice.open_start > 0
                            || s.slice.open_end > 0
                            || (0..s.slice.content.child_count())
                                .any(|i| !s.slice.content.child(i).is_text())
                    })
        });
        let from = steps.first().and_then(|step| {
            step.as_any()
                .downcast_ref::<ReplaceStep>()
                .map(|s| s.from)
                .or_else(|| {
                    step.as_any()
                        .downcast_ref::<ReplaceAroundStep>()
                        .map(|s| s.from)
                })
        });
        if structural && let Some(from) = from {
            let mut base = 0;
            for block in &projection.blocks {
                let end = base + block.node.node_size();
                if list_name(&block.node) && from > base && from < end {
                    return Err("该多步列表结构操作暂不能保真映射，原文未变".into());
                }
                base = end;
            }
        }
        return Ok(None);
    };
    let replace = step.as_any().downcast_ref::<ReplaceStep>();
    let around = step.as_any().downcast_ref::<ReplaceAroundStep>();
    let structural = around.is_some()
        || replace.is_some_and(|s| {
            s.structure
                || s.slice.open_start > 0
                || s.slice.open_end > 0
                || (0..s.slice.content.child_count()).any(|i| !s.slice.content.child(i).is_text())
        });
    if !structural {
        return Ok(None);
    }
    if let Some(step) = replace {
        if let Some(edit) = split_candidate(projection, next, step) {
            return Ok(Some(vec![edit]));
        }
    }
    let (from, to) = around
        .map(|s| (s.from, s.to))
        .or_else(|| replace.map(|s| (s.from, s.to)))
        .unwrap();
    let mut base = 0;
    let mut in_list = false;
    for block in &projection.blocks {
        let end = base + block.node.node_size();
        if list_name(&block.node) && from < end && to > base {
            in_list = true;
        }
        let Some(items) = item_sources(block, &projection.source, LaterParagraphs::MapMovableItems)
        else {
            base = end;
            continue;
        };
        if let Some(step) = replace
            && let Some(edits) = join_adjacent_items(projection, next, &items, base, step)
        {
            return Ok(Some(edits));
        }
        for item in &items {
            // A structural step, not a text search, identifies the source item.
            let moves_this_item = around.is_some_and(|s| {
                (s.gap_from == base + item.rich.start && s.gap_to == base + item.rich.end)
                    || (s.gap_from == base + item.rich.start + 1
                        && s.gap_to == base + item.rich.end - 1)
            });
            let matches = moves_this_item
                || (item.paragraph.is_empty()
                    && from <= base + item.paragraph.start
                    && to >= base + item.paragraph.start);
            if !matches || !item.movable {
                continue;
            }
            let mut candidates = Vec::new();
            if let Some(previous) = item.previous {
                let parent = &items[previous];
                // Only the last nested list can be joined by sink_list_item.
                // Its last item's end precedes the list and parent closers.
                let last_child = items.iter().rev().find(|child| {
                    child.parent == Some(previous) && child.rich.end + 2 == parent.rich.end
                });
                let existing = last_child.filter(|child| {
                    child.checked.is_some() == item.checked.is_some()
                        && projection.source.as_bytes()[child.marker.start].is_ascii_digit()
                            == projection.source.as_bytes()[item.marker.start].is_ascii_digit()
                });
                let column = existing.map_or_else(
                    || content_column(&projection.source, parent),
                    |child| child.indent,
                );
                if let Some(amount) = column.checked_sub(item.indent).filter(|n| *n > 0) {
                    if let Some(edits) = indentation(
                        item.span.clone(),
                        &projection.source,
                        amount,
                        true,
                        "",
                        None,
                    ) {
                        let first = candidates.len();
                        indent_candidates(
                            &projection.source,
                            item,
                            edits,
                            existing,
                            &mut candidates,
                        );
                        // A different bullet keeps the empty task out of the ordinary
                        // list. Try it after preserving the original spelling.
                        if moves_this_item
                            && existing.is_none()
                            && parent.checked.is_some()
                            && let Some(marker) = last_child.and_then(|child| {
                                separate_empty_task_marker(&projection.source, item, child)
                            })
                        {
                            candidates.push(with_indented_marker(
                                &projection.source,
                                item,
                                candidates[first].clone(),
                                marker,
                            ));
                        }
                        // An empty list item cannot interrupt its parent's paragraph.
                        // Try a blank separator only when creating the first child
                        // list of a plain item directly above the empty item.
                        if moves_this_item
                            && existing.is_none()
                            && item.checked.is_none()
                            && parent.checked.is_none()
                            && item.paragraph.is_empty()
                            && item.body.is_empty()
                            && !parent.paragraph.is_empty()
                            && parent.paragraph_source_end == parent.span.end
                            && let Some(separator @ ("\n" | "\r\n")) =
                                projection.source.get(parent.span.end..item.span.start)
                        {
                            let separated: Vec<_> = candidates[first..]
                                .iter()
                                .cloned()
                                .filter_map(|mut candidate| {
                                    let (range, replacement) = candidate.first_mut()?;
                                    if range.start != item.span.start {
                                        return None;
                                    }
                                    replacement.insert_str(0, separator);
                                    Some(candidate)
                                })
                                .collect();
                            candidates.extend(separated);
                        }
                    }
                }
            }
            if let Some(parent) = item.parent {
                let parent = &items[parent];
                if let Some(amount) = item.indent.checked_sub(parent.indent).filter(|n| *n > 0) {
                    if let Some(edits) = indentation(
                        item.span.clone(),
                        &projection.source,
                        amount,
                        false,
                        "",
                        Some(item.body.end + 1..item.paragraph_source_end),
                    ) {
                        indent_candidates(
                            &projection.source,
                            item,
                            edits,
                            Some(parent),
                            &mut candidates,
                        );
                    }
                }
                if item.paragraph.is_empty() && item.body.is_empty() {
                    candidates.push(vec![(
                        item.prefix.clone(),
                        continuation(parent, &projection.source).ok_or("列表前缀无效")?,
                    )]);
                }
            } else {
                // Lift strips only this item's prefix. Separator variants
                // account for the parser's projected empty paragraphs.
                for before in 0..=2 {
                    for after in 0..=2 {
                        let mut edits = vec![(item.prefix.clone(), "\n".repeat(before))];
                        if after > 0 {
                            edits.push((item.span.end..item.span.end, "\n".repeat(after)));
                        }
                        candidates.push(edits);
                    }
                }
            }
            for edits in candidates {
                if let Some(edits) = verified(projection, next, edits) {
                    return Ok(Some(edits));
                }
            }
        }
        base = end;
    }
    if in_list {
        Err("该列表结构操作暂不能保真映射，原文未变".into())
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Projection, ReplaceStep};
    use crate::rich_projection::manager;
    use nsh_base::rich_editor::{
        extensions::list_keymap::{ListKeymapOptions, list_keymap},
        state::{EditorState, EditorStateConfig, TextSelection},
    };

    #[test]
    fn mixed_list_families_keep_opening_indent_and_literal_checkboxes() {
        let manager = manager();
        let source = concat!(
            "- [x] first\n- plain\n - [ ] task\n\n      child prose\n",
            "- \\[ ] literal\n- [x] last\n- [ ] \n"
        );
        let projection = Projection::parse(manager.schema(), source.into()).unwrap();
        let names = projection
            .blocks
            .iter()
            .map(|block| block.node.ty().name())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "taskList",
                "bulletList",
                "taskList",
                "bulletList",
                "taskList"
            ]
        );
        assert!(projection.blocks.iter().all(|block| !block.opaque));
        let loose = &projection.blocks[2];
        assert_eq!(
            &source[loose.source.clone()],
            " - [ ] task\n\n      child prose"
        );
        let item = loose.node.child(0);
        assert_eq!(item.child_count(), 2);
        assert_eq!(item.child(1).ty().name(), "paragraph");
        assert_eq!(item.child(1).text_content(), "child prose");
        assert_eq!(projection.blocks[3].node.text_content(), "[ ] literal");
        let last = &projection.blocks[4].node;
        assert_eq!(last.child_count(), 2);
        assert_eq!(last.child(1).attrs()["checked"], false);
        assert_eq!(last.child(1).child(0).child_count(), 0);
        for probe in ["plain", "child prose", "literal", "last"] {
            let byte = source.find(probe).unwrap() + 1;
            let rich = projection.rich_position(byte).expect(probe);
            assert_eq!(projection.source_position(rich), Some(byte), "{probe}");
        }
    }

    fn break_then_outdent(continuation: &str) {
        let tail = format!("{continuation}\n\nTail __Keep__\n");
        let original = format!("- first\n  - beta{tail}");
        let broken = format!("- first\n  - be\\\n    ta{tail}");
        let lifted = format!("- first\n- be\\\n  ta{tail}");
        let case = serde_json::json!({
            "id":"P85-break-then-outdent", "source":original, "caretByte":14,
            "exactKeySequence":true, "requiresEdit":true,
            "steps":[
                {"key":"shift+enter","ownUndo":true,"raw":broken,
                 "path":"doc/bulletList/listItem/bulletList/listItem/paragraph"},
                {"key":"shift+tab","ownUndo":true,"raw":lifted,
                 "path":"doc/bulletList/listItem/paragraph"}
            ],
            "untouchedSuffix":tail, "final":lifted,
        });
        crate::quiet_input_tests::run_case(&case, "\n");
    }

    #[test]
    fn outdent_after_hard_break_keeps_lazy_continuation() {
        break_then_outdent("\nlazy text");
    }

    #[test]
    fn outdent_after_hard_break_keeps_one_space_lazy_continuation() {
        break_then_outdent("\n lazy text");
    }

    #[test]
    fn outdent_after_hard_break_without_lazy_continuation() {
        break_then_outdent("");
    }

    #[test]
    fn mounted_list_hard_break_preserves_source_and_reopens_with_one_undo() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/hard_break_cases.json")).unwrap();
        for case in &cases {
            if case["originalDisk"].is_string() {
                crate::quiet_input_tests::run_case(case, "mixed");
                continue;
            }
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(case, eol);
            }
        }
    }

    #[test]
    fn mounted_second_item_indent_and_outdent_preserve_author_source() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/indent_cases.json")).unwrap();
        for case in &cases {
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(case, eol);
            }
        }
    }

    #[test]
    fn empty_item_index_agrees_with_structural_mapping_after_source_shifts() {
        let inputs = [
            "- a\n- \n\n1. b\n2. \n\nend",
            "- [X] a\n- [ ] \n  - b\n  - \n\ntail",
            "---\ntitle: value\n---\n\n1) a\n2) \n\n> - held\n\n[ref]: ./guard",
            "- item\n  ~~~\n  keep\n  ~~~\n- \n",
        ];
        let manager = manager();
        for source in inputs {
            for prefix in ["", "前😀文\n\n"] {
                let source = format!("{prefix}{source}");
                let projection = Projection::parse(manager.schema(), source.clone()).unwrap();
                for block in &projection.blocks {
                    let old: Vec<_> =
                        super::item_sources(block, &source, super::LaterParagraphs::Reject)
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|item| item.body.is_empty() && item.paragraph.is_empty())
                            .map(|item| (item.paragraph.start, item.body.start))
                            .collect();
                    assert_eq!(
                        super::empty_positions(&projection, block).collect::<Vec<_>>(),
                        old,
                        "{source:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn empty_nested_list_item_needs_a_separator_after_the_parent_paragraph() {
        let manager = manager();
        for (source, old, expected) in [
            (
                "- 甲  \n- \n\n尾",
                "- 甲  \n  - \n\n尾",
                "- 甲  \n\n  - \n\n尾",
            ),
            (
                "1. 甲\n2. \n\n尾",
                "1. 甲\n   1. \n\n尾",
                "1. 甲\n\n   1. \n\n尾",
            ),
        ] {
            let input = Projection::parse(manager.schema(), source.into()).unwrap();
            let empty_byte = source.find("\n\n尾").unwrap();
            let (caret, _) = super::empty_positions(&input, &input.blocks[0])
                .into_iter()
                .find(|&(_, byte)| byte == empty_byte)
                .expect("empty list item maps to its original marker line");
            let state = EditorState::create(
                EditorStateConfig::new(manager.schema().clone())
                    .doc(input.doc.clone())
                    .selection(TextSelection::create(&input.doc, caret, None)),
            )
            .unwrap();
            let mut captured = None;
            // The adjacent-paragraph Tab command does not operate inside a list.
            // The application's list-indentation command uses the same step as
            // the rich editor's Tab binding at this caret.
            crate::rich_owner::list_indentation(&state, false, Some(&mut |tr| captured = Some(tr)))
                .unwrap();
            let transaction = captured.unwrap();
            let legacy = Projection::parse(manager.schema(), old.into()).unwrap();
            assert_ne!(transaction.doc(), &legacy.doc);
            let edits = super::transaction_edits(
                &input,
                transaction.doc(),
                std::slice::from_ref(&transaction),
            )
            .unwrap()
            .unwrap();
            let mut actual = source.to_owned();
            for (range, replacement) in edits.into_iter().rev() {
                actual.replace_range(range, &replacement);
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn mounted_list_hard_break_respects_selection_and_source_boundaries() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/selected_break_cases.json")).unwrap();
        for case in &cases {
            if case["originalDisk"].is_string() {
                crate::quiet_input_tests::run_case(case, "mixed");
            } else {
                for eol in ["\n", "\r\n"] {
                    crate::quiet_input_tests::run_case(case, eol);
                }
            }
        }
    }

    fn run_selected_list_keys(key: &str) {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/selected_key_cases.json")).unwrap();
        for case in cases.iter().filter(|case| case["steps"][0]["key"] == key) {
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(case, eol);
            }
        }
    }

    #[test]
    fn mounted_list_enter_splits_a_selection_without_rewriting_neighbors() {
        run_selected_list_keys("enter");
    }

    #[test]
    fn mounted_list_hard_break_keeps_authored_marks_across_the_break() {
        run_selected_list_keys("shift+enter");
    }

    #[test]
    fn mounted_delete_hoists_then_joins_without_rewriting_list_source() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/hoist_delete_cases.json")).unwrap();
        for case in &cases {
            if case["originalDisk"].is_string() {
                crate::quiet_input_tests::run_case(case, "mixed");
            } else {
                for eol in ["\n", "\r\n"] {
                    crate::quiet_input_tests::run_case(case, eol);
                }
            }
        }
    }

    #[test]
    fn list_delete_keeps_soft_breaks_as_text_in_the_key_transaction() {
        let manager = manager();
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/primary_lazy_delete_cases.json"))
                .unwrap();
        let (_, delete) = list_keymap(&ListKeymapOptions::default())
            .into_iter()
            .find(|(key, _)| key == "Delete")
            .unwrap();
        for case in cases.iter().filter(|case| case["requiresEdit"] == true) {
            let (left, right) = case["source"].as_str().unwrap().split_once('|').unwrap();
            let input = Projection::parse(manager.schema(), format!("{left}{right}")).unwrap();
            let final_source = case["final"]
                .as_str()
                .or_else(|| case["finalDisk"].as_str())
                .unwrap()
                .trim_start_matches('\u{feff}')
                .replace("\r\n", "\n");
            let expected = Projection::parse(manager.schema(), final_source).unwrap();
            let from = input.rich_position(left.len()).unwrap();
            let selection = TextSelection::create(&input.doc, from, None);
            let state = EditorState::create(
                EditorStateConfig::new(manager.schema().clone())
                    .doc(input.doc)
                    .selection(selection),
            )
            .unwrap();
            let mut captured = None;
            assert!(delete(&state, Some(&mut |tr| captured = Some(tr))));
            let joined = captured.unwrap();
            let [step] = joined.steps.as_slice() else {
                panic!(
                    "list Delete must only emit a structural join: {}",
                    case["id"]
                );
            };
            let join = step.as_any().downcast_ref::<ReplaceStep>().unwrap();
            assert!(join.structure && join.slice.content.size() == 0);
            assert_eq!((join.from, join.to), (from, from + 4));
            assert_eq!(joined.selection().from(), from);
            assert_eq!(joined.doc(), &expected.doc, "{}", case["id"]);

            if case["id"] == "V060-list-join-lazy-line" {
                let mut legacy = state.tr();
                legacy.join(from + 2, 2).unwrap();
                let [_, step] = legacy.steps.as_slice() else {
                    panic!("generic join must still convert the inline LF");
                };
                let conversion = step.as_any().downcast_ref::<ReplaceStep>().unwrap();
                assert_eq!((conversion.from, conversion.to), (17, 18));
                assert_eq!(conversion.slice.content.child(0).ty().name(), "hardBreak");
                assert_ne!(legacy.doc(), joined.doc());
            }
        }
    }

    #[test]
    fn mounted_list_delete_preserves_the_right_paragraph_soft_breaks() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("list_items/primary_lazy_delete_cases.json"))
                .unwrap();
        for case in &cases {
            if case["originalDisk"].is_string() {
                crate::quiet_input_tests::run_case(case, "mixed");
            } else {
                for eol in ["\n", "\r\n"] {
                    crate::quiet_input_tests::run_case(case, eol);
                }
            }
        }
    }
}
