//! Spaces between Chinese and Latin text for the whole document. The Store
//! receives only ASCII-space insertions at parser-owned original byte
//! boundaries.
use crate::rich_projection::Projection;
use markdown::{ParseOptions, mdast};
use nsh_base::rich_editor::{
    formats::MarkdownFormat,
    model::{Fragment, Mark, Node},
    state::{EditorState, TextSelection, Transaction},
    transform::StepMap,
};
use std::{collections::BTreeMap, ops::Range};

const META: &str = "texziQuietSpacing";
const UNMAPPED: &str = "整理空格不能保真映射到 Markdown，原文未变";

struct Replacement {
    start: usize,
    end: usize,
    content: Fragment,
}

fn mark<'a>(node: &'a Node, name: &str) -> Option<&'a Mark> {
    node.marks().iter().find(|m| m.ty.name() == name)
}

fn textblock(node: &Node, start: usize, positions: &mut Vec<usize>) -> Option<Replacement> {
    let mut visible = String::new();
    let mut ends = Vec::with_capacity(node.child_count());
    for i in 0..node.child_count() {
        visible.push_str(node.child(i).text().unwrap_or("\u{fffc}"));
        ends.push(visible.len());
    }
    let gaps = texzi_markdown::spacing::gaps(&visible, |a, b| {
        let left = node.child(ends.partition_point(|&end| end <= a));
        let right = node.child(ends.partition_point(|&end| end <= b));
        left.text().is_none()
            || right.text().is_none()
            || (mark(left, "code").is_some() && mark(right, "code").is_some())
            || mark(left, "link").is_some_and(|m| {
                mark(right, "link").is_some_and(|n| m.attrs.get("href") == n.attrs.get("href"))
            })
    });
    if gaps.is_empty() {
        return None;
    }
    let mut gaps = gaps.into_iter().peekable();
    let mut nodes = Vec::with_capacity(node.child_count());
    let mut units = start;
    let mut begin = 0;
    for (i, end) in ends.into_iter().enumerate() {
        let child = node.child(i);
        let Some(text) = child.text() else {
            nodes.push(child.clone());
            units += child.node_size();
            begin = end;
            continue;
        };
        if gaps.peek() == Some(&begin) {
            // Place a space between adjacent Markdown wrappers, outside a
            // closing/opening delimiter and inside their shared formatting.
            let left = node.child(i - 1);
            let shared = child
                .marks()
                .iter()
                .filter(|m| !matches!(m.ty.name(), "code" | "link") && left.marks().contains(m))
                .cloned()
                .collect();
            nodes.push(node.ty().schema().text(" ", shared));
            positions.push(units);
            gaps.next();
        }
        let mut after = String::new();
        let mut offset = 0;
        while let Some(&gap) = gaps.peek().filter(|&&g| g < end) {
            let local = gap - begin;
            let chunk = &text[offset..local];
            units += chunk.encode_utf16().count();
            positions.push(units);
            after.push_str(chunk);
            after.push(' ');
            offset = local;
            gaps.next();
        }
        units += text[offset..].encode_utf16().count();
        if offset == 0 {
            nodes.push(child.clone());
        } else {
            after.push_str(&text[offset..]);
            nodes.push(child.with_text(after));
        }
        begin = end;
    }
    Some(Replacement {
        start,
        end: start + node.content().size(),
        content: Fragment::from(nodes),
    })
}

fn collect(node: &Node, before: usize, blocks: &mut Vec<Replacement>, positions: &mut Vec<usize>) {
    if node.ty().name() == "codeBlock" {
        return;
    }
    if node.is_textblock() {
        if let Some(change) = textblock(node, before + 1, positions) {
            blocks.push(change);
        }
    } else {
        let mut child_at = before + 1;
        for i in 0..node.child_count() {
            let child = node.child(i);
            collect(child, child_at, blocks, positions);
            child_at += child.node_size();
        }
    }
}

