//! Bind visible text to parser-owned source spans, including escapes/entities.
//! Text identity comes from AST order, never from a substring search.
use markdown::mdast;
use nsh_base::rich_editor::model::Node;
use std::ops::Range;

pub(super) use texzi_markdown::mapping::Unit;
use texzi_markdown::mapping::{DecodedLeaf, SharedUnits, bind_text, bind_verbatim_prose};

#[cfg(test)]
thread_local! {
    pub(super) static VERBATIM_UNITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Default)]
pub(super) struct TextMap {
    pub units: SharedUnits,
    pub(super) inline_start: usize,
    pub(super) wiki: Vec<super::wiki_projection::VisibleWiki>,
}

fn prose(text: &mdast::Text, source: &str) -> Option<DecodedLeaf> {
    let at = text.position.as_ref()?;
    let mut start = at.start.offset;
    // markdown 1.0 starts a new Text at CharacterEscapeValue, after its
    // backslash. Interior escapes are already in the span. Recover exactly
    // the missing marker, then verify the entire decoded leaf as usual.
    if start > 0
        && source.as_bytes().get(start - 1) == Some(&b'\\')
        && source
            .as_bytes()
            .get(start)
            .is_some_and(u8::is_ascii_punctuation)
        && source.as_bytes().get(start) == text.value.as_bytes().first()
    {
        start -= 1;
    }
    let raw = source.get(start..at.end.offset)?;
    // An address keeps its escapes and entities as they are written. Where the
    // text is the source itself, nothing was decoded.
    if raw == text.value {
        return DecodedLeaf::literal(raw, start);
    }
    DecodedLeaf::prose(raw, &text.value, start)
}

/// Source and rendered byte boundaries for unescaped syntax within one text leaf.
pub(super) fn text_units(
    text: &mdast::Text,
    source: &str,
) -> Option<Vec<(Range<usize>, Range<usize>)>> {
    prose(text, source).map(DecodedLeaf::into_byte_units)
}

fn atoms(
    node: &mdast::Node,
    source: &str,
    out: &mut Vec<DecodedLeaf>,
    in_table_cell: bool,
) -> Option<()> {
    let p = node.position();
    let atom = match node {
        mdast::Node::InlineMath(m) if super::equations::inline_latex(source, m).is_none() => {
            let p = p?;
            let raw = source.get(p.start.offset..p.end.offset)?;
            Some(DecodedLeaf::literal(raw, p.start.offset)?)
        }
        mdast::Node::Text(t) => Some(prose(t, source)?),
        mdast::Node::InlineCode(c) => {
            let p = p?;
            Some(DecodedLeaf::inline_code(
                source.get(p.start.offset..p.end.offset)?,
                &c.value,
                p.start.offset,
                in_table_cell,
            )?)
        }
        mdast::Node::Code(c) => {
            let p = p?;
            let indent = super::top_level_fence_indent(source, p.start.offset);
            Some(DecodedLeaf::block_code(
                source.get(p.start.offset..p.end.offset)?,
                &c.value,
                p.start.offset,
                indent,
            )?)
        }
        // Images and hard breaks have rich node positions but no text leaf.
        mdast::Node::Image(_) | mdast::Node::Break(_) => None,
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    atoms(
                        child,
                        source,
                        out,
                        in_table_cell || matches!(node, mdast::Node::TableCell(_)),
                    )?;
                }
            }
            None
        }
    };
    if let Some(atom) = atom {
        out.push(atom);
    }
    Some(())
}

/// Whether a node has a place of its own, but no text.
fn is_object(node: &Node) -> bool {
    matches!(
        node.ty().name(),
        "image"
            | "hardBreak"
            | super::table_inline::NODE
            | super::equations::NODE
            | super::footnotes::NODE
    )
}

