//! Import unsupported table-cell phrases as source-owned inline nodes.
use super::{Projection, SourceEdit, local_patch, references};
use markdown::mdast;
use nsh_base::rich_editor::{
    extensions::Extension,
    formats::{DocFormat, MarkdownFormat},
    model::{
        AttrParse, AttrSpec, Attrs, DomOutputSpec, Fragment, Node, NodeSpec, ParseRule, Schema,
        TextRender,
    },
    transform::ReplaceStep,
};
use serde_json::Value;
use std::ops::Range;

pub(super) const NODE: &str = "tableInlineSource";
// The disposable token is parsed as inline HTML by the Markdown reader,
// which keeps it as literal text. Its opening and closing punctuation keep
// CommonMark's delimiter flanking identical to the original table phrase.
const PREFIX: &str = "<texzi-inline-source-";
const SUFFIX: &str = "/>";
const DOM_SOURCE: &str = "data-texzi-table-source";

pub(super) fn raw_phrase(node: &mdast::Node) -> bool {
    matches!(
        node,
        mdast::Node::Html(_) | mdast::Node::InlineMath(_) | mdast::Node::FootnoteReference(_)
    )
}

pub(super) fn extension() -> Extension {
    Extension::node(NODE, |_| {
        let mut spec = NodeSpec::default();
        spec.group = Some("inline".into());
        spec.inline = true;
        spec.atom = true;
        let mut source_attr = AttrSpec::default();
        source_attr.parse_html = Some(AttrParse::Attribute(DOM_SOURCE.into()));
        source_attr.rendered = false;
        spec.attrs.push(("source".into(), source_attr));
        spec.parse_dom
            .push(ParseRule::tag(format!("span[{DOM_SOURCE}]")));
        spec.to_dom = Some(
            DomOutputSpec::tag("span")
                .attr_of(DOM_SOURCE, "source")
                .child(DomOutputSpec::AttrText("source".into())),
        );
        spec.render_text = Some(TextRender::new(|node| {
            let source = node
                .attrs()
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("");
            if html_break(source) {
                "\n".to_owned()
            } else {
                source.to_owned()
            }
        }));
        spec
    })
}

/// Clipboard spans carry their source token as inert data. A closed inline
/// paste within an existing cell can write that token only if replay yields
/// exactly the requested rich document.
pub(super) fn paste_edit(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    if !step
        .slice
        .content
        .iter()
        .any(|node| node.ty().name() == NODE)
    {
        return Ok(None);
    }
    let candidate = |spelling: usize| {
        if step.structure || step.slice.open_start != 0 || step.slice.open_end != 0 {
            return None;
        }
        let start = projection.doc.resolve(step.from).ok()?;
        let end = projection.doc.resolve(step.to).ok()?;
        if !start.same_parent(&end)
            || !(0..start.depth)
                .any(|depth| matches!(start.node(depth).ty().name(), "tableCell" | "tableHeader"))
        {
            return None;
        }
        let from = projection.source_position(step.from)?;
        let to = projection.source_position(step.to)?;
        let mut inserted = String::new();
        for node in step.slice.content.iter() {
            if node.ty().name() == NODE {
                inserted.push_str(node.attrs().get("source")?.as_str()?);
            } else {
                inserted.push_str(&local_patch::inline_spellings(node.text()?)[spelling]);
            }
        }
        if from > to || inserted.contains(['\r', '\n']) {
            return None;
        }
        let mut raw = projection.source.clone();
        raw.replace_range(from..to, &inserted);
        let verified = Projection::parse(next.ty().schema(), raw).ok()?;
        (&verified.doc == next).then_some(((from..to, inserted), verified))
    };
    (0..3)
        .find_map(candidate)
        .map(Some)
        .ok_or_else(|| "表格内联原文无法在该位置保真粘贴，原文未变".into())
}

fn html_break(source: &str) -> bool {
    let Some(tag) = source
        .strip_prefix('<')
        .and_then(|tag| tag.strip_suffix('>'))
    else {
        return false;
    };
    let tag = tag.trim_end();
    tag.strip_suffix('/')
        .unwrap_or(tag)
        .trim_end()
        .eq_ignore_ascii_case("br")
}

pub(super) fn import(
    schema: &Schema,
    ast: &mdast::Node,
    source: &str,
    definitions: &[&mdast::Definition],
    spans: &[Range<usize>],
) -> Option<Node> {
    let span = ast.position()?;
    if source
        .get(span.start.offset..span.end.offset)?
        .contains(PREFIX)
    {
        return None;
    }
    let edits = spans
        .iter()
        .enumerate()
        .map(|(i, range)| (range.clone(), format!("{PREFIX}{i}{SUFFIX}")))
        .collect();
    let input = references::import_with_source_edits(ast, source, definitions, edits)?;
    let imported = MarkdownFormat::default().parse(schema, &input).ok()?;
    let mut seen = vec![false; spans.len()];
    let root = restore(schema, &imported, source, spans, &mut seen)?;
    if !seen.into_iter().all(|found| found) || root.len() != 1 {
        return None;
    }
    root.into_iter().next()
}

fn restore(
    schema: &Schema,
    node: &Node,
    source: &str,
    spans: &[Range<usize>],
    seen: &mut [bool],
) -> Option<Vec<Node>> {
    if let Some(mut text) = node.text() {
        let mut children = Vec::new();
        while let Some((before, after)) = text.split_once(PREFIX) {
            if !before.is_empty() {
                children.push(node.with_text(before));
            }
            let (index, remaining) = after.split_once(SUFFIX)?;
            let index = index.parse::<usize>().ok()?;
            let found = seen.get_mut(index)?;
            if std::mem::replace(found, true) {
                return None;
            }
            let raw = source.get(spans.get(index)?.clone())?;
            let attrs = Attrs::from([("source".into(), Value::String(raw.to_owned()))]);
            children.push(
                schema
                    .node(NODE, Some(attrs), Fragment::empty(), node.marks().to_vec())
                    .ok()?,
            );
            text = remaining;
        }
        if !text.is_empty() {
            children.push(node.with_text(text));
        }
        Some(children)
    } else if node.is_leaf() {
        Some(vec![node.clone()])
    } else {
        let mut children = Vec::new();
        for child in node.content().iter() {
            children.extend(restore(schema, child, source, spans, seen)?);
        }
        Some(vec![node.copy(Fragment::from(children))])
    }
}
