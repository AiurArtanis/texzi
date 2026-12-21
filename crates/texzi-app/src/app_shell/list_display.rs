//! Rich-only layout. Source positions come from the current immutable projection.
use super::*;
use crate::rich_projection::Projection;
use nsh_base::rich_editor::view::RichEditorClasses;

pub(super) fn classes(shell: &Shell, doc: &Document, size: f32, zen: bool) -> RichEditorClasses {
    let mut classes = crate::app::rich_classes_with_inset(size, "", zen);
    let mode = shell.preference(settings::ORDERED_STYLE);
    classes.ordered_list_style = mode
        .as_str()
        .map(|value| SharedString::from(value.to_owned()));
    if shell.preference(settings::LIST_SPACING) == "loose" {
        let scale = size / crate::origami::font_size("richBody");
        if let Some(nodes) = &mut classes.nodes {
            for key in ["listItem", "taskItem"] {
                nodes.insert(key.into(), format!("mb-[{:.2}px]", 10. * scale));
            }
        }
        if let Some(contexts) = &mut classes.block_contexts {
            contexts.insert(
                "nestedList".into(),
                format!("pl-[{:.2}px] mt-[{:.2}px] mb-0", 20. * scale, 10. * scale),
            );
        }
    } else if let Some(snapshot) = doc.source.body_snapshot() {
        classes.loose_list_items = doc
            .gate
            .with_visible_projection(snapshot.revision.0, blank_items)
            .filter(|items| !items.is_empty());
    }
    classes
}

fn blank_items(p: &Projection) -> Vec<u32> {
    let mut positions = Vec::new();
    let mut base = 0;
    for block in &p.blocks {
        if matches!(
            block.node.ty().name(),
            "orderedList" | "bulletList" | "taskList"
        ) && !block.opaque
        {
            block.node.descendants(&mut |node, pos, _, index| {
                if index > 0
                    && matches!(node.ty().name(), "listItem" | "taskItem")
                    && let Some(byte) = block.unique_text_source(pos + 3)
                    && let Some(before) = p.source.get(block.source.start..byte)
                    && let Some((prior, _)) = before.rsplit_once('\n')
                    && prior
                        .rsplit('\n')
                        .next()
                        .is_some_and(|line| line.trim().is_empty())
                    && let Ok(rich) = u32::try_from(base + pos + 1)
                {
                    positions.push(rich);
                }
                !node.is_textblock()
            });
        }
        base += block.node.node_size();
    }
    positions
}

#[test]
fn blank_list_gaps_preserve_crlf_and_skip_visual_continuations() {
    let manager = crate::rich_projection::manager();
    for eol in ["\n", "\r\n"] {
        let source = [
            "before",
            "",
            "3. first",
            "   continuation",
            "",
            "4. second",
            "5. third",
            "",
            "after",
        ]
        .join(eol);
        let p = Projection::parse(manager.schema(), source.clone()).unwrap();
        assert_eq!(
            blank_items(&p),
            vec![(p.blocks[0].node.node_size() + 1 + p.blocks[1].node.child(0).node_size()) as u32]
        );
        assert_eq!(p.source, source);
    }
}
