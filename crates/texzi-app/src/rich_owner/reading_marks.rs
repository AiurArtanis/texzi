//! The gutter reserves digits for the highest physical source line it labels.
//! Both flat paragraphs and general blocks emit anchors in document order.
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
    if projection.blocks.len() > 1 {
        let lines = projection.paragraph_lines.get();
        if let Some(rows) = paragraph_rows(projection, lines.map(AsRef::as_ref)) {
            if lines.is_none() {
                let _ = projection
                    .paragraph_lines
                    .set(rows.iter().map(|row| row.line).collect());
            }
            return (rows.last().map_or(0, |row| row.line), rows);
        }
    }
    general_marks(projection)
}

// A flat document has exactly one numbered row per paragraph, including
// projected blank paragraphs. Scan ordered source anchors once on first use.
// Even on a hit, derive positions from *this* model's UTF-16 sizes.
fn paragraph_rows(
    projection: &Projection,
    cached: Option<&[u32]>,
) -> Option<Vec<RichEditorLineNumber>> {
    let blocks = &projection.blocks;
    u32::try_from(blocks.len()).ok()?;
    if let Some(lines) = cached {
        if lines.len() != blocks.len() {
            return None;
        }
    } else if !blocks
        .iter()
        .all(|b| !b.opaque && b.node.is_textblock() && b.node.ty().name() == "paragraph")
    {
        return None;
    }
    let mut rows = Vec::with_capacity(blocks.len());
    let mut newlines = projection.source.match_indices('\n').peekable();
    let mut previous = 0;
    let mut physical = 1u32;
    let mut base = 0usize;
    for (i, block) in blocks.iter().enumerate() {
        let line = if let Some(lines) = cached {
            lines[i]
        } else {
            let start = block.source.start;
            if start < previous || start > projection.source.len() {
                return None;
            }
            while newlines.peek().is_some_and(|&(at, _)| at < start) {
                newlines.next();
                physical = physical.checked_add(1)?;
            }
            previous = start;
            physical
        };
        rows.push(RichEditorLineNumber {
            position: base.try_into().ok()?,
            line,
        });
        base = base.checked_add(block.node.node_size())?;
    }
    Some(rows)
}