fn verbatim_paragraph(
    node: &Node,
    ast: &mdast::Node,
    source: &str,
    span: &Range<usize>,
) -> Option<Vec<Unit>> {
    let mdast::Node::Paragraph(paragraph) = ast else {
        return None;
    };
    let [mdast::Node::Text(text)] = paragraph.children.as_slice() else {
        return None;
    };
    if node.ty().name() != "paragraph" || node.child_count() != 1 {
        return None;
    }
    let run = node.child(0);
    if !run.is_text() || !run.marks().is_empty() {
        return None;
    }
    let pos = text.position.as_ref()?;
    if pos.start.offset < span.start || pos.end.offset > span.end {
        return None;
    }
    // Exactly one direct child: the paragraph opens at 0, text starts at 1.
    bind_verbatim_prose(
        source,
        pos.start.offset..pos.end.offset,
        &text.value,
        (1, run.text()?),
    )
}

impl TextMap {
    /// The units of the texts, and those of the objects.
    pub(super) fn parts(&self) -> (&[Unit], &[Unit]) {
        self.units.split_at(self.inline_start)
    }

    /// Whether all objects of a block have their place. One that has none in
    /// the source leaves all of them without.
    pub(super) fn has_objects_of(&self, node: &Node) -> bool {
        let mut count = usize::from(is_object(node));
        node.descendants(&mut |node, _, _, _| {
            count += usize::from(is_object(node));
            true
        });
        count == self.parts().1.len()
    }

    pub(super) fn shift_source(&mut self, bytes: usize) {
        self.shift_source_between(0, bytes)
            .expect("source spans fit in the containing document");
    }

    pub(super) fn shift_source_between(&mut self, old: usize, new: usize) -> Option<()> {
        if old == new {
            return Some(());
        }
        let shift = |s: &Range<usize>| texzi_markdown::mapping::shifted_range(s, old, new);
        // The unit buffer checks its cached extrema. Wiki target and label
        // offsets are link-local; only the authored range moves.
        for hit in &self.wiki {
            shift(&hit.link.source)?;
        }
        self.units.shift_source_between(old, new)?;
        for hit in &mut self.wiki {
            hit.link.source = shift(&hit.link.source)?;
        }
        Some(())
    }

