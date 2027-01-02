//! A simple footnote definition is editable text, including its own label.
//! The parser's byte spans stay in the authored document throughout.
use markdown::{mdast, unist::Position};
use nsh_base::rich_editor::model::Node;

pub(super) const NODE: &str = "footnoteReference";

/// Recognize the same candidate spans in a live transaction and on import.
/// A reference in plain paragraph text only binds to an exact destination.
pub(super) fn recognize_unresolved(node: &mut mdast::Node, source: &str) {
    if matches!(
        node,
        mdast::Node::Link(_) | mdast::Node::LinkReference(_) | mdast::Node::FootnoteDefinition(_)
    ) {
        return;
    }
    let Some(children) = node.children_mut() else {
        return;
    };
    let mut index = 0;
    while index < children.len() {
        let count = match &mut children[index] {
            mdast::Node::Text(text) if text.value.contains("[^") => {
                if let Some(split) = split_unresolved(text, source) {
                    let count = split.len();
                    children.splice(index..=index, split);
                    count
                } else {
                    1
                }
            }
            child => {
                recognize_unresolved(child, source);
                1
            }
        };
        index += count;
    }
}

fn split_unresolved(text: &mdast::Text, source: &str) -> Option<Vec<mdast::Node>> {
    use markdown::unist::Point;
    let span = text.position.as_ref()?;
    let units = super::text_map::text_units(text, source)?;
    let raw = source.get(span.start.offset..span.end.offset)?;
    let mut parts = Vec::new();
    let mut prev = 0;
    let mut last_point = span.start.clone();
    // Walk the source forward even for a long paragraph containing many notes.
    let point = |from: &Point, to: usize| {
        let tail = &source[from.offset..to];
        let lines = tail.bytes().filter(|b| *b == b'\n').count();
        let column = tail
            .rsplit_once('\n')
            .map_or(from.column + tail.len(), |(_, last)| 1 + last.len());
        Point::new(from.line + lines, column, to)
    };
    for (start, _) in raw.match_indices("[^") {
        let tail = &raw[start + 2..];
        let Some(end) =
            tail.find(|c: char| c == ']' || c == '[' || c == '^' || c == '\\' || c.is_whitespace())
        else {
            break;
        };
        if !tail[end..].starts_with(']') {
            continue;
        }
        let token_end = start + 3 + end;
        let Some((id, _)) = texzi_markdown::footnote::reference(&raw[start..token_end]) else {
            continue;
        };
        let absolute = span.start.offset + start;
        let index = units.partition_point(|(_, r)| r.start < absolute);
        let Some((display, original)) = units.get(index) else {
            continue;
        };
        if original.start != absolute
            || original.len() != 1
            || text.value[..display.start].ends_with('!')
            || raw[token_end..].starts_with('(')
            || start == 0 && raw[token_end..].starts_with(':')
        {
            continue;
        }
        let visible_end = display.start + token_end - start;
        if text.value.get(display.start..visible_end) != Some(&raw[start..token_end]) {
            continue;
        }
        let begin = point(&last_point, absolute);
        if prev < display.start {
            parts.push(mdast::Node::Text(mdast::Text {
                value: text.value[prev..display.start].to_owned(),
                position: Some(Position {
                    start: last_point.clone(),
                    end: begin.clone(),
                }),
            }));
        }
        let end = point(&begin, span.start.offset + token_end);
        parts.push(mdast::Node::FootnoteReference(mdast::FootnoteReference {
            label: Some(id.to_owned()),
            identifier: id.to_lowercase(),
            position: Some(Position {
                start: begin,
                end: end.clone(),
            }),
        }));
        prev = visible_end;
        last_point = end;
    }
    if parts.is_empty() {
        return None;
    }
    if prev < text.value.len() {
        parts.push(mdast::Node::Text(mdast::Text {
            value: text.value[prev..].to_owned(),
            position: Some(Position {
                start: last_point,
                end: span.end.clone(),
            }),
        }));
    }
    Some(parts)
}

/// Expose the label line and any continuation blocks in the same source
/// coordinates. In particular the indentation of a later paragraph remains
/// owned by the file, outside that paragraph's editable text.
pub(super) fn expose_definitions(tree: &mut mdast::Node, source: &str) {
    let Some(children) = tree.children_mut() else {
        return;
    };
    let mut index = 0;
    while index < children.len() {
        let mdast::Node::FootnoteDefinition(def) = &children[index] else {
            index += 1;
            continue;
        };
        if let Some(parts) = definition_blocks(def, source) {
            let count = parts.len();
            children.splice(index..=index, parts);
            index += count;
        } else {
            index += 1;
        }
    }
}

