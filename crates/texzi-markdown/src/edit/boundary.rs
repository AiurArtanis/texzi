//! Backspace at the start and Delete at the end of a block.
use super::{
    Caret, Decline, Draft, Outcome, Place, Reply, item, rows,
    rows::{Row, StepKind},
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
    if !doc.blocks[next].kind.is_container() {
        // Text beside this one has nothing to leave.
        return Err(Decline::NotMine);
    }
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

/// Backspace at the start of a quote opens it, like Delete does from above.
pub(super) fn open_quote(doc: &Document, leaf: usize, at: usize) -> Reply {
    let quote = doc.blocks[leaf]
        .parent
        .filter(|&i| doc.blocks[i].kind == Kind::Quote && doc.children(i).next() == Some(leaf))
        .ok_or(Decline::NotMine)?;
    let start = doc.region(leaf).first().ok_or(Decline::NotMine)?.start;
    if at > start {
        return Err(Decline::NotMine);
    }
    leave_quote(doc, leaf, quote, start)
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

/// Where a block's own spelling begins, behind its containers.
fn opening(doc: &Document, block: usize) -> usize {
    match doc.blocks[block].kind {
        Kind::List { .. } => doc
            .children(block)
            .next()
            .map_or(doc.blocks[block].span.start, |item| opening(doc, item)),
        Kind::Item => doc
            .head(block)
            .map_or(doc.blocks[block].span.start, |head| head.marker.start),
        _ => doc.blocks[block].span.start,
    }
}

/// The list that exactly fills a range, from its first marker on. Text and
/// single objects such as a rule are selected by their own rules.
pub(super) fn covered(doc: &Document, range: &std::ops::Range<usize>) -> Option<usize> {
    (1..doc.blocks.len()).find(|&i| {
        matches!(doc.blocks[i].kind, Kind::List { .. })
            && opening(doc, i) == range.start
            && doc.last_line_end(i) == range.end
    })
}

pub(super) fn replace_blocks(
    doc: &Document,
    range: std::ops::Range<usize>,
    text: Option<&str>,
) -> Reply {
    let list = covered(doc, &range).ok_or(Decline::NotMine)?;
    if text.is_some_and(|text| text.contains('\n') || is_blank(text)) {
        return Err(Decline::NotMine);
    }
    let parent = doc.blocks[list].parent.ok_or(Decline::NotMine)?;
    let mut expected = rows::of(doc);
    let inside = |row: &Row| doc.within(row.block, list);
    let at = expected.iter().position(inside).ok_or(Decline::NotMine)?;
    let count = expected.iter().filter(|row| inside(row)).count();
    let replacement = text.map(|text| Row {
        kind: Kind::Paragraph,
        lines: vec![text.to_owned()],
        path: rows::path(doc, parent),
        absorbed: false,
        block: list,
    });
    expected.splice(at..at + count, replacement);
    let line = line_start(doc.source, range.start);
    let end = doc.last_line_end(list);
    let above = doc.source[..line]
        .trim_end_matches(['\n', ' ', '\t', '>'])
        .len();
    let below = end + doc.source[end..].len()
        - doc.source[end..]
            .trim_start_matches(['\n', ' ', '\t', '>'])
            .len();
    let mut drafts = Vec::new();
    if let Some(text) = text {
        let prefix = &doc.source[line..range.start];
        let empty = prefix.trim_end_matches([' ', '\t']);
        for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut draft = Draft::new(Place::Kept {
                at: range.start,
                after: false,
            });
            if before {
                draft.replace(line..line, format!("{empty}\n"));
            }
            let caret = Place::Written {
                edit: draft.edits.len(),
                offset: text.len(),
            };
            let tail = if after {
                format!("\n{empty}")
            } else {
                String::new()
            };
            draft.replace(range.start..end, format!("{text}{tail}"));
            (draft.anchor, draft.head) = (caret, caret);
            drafts.push(draft);
        }
    } else {
        let next = line_start(doc.source, below);
        let caret = Place::Kept {
            at: if above > 0 {
                line_end(doc.source, above)
            } else {
                below
            },
            after: false,
        };
        let removed = [
            // Nothing follows: the previous text becomes the last again.
            (below == doc.source.len()).then(|| line_end(doc.source, above)..end),
            // Keep an authored gap above, else the one below.
            (below < doc.source.len()
                && (line == 0 || doc.source[above..line].matches('\n').count() > 1))
                .then_some(line..next),
            (below < doc.source.len()).then_some(line..(end + 1).min(next)),
            (below < doc.source.len()).then_some(line..next),
        ];
        for range in removed.into_iter().flatten() {
            let mut draft = Draft::new(caret);
            draft.replace(range, "");
            drafts.push(draft);
        }
    }
    settle(doc, &expected, drafts, None)
}
