use super::NODE;
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use std::{collections::HashMap, ops::Range};

/// The Markdown reader exposes an HTML opening tag and its closing tag as
/// separate atoms. Re-parsing a lone closing tag therefore still succeeds.
/// Preserve pairs when a normal text edit would consume only one endpoint.
pub(in crate::rich_projection) fn protect_html_pairs(
    before: &Node,
    step: &ReplaceStep,
) -> Result<(), String> {
    if step.from >= step.to
        || step.structure
        || step.slice.open_start != 0
        || step.slice.open_end != 0
        || !step.slice.content.iter().all(Node::is_text)
    {
        return Ok(());
    }
    let from = before.resolve(step.from).map_err(|e| e.to_string())?;
    let to = before.resolve(step.to).map_err(|e| e.to_string())?;
    let same_parent = from.same_parent(&to);
    // A GFM cell has one inline paragraph. Every cell strictly between the
    // endpoints is selected in full, so only boundary paragraphs can split a pair.
    let removed = step.from..step.to;
    for edge in std::iter::once(&from).chain((!same_parent).then_some(&to)) {
        if edge.depth == 0
            || edge.parent().ty().name() != "paragraph"
            || !matches!(
                edge.node(edge.depth - 1).ty().name(),
                "tableCell" | "tableHeader"
            )
        {
            continue;
        }
        if same_parent
            && !edge.parent().content().children()[from.index(from.depth)..to.index_after(to.depth)]
                .iter()
                .any(|n| n.ty().name() == NODE)
        {
            continue;
        }
        if splits_pair(edge.parent(), edge.start(edge.depth), &removed) {
            return Err("此编辑只会删除配对 HTML 标签的一端，请选中完整范围或在源码中编辑".into());
        }
    }
    Ok(())
}

fn splits_pair(paragraph: &Node, mut pos: usize, removed: &Range<usize>) -> bool {
    let mut openings: HashMap<String, Vec<bool>> = HashMap::new();
    for node in paragraph.content().iter() {
        let selected = removed.contains(&pos);
        pos += node.node_size();
        if node.ty().name() != NODE {
            continue;
        }
        let Some((name, closing)) = node
            .attrs()
            .get("source")
            .and_then(|s| s.as_str())
            .and_then(tag)
        else {
            continue;
        };
        if closing {
            if let Some(open_selected) = openings.get_mut(&name).and_then(Vec::pop)
                && open_selected != selected
            {
                return true;
            }
        } else {
            openings.entry(name).or_default().push(selected);
        }
    }
    false
}

// The input is already an mdast HTML token. Comments, declarations, void
// elements and self-closing tags have no paired endpoint to protect.
fn tag(raw: &str) -> Option<(String, bool)> {
    let body = raw.strip_prefix('<')?.strip_suffix('>')?.trim_end();
    let closing = body.starts_with('/');
    let body = body.strip_prefix('/').unwrap_or(body);
    if !body.as_bytes().first()?.is_ascii_alphabetic() || body.ends_with('/') {
        return None;
    }
    let end = body
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(body.len());
    let name = body[..end].to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    ) {
        return None;
    }
    Some((name, closing))
}