fn definition_blocks(def: &mdast::FootnoteDefinition, source: &str) -> Option<Vec<mdast::Node>> {
    let start = &def.position.as_ref()?.start;
    let raw = source.get(start.offset..def.position.as_ref()?.end.offset)?;
    let (_, label_len) = texzi_markdown::footnote::reference(raw)?;
    raw.get(label_len..)?.strip_prefix(':')?;
    let first_line = raw.split(['\r', '\n']).next()?;
    let mut children = def.children.iter();
    let mut prefix_end = start.clone();
    let mut inline = Vec::new();
    let paragraph_end;
    if let Some(mdast::Node::Paragraph(body)) = def.children.first()
        && let Some(first) = body.children.first().and_then(mdast::Node::position)
        && first.start.line == start.line
    {
        prefix_end = first.start.clone();
        inline.extend(body.children.iter().cloned());
        paragraph_end = body.position.as_ref()?.end.clone();
        children.next();
    } else {
        // Non-paragraph content on this same line has no independent label
        // span. Keep the original protected block if it cannot be separated.
        if !first_line
            .get(label_len + 1..)?
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t'))
        {
            return None;
        }
        prefix_end.offset += first_line.len();
        prefix_end.column += first_line.len();
        paragraph_end = prefix_end.clone();
    }
    let prefix = source.get(start.offset..prefix_end.offset)?;
    if !prefix
        .get(label_len + 1..)?
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'))
    {
        return None;
    }
    inline.insert(
        0,
        mdast::Node::Text(mdast::Text {
            value: prefix.to_owned(),
            position: Some(Position {
                start: start.clone(),
                end: prefix_end,
            }),
        }),
    );
    let first = mdast::Node::Paragraph(mdast::Paragraph {
        children: inline,
        position: Some(Position {
            start: start.clone(),
            end: paragraph_end,
        }),
    });
    Some(std::iter::once(first).chain(children.cloned()).collect())
}

pub(crate) fn id_of_reference(node: &Node) -> Option<&str> {
    if node.ty().name() != NODE {
        return None;
    }
    let raw = node.attrs().get("source")?.as_str()?;
    let (id, len) = texzi_markdown::footnote::reference(raw)?;
    (len == raw.len()).then_some(id)
}

/// A missing or differently cased definition must not turn an editable
/// spelling into one atomic Backspace target when the document is reopened.
/// Use only exposed top-level paragraphs, as in footnote_destination. Leave
/// container and marked inline content to their own importers.
pub(super) fn unbound_in_paragraphs(tree: &mdast::Node, source: &str) -> Vec<usize> {
    let Some(children) = tree.children() else {
        return Vec::new();
    };
    let paragraphs = children.iter().filter_map(|child| match child {
        mdast::Node::Paragraph(p) => Some(p),
        _ => None,
    });
    let definitions = paragraphs
        .clone()
        .filter_map(|p| {
            let span = p.position.as_ref()?;
            texzi_markdown::footnote::definition(source.get(span.start.offset..span.end.offset)?)
        })
        .collect::<std::collections::HashSet<_>>();
    paragraphs
        .flat_map(|p| &p.children)
        .filter_map(|child| {
            let mdast::Node::FootnoteReference(note) = child else {
                return None;
            };
            let span = note.position.as_ref()?;
            let raw = source.get(span.start.offset..span.end.offset)?;
            let (id, len) = texzi_markdown::footnote::reference(raw)?;
            (len == raw.len() && !definitions.contains(id)).then_some(span.start.offset)
        })
        .collect()
}

pub(super) fn keep_literal(node: &mut mdast::Node, source: &str, starts: &[usize]) {
    if let mdast::Node::FootnoteReference(r) = node
        && let Some(span) = &r.position
        && starts.binary_search(&span.start.offset).is_ok()
        && let Some(raw) = source.get(span.start.offset..span.end.offset)
    {
        *node = mdast::Node::Text(mdast::Text {
            value: raw.to_owned(),
            position: Some(span.clone()),
        });
    } else if let Some(children) = node.children_mut() {
        for child in children {
            keep_literal(child, source, starts);
        }
    }
}

