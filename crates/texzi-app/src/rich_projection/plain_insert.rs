use super::{Projection, SourceEdit, parse_options, text_map::TextMap};
use markdown::mdast;
use nsh_base::rich_editor::{formats::DocFormat, model::Node, transform::ReplaceStep};

use texzi_markdown::{
    incremental::{BlockEdit, BlockKind},
    mapping::shifted_range,
};

mod single_line;
mod table_word;

fn boundary(s: &str, byte: usize) -> bool {
    unicode_segmentation::GraphemeCursor::new(byte, s.len(), true)
        .is_boundary(s, 0)
        .unwrap_or(false)
}

/// Reimport a complete isolated block. A container edit must keep the same
/// literal word in the same unmarked text leaf, with no global dependencies.
pub(super) fn project(
    current: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    if current.pending_break.is_some()
        || step.structure
        || step.slice.open_start != 0
        || step.slice.open_end != 0
        || next.child_count() != current.blocks.len()
        || !current.doc.same_markup(next)
    {
        return None;
    }
    // An apparent leading rule may become YAML when a later line crosses the
    // property reader's byte limit. Only a recognized, immutable header can
    // be carried unchanged past a body edit without a fresh document parse.
    if current.blocks.first()?.frontmatter.is_none()
        && super::frontmatter::opening_end(&current.source).is_some()
    {
        return None;
    }
    let text = match step.slice.content.child_count() {
        0 => "",
        1 if step.slice.content.child(0).marks().is_empty() => {
            step.slice.content.child(0).text()?
        }
        _ => return None,
    };
    let mut base = 0;
    let (index, offset, block) = current
        .blocks
        .iter()
        .enumerate()
        .find_map(|(index, block)| {
            let start = base;
            base += block.node.node_size();
            (start < step.from && step.from < base).then(|| (index, step.from - start, block))
        })?;
    if block.opaque {
        return None;
    }
    let kind = match block.node.ty().name() {
        "paragraph" => BlockKind::Paragraph,
        "orderedList" | "bulletList" => BlockKind::List,
        "blockquote" => BlockKind::Quote,
        "table" => BlockKind::Table,
        _ => return None,
    };
    if kind != BlockKind::Paragraph {
        let start = current.doc.resolve(step.from).ok()?;
        let finish = current.doc.resolve(step.to).ok()?;
        let parent = start.parent();
        if !start.same_parent(&finish)
            || parent.ty().name() != "paragraph"
            || parent.child_count() != 1
            || !parent.child(0).is_text()
            || !parent.child(0).marks().is_empty()
        {
            if kind == BlockKind::Table && step.from == step.to && parent.child_count() > 1 {
                return table_word::insert(current, next, &start, text);
            }
            return None;
        }
    }
    let span = &block.source;
    let end = offset.checked_add(step.to.checked_sub(step.from)?)?;
    if end >= block.node.node_size() {
        return None;
    }
    let at = block.unique_text_source(offset)?;
    let to = block.unique_text_source(end)?;
    if kind == BlockKind::Paragraph
        && let Some(change) = single_line::project(current, next, step, at..to, text)
    {
        return Some(change);
    }
    let plan = BlockEdit::plan(kind, &current.source, span.clone(), at..to, text).ok()?;
    let paragraph = plan.replacement();
    if plan.requires_literal_paragraph()
        || kind != BlockKind::Paragraph
            && (!text.is_ascii() || !current.source.get(at..to)?.is_ascii())
    {
        // Some combining marks are themselves alphabetic. A scalar word
        // check cannot prove that a seam is outside a neighbouring cluster.
        let old = current.source.get(span.clone())?;
        if plan.requires_literal_paragraph()
            && (block.node.child_count() != 1
                || block.node.child(0).text() != Some(old)
                || !block.node.child(0).marks().is_empty())
        {
            return None;
        }
        let start = at - span.start;
        if !boundary(old, start)
            || !boundary(old, to - span.start)
            || !boundary(paragraph, start)
            || !boundary(paragraph, plan.caret())
        {
            return None;
        }
    }
    let ast = super::import_format()
        .parse_mdast(paragraph, &parse_options())
        .ok()?;
    let [plain] = ast.children()?.as_slice() else {
        return None;
    };
    if !matches!(
        (kind, plain),
        (BlockKind::Paragraph, mdast::Node::Paragraph(_))
            | (BlockKind::List, mdast::Node::List(_))
            | (BlockKind::Quote, mdast::Node::Blockquote(_))
            | (BlockKind::Table, mdast::Node::Table(_))
    ) {
        return None;
    }
    let position = plain.position()?;
    if position.start.offset != 0 || position.end.offset != paragraph.len() {
        return None;
    }
    let imported = super::import_format()
        .parse(next.ty().schema(), paragraph)
        .ok()?;
    if imported.child_count() != 1
        || imported.child(0) != next.child(index)
        || current
            .blocks
            .iter()
            .enumerate()
            .any(|(i, b)| i != index && &b.node != next.child(i))
    {
        return None;
    }
    let node = next.child(index);
    let mut map = TextMap::build(node, plain, paragraph, false, 0..paragraph.len(), false);
    if map.rich_position(plan.caret()) != Some(offset + text.encode_utf16().count()) {
        return None;
    }
    map.shift_source(span.start);
    let mut blocks = current.blocks.clone();
    blocks[index].node = node.clone();
    let new_end = at.checked_add(text.len())?;
    // A container replacement can move an empty child or change the byte
    // prefix of a nested list. Never carry its old local witnesses across.
    if kind != BlockKind::Paragraph {
        let block = &mut blocks[index];
        block.list_item_offsets.take();
        block.table_cells.take();
        block.list_empty_offsets = None;
        if kind == BlockKind::List {
            block.source = 0..paragraph.len();
            super::list_items::index_empty_items(std::slice::from_mut(block), paragraph, &ast);
        }
    }
    blocks[index].source = span.start..span.start + paragraph.len();
    blocks[index].text_map = map;
    for later in &mut blocks[index + 1..] {
        later.source = shifted_range(&later.source, to, new_end)?;
        later.text_map.shift_source_between(to, new_end)?;
    }
    let literal_footnotes = current
        .literal_footnotes
        .iter()
        .map(|&start| {
            if start >= to {
                start.checked_sub(to)?.checked_add(new_end)
            } else {
                (start < at).then_some(start)
            }
        })
        .collect::<Option<Vec<_>>>()?;
    let source = plan.materialize();
    if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
        log::info!("RICH_PROJECTION action=local_insert bytes={}", text.len());
    }
    let mut updated = rebuilt(next, source, blocks, literal_footnotes);
    updated.link_names = current.link_names.next();
    if kind == BlockKind::Paragraph {
        // The target was non-opaque, reimported as a paragraph, and all
        // other blocks were checked and cloned without changing their kind.
        updated.opaque_free = current.opaque_free.clone();
    }
    Some(((at..to, text.into()), updated))
}