fn general_marks(projection: &Projection) -> (u32, Vec<RichEditorLineNumber>) {
    let source = &projection.source;
    let line_breaks: Vec<_> = source.match_indices('\n').map(|(byte, _)| byte).collect();
    let mut positions = Vec::new();
    let mut base = 0;
    for block in &projection.blocks {
        let node = &block.node;
        match node.ty().name() {
            "orderedList" | "bulletList" | "taskList" => {
                if let Some(items) = block.list_item_offsets(source, list_item_offsets)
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
    (labels.iter().map(|row| row.line).max().unwrap_or(0), labels)
}

fn has_text_row(node: &Node) -> bool {
    node.is_textblock() || node.content().iter().any(has_text_row)
}

#[cfg(test)]
thread_local! {
    static LIST_MARK_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn list_item_offsets(source: &str) -> Option<Vec<usize>> {
    #[cfg(test)]
    LIST_MARK_PARSES.set(LIST_MARK_PARSES.get() + 1);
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
mod short_edits;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_projection::manager;
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
    use std::fmt::Write;

    fn mark_pairs(projection: &Projection) -> Vec<(u32, u32)> {
        let (count, labels) = marks(projection);
        assert_eq!(
            count,
            labels.iter().map(|label| label.line).max().unwrap_or(0)
        );
        labels
            .into_iter()
            .map(|mark| (mark.position, mark.line))
            .collect()
    }

    #[test]
    fn plain_roundtrip_reuses_list_marks() {
        let m = manager();
        let raw = "First paragraph\n\nDivider 0\n\n- Item 0\n- Tail 0";
        let mut p = Projection::parse(m.schema(), raw.to_owned()).unwrap();
        let mut calls = Vec::new();
        use crate::rich_projection::FULL_PARSE_COUNT;
        let mut full_calls = Vec::new();
        let mut read = |p: &Projection| {
            LIST_MARK_PARSES.set(0);
            let pairs = mark_pairs(p);
            calls.push(LIST_MARK_PARSES.replace(0));
            pairs
        };
        let initial = read(&p);
        assert_eq!(initial.len(), 4);
        for (end, text) in [(8, "X"), (9, "")] {
            let state =
                EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                    .unwrap();
            let mut tr = state.tr();
            let from = p.rich_position(8).unwrap();
            if text.is_empty() {
                tr.delete(from, p.rich_position(end).unwrap()).unwrap();
            } else {
                tr.insert_text(text, Some(from), Some(from));
            }
            let (next, applied) = state.apply_transaction(tr).unwrap();
            FULL_PARSE_COUNT.set(0);
            let (edits, verified) = p
                .transaction_edits_with_projection(next.doc(), &applied)
                .unwrap();
            full_calls.push(FULL_PARSE_COUNT.replace(0));
            assert_eq!(edits, vec![(8..end, text.to_owned())]);
            p = verified.expect("closed plain text step");
            let actual = read(&p);
            let mut expected = raw.to_owned();
            expected.insert_str(8, text);
            assert_eq!(p.source, expected);
            let full = Projection::parse(m.schema(), expected).unwrap();
            assert_eq!(p.doc, full.doc);
            assert_eq!(actual, mark_pairs(&full));
            for (pos, _) in actual {
                assert_eq!(
                    p.source_position(pos as usize),
                    full.source_position(pos as usize)
                );
            }
        }
        assert_eq!(read(&p), initial);
        eprintln!("full parse: {full_calls:?}");
        eprintln!("initial, insert, delete, reread = {calls:?}");
        assert_eq!(calls, [1, 0, 0, 0]);
    }

    #[test]
    fn plain_typing_reuses_source_offsets_for_unchanged_lists() {
        const ROWS: usize = 18;
        const INSERTIONS: [&str; 4] = ["X", "汉", "🙂", "Y"];
        let m = manager();
        let run = |lists| {
            let mut source = "First paragraph".to_owned();
            for row in 0..ROWS {
                write!(source, "\n\nDivider {row}\n\n").unwrap();
                if lists {
                    match row % 3 {
                        0 => write!(source, "- Item {row}\n- Tail {row}").unwrap(),
                        1 => write!(source, "1. Item {row}\n2. Tail {row}").unwrap(),
                        _ => write!(source, "- [ ] Item {row}\n- [x] Tail {row}").unwrap(),
                    }
                } else {
                    write!(source, "Item {row}\n\nTail {row}").unwrap();
                }
            }
            let mut p = Projection::parse(m.schema(), source.clone()).unwrap();
            LIST_MARK_PARSES.set(0);
            let mut previous = mark_pairs(&p);
            assert_eq!(previous.len(), 1 + ROWS * 3);
            let initial = LIST_MARK_PARSES.replace(0);
            let mut reparses = Vec::new();
            let mut at = "First ".len();
            for inserted in INSERTIONS {
                let state = EditorState::create(
                    EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()),
                )
                .unwrap();
                let pos = p.rich_position(at).unwrap();
                let mut tr = state.tr();
                tr.insert_text(inserted, Some(pos), Some(pos));
                let (next, applied) = state.apply_transaction(tr).unwrap();
                let (edits, verified) = p
                    .transaction_edits_with_projection(next.doc(), &applied)
                    .unwrap();
                assert_eq!(edits, vec![(at..at, inserted.to_owned())]);
                p = verified.expect("literal input projects only the first paragraph");
                source.insert_str(at, inserted);
                at += inserted.len();

                LIST_MARK_PARSES.set(0);
                let current = mark_pairs(&p);
                reparses.push(LIST_MARK_PARSES.replace(0));
                let full = Projection::parse(m.schema(), source.clone()).unwrap();
                assert_eq!(p.source, source);
                assert_eq!(p.doc, full.doc);
                assert_eq!(current, mark_pairs(&full));
                let shift = inserted.encode_utf16().count() as u32;
                assert_eq!(current[0], previous[0]);
                for ((pos, line), (old_pos, old_line)) in current[1..].iter().zip(&previous[1..]) {
                    assert_eq!((*pos, *line), (*old_pos + shift, *old_line));
                    assert_eq!(
                        p.source_position(*pos as usize),
                        full.source_position(*pos as usize)
                    );
                }
                previous = current;
            }
            (initial, reparses)
        };
        let paragraphs = run(false);
        let lists = run(true);
        eprintln!("list mark parser calls: paragraphs={paragraphs:?}, lists={lists:?}");
        assert_eq!(paragraphs, (0, vec![0; INSERTIONS.len()]));
        assert_eq!(lists, (ROWS, vec![0; INSERTIONS.len()]));
    }

    #[test]
    fn item_edits_only_reparse_the_edited_list_among_identical_nested_lists() {
        let m = manager();
        let list = "* one\n  * child\n* __two__";
        let raw = [list; 3].join("\n\nDivider\n\n");
        let at = raw.match_indices("child").nth(1).unwrap().0 + 2;
        let mut p = Projection::parse(m.schema(), raw.clone()).unwrap();
        LIST_MARK_PARSES.set(0);
        let original = mark_pairs(&p);
        assert_eq!(LIST_MARK_PARSES.replace(0), 3);

        for (end, text) in [(at, "汉"), (at + "汉".len(), "")] {
            let state =
                EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                    .unwrap();
            let mut tr = state.tr();
            let pos = p.rich_position(at).unwrap();
            if text.is_empty() {
                tr.delete(pos, p.rich_position(end).unwrap()).unwrap();
            } else {
                tr.insert_text(text, Some(pos), Some(pos));
            }
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let (edits, verified) = p
                .transaction_edits_with_projection(next.doc(), &applied)
                .unwrap();
            assert_eq!(edits, vec![(at..end, text.to_owned())]);
            p = verified.expect("verified list text edit");
            let mut expected = raw.clone();
            expected.insert_str(at, text);
            assert_eq!(p.source, expected);
            LIST_MARK_PARSES.set(0);
            let actual = mark_pairs(&p);
            assert_eq!(LIST_MARK_PARSES.replace(0), 1);
            let fresh = Projection::parse(m.schema(), expected).unwrap();
            assert_eq!(p.doc, fresh.doc);
            assert_eq!(actual, mark_pairs(&fresh));
            for (pos, _) in actual {
                assert_eq!(
                    p.source_position(pos as usize),
                    fresh.source_position(pos as usize)
                );
            }
        }
        assert_eq!(mark_pairs(&p), original);
    }

    #[test]
    fn editing_a_list_rebuilds_its_cached_source_offsets() {
        let m = manager();
        let raw = "Lead\n\n- one\n- two";
        let original = Projection::parse(m.schema(), raw.to_owned()).unwrap();
        assert_eq!(
            original.blocks[1].list_item_offsets(raw, list_item_offsets),
            Some([0, "- one\n".len()].as_slice())
        );

        let at = raw.find("one").unwrap() + "one".len();
        let position = original.rich_position(at).unwrap();
        let state = EditorState::create(
            EditorStateConfig::new(m.schema().clone()).doc(original.doc.clone()),
        )
        .unwrap();
        let mut tr = state.tr();
        tr.insert_text("汉", Some(position), Some(position));
        let (next, applied) = state.apply_transaction(tr).unwrap();
        let (edits, verified) = original
            .transaction_edits_with_projection(next.doc(), &applied)
            .unwrap();
        let mut source = raw.to_owned();
        for (range, text) in edits.iter().rev() {
            source.replace_range(range.clone(), text);
        }
        assert_eq!(source, "Lead\n\n- one汉\n- two");
        let updated =
            verified.unwrap_or_else(|| Projection::parse_live(next.doc(), source).unwrap());

        LIST_MARK_PARSES.set(0);
        assert_eq!(
            updated.blocks[1].list_item_offsets(&updated.source, list_item_offsets),
            Some([0, "- one汉\n".len()].as_slice())
        );
        assert_eq!(LIST_MARK_PARSES.replace(0), 1);
        assert_eq!(
            mark_pairs(&updated)
                .into_iter()
                .map(|(_, line)| line)
                .collect::<Vec<_>>(),
            [1, 3, 4]
        );
        assert_eq!(LIST_MARK_PARSES.replace(0), 0);
    }

    #[test]
    fn long_continuation_reserves_digits_for_physical_line_hundreds() {
        let source = format!("{}\nLAST", "a\n".repeat(100));
        let projection = Projection::parse(manager().schema(), source).unwrap();
        for _ in 0..2 {
            let (highest, labels) = marks(&projection);
            assert_eq!(labels.iter().map(|n| n.line).collect::<Vec<_>>(), [1, 102]);
            assert_eq!(highest, 102);
        }
    }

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
            assert_eq!(count, 15);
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
        assert_eq!(count, 18);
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
