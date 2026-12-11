//! Number the rich document's marked rows while retaining their source coordinates.
use super::{ModeGate, Projection};
use markdown::{ParseOptions, mdast};
use nsh_base::rich_editor::{model::Node, view::RichEditorLineNumber};

impl ModeGate {
    pub(crate) fn source_line_marks(&self) -> (u32, Vec<RichEditorLineNumber>) {
        let Some(owner) = self.active.borrow().clone() else {
            return (0, Vec::new());
        };
        owner.revision.get();
        let projection = owner.projection.borrow();
        marks(&projection)
    }
}

fn marks(projection: &Projection) -> (u32, Vec<RichEditorLineNumber>) {
    let source = &projection.source;
    let line_breaks: Vec<_> = source.match_indices('\n').map(|(byte, _)| byte).collect();
    let mut positions = Vec::new();
    let mut base = 0;
    for block in &projection.blocks {
        let node = &block.node;
        match node.ty().name() {
            "orderedList" | "bulletList" | "taskList" => {
                if let Some(raw) = source.get(block.source.clone())
                    && let Some(items) = list_item_offsets(raw)
                    && items.len() == node.child_count()
                {
                    node.for_each(&mut |_, offset, index| {
                        positions.push((base + offset + 1, block.source.start + items[index]));
                    });
                }
            }
            "table" => {
                if node
                    .maybe_child(0)
                    .and_then(|row| row.maybe_child(0))
                    .is_some_and(|cell| cell.ty().name() == "tableHeader")
                {
                    positions.push((base + 2, block.source.start));
                }
            }
            // A raw horizontal rule and the properties card have no text row
            // in the editor gutter. Neither consumes a displayed number.
            _ if has_text_row(node) => positions.push((base, block.source.start)),
            _ => {}
        }
        base += node.node_size();
    }
    let labels: Vec<_> = positions
        .into_iter()
        .filter_map(|(rich, byte)| {
            let line = line_breaks.partition_point(|&newline| newline < byte) + 1;
            Some(RichEditorLineNumber {
                position: u32::try_from(rich).ok()?,
                line: u32::try_from(line).ok()?,
            })
        })
        .collect();
    (u32::try_from(labels.len()).unwrap_or(u32::MAX), labels)
}

fn has_text_row(node: &Node) -> bool {
    node.is_textblock() || node.content().iter().any(has_text_row)
}

fn list_item_offsets(source: &str) -> Option<Vec<usize>> {
    let ast = markdown::to_mdast(source, &ParseOptions::gfm()).ok()?;
    let [mdast::Node::List(list)] = ast.children()?.as_slice() else {
        return None;
    };
    list.children
        .iter()
        .map(|item| item.position().map(|position| position.start.offset))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_projection::manager;

    #[test]
    fn all_heading_levels_mark_an_empty_editable_row_and_keep_hidden_source_lines() {
        let editor = manager();
        for level in 1..=6 {
            let prefix = "#".repeat(level);
            let source = format!(
                "---\ntitle: note\n---\n\n{prefix} title\n\n\n\nbody\n\n---\n\n- first\n  - child\n- second"
            );
            let projection = Projection::parse(editor.schema(), source).unwrap();
            let (count, labels) = marks(&projection);
            assert_eq!(count, 5);
            assert_eq!(
                labels.iter().map(|n| n.line).collect::<Vec<_>>(),
                [5, 7, 9, 13, 15]
            );
        }
    }

    #[test]
    fn block_marks_keep_logical_lines_and_skip_nested_items_and_headerless_rows() {
        let source = concat!(
            "first line\ncontinues here\n\n",
            "- one\n  - inner\n  - inner again\n- two\n\n",
            "| A | B |\n| --- | --- |\n| a | b |\n\n",
            "<!-- texzi:table-no-header -->\n| C | D |\n| --- | --- |\n| c | d |\n\n",
            "# end\n",
        );
        let projection = Projection::parse(manager().schema(), source.to_owned()).unwrap();
        let (count, positions) = marks(&projection);
        assert_eq!(count, 5);
        assert_eq!(
            positions.iter().map(|mark| mark.line).collect::<Vec<_>>(),
            [1, 4, 7, 9, 18],
        );
        for mark in positions {
            let (rich, line) = (mark.position, mark.line);
            let mut matched = None;
            projection.doc.descendants(&mut |node, pos, _, _| {
                if pos == rich as usize {
                    matched = Some(node.ty().name().to_owned());
                    return false;
                }
                pos < rich as usize
            });
            assert_eq!(
                matched.as_deref(),
                Some(match line {
                    1 => "paragraph",
                    4 | 7 => "listItem",
                    9 => "tableHeader",
                    18 => "heading",
                    _ => unreachable!(),
                }),
            );
        }
    }
}