fn rebuilt(
    next: &Node,
    source: String,
    blocks: Vec<super::Block>,
    literal_footnotes: Vec<usize>,
) -> Projection {
    Projection {
        source,
        doc: next.clone(),
        blocks,
        opaque_free: Default::default(),
        paragraph_lines: Default::default(),
        handle_siblings: Default::default(),
        footnote_index: Default::default(),
        resources: Default::default(),
        authored_resources: Default::default(),
        link_names: Default::default(),
        literal_footnotes,
        unbound_atoms: Vec::new(),
        pending_break: None,
        focus: None,
        opened: Default::default(),
        identities: Default::default(),
        generated_spaces: Default::default(),
    }
}

impl Projection {
    /// Rebuild in this view's schema. Never dispatch the step or share nodes
    /// with the originating session. The notification carries no text.
    pub(crate) fn follow_word_insert(
        &self,
        previous: &Node,
        source: &str,
        at: usize,
    ) -> Option<Self> {
        use nsh_base::rich_editor::{
            model::{Fragment, Slice},
            transform::Step,
        };
        if previous != &self.doc
            || !self.literal_footnotes.is_empty()
            || !self.generated_spaces.is_empty()
            || source.len() != self.source.len().checked_add(1)?
            || !matches!(*source.as_bytes().get(at)?, b' ' | b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9')
            || !source
                .as_bytes()
                .get(at.checked_sub(1)?)?
                .is_ascii_alphanumeric()
            || !source.as_bytes().get(at + 1)?.is_ascii_alphanumeric()
        {
            return None;
        }
        // Limit this path to simple text documents. In particular no hidden
        // definitions, references, authored marks or changes of block syntax.
        if !self
            .source
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'\n'))
            || self.blocks.iter().any(|b| {
                b.opaque
                    || b.node.ty().name() != "paragraph"
                    || b.node.child_count() != 1
                    || b.node.child(0).text().is_none()
                    || !b.node.child(0).marks().is_empty()
                    || self
                        .source
                        .get(b.source.clone())
                        .is_none_or(|line| line.contains('\n'))
            })
        {
            return None;
        }
        let pos = self.rich_position(at)?;
        let text = source.get(at..at + 1)?;
        let slice = Slice::new(
            Fragment::from(previous.ty().schema().text(text, vec![])),
            0,
            0,
        );
        let step = ReplaceStep::new(pos, pos, slice, false);
        let next = step.apply(previous).ok()?;
        let ((range, inserted), mut projected) = project(self, &next, &step)?;
        // A peer refresh starts with its own guard, just like a cold import.
        projected.opaque_free.take();
        (range == (at..at) && inserted == text && projected.source == source).then_some(projected)
    }
}