impl super::Projection {
    /// Match the actual input steps before normalizing the display. Typing
    /// creates text, while deleting a definition leaves the old atoms in
    /// place. The owner verifies both transitions before committing any bytes.
    pub(crate) fn parse_live(next: &Node, raw: String) -> Result<Self, String> {
        #[cfg(test)]
        super::FULL_PARSE_COUNT.set(super::FULL_PARSE_COUNT.get() + 1);
        let parsed = Self::parse_notes(next.ty().schema(), raw, Vec::new(), true, None, true)?;
        if &parsed.doc == next || !parsed.source.contains("[^") {
            return Ok(parsed);
        }
        let mut literal = Vec::new();
        let mut base = 0;
        let mut shift = 0;
        let size = next.content().size();
        for block in &parsed.blocks {
            block.node.descendants(&mut |n, position, _, _| {
                if id_of_reference(n).is_none() {
                    return true;
                }
                let local = position + 1;
                let at = base + local + shift;
                if at >= size || next.node_at(at).as_ref() == Some(n) {
                    return false;
                }
                let Some(unit) = block.text_map.unit_at(local) else {
                    return false;
                };
                let spelling = &parsed.source[unit.source.clone()];
                let len = spelling.encode_utf16().count();
                if at + len <= size && next.text_between(at, at + len, None, None) == spelling {
                    literal.push(unit.source.start);
                    shift += len - 1;
                }
                false
            });
            base += block.node.node_size();
        }
        if literal.is_empty() {
            return Ok(parsed);
        }
        Self::parse_notes(next.ty().schema(), parsed.source, literal, true, None, true)
    }

    /// Source-driven commands (for example a link properties form) construct
    /// the next model themselves. Carry the live spelling only for complete,
    /// untouched note tokens at their mapped offsets.
    pub(super) fn reparse_edits(
        &self,
        source: String,
        edits: &[super::SourceEdit],
    ) -> Result<Self, String> {
        let mut starts = Vec::new();
        let mut edits = edits.iter().peekable();
        let mut shift = 0isize;
        for &start in &self.literal_footnotes {
            while let Some((range, replacement)) = edits.next_if(|(range, _)| range.end <= start) {
                shift += replacement.len() as isize - range.len() as isize;
            }
            let Some((_, len)) = texzi_markdown::footnote::reference(&self.source[start..]) else {
                continue;
            };
            if edits
                .peek()
                .is_some_and(|(range, _)| range.start < start + len)
            {
                continue;
            }
            if let Some(mapped) = start.checked_add_signed(shift)
                && source.get(mapped..mapped + len) == self.source.get(start..start + len)
            {
                starts.push(mapped);
            }
        }
        Self::parse_with_literal_notes(self.doc.ty().schema(), source, starts)
    }
    /// Match Quiet's first definition in reading order, with exact ID spelling.
    /// A code example containing the same characters is never a destination.
    pub(crate) fn footnote_destination(&self, id: &str) -> Option<usize> {
        self.footnote_index
            .get_or_init(|| {
                // The projection, including literal footnotes and block sizes,
                // supplies the positions. Never share them across projections.
                let mut base = 0;
                texzi_markdown::references::FootnoteIndex::from_paragraphs(
                    self.blocks.iter().filter_map(|block| {
                        let at = base + 1;
                        base += block.node.node_size();
                        if block.node.ty().name() != "paragraph" {
                            return None;
                        }
                        texzi_markdown::footnote::definition(&self.source[block.source.clone()])
                            .map(|label| (label, at))
                    }),
                )
            })
            .destination(id)
    }
}

#[cfg(all(test, windows))]
pub(crate) mod tests {
    use super::*;
    use crate::quiet_input_tests::run_case;
    use serde_json::json;

