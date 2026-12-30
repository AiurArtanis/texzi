//! Toolbox commands in rich text. They edit the characters of one text block
//! or restyle it, through the same session and source bridge as typing.
use super::super::Document;
use super::{case, inserted, joins_words};
use crate::editor_owner::enclosed;
use crate::rich_owner::RichBlockAction;
use crate::text_transforms::{Case, convert_case};
use nsh_base::rich_editor::{
    state::{EditorState, NodeSelection, TextSelection, Transaction, TransactionOrigin},
    view::{RichEditorApi, RichEditorBlockMenu},
};
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shape {
    Paragraph {
        lines: bool,
    },
    Heading,
    List(RichBlockAction),
    Quote,
    #[default]
    Other,
}

/// The block around the rich selection, as far as commands depend on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Block {
    /// The selection stays inside one text block.
    pub(super) single: bool,
    /// The selection covers text in more than one inline format.
    pub(super) mixed: bool,
    shape: Shape,
}

impl Block {
    pub(super) fn read(doc: &Document) -> Self {
        let state = doc
            .rich_reference
            .api::<RichEditorApi>()
            .map_or_else(|| doc.gate.session().state(), |api| api.selection_state());
        Self::of(&state)
    }

    fn of(state: &EditorState) -> Self {
        let selection = state.selection();
        let (from, to) = (selection.resolved_from(), selection.resolved_to());
        if selection.as_text().is_none() || !from.same_parent(to) || !from.parent().is_textblock() {
            return Self::default();
        }
        let parent = from.parent();
        let shape = match parent.ty().name() {
            "heading" => Shape::Heading,
            "paragraph" if from.depth == 1 => Shape::Paragraph {
                lines: (0..parent.child_count()).any(|index| {
                    let child = parent.child(index);
                    child.ty().name() == "hardBreak"
                        || child.text().is_some_and(|text| text.contains('\n'))
                }),
            },
            "paragraph" => (1..from.depth)
                .rev()
                .find_map(|depth| match from.node(depth).ty().name() {
                    "bulletList" => Some(Shape::List(RichBlockAction::Bullet)),
                    "orderedList" => Some(Shape::List(RichBlockAction::Ordered)),
                    "taskList" => Some(Shape::List(RichBlockAction::Todo)),
                    "blockquote" => Some(Shape::Quote),
                    "tableCell" | "tableHeader" => Some(Shape::Other),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => Shape::Other,
        };
        Self {
            single: true,
            mixed: Text::read(state).is_some_and(|text| text.runs.len() > 1),
            shape,
        }
    }
}

/// Refusals of the list and block commands, checked against the projection
/// that is already mounted.
pub(super) fn structure(doc: &Document) -> Vec<(&'static str, String)> {
    const IDS: [&str; 4] = [
        crate::rich_commands::INDENT_LIST,
        crate::rich_commands::OUTDENT_LIST,
        "texzi.markdown.moveBlockUp",
        "texzi.markdown.moveBlockDown",
    ];
    crate::rich_commands::availability_all(&doc.gate, &doc.source, true, &IDS)
        .into_iter()
        .filter_map(|(id, ready)| Some((id, ready.err()?)))
        .collect()
}

fn style(id: &str) -> Option<RichBlockAction> {
    use RichBlockAction::*;
    Some(match id {
        "texzi.markdown.paragraph" => Paragraph,
        "texzi.markdown.bulletList" => Bullet,
        "texzi.markdown.orderedList" => Ordered,
        "texzi.markdown.taskList" => Todo,
        "texzi.markdown.blockquote" => Quote,
        _ => Heading(id.strip_prefix("texzi.markdown.heading")?.parse().ok()?),
    })
}

/// Why the block cannot take the style, and whether plain text could.
pub(super) fn style_block(id: &str, block: Block) -> Option<(&'static str, bool)> {
    use RichBlockAction::*;
    match (style(id)?, block.shape) {
        (_, Shape::Other) => Some(("tool.placeInParagraph", false)),
        (Heading(_), Shape::Paragraph { lines: true }) => Some(("tool.oneLineHeading", false)),
        (Bullet | Ordered | Todo | Quote, Shape::Heading) => Some(("tool.paragraphFirst", false)),
        (Quote, Shape::Quote) => Some(("tool.quoteInSource", true)),
        (action, Shape::List(list)) if action != list && action != Paragraph => {
            Some(("tool.leaveListFirst", false))
        }
        (_, Shape::Quote) => Some(("tool.quoteInSource", true)),
        _ => None,
    }
}

pub(super) fn run(doc: &Rc<Document>, id: &str) -> Result<(), String> {
    if let Some(action) = style(id) {
        return restyle(doc, action);
    }
    if id == "texzi.navigation.lastEdit" {
        return last_edit(doc);
    }
    let state = doc.gate.session().state();
    let text = Text::read(&state).ok_or(crate::i18n::text("tool.oneBlock"))?;
    let mut tr = state.tr();
    if let Some(case) = case(id) {
        text.convert(&mut tr, case)?;
    } else if let Some(value) = inserted(id) {
        tr.insert_text(&value?, Some(text.at(text.from)), Some(text.at(text.to)));
    } else {
        let range = match id {
            "texzi.selection.word" => text.word(),
            "texzi.selection.paragraph" => 0..text.content.len(),
            "texzi.selection.brackets" => enclosed(&text.content, text.from, text.to)
                .ok_or(crate::i18n::text("tool.noPair"))?,
            _ => return Err(crate::i18n::text("shell.actionUnavailable").into()),
        };
        let (from, to) = (text.at(range.start), text.at(range.end));
        tr.set_selection(TextSelection::create(state.doc(), from, Some(to)));
    }
    dispatch(doc, tr)
}

fn dispatch(doc: &Document, mut tr: Transaction) -> Result<(), String> {
    tr.set_origin(TransactionOrigin::User);
    doc.gate.status.set(String::new());
    doc.gate
        .session()
        .dispatch(tr)
        .map_err(|error| error.to_string())?;
    let status = doc.gate.status.get();
    if status.is_empty() {
        Ok(())
    } else {
        Err(status)
    }
}

/// The text of the selected block with the document position of each byte.
/// An inline object counts as one placeholder character.
struct Text {
    content: String,
    /// Byte offset and document position of every character, then of the end.
    starts: Vec<(usize, usize)>,
    from: usize,
    to: usize,
    /// Selected part of each text node, in bytes of `content`.
    runs: Vec<std::ops::Range<usize>>,
}

impl Text {
    fn read(state: &EditorState) -> Option<Self> {
        let selection = state.selection();
        let (from, to) = (selection.resolved_from(), selection.resolved_to());
        if selection.as_text().is_none() || !from.same_parent(to) || !from.parent().is_textblock() {
            return None;
        }
        let parent = from.parent();
        let mut text = Self {
            content: String::new(),
            starts: Vec::new(),
            from: 0,
            to: 0,
            runs: Vec::new(),
        };
        let mut nodes = Vec::new();
        let mut position = from.start(from.depth);
        for index in 0..parent.child_count() {
            let child = parent.child(index);
            let start = text.content.len();
            if let Some(value) = child.text() {
                for ch in value.chars() {
                    text.starts.push((text.content.len(), position));
                    text.content.push(ch);
                    position += ch.len_utf16();
                }
                nodes.push(start..text.content.len());
            } else {
                text.starts.push((start, position));
                text.content.push('\u{fffc}');
                position += child.node_size();
            }
        }
        text.starts.push((text.content.len(), position));
        text.from = text.byte(selection.from());
        text.to = text.byte(selection.to());
        text.runs = nodes
            .into_iter()
            .map(|node| node.start.max(text.from)..node.end.min(text.to))
            .filter(|run| !run.is_empty())
            .collect();
        Some(text)
    }

    fn at(&self, byte: usize) -> usize {
        let index = self.starts.partition_point(|&(start, _)| start < byte);
        self.starts[index].1
    }

    fn byte(&self, position: usize) -> usize {
        let index = self.starts.partition_point(|&(_, at)| at < position);
        self.starts[index.min(self.starts.len() - 1)].0
    }

    /// The word at the caret, preferring the one that starts there.
    fn word(&self) -> std::ops::Range<usize> {
        let mut found = self.from..self.to;
        for (start, word) in self.content.split_word_bound_indices() {
            let end = start + word.len();
            if start > self.from {
                break;
            }
            if end >= self.from && word.chars().any(char::is_alphanumeric) {
                found = start..end.max(self.to);
            }
        }
        found
    }

    /// Rewrites each formatted run by itself, so its marks stay.
    fn convert(&self, tr: &mut Transaction, case: Case) -> Result<(), String> {
        if self.runs.len() > 1 && joins_words(case) {
            return Err(crate::i18n::text("tool.mixedFormat").into());
        }
        let (from, mut to) = (self.at(self.from), self.at(self.to));
        for run in self.runs.iter().rev() {
            let old = &self.content[run.clone()];
            let new = convert_case(old, case);
            if new != old {
                let (start, end) = (self.at(run.start), self.at(run.end));
                tr.insert_text(&new, Some(start), Some(end));
                to = to + new.encode_utf16().count() - (end - start);
            }
        }
        let selection = TextSelection::create(tr.doc(), from, Some(to));
        tr.set_selection(selection);
        Ok(())
    }
}

/// Goes to an edit without leaving rich text.
fn last_edit(doc: &Document) -> Result<(), String> {
    let missing = crate::i18n::text("tool.noEdit");
    let (revision, at) = doc.gate.selection_view().previous_edit().ok_or(missing)?;
    let position = doc
        .gate
        .with_visible_projection(revision, |projection| projection.nearest_rich_position(at))
        .flatten()
        .ok_or(missing)?;
    doc.gate.find_rich_select(revision, position..position)
}

/// Only the block at the caret changes. Running a list command again in the
/// same kind of list takes the item out.
fn restyle(doc: &Rc<Document>, action: RichBlockAction) -> Result<(), String> {
    use RichBlockAction::*;
    let state = doc.gate.session().state();
    let block = Block::of(&state);
    if matches!(block.shape, Shape::List(list) if action == Paragraph || action == list) {
        let id = crate::rich_commands::OUTDENT_LIST;
        return crate::rich_commands::run(&doc.gate, &doc.source, id, true).map(|_| ());
    }
    let level = match action {
        Paragraph => Some(None),
        Heading(level) => Some(Some(level)),
        _ => None,
    };
    if let Some(level) = level {
        let blocks = &doc.controls.blocks;
        return nsh_core::prelude::batch(|| {
            blocks.begin()?;
            let result = blocks.apply_level(level);
            blocks.cancel();
            result
        });
    }
    // The block menu converts the paragraph that its grip selected.
    let selection = state.selection();
    let from = selection.resolved_from();
    if !matches!(block.shape, Shape::Paragraph { .. }) {
        return Err(crate::i18n::text("tool.placeInParagraph").into());
    }
    let pos = from.before(from.depth);
    let mut tr = state.tr();
    tr.set_selection(NodeSelection::create(state.doc(), pos));
    dispatch(doc, tr)?;
    let mut request = RichEditorBlockMenu::default();
    request.pos = pos as u32;
    request.revision = doc.gate.session().state().revision();
    let result = doc.gate.run_block_action(&request, action).map(|_| ());
    if result.is_err() {
        let state = doc.gate.session().state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(
            state.doc(),
            selection.anchor(),
            Some(selection.head()),
        ));
        dispatch(doc, tr)?;
    }
    result
}