    pub fn build(
        node: &Node,
        ast: &mdast::Node,
        source: &str,
        opaque: bool,
        span: Range<usize>,
        has_underline: bool,
    ) -> Self {
        let mut parsed = Vec::new();
        let mut units = if !opaque
            && !has_underline
            && let Some(units) = verbatim_paragraph(node, ast, source, &span)
        {
            #[cfg(test)]
            VERBATIM_UNITS.set(VERBATIM_UNITS.get() + units.len());
            units
        } else {
            if opaque {
                let raw = &source[span.clone()];
                if let Some(atom) = DecodedLeaf::literal(raw, span.start) {
                    parsed.push(atom);
                }
            } else if atoms(ast, source, &mut parsed, false).is_none() {
                return Self::default();
            }
            let mut leaves = Vec::new();
            node.descendants(&mut |n, at, _, _| {
                if let Some(text) = n.text() {
                    leaves.push((at + 1, text.to_owned()));
                }
                true
            });
            let Some(units) = bind_text(&leaves, parsed) else {
                return Self::default();
            };
            units
        };
        fn inline_atoms(
            node: &mdast::Node,
            source: &str,
            in_table_cell: bool,
            has_underline: bool,
            out: &mut Vec<(&'static str, Range<usize>)>,
        ) {
            let kind = match node {
                mdast::Node::Image(_) | mdast::Node::ImageReference(_) => Some("image"),
                mdast::Node::Break(_) => Some("hardBreak"),
                mdast::Node::Html(h)
                    if has_underline && matches!(h.value.as_str(), "<u>" | "</u>") =>
                {
                    None
                }
                mdast::Node::Math(_) => Some(super::equations::NODE),
                mdast::Node::InlineMath(m)
                    if super::equations::inline_latex(source, m).is_none() =>
                {
                    None
                }
                _ => super::table_inline::node_name(node, in_table_cell),
            };
            if let (Some(kind), Some(p)) = (kind, node.position()) {
                out.push((kind, p.start.offset..p.end.offset));
            }
            if let Some(children) = node.children() {
                for child in children {
                    inline_atoms(
                        child,
                        source,
                        in_table_cell || matches!(node, mdast::Node::TableCell(_)),
                        has_underline,
                        out,
                    );
                }
            }
        }
        // A bare quote marker owns no text span. Its editable paragraph has
        // one caret, immediately after the authored quote prefix.
        if !opaque
            && matches!(ast, mdast::Node::Blockquote(q) if q.children.is_empty())
            && node.ty().name() == "blockquote"
            && node.child_count() == 1
            && let Some(span) = ast.position()
            && source
                .get(span.start.offset..span.end.offset)
                .is_some_and(|line| line.trim_matches([' ', '\t']) == ">")
        {
            let byte = span.end.offset;
            units.push(Unit {
                rich: 2..2,
                source: byte..byte,
            });
        }
        if !opaque && node.ty().name() == "blockquote" {
            super::quote_edges::map(node, &span, &source[span.clone()], &mut units);
            // One more open node than a bare quote. Only this explicitly
            // authored nested prefix owns the inner empty paragraph.
            if source.get(span.clone()) == Some("> > ")
                && node.child_count() == 1
                && node.child(0).ty().name() == "blockquote"
                && node.child(0).child_count() == 1
                && node.child(0).child(0).ty().name() == "paragraph"
                && node.child(0).child(0).content().size() == 0
            {
                units.push(Unit {
                    rich: 3..3,
                    source: span.end..span.end,
                });
            }
        }
        let inline_start = units.len();
        if !opaque {
            let mut ast_atoms = Vec::new();
            inline_atoms(ast, source, false, has_underline, &mut ast_atoms);
            let mut rich_atoms = Vec::new();
            node.descendants(&mut |n, at, _, _| {
                if is_object(n) {
                    rich_atoms.push((n.ty().name().to_owned(), at + 1..at + 1 + n.node_size()));
                }
                true
            });
            if ast_atoms.len() == rich_atoms.len()
                && ast_atoms.iter().zip(&rich_atoms).all(|(a, z)| a.0 == z.0)
            {
                units.extend(
                    ast_atoms
                        .into_iter()
                        .zip(rich_atoms)
                        .map(|((_, source), (_, rich))| Unit { rich, source }),
                );
            }
        }
        Self {
            units: units.into(),
            inline_start,
            wiki: Vec::new(),
        }
    }

    pub fn source_positions(&self, rich: usize) -> Vec<usize> {
        self.units
            .to_source(self.inline_start, rich)
            .into_candidates()
    }

    pub(super) fn unit_at(&self, rich: usize) -> Option<Unit> {
        self.units.unit_at(self.inline_start, rich)
    }

    pub(super) fn rich_span_of_source(&self, source: &Range<usize>) -> Option<Range<usize>> {
        self.units.covered_rich_span(self.inline_start, source)
    }

    pub fn rich_position(&self, source: usize) -> Option<usize> {
        self.units
            .to_rich(self.inline_start, source)
            .sole_boundary()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        editor_owner::NativeView,
        rich_owner::ModeGate,
        rich_projection::{Projection, manager},
    };
    use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};
    use nsh_core::prelude::*;

    #[test]
    fn verbatim_binding_requires_a_single_literal_run_and_keeps_absolute_bytes() {
        let schema = manager().schema().clone();
        let line = "甲𠀀 e\u{301} | emoji 👩‍💻";
        let prefix = "# 头\r\n\r\n";
        let raw = format!("{prefix}{line}  \r\n\r\nTail __keep__ &amp;");
        let before = super::VERBATIM_UNITS.get();
        let p = Projection::parse(&schema, raw).unwrap();
        assert_eq!(super::VERBATIM_UNITS.get() - before, line.chars().count());
        let leaf = super::DecodedLeaf::prose(line, line, prefix.len()).unwrap();
        let decoded = super::bind_text(&[(1, line)], vec![leaf]).unwrap();
        assert_eq!(&p.blocks[1].text_map.units[..], &decoded[..]);

        for other in [
            "\\*escaped",
            "a &amp; b",
            "**bold**",
            "a __b__ c",
            "a\nb",
            "a\\\nb",
            "> quoted",
            "[go](./target)",
            "a `b` c",
            "<u>under</u>",
        ] {
            let before = super::VERBATIM_UNITS.get();
            Projection::parse(&schema, other.to_owned()).unwrap();
            assert_eq!(super::VERBATIM_UNITS.get(), before, "{other:?}");
        }
    }