// At the first visible byte in a link, code span or emphasis, SourceMap
// names its text. Insert before the opening delimiters that start here.
// Interior entity bytes and source hidden inside link destinations stay put.
fn opening_boundaries(
    node: &mdast::Node,
    raw: &str,
    out: &mut BTreeMap<usize, usize>,
) -> Option<usize> {
    let pos = node.position()?;
    let first = if let Some(children) = node.children() {
        let mut first = None;
        for (i, child) in children.iter().enumerate() {
            let at = opening_boundaries(child, raw, out);
            if i == 0 {
                first = at;
            }
        }
        first
    } else if let mdast::Node::InlineCode(_) = node {
        let token = raw.get(pos.start.offset..pos.end.offset)?;
        let n = token.bytes().take_while(|&b| b == 96).count();
        let body = token.get(n..token.len().checked_sub(n)?)?;
        let pad = |b: u8| matches!(b, b' ' | b'\n' | b'\r');
        let trim = body.bytes().next().is_some_and(pad)
            && body.bytes().last().is_some_and(pad)
            && body.bytes().any(|b| !pad(b));
        Some(pos.start.offset + n + usize::from(trim))
    } else {
        Some(pos.start.offset)
    };
    if matches!(
        node,
        mdast::Node::InlineCode(_)
            | mdast::Node::Strong(_)
            | mdast::Node::Emphasis(_)
            | mdast::Node::Delete(_)
            | mdast::Node::Link(_)
            | mdast::Node::LinkReference(_)
    ) && let Some(at) = first
    {
        out.insert(at, pos.start.offset);
    }
    first
}

pub(super) fn transaction(state: &EditorState, p: &Projection) -> Result<Transaction, String> {
    let mut positions = Vec::new();
    let mut blocks = Vec::new();
    let mut before = 0;
    for block in &p.blocks {
        if !block.opaque && block.frontmatter.is_none() {
            collect(&block.node, before, &mut blocks, &mut positions);
        }
        before += block.node.node_size();
    }
    let mut tr = state.tr();
    if positions.is_empty() {
        return Ok(tr);
    }
    let format = MarkdownFormat::default().keep_bare_web_urls_as_text();
    let ast = format
        .parse_mdast(&p.source, &ParseOptions::gfm())
        .map_err(|e| e.to_string())?;
    let mut openings = BTreeMap::new();
    opening_boundaries(&ast, &p.source, &mut openings);
    let offsets = p
        .sidebar_source_positions(&positions)
        .into_iter()
        .map(|at| {
            let at = at.ok_or(UNMAPPED)?;
            Ok(openings.get(&at).copied().unwrap_or(at))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if !offsets.windows(2).all(|pair| pair[0] < pair[1]) {
        return Err(UNMAPPED.into());
    }
    for block in blocks.into_iter().rev() {
        tr.replace_with(block.start, block.end, block.content)
            .map_err(|e| e.to_string())?;
    }
    // An endpoint exactly on a gap stays before the inserted space.
    let selection = if state.selection().as_text().is_some() {
        let map = |pos| pos + positions.partition_point(|&at| at < pos);
        TextSelection::create(
            tr.doc(),
            map(state.selection().anchor()),
            Some(map(state.selection().head())),
        )
    } else {
        let ranges = positions.iter().flat_map(|&pos| [pos, 0, 1]).collect();
        state
            .selection()
            .map(tr.doc(), &StepMap::new(ranges, false))
    };
    tr.set_selection(selection);
    tr.set_meta(META, serde_json::json!(offsets));
    Ok(tr)
}

type Edits = Vec<(Range<usize>, String)>;
pub(crate) fn verified_edits(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(Edits, Projection)>, String> {
    let Some(offsets) = applied.iter().find_map(|tr| tr.get_meta(META)) else {
        return Ok(None);
    };
    let offsets = offsets.as_array().ok_or(UNMAPPED)?;
    let mut edits = Vec::with_capacity(offsets.len());
    let mut raw = String::with_capacity(p.source.len() + offsets.len());
    let mut previous = 0;
    for value in offsets {
        let at = value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(UNMAPPED)?;
        if at <= previous {
            return Err(UNMAPPED.into());
        }
        raw.push_str(p.source.get(previous..at).ok_or(UNMAPPED)?);
        raw.push(' ');
        edits.push((at..at, " ".into()));
        previous = at;
    }
    raw.push_str(&p.source[previous..]);
    let verified = Projection::parse(next.ty().schema(), raw)?;
    if &verified.doc != next {
        return Err(UNMAPPED.into());
    }
    Ok(Some((edits, verified)))
}

#[cfg(test)]
#[path = "spacing_tests.rs"]
mod tests;