    pub(crate) fn typed_and_reopened(
        saved: &serde_json::Value,
        spelling: &str,
        count: usize,
    ) -> bool {
        let Some((id, len)) = texzi_markdown::footnote::reference(spelling) else {
            return false;
        };
        let schema = super::super::manager();
        let saved_source = saved["raw"].as_str().unwrap().to_owned();
        let p = super::super::Projection::parse(schema.schema(), saved_source).unwrap();
        if count == 0 || len != spelling.len() || p.footnote_destination(id).is_some() {
            return false;
        }
        // No normalization of the fresh model is permitted. Pending notes
        // have to be editable text in both states, at actual mapped spans.
        saved["model"] == saved["reopened"]
            && saved["model"] == p.doc.to_json()
            && p.literal_footnotes
                .iter()
                .filter(|&&start| {
                    p.source[start..].starts_with(spelling)
                        && p.rich_position(start)
                            .zip(p.rich_position(start + len))
                            .is_some_and(|(a, b)| {
                                b == a + spelling.encode_utf16().count()
                                    && p.doc.text_between(a, b, None, None) == spelling
                            })
                })
                .count()
                == count
    }
    #[test]
    fn existing_reference_and_marked_definition_keep_their_authored_source() {
        let raw = "ref[^QA] &amp; \u{732b}\n\n[^QA]:  *alpha* &amp; beta\n\nQA-tail";
        let manager = super::super::manager();
        let p = super::super::Projection::parse(manager.schema(), raw.to_owned()).unwrap();
        let mut refs = Vec::new();
        p.doc.descendants(&mut |node, _, _, _| {
            if let Some(id) = id_of_reference(node) {
                refs.push(id.to_owned());
            }
            true
        });
        assert_eq!(refs, ["QA"]);
        let pos = p.footnote_destination("QA").unwrap();
        assert_eq!(p.source_position(pos), raw.find("[^QA]:"));
        assert!(p.footnote_destination("qa").is_none());
        assert_eq!(p.blocks[1].node.text_content(), "[^QA]:  alpha & beta");
        assert!(!p.blocks[1].opaque);
        let from = raw.find("beta").unwrap();
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"MD16-footnote","source":raw,"caretByte":from,"endByte":from+4,
                "steps":[{"text":"\u{4e2d}","ownUndo":true}],
                "final":raw.replace("beta","\u{4e2d}")}),
                eol,
            );
        }
    }

    #[test]
    fn only_literal_missing_references_become_notes_on_open() {
        let raw =
            "A &amp; [^first] with \\[^escaped] and `[^orphan]`, plus [^last] and [^ unfinished"
                .to_owned();
        let m = super::super::manager();
        // The importer still recognizes these two genuine spans (and no
        // escaped or code spelling) before resolving their editability.
        let recognized = super::super::Projection::parse_notes(
            m.schema(),
            raw.clone(),
            Vec::new(),
            true,
            None,
            true,
        )
        .unwrap();
        let mut ids = Vec::new();
        recognized.doc.descendants(&mut |n, _, _, _| {
            if let Some(id) = id_of_reference(n) {
                ids.push(id.to_owned());
            }
            true
        });
        assert_eq!(ids, ["first", "last"]);
        let p = super::super::Projection::parse(m.schema(), raw.clone()).unwrap();
        assert_eq!(recognized.unbound_atoms, p.literal_footnotes);
        assert_eq!(
            p.literal_footnotes,
            [raw.find("[^first]").unwrap(), raw.find("[^last]").unwrap()]
        );
        assert!(p.doc.text_content().contains("[^first]"));
        assert!(p.doc.text_content().contains("[^last]"));
        assert!(p.footnote_destination("first").is_none());
        assert!(p.doc.text_content().contains("[^escaped]"));
        assert!(p.doc.text_content().contains("[^orphan]"));
        assert_eq!(p.source, raw);
    }

    #[test]
    fn completing_a_defined_note_matches_its_saved_model_and_history() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("footnotes/defined.json")).unwrap();
        for case in &cases {
            if case["originalDisk"].is_string() {
                run_case(case, "mixed");
            } else {
                for eol in ["\n", "\r\n"] {
                    run_case(case, eol);
                }
            }
        }
    }

    #[test]
    fn typing_the_definition_later_resolves_matching_notes_in_the_same_history_entry() {
        for (start, typed, id, matches, target) in [
            ("", "AB[^1]", "1", 1, 8),
            ("A", "[^q]B[^q]", "q", 2, 9),
            ("前𠀀", "[^甲]", "甲", 1, 9),
        ] {
            let token = format!("[^{id}]");
            let mut steps: Vec<_> = typed.chars().map(|c| json!({"text": c})).collect();
            steps.extend([json!({"key":"enter"}), json!({"key":"enter"})]);
            steps.extend(token.chars().map(|c| json!({"text": c})));
            steps.extend([
                json!({"text":":","selection":[target+5,target+5],"save":true}),
                json!({"text":" "}),
                json!({"text":"C"}),
                json!({"text":"D","save":true}),
                json!({"footnote":id,"selection":[target,target],"offset":0,"unpublished":true}),
            ]);
            let mut pending = json!({});
            for op in ["undo", "redo"] {
                for depth in 1..=3 {
                    pending[format!("{op}-{depth}")] = json!({"token":token, "count":matches});
                }
            }
            // Empty documents use the Windows default EOL. The seeded
            // documents retain their BOM, EOL and unrelated final paragraph.
            let suffix = if start.is_empty() {
                ""
            } else {
                "\n\n__尾__ &amp;\n"
            };
            let case = json!({
                "id":format!("late-note-{id}"), "source":format!("{start}|{suffix}"),
                "steps":steps, "requiresEdit":true, "pendingNotes":pending, "bom":!start.is_empty(),
                // #256: the second Enter adds a single line.
                "final":format!("{start}{typed}\n\n\n{token}: CD{suffix}"),
            });
            run_case(&case, "\r\n");
            if !start.is_empty() {
                run_case(&case, "\n");
            }
            let existing = json!({
                "id":format!("authored-note-{id}"),"source":format!("{start}{typed}\n\n\n\n{token}:&#32;C|{suffix}"),
                "bom":true, "requiresEdit":true,
                "steps":[{"text":"D","save":true,"ownUndo":true},
                    {"footnote":id,"selection":[target,target],"offset":0,"unpublished":true}],
                "final":format!("{start}{typed}\n\n\n\n{token}:&#32;CD{suffix}"),
            });
            for eol in ["\n", "\r\n"] {
                run_case(&existing, eol);
            }
        }
    }

    #[test]
    fn removing_a_definition_invalidates_the_jump_without_removing_the_reference() {
        let raw = "AB[^1]\n\n‹[^1]: CD›\n\nTail __keep__\n";
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":"note-remove-target","source":raw,"bom":true,"requiresEdit":true,
                    "steps":[
                        {"key":"delete","ownUndo":true,"selection":[9,9],"save":true},
                        {"footnote":"1","selection":[9,9],"unpublished":true},
                        {"undo":true}, {"footnote":"1","selection":[6,6],"offset":0,"unpublished":true},
                        {"undo":false}, {"footnote":"1","selection":[9,9],"unpublished":true}
                    ],
                    "final":"AB[^1]\n\n\n\nTail __keep__\n"
                }),
                eol,
            );
        }
    }

    #[test]
    fn typing_a_new_reference_keeps_every_key_and_reopens_as_a_note() {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"MD16-typed-ref","source":"QA tail","caretByte":3,
                "steps":[{"text":"["},{"text":"^"},{"text":"q"},{"text":"a"},{"text":"]"}],
                "final":"QA [^qa]tail","requiresEdit":true,"expectTypedNote":"[^qa]"}),
                eol,
            );
        }
        let m = super::super::manager();
        let unbound =
            super::super::Projection::parse(m.schema(), "QA [^qa]tail".to_owned()).unwrap();
        assert_eq!(unbound.doc.text_content(), "QA [^qa]tail");
        assert_eq!(unbound.rich_position(8), Some(9));
        let p =
            super::super::Projection::parse(m.schema(), "QA [^qa]tail\n\n[^qa]: exact".to_owned())
                .unwrap();
        assert_eq!(id_of_reference(&p.blocks[0].node.child(1)), Some("qa"));
    }

    #[test]
    fn pending_text_and_bound_notes_have_the_same_keyboard_edges_after_reopen() {
        for (suffix, bound) in [
            ("\n\nTail __keep__ &amp;\n", false),
            ("\n\n[^QA]: different\n", false),
            ("\n\n[^qa]: exact\n", true),
        ] {
            for opened in [false, true] {
                let src = if opened { "QA [^qa]|tail" } else { "QA |tail" };
                let mut steps = Vec::new();
                if !opened {
                    let at = if bound { 5 } else { 9 };
                    steps.extend("[^qa".chars().map(|c| json!({"text":c})));
                    steps.push(json!({"text":"]","save":true,"selection":[at,at],
                        "raw":format!("QA [^qa]tail{suffix}")}));
                }
                for (backspace, expected) in [
                    (true, if bound { "QA tail" } else { "QA [^qatail" }),
                    (
                        false,
                        if bound {
                            "QA Ω[^qa]tail"
                        } else {
                            "QA [^qaΩ]tail"
                        },
                    ),
                ] {
                    let mut actions = steps.clone();
                    let at = if bound { 4 } else { 8 };
                    if backspace {
                        actions.push(json!({"key":"backspace","ownUndo":true,"selection":[at,at]}));
                    } else {
                        actions.push(json!({"key":"left","selection":[at,at]}));
                        actions.push(json!({"text":"Ω","ownUndo":true,"selection":[at+1,at+1]}));
                    }
                    for eol in ["\n", "\r\n"] {
                        run_case(
                            &json!({
                                "id":"note-keyboard-pair","source":format!("{src}{suffix}"),
                                "bom":true,"steps":actions,"final":format!("{expected}{suffix}")
                            }),
                            eol,
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn primary_gesture_places_caret_at_the_first_real_definition_only() {
        let raw = "ref[^qa] and [^missing]\n\n[^qa]: beta text\n\nQA-tail";
        let manager = super::super::manager();
        let p = super::super::Projection::parse(manager.schema(), raw.to_owned()).unwrap();
        let at = p.footnote_destination("qa").unwrap();
        let initial = p.rich_position(1).unwrap();
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"MD16-jump","source":raw,"caretByte":1,"requiresEdit":false,
                "steps":[{"footnote":"missing","selection":[initial,initial],"unpublished":true},
                {"footnote":"qa","selection":[at,at],"offset":0,"path":"doc/paragraph","unpublished":true}],
                "final":raw}),
                eol,
            );
        }
    }

    #[test]
    fn deleting_one_reference_preserves_the_other_reference_and_definition() {
        let raw = "A [^qa] then [^qa] B\n\n[^qa]: *exact* &amp; tail";
        let from = raw.find("[^qa]").unwrap();
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"MD16-remove-one","source":raw,"caretByte":from,"endByte":from+5,
                "steps":[{"key":"delete","ownUndo":true}],
                "final":raw.replacen("[^qa]","",1),"requiresEdit":true}),
                eol,
            );
        }
    }

    #[test]
    fn editing_a_later_definition_paragraph_preserves_its_indentation() {
        let raw = "A [^qa] B\n\n[^qa]: *old* &amp; x\n\n    continuation beta\n\nend";
        let from = raw.find("beta").unwrap();
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"MD16-continuation","source":raw,"caretByte":from,"endByte":from+4,
                "steps":[{"text":"字","ownUndo":true}],"final":raw.replace("beta","字")}),
                eol,
            );
        }
    }

    #[test]
    fn warmed_destinations_follow_the_new_projection_after_a_local_prefix_edit() {
        let raw = "Alpha\n\n[^qa]: real\n\nTail [^qa]";
        let manager = super::super::manager();
        let p = super::super::Projection::parse(manager.schema(), raw.into()).unwrap();
        assert!(p.footnote_index.get().is_none());
        assert_eq!(p.footnote_destination("QA"), None);
        assert!(p.footnote_index.get().is_some());
        let before = p.footnote_destination("qa").unwrap();
        use nsh_base::rich_editor::{
            model::{Fragment, Slice},
            transform::{ReplaceStep, Step},
        };
        let at = p.rich_position(1).unwrap();
        let insert = Slice::new(Fragment::from(manager.schema().text("x", vec![])), 0, 0);
        let step = ReplaceStep::new(at, at, insert, false);
        let target = step.apply(&p.doc).unwrap();
        let (_, moved) = super::super::plain_insert::project(&p, &target, &step).unwrap();
        assert_eq!(moved.source, raw.replacen("Al", "Axl", 1));
        assert!(moved.footnote_index.get().is_none());
        assert_eq!(moved.footnote_destination("qa"), Some(before + 1));
        assert_eq!(
            moved.source_position(before + 1),
            moved.source.find("[^qa]:")
        );
        assert_eq!(p.footnote_destination("qa"), Some(before));
    }

    #[test]
    fn definition_inside_a_code_example_is_not_a_jump_target() {
        let tick = char::from(96).to_string().repeat(3);
        let raw = format!("{tick}\n[^qa]: code\n{tick}\n\nref[^qa]\n\n[^qa]: real\n\n[^qa]: later");
        let m = super::super::manager();
        let p = super::super::Projection::parse(m.schema(), raw.clone()).unwrap();
        let pos = p.footnote_destination("qa").unwrap();
        assert_eq!(p.source_position(pos), raw.find("[^qa]: real"));
    }
}