#[cfg(test)]
mod container_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};

    #[test]
    fn following_one_word_byte_requires_exact_text_and_plain_blocks() {
        let schema = super::super::manager().schema().clone();
        let original = "First paragraph\n\nSecond word";
        let p = Projection::parse(&schema, original.into()).unwrap();
        let expected = "First paragraph\n\nSecXond word";
        let at = expected.find('X').unwrap();
        let followed = p.follow_word_insert(&p.doc, expected, at).unwrap();
        let full = Projection::parse(&schema, expected.into()).unwrap();
        assert_eq!(followed.source, full.source);
        assert_eq!(followed.doc, full.doc);
        for i in 0..=expected.len() {
            assert_eq!(followed.rich_position(i), full.rich_position(i));
        }
        assert!(p.follow_word_insert(&full.doc, expected, at).is_none());
        assert!(p.follow_word_insert(&p.doc, expected, at - 1).is_none());
        assert!(
            p.follow_word_insert(&p.doc, &expected.replace("First", "Other"), at)
                .is_none()
        );
        assert!(
            p.follow_word_insert(&p.doc, &expected.replace('X', " "), at)
                .is_some()
        );
        for suffix in [
            "", // A double LF at EOF adds an editable empty paragraph.
            "> quote",
            "__bold__",
            "A &amp; B",
            "[^n]: note",
            "first\nsecond",
            "![alt](pic.png)",
        ] {
            let p = Projection::parse(&schema, format!("word\n\n{suffix}")).unwrap();
            assert!(
                p.follow_word_insert(&p.doc, &format!("woXrd\n\n{suffix}"), 2)
                    .is_none(),
                "{suffix}"
            );
        }
    }

    #[test]
    fn literal_insert_matches_full_projection_at_chinese_and_emoji_boundaries() {
        let schema = super::super::manager().schema().clone();
        let raw = "　　正文😀\n　　第二行。\n\n后段🙂\n\n[保留][ref]\n\n[ref]: /old\n";
        let first_end = raw.find("\n\n").unwrap();
        for (at, inserted) in [(0, "汉"), ("　　正文😀".len(), "🙂"), (first_end, "尾")] {
            let current = Projection::parse(&schema, raw.into()).unwrap();
            let pos = current.rich_position(at).unwrap();
            let state = EditorState::create(
                EditorStateConfig::new(schema.clone()).doc(current.doc.clone()),
            )
            .unwrap();
            let mut tr = state.tr();
            tr.insert_text(inserted, Some(pos), Some(pos));
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            let (edit, updated) = project(&current, tr.doc(), step).expect("isolated paragraph");
            assert_eq!(edit, (at..at, inserted.into()));
            let mut expected = raw.to_owned();
            expected.insert_str(at, inserted);
            let full = Projection::parse(&schema, expected.clone()).unwrap();
            assert_eq!(updated.source, expected);
            assert_eq!(updated.doc, full.doc);
            let caret = pos + inserted.encode_utf16().count();
            assert_eq!(updated.source_position(caret), Some(at + inserted.len()));
            for (local, reparsed) in updated.blocks.iter().zip(&full.blocks) {
                assert_eq!(local.source, reparsed.source);
                assert_eq!(local.opaque, reparsed.opaque);
                assert!(
                    local
                        .text_map
                        .units
                        .iter()
                        .map(|unit| (&unit.rich, &unit.source))
                        .eq(reparsed
                            .text_map
                            .units
                            .iter()
                            .map(|unit| (&unit.rich, &unit.source)))
                );
            }
        }
    }

    #[test]
    fn shifting_a_list_reuses_its_empty_anchor_without_a_hidden_parse() {
        use super::super::list_items::ITEM_SOURCE_INPUT;
        let schema = super::super::manager().schema().clone();
        for context in [
            "",
            "$x$\n\n",
            "---\ntitle: a\n---\n\n",
            "Ref[^n]\n\n[^n]: note\n\n",
        ] {
            for eol in ["\n", "\r\n"] {
                let src = format!("{context}Alphabet\n\n- first\n- \n\nTail").replace('\n', eol);
                ITEM_SOURCE_INPUT.set((0, 0));
                let old = Projection::parse(&schema, src.clone()).unwrap();
                // Math, metadata and footnotes elsewhere do not matter.
                assert_eq!(ITEM_SOURCE_INPUT.take(), (0, 0));
                let anchor = src.find("- \n").or_else(|| src.find("- \r\n")).unwrap() + 2;
                let before = old.rich_position(anchor).unwrap();
                let mut expected = src;
                let at = expected.find("Alphabet").unwrap() + 3;
                expected.insert(at, '中');
                let state = EditorState::create(
                    EditorStateConfig::new(schema.clone()).doc(old.doc.clone()),
                )
                .unwrap();
                let pos = old.rich_position(at).unwrap();
                let mut tr = state.tr();
                tr.insert_text("中", Some(pos), Some(pos));
                let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
                let (_, updated) = project(&old, tr.doc(), step).expect("plain paragraph insert");
                assert_eq!(updated.source, expected);
                let moved = updated.rich_position(anchor + 3).unwrap();
                assert_eq!(moved, before + 1);
                assert_eq!(updated.source_position(moved), Some(anchor + 3));
                let offsets = |p: &Projection| {
                    p.blocks
                        .iter()
                        .find_map(|b| b.list_empty_offsets.clone())
                        .unwrap()
                };
                assert!(std::sync::Arc::ptr_eq(&offsets(&old), &offsets(&updated)));
                assert_eq!(ITEM_SOURCE_INPUT.take(), (0, 0));
                let oracle = Projection::parse(&schema, expected).unwrap();
                assert_eq!(updated.doc, oracle.doc);
                assert_eq!(oracle.rich_position(anchor + 3), Some(moved));
                assert_eq!(oracle.source_position(moved), Some(anchor + 3));
            }
        }
        // A list with a formula or a footnote of its own takes the separate
        // source-list dialect once, for its own lines.
        for item in ["$x$", "a[^n]"] {
            let list = format!("  - {item}\n  - ");
            let src = format!("Alphabet\n\n{list}\n\nTail\n\n[^n]: note\n");
            ITEM_SOURCE_INPUT.set((0, 0));
            let old = Projection::parse(&schema, src.clone()).unwrap();
            assert_eq!(ITEM_SOURCE_INPUT.take(), (1, list.len()));
            let anchor = src.find("  - \n").unwrap() + 4;
            let caret = old.rich_position(anchor).unwrap();
            assert_eq!(old.source_position(caret), Some(anchor));
        }
    }

    #[test]
    fn seeded_replacements_and_deletions_match_fresh_projection_at_every_boundary() {
        let schema = super::super::manager().schema().clone();
        for eol in ["\n", "\r\n"] {
            let mut raw = "repeat\n\nAabcdefghijZ\n\nrepeat\n\n[[Page|字🙂]] ![alt](p.png)\n\n[Go][ref]\n\n- first\n- \n\n[ref]: ./x 'title'\n".replace('\n', eol);
            let mut current = Projection::parse(&schema, raw.clone()).unwrap();
            let mut seed = 0x1490_7001_u32;
            for turn in 0..72 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let word = &raw[current.blocks[1].source.clone()];
                let points: Vec<_> = word.char_indices().map(|p| p.0).collect();
                let i = 1 + seed as usize % (points.len() - 2);
                let (number, insert) = match turn % 4 {
                    0 => (1, "中"),
                    1 => (0, "α"),
                    2 => (1, ""),
                    _ => (1, "字"),
                };
                let at = current.blocks[1].source.start;
                let range = at + points[i]..at + points[i + number];
                let from = current.rich_position(range.start).unwrap();
                let to = current.rich_position(range.end).unwrap();
                let state = EditorState::create(
                    EditorStateConfig::new(schema.clone()).doc(current.doc.clone()),
                )
                .unwrap();
                let mut tr = state.tr();
                let insert = if &raw[range.clone()] == insert {
                    "q"
                } else {
                    insert
                };
                tr.insert_text(insert, Some(from), Some(to));
                let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
                let (edit, local) =
                    project(&current, tr.doc(), step).expect("literal interior edit");
                assert_eq!(edit, (range.clone(), insert.to_owned()));
                raw.replace_range(range, insert);
                let full = Projection::parse(&schema, raw.clone()).unwrap();
                assert_eq!(local.source, raw);
                assert_eq!(local.doc, full.doc);
                assert_eq!(local.blocks.len(), full.blocks.len());
                for (a, b) in local.blocks.iter().zip(&full.blocks) {
                    assert_eq!((a.opaque, &a.source), (b.opaque, &b.source));
                    assert_eq!(&a.text_map.units[..], &b.text_map.units[..]);
                }
                for pos in 0..=local.doc.content().size() {
                    assert_eq!(
                        local.source_position(pos),
                        full.source_position(pos),
                        "rich={pos} seed={seed}"
                    );
                }
                for at in 0..=raw.len() {
                    assert_eq!(
                        local.rich_position(at),
                        full.rich_position(at),
                        "byte={at} seed={seed}"
                    );
                }
                current = local;
            }
        }
    }

    #[test]
    fn mounted_replacements_use_one_history_entry_and_preserve_the_authored_tail() {
        for reverse in [false, true] {
            let case = serde_json::json!({
                "id":format!("core-literal-replace-{reverse}"),
                "source":"first\n\nA‹替换›b\n\nTail __keep__ &amp;\n",
                "final":"first\n\nA字b\n\nTail __keep__ &amp;\n",
                "bom":true, "reverseSelection":reverse, "requiresEdit":true,
                "steps":[{"text":"字","ownUndo":true,"path":"doc/paragraph"}],
            });
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(&case, eol);
            }
        }
    }

    #[test]
    fn markdown_syntax_insert_uses_full_projection() {
        let schema = super::super::manager().schema().clone();
        let current = Projection::parse(&schema, "正文\n\n后段".into()).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(current.doc.clone()))
                .unwrap();
        let mut tr = state.tr();
        tr.insert_text("# ", Some(1), Some(1));
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(project(&current, tr.doc(), step).is_none());
        let (edits, verified) = current
            .transaction_edits_with_projection(tr.doc(), std::slice::from_ref(&tr))
            .unwrap();
        let verified = verified.expect("full projection verified an escaped candidate");
        assert_eq!(edits, vec![(0..0, "\\# ".into())]);
        assert_eq!(verified.doc, *tr.doc());
    }

    #[test]
    fn word_space_matches_full_projection_and_preserves_other_blocks() {
        let schema = super::super::manager().schema().clone();
        for (raw, at) in [
            ("A9b\r\n\r\n- __keep__\r\n- next", 1),
            ("汉😀ab\n\nTail &amp;", "汉😀a".len()),
            ("First\nsecond\n\n[^n]: note", "First\nsec".len()),
        ] {
            let current = Projection::parse(&schema, raw.into()).unwrap();
            let pos = current.rich_position(at).unwrap();
            let state = EditorState::create(
                EditorStateConfig::new(schema.clone()).doc(current.doc.clone()),
            )
            .unwrap();
            let mut tr = state.tr();
            tr.insert_text(" ", Some(pos), Some(pos));
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            let (edit, updated) = project(&current, tr.doc(), step).expect("interior word space");
            assert_eq!(edit, (at..at, " ".into()));
            let mut expected = raw.to_owned();
            expected.insert(at, ' ');
            let full = Projection::parse(&schema, expected.clone()).unwrap();
            assert_eq!(updated.source, expected);
            assert_eq!(updated.doc, full.doc);
            assert_eq!(updated.source_position(pos + 1), Some(at + 1));
            for byte in 0..=expected.len() {
                if expected.is_char_boundary(byte) {
                    assert_eq!(updated.rich_position(byte), full.rich_position(byte));
                }
            }
        }
    }

    #[test]
    fn non_word_spaces_keep_the_general_projection_path() {
        let schema = super::super::manager().schema().clone();
        for (raw, at, text) in [
            ("abc", 0, " "),
            ("abc", 3, " "),
            ("a b", 1, " "),
            ("a b", 2, " "),
            ("ab", 1, "  "),
            ("ab", 1, "a b"),
            ("ab", 1, "\u{a0}"),
            ("a\nb", 1, " "),
            ("a\nb", 2, " "),
            ("a🙂b", 1, " "),
            ("甲乙", "甲".len(), " "),
            ("का", "क".len(), " "),
            ("a\u{200d}b", 1, " "),
            ("a/b", 1, " "),
            ("a\\b", 1, " "),
            ("ab __c__", 1, " "),
            ("- abc", 3, " "),
            ("# abc", 3, " "),
        ] {
            let current = Projection::parse(&schema, raw.into()).unwrap();
            let Some(pos) = current.rich_position(at) else {
                // A soft break need not have a reversible cursor on both edges.
                assert!(raw.contains('\n'));
                continue;
            };
            let state = EditorState::create(
                EditorStateConfig::new(schema.clone()).doc(current.doc.clone()),
            )
            .unwrap();
            let mut tr = state.tr();
            tr.insert_text(text, Some(pos), Some(pos));
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            assert!(
                project(&current, tr.doc(), step).is_none(),
                "{raw:?} at {at} + {text:?}"
            );
        }
    }
}
