//! Quiet's uniform mark toggle for non-empty text selections.
use crate::rich_projection::Projection;
use markdown::mdast;
use nsh_base::rich_editor::{
    formats::MarkdownFormat,
    model::{MarkType, Node},
    state::{EditorState, KeyEvent, Transaction, TransactionOrigin},
};
use quiet_core::{
    editor::core::{Core, Pos, Selection},
    model::{Block, BlockKind, Document, Marks, RichText},
};
use std::ops::Range;

const META: &str = "texziQuietSelectionMark";
const PROTECTED: &str = "该格式不能保留当前 Markdown 拼写与相邻内容，原文未变";
type Edits = Vec<(Range<usize>, String)>;
type Getter = fn(&Marks) -> bool;
type Setter = fn(&mut Marks, bool);

fn accessors(name: &str) -> Option<(Getter, Setter)> {
    match name {
        "bold" => Some((|m| m.bold, |m, v| m.bold = v)),
        "italic" => Some((|m| m.italic, |m, v| m.italic = v)),
        "strike" => Some((|m| m.strike, |m, v| m.strike = v)),
        "code" => Some((|m| m.code, |m, v| m.code = v)),
        _ => None,
    }
}

fn eligible(node: &Node, parent: Option<&Node>, ty: &MarkType) -> bool {
    node.is_text()
        && parent.is_some_and(|p| p.ty().name() != "codeBlock" && p.ty().allows_mark_type(ty))
}

pub(super) fn available(state: &EditorState, ty: &MarkType) -> bool {
    let sel = state.selection();
    if sel.as_text().is_none() {
        return false;
    }
    if sel.empty() {
        return sel.resolved_head().parent().ty().allows_mark_type(ty);
    }
    let mut found = false;
    state
        .doc()
        .nodes_between(sel.from(), sel.to(), &mut |node, _, parent, _| {
            found |= eligible(node, parent, ty);
            !found
        });
    found
}

pub(crate) fn transaction(state: &EditorState, name: &str) -> Result<Transaction, String> {
    let ty = state.schema().mark_type(name).ok_or("此格式尚未安装")?;
    let mark = state.schema().mark(name, None).map_err(|e| e.to_string())?;
    let (get, set) = accessors(name).ok_or("此选区格式尚未接入")?;
    let sel = state.selection();
    let mut text = RichText::default();
    let mut ranges = Vec::new();
    state
        .doc()
        .nodes_between(sel.from(), sel.to(), &mut |node, at, parent, _| {
            if eligible(node, parent, &ty) {
                let from = at.max(sel.from());
                let to = (at + node.node_size()).min(sel.to());
                if from < to {
                    let active = ty.is_in_set(node.marks()).is_some();
                    let mut on = Marks::default();
                    set(&mut on, active);
                    let slice = node.cut(from - at, to - at);
                    text.push(slice.text().unwrap(), on);
                    ranges.push((from..to, active, node.marks().to_vec()));
                }
            }
            true
        });
    if ranges.is_empty() {
        return Err("选区内没有可设置此格式的正文文字".into());
    }
    // The host supplies the selected UTF-16 ranges. Quiet decides one add/remove
    // polarity over their actual text, including mixed styles and reversed ranges.
    let end = text.len();
    let block = Block::new(BlockKind::Text, text);
    let id = block.id;
    let mut core = Core::new(Document {
        blocks: vec![block],
        ..Default::default()
    });
    core.sel = Selection {
        anchor: Pos::new(id, 0),
        head: Pos::new(id, end),
    };
    core.toggle_mark(get, set);
    let add = core.doc.blocks[0].text.all_marks(0..end, get);
    let mut tr = state.tr();
    for (r, active, previous) in ranges {
        if active == add {
            continue;
        }
        if add {
            let after = mark.add_to_set(&previous);
            if !after.contains(&mark) || previous.iter().any(|m| !after.contains(m)) {
                return Err(PROTECTED.into());
            }
            tr.add_mark(r.start, r.end, mark.clone())
                .map_err(|e| e.to_string())?;
        } else {
            tr.remove_mark(r.start, r.end, ty.clone().into())
                .map_err(|e| e.to_string())?;
        }
    }
    tr.set_origin(TransactionOrigin::User);
    tr.set_meta(META, serde_json::json!(name));
    Ok(tr)
}

pub(crate) fn key_name(event: &KeyEvent) -> Option<&'static str> {
    if event.alt || event.meta || !(event.ctrl || event.mod_key) {
        return None;
    }
    match (event.key.to_ascii_lowercase().as_str(), event.shift) {
        ("b", false) => Some("bold"),
        ("i", false) => Some("italic"),
        ("s", true) => Some("strike"),
        ("e", false) | ("c", true) => Some("code"),
        _ => None,
    }
}

#[derive(Default)]
struct References<'a> {
    definitions: std::collections::BTreeMap<&'a str, &'a str>,
    uses: Vec<(usize, &'a str)>,
}
impl<'a> References<'a> {
    fn visit(&mut self, node: &'a mdast::Node, source: &'a str) {
        if let Some(p) = node.position() {
            match node {
                mdast::Node::Definition(d) => {
                    self.definitions
                        .entry(&d.identifier)
                        .or_insert(&source[p.start.offset..p.end.offset]);
                }
                mdast::Node::LinkReference(r) => self.uses.push((p.start.offset, &r.identifier)),
                mdast::Node::ImageReference(r) => self.uses.push((p.start.offset, &r.identifier)),
                _ => (),
            }
        }
        if let Some(children) = node.children() {
            for child in children {
                self.visit(child, source);
            }
        }
    }
    fn append_for(&self, block: &Range<usize>, scoped: &mut String) {
        let start = self.uses.partition_point(|(at, _)| *at < block.start);
        let mut seen = std::collections::BTreeSet::new();
        for (_, label) in self.uses[start..]
            .iter()
            .take_while(|(at, _)| *at < block.end)
        {
            if seen.insert(label)
                && let Some(raw) = self.definitions.get(label)
            {
                scoped.push_str("\n\n");
                scoped.push_str(raw);
            }
        }
    }
}

