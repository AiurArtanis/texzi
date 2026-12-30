//! Backspace at the start and Delete at the end of a block.
use super::{
    Caret, Decline, Draft, Outcome, Place, Reply, item, rows,
    rows::StepKind,
    settle,
    tree::{Document, Kind, is_blank, line_end, line_start},
};

pub(super) fn backspace(doc: &Document, leaf: usize, at: usize) -> Reply {
    let Some(item) = doc.blocks[leaf]
        .parent
        .filter(|&i| doc.blocks[i].kind == Kind::Item)
    else {
        return Err(Decline::NotMine);
    };
    let head = doc.head(item).ok_or(Decline::NotMine)?;
    if doc.first_paragraph(item) != Some(leaf) || at < head.marker.start || at > head.body {
        return Err(Decline::NotMine);
    }
    let list = doc.blocks[item].parent.ok_or(Decline::NotMine)?;
    let nested = doc.blocks[list]
        .parent
        .is_some_and(|i| doc.blocks[i].kind == Kind::Item);
    if !nested {
        return item::lift(doc, item, Caret::at(head.body));
    }
    let mut siblings = doc.children(list);
    let middle = siblings.next() != Some(item) && doc.children(list).last() != Some(item);
    if middle
        && doc.blocks[list].kind == (Kind::List { ordered: false })
        && item::is_simple(doc, item)
    {
        // The bullet goes, the level stays.
        return item::lift(doc, item, Caret::at(head.body));
    }
    item::outdent(doc, Caret::at(head.body))
}

pub(super) fn delete(doc: &Document, leaf: usize, at: usize) -> Reply {
    let region = doc.region(leaf);
    let last = region.last().ok_or(Decline::NotMine)?;
    if doc.blocks[leaf].kind != Kind::Paragraph
        || at < last.start
        || !is_blank(&doc.source[at.min(last.end)..last.end])
    {
        return Err(Decline::NotMine);
    }
    let parent = doc.blocks[leaf].parent.ok_or(Decline::NotMine)?;
    if !matches!(doc.blocks[parent].kind, Kind::Root | Kind::Quote) {
        return Err(Decline::NotMine);
    }
    let next = doc
        .children(parent)
        .find(|&i| i > leaf)
        .ok_or(Decline::NotMine)?;
    // The first text below, and what directly holds it.
    let mut first = next;
    while doc.blocks[first].kind.is_container() {
        if doc.blocks[first].kind == Kind::Item && doc.is_empty_item(first) {
            return Err(Decline::NotMine);
        }
        first = doc.children(first).next().ok_or(Decline::NotMine)?;
    }
    let holder = doc.blocks[first].parent.ok_or(Decline::NotMine)?;
    match doc.blocks[holder].kind {
        Kind::Quote
            if matches!(
                doc.blocks[first].kind,
                Kind::Paragraph | Kind::Heading { .. }
            ) =>
        {
            leave_quote(doc, first, holder, at)
        }
        Kind::Item if item::is_simple(doc, holder) => item::lift(doc, holder, Caret::at(at)),
        // A branching list cannot lose only its first marker. Select it all,
        // so that the next key acts on something visible.
        Kind::Item => {
            let list = doc.blocks[holder].parent.ok_or(Decline::NotMine)?;
            let start = doc.head(holder).ok_or(Decline::NotMine)?.marker.start;
            Ok(Outcome::Select(Caret {
                anchor: start,
                head: doc.last_line_end(list),
            }))
        }
        _ => Err(Decline::NotMine),
    }
}

/// Takes the first block of a quote out of it.
fn leave_quote(doc: &Document, leaf: usize, quote: usize, at: usize) -> Reply {
    let mut expected = rows::of(doc);
    let depth = rows::path(doc, quote).len() - 1;
    let row = expected
        .iter_mut()
        .find(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    debug_assert!(row.path[depth].kind == StepKind::Quote);
    row.path.remove(depth);
    let mut lines = Vec::new();
    let mut line = line_start(doc.source, doc.blocks[leaf].span.start);
    let first = line;
    let last = doc.last_line_end(leaf);
    while line <= last {
        let from = doc.prefix_end(quote, line);
        let to = doc.prefix_end(leaf, line);
        if from < to {
            lines.push(from..to);
        }
        line = line_end(doc.source, line) + 1;
    }
    let prefix = doc.source[first..doc.prefix_end(quote, first)].trim_end_matches([' ', '\t']);
    let mut drafts = Vec::new();
    for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut draft = Draft::new(Place::Kept { at, after: false });
        if before {
            draft.replace(first..first, format!("{prefix}\n"));
        }
        for range in &lines {
            draft.replace(range.clone(), "");
        }
        if after {
            draft.replace(last..last, format!("\n{prefix}"));
        }
        drafts.push(draft);
    }
    settle(doc, &expected, drafts, None)
}
