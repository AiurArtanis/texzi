//! CommonMark needs a following inline for a break. Only an explicit command
//! may own the otherwise ambiguous last marker, and only for that Store state.
use super::{Block, Fragment, Projection, ReplaceStep, Schema, SourceEdit, Transaction, text_map};
use nsh_base::rich_editor::state::{EditorState, TransactionOrigin};
use texzi_markdown::mapping::{DecodedLeaf, Unit, bind_text};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingBreak {
    start: usize,
    end: usize,
}

impl PendingBreak {
    /// The complete document was parsed from its actual bytes. Change only the
    /// last atom of one otherwise literal paragraph. Leave following separators
    /// for the ordinary empty-paragraph importer.
    pub(super) fn bind(self, schema: &Schema, source: &str, blocks: &mut [Block]) -> Option<()> {
        let marker = source.get(self.start..self.end)?;
        let tail = source.get(self.end..)?;
        if !matches!(tail, "" | "\n") && !tail.starts_with("\n\n") {
            return None;
        }
        let block = blocks.iter_mut().find(|b| {
            b.source.start < self.start && (self.start..self.end).contains(&b.source.end)
        })?;
        if block.opaque || block.node.ty().name() != "paragraph" || block.node.child_count() != 1 {
            return None;
        }
        let visible = block.node.child(0);
        let body = source.get(block.source.start..self.start)?;
        if body.is_empty()
            || body.contains(['\n', '\r'])
            || body.ends_with([' ', '\t', '\\'])
            || !visible.marks().is_empty()
            || match marker {
                "  \n" => visible.text()? != body,
                "\\\n" => visible.text()?.strip_suffix('\\')? != body,
                _ => true,
            }
        {
            return None;
        }
        let leaf = schema.text(body, vec![]);
        let at = 1 + leaf.node_size();
        let br = schema
            .node("hardBreak", None, Fragment::empty(), vec![])
            .ok()?;
        let mut units = bind_text(
            &[(1, body)],
            vec![DecodedLeaf::literal(body, block.source.start)?],
        )?;
        let inline_start = units.len();
        units.push(Unit {
            rich: at..at + 1,
            source: self.start..self.end,
        });
        block.text_map = text_map::TextMap {
            units: units.into(),
            inline_start,
            wiki: Vec::new(),
        };
        block.node = block.node.copy(Fragment::from(vec![leaf, br]));
        block.source.end = self.end;
        Some(())
    }
}