fn tokens<'a>(
    ast: &'a mdast::Node,
    kind: &str,
    selected: &Range<usize>,
    raw: &str,
    out: &mut Vec<Range<usize>>,
) {
    let width = match (ast, kind) {
        (mdast::Node::Strong(_), "bold") => 2,
        (mdast::Node::Emphasis(_), "italic") => 1,
        (mdast::Node::Delete(_), "strike") | (mdast::Node::InlineCode(_), "code") => {
            let Some(pos) = ast.position() else { return };
            let bytes = &raw.as_bytes()[pos.start.offset..pos.end.offset];
            bytes.iter().take_while(|b| **b == bytes[0]).count()
        }
        _ => 0,
    };
    if width > 0
        && let Some(p) = ast.position()
        && p.start.offset < selected.end
        && p.end.offset > selected.start
    {
        out.push(p.start.offset..p.start.offset + width);
        out.push(p.end.offset - width..p.end.offset);
    }
    if let Some(children) = ast.children() {
        for child in children {
            tokens(child, kind, selected, raw, out);
        }
    }
}

// This GFM tree is used only for reference definitions/uses and removable
// delimiters. References require a literal '[' and each matching mark needs
// its own raw marker. An entity decoded into either is text, not syntax.
fn mark_source_ast(source: &str, delimiters: &[u8]) -> Result<Option<mdast::Node>, String> {
    let bytes = source.as_bytes();
    if !bytes.contains(&b'[') && !delimiters.iter().any(|marker| bytes.contains(marker)) {
        return Ok(None);
    }
    MarkdownFormat::default()
        .keep_bare_web_urls_as_text()
        .parse_mdast(source, &markdown::ParseOptions::gfm())
        .map(Some)
        .map_err(|e| e.to_string())
}

pub(crate) fn verified_edits(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(Edits, Projection)>, String> {
    let Some((tr, kind)) = applied
        .iter()
        .find_map(|tr| Some((tr, tr.get_meta(META)?.as_str()?)))
    else {
        return Ok(None);
    };
    let delimiters = match kind {
        "bold" | "italic" => b"*_".as_slice(),
        "strike" => b"~",
        "code" => b"`",
        _ => return Err(PROTECTED.into()),
    };
    let from = p.source_position(tr.selection().from()).ok_or(PROTECTED)?;
    let to = p.source_position(tr.selection().to()).ok_or(PROTECTED)?;
    let selected = from..to;
    let ast = mark_source_ast(&p.source, delimiters)?;
    let mut refs = References::default();
    let mut removable = Vec::new();
    if let Some(ast) = &ast {
        refs.visit(ast, &p.source);
        tokens(ast, kind, &selected, &p.source, &mut removable);
        removable.sort_by_key(|t| t.start);
    }
    let mut result = Vec::new();
    let mut raw = String::new();
    let mut last = 0;
    if p.blocks.len() != next.child_count() {
        return Err(PROTECTED.into());
    }
    for (i, b) in p.blocks.iter().enumerate() {
        let target = next.child(i);
        if b.node == *target {
            continue;
        }
        if b.opaque || b.frontmatter.is_some() {
            return Err(PROTECTED.into());
        }
        let source = &p.source[b.source.clone()];
        // Reuse the existing verified formatter on one top-level block, with
        // the original reference definitions in scope. It may propose broader
        // Markdown changes; publish solely the target mark's delimiter edits.
        let mut scoped = source.to_owned();
        refs.append_for(&b.source, &mut scoped);
        let local = Projection::parse(next.ty().schema(), scoped)?;
        if local.doc.maybe_child(0) != Some(&b.node) {
            return Err(PROTECTED.into());
        }
        let expected = local
            .doc
            .copy(local.doc.content().replace_child(0, target.clone()));
        for (r, add) in local.source_edits(&expected)? {
            if r.end > source.len() || !add.bytes().all(|v| delimiters.contains(&v)) {
                return Err(PROTECTED.into());
            }
            let r = (r.start + b.source.start)..(r.end + b.source.start);
            if r.clone().any(|pos| {
                let i = removable.partition_point(|t| t.end <= pos);
                removable.get(i).is_none_or(|t| !t.contains(&pos))
            }) {
                return Err(PROTECTED.into());
            }
            raw.push_str(p.source.get(last..r.start).ok_or(PROTECTED)?);
            raw.push_str(&add);
            last = r.end;
            result.push((r, add));
        }
    }
    raw.push_str(&p.source[last..]);
    // Recompute every source edit, including references and removals. Only
    // the final parse of the exact same complete candidate can be shared.
    let verified = match crate::rich_owner::mark_preview::take(p, next, applied, &raw) {
        Some(preview) => preview,
        None => Projection::parse(next.ty().schema(), raw)?,
    };
    if &verified.doc != next {
        return Err(PROTECTED.into());
    }
    Ok(Some((result, verified)))
}

#[cfg(test)]
#[path = "marks_tests.rs"]
mod tests;
