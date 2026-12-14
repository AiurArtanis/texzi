//! Quiet Markdown writes its underline mark as a balanced, attribute-free
//! `<u>` pair. Decode only those parser-owned tokens. All other raw HTML keeps
//! the existing source-only path.
use super::table_inline;
use markdown::mdast;
use nsh_base::rich_editor::model::{Fragment, Mark, Node, Schema};
fn tags<'a>(ast: &'a mdast::Node, spans: &mut Vec<&'a mdast::Node>) -> Option<()> {
    match ast {
        mdast::Node::Html(html) if matches!(html.value.as_str(), "<u>" | "</u>") => {
            spans.push(ast);
        }
        mdast::Node::Html(_)
        | mdast::Node::Math(_)
        | mdast::Node::InlineMath(_)
        | mdast::Node::Definition(_)
        | mdast::Node::FootnoteDefinition(_)
        | mdast::Node::FootnoteReference(_) => return None,
        _ => {
            for child in ast.children().into_iter().flatten() {
                tags(child, spans)?;
            }
        }
    }
    Some(())
}

fn restore(node: &Node, underline: &Mark) -> Option<Node> {
    if node.is_leaf() {
        return Some(node.clone());
    }
    let mut openings = Vec::new();
    let mut children = Vec::with_capacity(node.child_count());
    for child in node.content().iter() {
        if child.ty().name() == table_inline::NODE {
            match child.attrs().get("source")?.as_str()? {
                "<u>" => openings.push(children.len()),
                "</u>" if openings.pop()? < children.len() => (),
                _ => return None,
            }
        } else if !openings.is_empty() {
            if !child.is_inline() {
                return None;
            }
            let marks = underline.add_to_set(child.marks());
            // Code and other excluding marks keep their ordinary semantics.
            children.push(child.mark(marks));
        } else {
            children.push(restore(child, underline)?);
        }
    }
    openings
        .is_empty()
        .then(|| node.copy(Fragment::from(children)))
}

pub(super) fn import(
    schema: &Schema,
    ast: &mdast::Node,
    source: &str,
    definitions: &super::references::Definitions<'_>,
) -> Option<Node> {
    let mut spans = Vec::new();
    tags(ast, &mut spans)?;
    if spans.len() < 2 {
        return None;
    }
    let node = table_inline::import(schema, ast, source, definitions, &spans)?;
    restore(&node, &schema.mark("underline", None).ok()?)
}
