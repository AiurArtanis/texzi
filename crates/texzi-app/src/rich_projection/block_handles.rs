use super::Projection;
use markdown::mdast;
use std::{cell::RefCell, ops::Range, sync::Arc};

/// Only the last nested parent is retained. Hundreds of menu capability checks
/// on an unchanged projection share its parsed source spans.
#[derive(Default)]
pub(super) struct HandleSiblings(RefCell<Option<Entry>>);
struct Entry {
    path: Vec<usize>,
    spans: Option<Arc<[Range<usize>]>>,
}
impl Projection {
    // mdast starts at the first syntactic character. An author's indentation
    // and trailing horizontal whitespace on that line travel with the block.
    pub(crate) fn handle_root_span(&self, i: usize) -> Option<Range<usize>> {
        let raw = self.blocks.get(i)?.source.clone();
        if raw.is_empty() {
            return None;
        }
        let line = self
            .source
            .get(..raw.start)?
            .rfind('\n')
            .map_or(0, |n| n + 1);
        let start = if self
            .source
            .get(line..raw.start)?
            .bytes()
            .all(|ch| matches!(ch, b' ' | b'\t'))
        {
            line
        } else {
            raw.start
        };
        Some(start..trailing_end(&self.source, raw.end)?)
    }
    pub(crate) fn handle_sibling_spans(&self, path: &[usize]) -> Option<Arc<[Range<usize>]>> {
        let mut cached = self.handle_siblings.0.borrow_mut();
        if let Some(entry) = cached.as_ref()
            && entry.path == path
        {
            return entry.spans.clone();
        }
        let spans = spans(self, path).map(Arc::<[Range<usize>]>::from);
        *cached = Some(Entry {
            path: path.to_vec(),
            spans: spans.clone(),
        });
        spans
    }
}
/// Source extent of each direct sibling. Nested Markdown moves carry their
/// physical line prefixes, including list indentation or quote markers.
fn spans(p: &Projection, path: &[usize]) -> Option<Vec<Range<usize>>> {
    let root = p.blocks.get(*path.first()?)?;
    if root.opaque || root.frontmatter.is_some() {
        return None;
    }
    let text = p.source.get(root.source.clone())?;
    let tree = markdown::to_mdast(text, &markdown::ParseOptions::gfm()).ok()?;
    if tree.children()?.len() != 1 {
        return None;
    }
    let mut ast = tree.children()?.first()?;
    let mut rich = &root.node;
    for &i in &path[1..] {
        if ast.children()?.len() != rich.child_count() {
            return None;
        }
        ast = ast.children()?.get(i)?;
        rich = rich.maybe_child(i)?;
    }
    if !matches!(
        (ast, rich.ty().name()),
        (
            mdast::Node::List(_),
            "bulletList" | "orderedList" | "taskList"
        ) | (mdast::Node::Blockquote(_), "blockquote")
    ) {
        return None;
    }
    let children = ast.children()?;
    if children.len() != rich.child_count() {
        return None;
    }
    children
        .iter()
        .map(|n| {
            let pos = n.position()?;
            let at = root.source.start.checked_add(pos.start.offset)?;
            let start = p.source.get(..at)?.rfind('\n').map_or(0, |n| n + 1);
            let end = root.source.start.checked_add(pos.end.offset)?;
            if !p
                .source
                .get(start..at)?
                .bytes()
                .all(|ch| matches!(ch, b' ' | b'\t' | b'>'))
                || !(root.source.start..=root.source.end).contains(&end)
            {
                return None;
            }
            Some(start..trailing_end(&p.source, end)?)
        })
        .collect()
}

fn trailing_end(source: &str, end: usize) -> Option<usize> {
    let tail = source.get(end..)?.split('\n').next()?;
    Some(if tail.bytes().all(|ch| matches!(ch, b' ' | b'\t')) {
        end + tail.len()
    } else {
        end
    })
}