    /// N01. Opening such a draft ended the program: each of its lines took a
    /// part of the stack.
    #[test]
    fn a_quote_of_many_wrapped_lines_has_a_place_for_each_of_them() {
        const LINES: usize = 20_000;
        let schema = manager().schema().clone();
        for (line, shown) in [("> \\-B\n", "-B"), ("> &lt;B\n", "<B"), ("> B\n", "B")] {
            let raw = format!("> A\n{}> 末", line.repeat(LINES));
            let p = Projection::parse(&schema, raw.clone()).unwrap();
            let text = p.doc.text_content();
            assert_eq!(text, format!("A\n{}末", format!("{shown}\n").repeat(LINES)));
            let units = p.blocks[0].text_map.parts().0;
            assert_eq!(units.len(), text.chars().count(), "{line:?}");
            // The end of the text, and the start of a line in the middle.
            let at = p.rich_position(raw.len()).unwrap();
            assert_eq!(p.source_position(at), Some(raw.len()));
            let middle = "> A\n".len() + line.len() * (LINES / 2) + "> ".len();
            let at = p.rich_position(middle).unwrap();
            assert_eq!(p.source_position(at), Some(middle), "{line:?}");
        }
    }

    #[test]
    fn verbatim_mounted_supplementary_letter_round_trips_with_its_neighbors() {
        let raw = "中甲 e\u{301} 😀 | 文字  \n\nTail __keep__ &amp;\n";
        let case = serde_json::json!({
            "id":"verbatim-supplementary", "source":raw, "caretByte":"中".len(), "bom":true,
            "exactKeySequence":true,
            "steps":[
                {"text":"𠀀","raw":raw.replacen("中甲","中𠀀甲",1),"ownUndo":true,"save":true},
                {"key":"backspace","raw":raw,"ownUndo":true,"save":true}
            ],
            "final":raw
        });
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }

    #[test]
    fn invalid_reference_prefix_stays_editable_next_to_a_real_entity() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let raw = "P&x&amp; &bogus; &#12345678; &#xFFFFFFF; &amp\r\n\r\nQ __keep__\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        let session = gate.session();
        let state = session.state();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            state.doc().child(0).text_content(),
            "P&x& &bogus; &#12345678; &#xFFFFFFF; &amp"
        );
        let p = Projection::parse(state.schema(), raw.into()).unwrap();
        // Source offsets 1..3 are the ordinary "&x". Only 3..8 owns the entity.
        for (at, rich) in [(1, 2), (2, 3), (3, 4), (8, 5)] {
            assert_eq!(p.rich_position(at), Some(rich));
            assert_eq!(p.source_position(rich), Some(at));
        }
        assert_eq!(p.rich_position(4), None);
        for spelling in ["&bogus;", "&#12345678;", "&#xFFFFFFF;", "&amp\r"] {
            let at = raw.find(spelling).unwrap() + 1;
            assert_eq!(
                p.rich_position(at).and_then(|r| p.source_position(r)),
                Some(at)
            );
        }
        let mut tr = state.tr();
        tr.insert_text("Y", Some(3), Some(4));
        session.dispatch(tr).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        let read = || {
            source.inspect(|store, id| {
                let doc = store.view(id).unwrap().doc;
                (
                    store.snapshot(doc).unwrap().body.to_utf8(),
                    store.history_depth(doc).unwrap(),
                )
            })
        };
        assert_eq!(read(), (raw.replacen("&x", "&Y", 1).into_bytes(), (1, 0)));
        gate.shell_history(true).unwrap();
        assert_eq!(read(), (raw.as_bytes().to_vec(), (0, 1)));
    }

    #[test]
    fn rebasing_text_objects_and_wiki_spans_is_atomic_in_both_directions() {
        let manager = manager();
        let p =
            Projection::parse(manager.schema(), "A [[Page|label]] ![alt](p.png)".into()).unwrap();
        let mut map = p.blocks[0].text_map.clone();
        let units = map.units.clone();
        let [wiki] = &map.wiki[..] else {
            panic!("expected an actual projected wiki link")
        };
        let link = wiki.link.source.clone();
        let label = wiki.link.label_source();
        assert!(
            map.inline_start < units.len(),
            "image is mapped as an object"
        );
        assert_eq!(map.shift_source_between(8, 15), Some(()));
        for (before, after) in units.iter().zip(&map.units) {
            assert_eq!(before.rich, after.rich);
            assert_eq!(after.source, before.source.start + 7..before.source.end + 7);
        }
        assert_eq!(map.wiki[0].link.source, link.start + 7..link.end + 7);
        assert_eq!(
            map.wiki[0].link.label_source(),
            label.start + 7..label.end + 7
        );
        assert_eq!(map.shift_source_between(15, 8), Some(()));
        // Both extremes reject the whole batch even if its earliest span fits.
        for (old, new) in [(1, 0), (0, usize::MAX - 1)] {
            assert_eq!(map.shift_source_between(old, new), None);
            assert_eq!(map.units, units);
            assert_eq!(map.wiki[0].link.source, link);
        }
    }

    #[test]
    fn prefix_edits_and_reversals_reuse_the_same_following_block_mapping() {
        use nsh_base::rich_editor::{
            state::{EditorState, EditorStateConfig},
            transform::ReplaceStep,
        };
        let schema = manager().schema().clone();
        let raw = "abcd\n\nB [[Page|label]] ![alt](p.png) 😀";
        let mut current = Projection::parse(&schema, raw.into()).unwrap();
        let original_units = current.blocks[1].text_map.units.clone();
        let mut expected = raw.to_string();
        for (bytes, inserted) in [(1..1, "X"), (2..2, "🙂"), (2..6, ""), (1..2, "")] {
            let from = current.rich_position(bytes.start).unwrap();
            let to = current.rich_position(bytes.end).unwrap();
            let state = EditorState::create(
                EditorStateConfig::new(schema.clone()).doc(current.doc.clone()),
            )
            .unwrap();
            let mut tr = state.tr();
            tr.insert_text(inserted, Some(from), Some(to));
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            let (patch, updated) =
                super::super::plain_insert::project(&current, tr.doc(), step).unwrap();
            assert_eq!(patch, (bytes.clone(), inserted.to_owned()));
            expected.replace_range(bytes, inserted);
            let label = expected.find("label").unwrap();
            assert_eq!(
                updated.blocks[1].text_map.wiki[0].link.label_source(),
                label..label + 5
            );
            let pos = updated.rich_position(label + 2).unwrap();
            assert_eq!(updated.source_position(pos), Some(label + 2));
            assert_eq!(updated.source, expected);
            current = updated;
        }
        assert_eq!(current.source, raw);
        // Comparing on a zero-net shift reads the unshifted allocation directly.
        assert_eq!(
            current.blocks[1].text_map.units.as_ptr(),
            original_units.as_ptr()
        );
    }

    #[test]
    fn long_mixed_paragraph_keeps_utf16_mapping_across_marked_leaves() {
        let manager = manager();
        let prefix = "中a😀".repeat(8192);
        let raw = format!("{prefix} **文😀** &amp; 尾");
        let projection = Projection::parse(manager.schema(), raw.clone()).unwrap();

        let marked_byte = prefix.len() + " **".len();
        let marked_position = 1 + 8192 * 4 + 1;
        assert_eq!(projection.rich_position(marked_byte), Some(marked_position));
        assert_eq!(
            projection.source_position(marked_position + 1),
            Some(marked_byte + "文".len())
        );
        let entity = raw.find("&amp;").unwrap();
        let rich = projection.rich_position(entity).unwrap();
        assert_eq!(projection.source_position(rich + 1), Some(entity + 5));
        assert_eq!(projection.rich_position(entity + 2), None);
    }

    #[test]
    fn gfm_code_cell_escaped_pipe_has_fixed_source_and_utf16_boundaries() {
        let manager = manager();
        let raw = "| h | v |\n| --- | --- |\n| `a\\|b` | x |";
        let p = Projection::parse(manager.schema(), raw.into()).unwrap();
        assert_eq!(p.doc.child(0).ty().name(), "table");
        assert_eq!(p.doc.child(0).child(1).child(0).text_content(), "a|b");
        // Fixed byte positions, independent of the source mapper: third line
        // starts at byte 24, code content at 27, and \| owns bytes 28..30.
        assert_eq!(raw.get(27..31), Some("a\\|b"));
        for (source, rich) in [
            (2, 4),
            (6, 9),
            (27, 16),
            (28, 17),
            (30, 18),
            (31, 19),
            (35, 23),
        ] {
            assert_eq!(p.rich_position(source), Some(rich), "source {source}");
            assert_eq!(p.source_position(rich), Some(source), "rich {rich}");
        }
        assert_eq!(
            p.rich_position(29),
            None,
            "no invented boundary inside the source escape"
        );
    }

    #[test]
    fn ordinary_code_keeps_backslash_pipe_and_table_code_keeps_other_literal_escapes() {
        let manager = manager();
        let ordinary = Projection::parse(manager.schema(), "`a\\|b`".into()).unwrap();
        assert_eq!(ordinary.doc.child(0).text_content(), "a\\|b");
        for (source, rich) in [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5)] {
            assert_eq!(ordinary.rich_position(source), Some(rich));
            assert_eq!(ordinary.source_position(rich), Some(source));
        }
        let raw = "| h |\n| --- |\n| `a\\|b &amp; \\*x\\*` |";
        let table = Projection::parse(manager.schema(), raw.into()).unwrap();
        assert_eq!(
            table.doc.child(0).child(1).child(0).text_content(),
            "a|b &amp; \\*x\\*"
        );
        let literal_amp = raw.find("&amp;").unwrap();
        let pos = table.rich_position(literal_amp).unwrap();
        assert_eq!(
            table.source_position(pos + 1),
            Some(literal_amp + 1),
            "entity spelling remains literal in code"
        );
        let literal_slash = raw.find("\\*x").unwrap();
        let pos = table.rich_position(literal_slash).unwrap();
        assert_eq!(
            table.source_position(pos + 1),
            Some(literal_slash + 1),
            "only a table pipe loses its escape"
        );
    }

    #[test]
    fn owner_gfm_code_cell_edit_patches_escape_only_and_shared_undo_restores_raw_eols() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let raw = "| h | v |\r\n| --- | --- |\n| `a\\|b` | x |\r\n\r\n<custom>keep</custom>\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        let before =
            source.inspect(|store, id| store.snapshot(store.view(id).unwrap().doc).unwrap().token);
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let session = gate.session();
        let state = session.state();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), 17, Some(18)));
        session.dispatch(select).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        let mut tr = session.state().tr();
        tr.insert_text("/", Some(17), Some(18));
        session.dispatch(tr).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        let expected = raw.replacen("\\|", "/", 1);
        source.inspect(|store, id| {
            let doc = store.view(id).unwrap().doc;
            let snapshot = store.snapshot(doc).unwrap();
            assert_eq!(snapshot.body.to_utf8(), expected.as_bytes());
            assert_eq!(store.history_depth(doc).unwrap(), (1, 0));
            assert!(store.dirty(doc).unwrap());
            let retained: usize = snapshot
                .body
                .origins()
                .into_iter()
                .filter_map(|(_, origin)| origin.map(|origin| origin.raw.len()))
                .sum();
            assert_eq!(
                retained,
                raw.len() - 2,
                "every byte outside the replaced \\| keeps its original provenance"
            );
        });
        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        gate.shell_history(true).unwrap();
        source.inspect(|store, id| {
            let doc = store.view(id).unwrap().doc;
            let snapshot = store.snapshot(doc).unwrap();
            assert_eq!(snapshot.body.to_utf8(), raw.as_bytes());
            assert_eq!(snapshot.token, before);
            assert!(!store.dirty(doc).unwrap());
            assert_eq!(store.history_depth(doc).unwrap(), (0, 1));
        });
        gate.shell_history(false).unwrap();
        assert_eq!(
            source.inspect(|store, id| store
                .snapshot(store.view(id).unwrap().doc)
                .unwrap()
                .body
                .to_utf8()),
            expected.as_bytes()
        );
    }
}