impl Projection {
    pub(crate) fn terminal_edit(
        &self,
        old: &EditorState,
        next: &EditorState,
        applied: &[Transaction],
    ) -> Option<(SourceEdit, Self)> {
        let [tr] = applied else { return None };
        let [step] = tr.steps.as_slice() else {
            return None;
        };
        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
        if step.structure
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || !matches!(
                tr.origin(),
                None | Some(TransactionOrigin::Input | TransactionOrigin::User)
            )
            || old.selection().as_text().is_none()
            || !next.selection().empty()
            || next.selection().as_text().is_none()
        {
            return None;
        }
        if let Some(edge) = self.pending_break {
            return self.continue_line(old, next, step, edge);
        }
        // A collapsed Backspace/Delete carries the erased range in the
        // step, not in the selection. Only the last visible grapheme after
        // an existing break can qualify. Never change the actual selection
        // used by Store history, or infer an edge from trailing raw bytes.
        let sel = old.selection();
        let insert = step.from == step.to;
        if insert {
            if !sel.empty()
                || step.slice.content.child_count() != 1
                || step.slice.content.child(0).ty().name() != "hardBreak"
            {
                return None;
            }
        } else if step.slice.size() != 0 {
            return None;
        }
        if tr.get_meta("composition").is_some() {
            return None;
        }
        let erased;
        let (start, end) = if sel.empty() && !insert {
            let caret = sel.cursor()?;
            let parent = caret.parent();
            if ![step.from, step.to].contains(&caret.pos)
                || caret.depth != 1
                || parent.child_count() != 3
                || parent.child(1).ty().name() != "hardBreak"
                || parent.child(2).text()?.graphemes(true).nth(1).is_some()
            {
                return None;
            }
            erased = (
                old.doc().resolve(step.from).ok()?,
                old.doc().resolve(step.to).ok()?,
            );
            (&erased.0, &erased.1)
        } else {
            if (sel.from(), sel.to()) != (step.from, step.to) {
                return None;
            }
            (sel.resolved_from(), sel.resolved_to())
        };
        if start.depth != 1
            || !start.same_parent(end)
            || start.parent().ty().name() != "paragraph"
            || end.parent_offset != end.parent().content().size()
        {
            return None;
        }
        let block = self.blocks.get(start.index(0))?;
        if block.opaque {
            return None;
        }
        let (edit, edge) = if insert {
            if block.node.child_count() != 1 || next.selection().head() != step.from + 1 {
                return None;
            }
            let at = block.unique_text_source(1 + start.parent_offset)?;
            if at != block.source.end
                || self.source.get(block.source.clone())? != block.node.child(0).text()?
            {
                return None;
            }
            // Two spaces leave no new visible backslash in a cold reader.
            let insert = "  \n";
            (
                (at..at, insert.to_owned()),
                PendingBreak {
                    start: at,
                    end: at + insert.len(),
                },
            )
        } else {
            if block.node.child_count() != 3
                || block.node.child(1).ty().name() != "hardBreak"
                || start.parent_offset != block.node.child(0).node_size() + 1
                || !block.node.child(2).marks().is_empty()
                || next.selection().head() != step.from
            {
                return None;
            }
            let marker = block.text_map.unit_at(start.parent_offset)?;
            let from = block.unique_text_source(start.parent_offset + 1)?;
            let to = block.unique_text_source(end.parent_offset + 1)?;
            if marker.rich != (start.parent_offset..start.parent_offset + 1)
                || from != marker.source.end
                || to != block.source.end
                || self.source.get(from..to)? != block.node.child(2).text()?
            {
                return None;
            }
            (
                (from..to, String::new()),
                PendingBreak {
                    start: marker.source.start,
                    end: from,
                },
            )
        };
        let mut raw = self.source.clone();
        raw.replace_range(edit.0.clone(), &edit.1);
        let projected = Self::parse_session(next.schema(), raw, Vec::new(), Some(edge)).ok()?;
        (projected.doc == *next.doc()
            && projected.rich_position(edge.end) == Some(next.selection().head()))
        .then_some((edit, projected))
    }

    /// The next character (or removal of the pending break) must work without
    /// any session hints. Reject a candidate whose cold tree differs.
    fn continue_line(
        &self,
        old: &EditorState,
        next: &EditorState,
        step: &ReplaceStep,
        edge: PendingBreak,
    ) -> Option<(SourceEdit, Self)> {
        let at = self.rich_position(edge.end)?;
        let edit = if step.from == at
            && step.to == at
            && old.selection().cursor()?.pos == at
            && step.slice.content.child_count() == 1
        {
            let leaf = step.slice.content.child(0);
            if !leaf.marks().is_empty() {
                return None;
            }
            (edge.end..edge.end, leaf.text()?.to_owned())
        } else if step.slice.size() == 0
            && step.to == at
            && step.from + 1 == at
            && self.rich_position(edge.start)? == step.from
            && (old.selection().empty() && [step.from, at].contains(&old.selection().head())
                || (old.selection().from(), old.selection().to()) == (step.from, at))
        {
            (edge.start..edge.end, String::new())
        } else {
            return None;
        };
        let mut raw = self.source.clone();
        raw.replace_range(edit.0.clone(), &edit.1);
        let verified = Self::parse_live(next.doc(), raw).ok()?;
        (verified.doc == *next.doc()).then_some((edit, verified))
    }
}
