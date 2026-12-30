//! The structure an edit must produce, one row per leaf in source order.
//!
//! A row names the leaf's kind, its text without container prefixes, and its
//! containers from the outside in. Container identities are only compared as
//! "starts here" or "continues", which together with the order fixes the tree.
use super::tree::{Dialect, Document, Kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepKind {
    Quote,
    Footnote,
    Item { ordered: bool, task: Option<bool> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub kind: StepKind,
    pub id: usize,
}

#[derive(Clone, Debug)]
pub(super) struct Row {
    /// `Kind::Item` stands for an item whose marker line has no text.
    pub kind: Kind,
    pub lines: Vec<String>,
    pub path: Vec<Step>,
    /// CommonMark reads a list that starts at another number than one, right
    /// below a paragraph, as more text of that paragraph.
    pub absorbed: bool,
    /// The block of the document this row came from.
    pub block: usize,
}

/// An identity for a container that an edit creates.
pub(super) const NEW: usize = usize::MAX;

pub(super) fn of(doc: &Document) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut leaves = doc.leaves().peekable();
    for (i, block) in doc.blocks.iter().enumerate() {
        let leaf = leaves.next_if_eq(&i).is_some();
        if !leaf && !(block.kind == Kind::Item && doc.is_empty_item(i)) {
            continue;
        }
        rows.push(Row {
            kind: block.kind,
            lines: if leaf {
                doc.region(i)
                    .into_iter()
                    .map(|r| doc.source[r].to_owned())
                    .collect()
            } else {
                Vec::new()
            },
            path: path(doc, i),
            absorbed: absorbed(doc, i),
            block: i,
        });
    }
    rows
}

pub(super) fn path(doc: &Document, block: usize) -> Vec<Step> {
    let mut path: Vec<_> = doc
        .ancestors(block)
        .filter_map(|id| {
            let kind = match doc.blocks[id].kind {
                Kind::Quote => StepKind::Quote,
                Kind::Footnote => StepKind::Footnote,
                Kind::Item => StepKind::Item {
                    ordered: doc.blocks[id]
                        .parent
                        .is_some_and(|list| doc.blocks[list].kind == Kind::List { ordered: true }),
                    task: doc.head(id).and_then(|head| {
                        head.checkbox
                            .map(|at| matches!(doc.source.as_bytes()[at], b'x' | b'X'))
                    }),
                },
                _ => return None,
            };
            Some(Step { kind, id })
        })
        .collect();
    path.reverse();
    path
}

fn absorbed(doc: &Document, block: usize) -> bool {
    let Some(item) = doc.item_of(block) else {
        return false;
    };
    let Some(list) = doc.blocks[item].parent else {
        return false;
    };
    let first = doc.children(list).next() == Some(item)
        && (block == item || doc.children(item).next() == Some(block));
    if !first
        || doc
            .head(item)
            .is_none_or(|head| head.number.is_none_or(|n| n == 1))
    {
        return false;
    }
    let Some(parent) = doc.blocks[list].parent else {
        return false;
    };
    doc.children(parent)
        .take_while(|&i| i < list)
        .last()
        .is_some_and(|above| {
            doc.blocks[above].kind == Kind::Paragraph
                && doc.source[doc.last_line_end(above)..doc.blocks[item].span.start]
                    .bytes()
                    .filter(|&b| b == b'\n')
                    .count()
                    < 2
        })
}

fn starts(rows: &[Row], i: usize, depth: usize) -> bool {
    i == 0
        || rows[i - 1].path.len() <= depth
        || (0..=depth).any(|d| rows[i - 1].path[d].id != rows[i].path[d].id)
}

fn same(actual: &[Row], expected: &[Row]) -> bool {
    actual.len() == expected.len()
        && actual.iter().zip(expected).enumerate().all(|(i, (a, e))| {
            a.kind == e.kind
                && a.lines == e.lines
                && a.path.len() == e.path.len()
                && (!a.absorbed || e.absorbed)
                && (0..a.path.len()).all(|d| {
                    a.path[d].kind == e.path[d].kind
                        && starts(actual, i, d) == starts(expected, i, d)
                })
        })
}

/// Whether other GFM readers agree once every empty item has some text. An
/// author's own exotic list elsewhere must not block an unrelated edit.
pub(super) fn readers_agree(doc: &Document) -> bool {
    filled(doc).is_none_or(|(source, rows)| {
        Document::parse(&source, Dialect::Standard).is_ok_and(|doc| same(&of(&doc), &rows))
    })
}

/// This source with one letter in each empty item, if there are any.
fn filled(doc: &Document) -> Option<(String, Vec<Row>)> {
    let mut source = String::with_capacity(doc.source.len() + 8);
    let mut at = 0;
    for i in 0..doc.blocks.len() {
        if !doc.is_empty_item(i) {
            continue;
        }
        let head = doc.head(i)?;
        source.push_str(&doc.source[at..head.body]);
        if !doc.source[..head.body].ends_with([' ', '\t']) {
            source.push(' ');
        }
        source.push('x');
        at = head.body;
    }
    if source.is_empty() {
        return None;
    }
    source.push_str(&doc.source[at..]);
    let mut rows = of(doc);
    fill(&mut rows);
    Some((source, rows))
}

fn fill(rows: &mut [Row]) {
    for row in rows.iter_mut().filter(|row| row.kind == Kind::Item) {
        row.kind = Kind::Paragraph;
        row.lines = vec!["x".into()];
    }
}

pub(super) fn holds(source: &str, expected: &[Row], strict: bool) -> bool {
    let Ok(doc) = Document::parse(source, Dialect::Editor) else {
        return false;
    };
    same(&of(&doc), expected) && (!strict || readers_agree(&doc))
}
