//! GFM drops blank lines at the edges of a quote. Keep the complete
//! pair emitted by a paragraph split, not a single decorative quote line.
use super::{
    Block, DocFormat, Fragment, MarkdownFormat, Node, Projection, Range, SourceEdit, root,
    text_map::Unit,
};
use nsh_base::rich_editor::{model::ResolvedPos, transform::ReplaceStep};

const BEFORE: &str = "> \n>\n";
const AFTER: &str = "\n>\n> ";

pub(super) fn restore(node: &mut Node, raw: &str) {
    let leading = raw.starts_with(BEFORE);
    let trailing = raw.ends_with(AFTER);
    if !(leading || trailing)
        || !(0..node.child_count()).all(|i| {
            let p = node.child(i);
            p.ty().name() == "paragraph" && p.content().size() > 0
        })
    {
        return;
    }
    let Some(paragraph) = node.first_child() else {
        return;
    };
    let empty = || paragraph.copy(Fragment::empty());
    let content = leading
        .then(empty)
        .into_iter()
        .chain((0..node.child_count()).map(|i| node.child(i).clone()))
        .chain(trailing.then(empty))
        .collect::<Vec<_>>();
    *node = node.copy(Fragment::from(content));
}

pub(super) fn map(node: &Node, span: &Range<usize>, raw: &str, units: &mut Vec<Unit>) {
    if node.child_count() < 2 {
        return;
    }
    let empty = |p: &Node| p.ty().name() == "paragraph" && p.content().size() == 0;
    if raw.starts_with(BEFORE) && node.first_child().is_some_and(empty) {
        let at = span.start + 2;
        units.insert(
            0,
            Unit {
                rich: 2..2,
                source: at..at,
            },
        );
    }
    if raw.ends_with(AFTER) && node.last_child().is_some_and(empty) {
        let pos = node.node_size() - 2;
        units.push(Unit {
            rich: pos..pos,
            source: span.end..span.end,
        });
    }
}

pub(super) fn split(
    p: &Projection,
    block: &Block,
    at: &ResolvedPos,
    next: &Node,
) -> Option<(SourceEdit, Projection)> {
    if block.opaque || at.parent().ty().name() != "paragraph" || at.parent().content().size() == 0 {
        return None;
    }
    let (byte, insert) = if at.index(1) == 0 && at.parent_offset == 0 {
        (block.source.start, BEFORE)
    } else if at.index(1) + 1 == block.node.child_count()
        && at.parent_offset == at.parent().content().size()
    {
        (block.source.end, AFTER)
    } else {
        return None;
    };
    let mut raw = p.source.clone();
    raw.insert_str(byte, insert);
    let verified = Projection::parse_live(next, raw).ok()?;
    (&verified.doc == next).then(|| ((byte..byte, insert.into()), verified))
}

/// Enter carries stored marks to the new line. Serialize only the new
/// paragraph at its empty anchor, never its already-authored siblings.
pub(super) fn insert_marked(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    if step.from != step.to
        || !(0..step.slice.content.child_count())
            .any(|i| !step.slice.content.child(i).marks().is_empty())
    {
        return Ok(None);
    }
    let Ok(at) = p.doc.resolve(step.from) else {
        return Ok(None);
    };
    if at.depth != 2
        || at.node(1).ty().name() != "blockquote"
        || at.parent().ty().name() != "paragraph"
        || at.parent().content().size() != 0
    {
        return Ok(None);
    }
    let Some(block) = p.blocks.get(at.index(0)) else {
        return Ok(None);
    };
    let raw = &p.source[block.source.clone()];
    if block.opaque
        || block.node.child_count() < 2
        || !(at.index(1) == 0 && raw.starts_with(BEFORE)
            || at.index(1) + 1 == block.node.child_count() && raw.ends_with(AFTER))
    {
        return Ok(None);
    }
    let preserve = || "该富文本操作不能保真往返；请在纯文本视图编辑此结构".to_owned();
    let byte = p.source_position(step.from).ok_or_else(preserve)?;
    let paragraph = at.parent().copy(step.slice.content.clone());
    let doc = root(&p.doc.ty().schema(), vec![paragraph])?;
    let mut piece = MarkdownFormat::default()
        .serialize(&doc)
        .map_err(super::message)?;
    if piece.ends_with('\n') {
        piece.pop();
    }
    let mut source = p.source.clone();
    source.insert_str(byte, &piece);
    let verified = Projection::parse_live(next, source)?;
    if &verified.doc != next {
        return Err(preserve());
    }
    Ok(Some(((byte..byte, piece), verified)))
}

#[cfg(all(test, windows))]
mod tests {
    use crate::rich_projection::{Projection, manager};
    use serde_json::json;

    #[test]
    fn split_quote_edges_map_once_and_keep_neighboring_spelling() {
        let guard = "\n\n__尾__ &amp; [原](u 'title')\n";
        for (source, split, typed, visible) in [
            ("> AB|", "> AB\n>\n> ", "> AB\n>\n> CD", "CD"),
            ("> |AB", "> \n>\n> AB", "> \n>\n> CDAB", "CDAB"),
            ("> A|B", "> A\n>\n> B", "> A\n>\n> CDB", "CDB"),
            (
                "> __AB|__",
                "> __AB__\n>\n> ",
                "> __AB__\n>\n> **CD**",
                "CD",
            ),
            (
                "> __A &amp; B|__",
                "> __A &amp; B__\n>\n> ",
                "> __A &amp; B__\n>\n> **CD**",
                "CD",
            ),
        ] {
            let case = json!({
                "id":"Q-QUOTE-BOUNDARY", "source":format!("{source}{guard}"), "bom":true,
                "steps":[{"key":"enter","path":"doc/blockquote/paragraph","offset":0,
                          "ownUndo":true,"save":true,"raw":format!("{split}{guard}")},
                         {"text":"CD","textContent":visible,"offset":2}],
                "untouchedSuffix":guard,"final":format!("{typed}{guard}")
            });
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(&case, eol);
            }
        }
    }

    #[test]
    fn quote_separator_alone_is_not_an_extra_editable_line() {
        let m = manager();
        for raw in ["> AB\n>", "> AB\n> ", ">\n> AB", "> AB\n>\n> CD"] {
            let p = Projection::parse(m.schema(), raw.into()).unwrap();
            assert_eq!(
                p.doc.child(0).child_count(),
                if raw.ends_with("CD") { 2 } else { 1 }
            );
        }
        for (raw, byte, pos) in [("> AB\n>\n> ", 9, 6), ("> \n>\n> AB", 2, 2)] {
            let p = Projection::parse(m.schema(), raw.into()).unwrap();
            assert_eq!(p.doc.child(0).child_count(), 2);
            assert_eq!(p.source_position(pos), Some(byte));
            assert_eq!(p.rich_position(byte), Some(pos));
        }
    }
}
