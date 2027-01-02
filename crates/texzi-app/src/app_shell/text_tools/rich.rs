//! Toolbox commands in rich text. They edit the characters of one text block
//! or restyle it, through the same session and source bridge as typing.
use super::super::Document;
use super::{case, inserted, joins_words};
use crate::editor_owner::enclosed;
use crate::rich_owner::RichBlockAction;
use crate::text_transforms::{Case, convert_case};
use crate::toolbox_catalog::{Tool, View};
use nsh_base::rich_editor::{
    model::{Node, ResolvedPos},
    state::{EditorState, NodeSelection, TextSelection, Transaction, TransactionOrigin},
    view::{RichEditorApi, RichEditorBlockMenu},
};
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shape {
    Paragraph,
    Heading,
    /// `nested` lists cannot become plain text in one step: taking the item
    /// out only moves it one level up.
    List {
        action: RichBlockAction,
        nested: bool,
    },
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
            "paragraph" if from.depth == 1 => Shape::Paragraph,
            "paragraph" => container(from),
            _ => Shape::Other,
        };
        Self {
            single: true,
            mixed: selected_runs(parent, from.parent_offset, to.parent_offset) > 1,
            shape,
        }
    }
}

fn list(name: &str) -> Option<RichBlockAction> {
    Some(match name {
        "bulletList" => RichBlockAction::Bullet,
        "orderedList" => RichBlockAction::Ordered,
        "taskList" => RichBlockAction::Todo,
        _ => return None,
    })
}

/// The nearest list, quote or table cell around a paragraph.
fn container(at: &ResolvedPos) -> Shape {
    let name = |depth: usize| at.node(depth).ty().name();
    for depth in (1..at.depth).rev() {
        match name(depth) {
            "blockquote" => return Shape::Quote,
            "tableCell" | "tableHeader" => return Shape::Other,
            found => {
                let Some(action) = list(found) else { continue };
                let item = at.node(depth + 1);
                let nested = (1..depth).any(|outer| list(name(outer)).is_some())
                    || (0..item.child_count())
                        .any(|index| list(item.child(index).ty().name()).is_some());
                return Shape::List { action, nested };
            }
        }
    }
    Shape::Other
}

/// How many text nodes the selection touches, counted up to two. Only the
/// children up to the end of the selection are visited.
fn selected_runs(parent: &Node, from: usize, to: usize) -> usize {
    let (mut at, mut found) = (0, 0);
    for index in 0..parent.child_count() {
        if at >= to || found > 1 {
            break;
        }
        let child = parent.child(index);
        let end = at + child.node_size();
        found += usize::from(end > from && child.text().is_some());
        at = end;
    }
    found
}

/// Refusals of the commands that `rich_commands` runs, checked against the
/// projection that is already mounted. List styles also need to know whether
/// the item can leave its list.
pub(super) fn structure(doc: &Document, tools: &[Tool]) -> Vec<(&'static str, String)> {
    use crate::rich_commands::{OUTDENT_LIST, availability_all, handles};
    let mut ids: Vec<_> = tools
        .iter()
        .filter(|tool| matches!(tool.view, View::Rich | View::Semantic) && handles(tool.id))
        .map(|tool| tool.id)
        .collect();
    if !ids.contains(&OUTDENT_LIST) && tools.iter().any(|tool| style(tool.id).is_some()) {
        ids.push(OUTDENT_LIST);
    }
    if ids.is_empty() {
        return Vec::new();
    }
    availability_all(&doc.gate, &doc.source, true, &ids)
        .into_iter()
        .filter_map(|(id, ready)| Some((id, ready.err()?)))
        .collect()
}

/// Block styles that no other module runs. Headings belong to `rich_commands`.
fn style(id: &str) -> Option<RichBlockAction> {
    use RichBlockAction::*;
    Some(match id {
        "texzi.markdown.paragraph" => Paragraph,
        "texzi.markdown.bulletList" => Bullet,
        "texzi.markdown.orderedList" => Ordered,
        "texzi.markdown.taskList" => Todo,
        "texzi.markdown.blockquote" => Quote,
        _ => return None,
    })
}

/// Why the block cannot take the style. `outdent` is the reason why the item
/// cannot leave its list. No reason offers plain text: these commands do not
/// exist there, so the switch would only lead to another refusal.
pub(super) fn style_block(id: &str, block: Block, outdent: Option<&str>) -> Option<String> {
    use RichBlockAction::*;
    let key = match (style(id)?, block.shape) {
        (_, Shape::Other) => "tool.placeInParagraph",
        (Bullet | Ordered | Todo | Quote, Shape::Heading) => "tool.paragraphFirst",
        // Removing the marks needs a transaction that keeps every other source
        // byte, which only `#330` can provide. Never switch the document or
        // rewrite it here instead.
        (Quote | Paragraph, Shape::Quote) => "tool.quoteInSource",
        (_, Shape::Quote) => "tool.placeInParagraph",
        (action, Shape::List { action: list, .. }) if action != list && action != Paragraph => {
            "tool.leaveListFirst"
        }
        (_, Shape::List { nested: true, .. }) => "tool.nestedList",
        (_, Shape::List { .. }) => return outdent.map(str::to_owned),
        _ => return None,
    };
    Some(crate::i18n::text(key).into())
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
    if matches!(block.shape, Shape::List { action: list, nested: false } if action == Paragraph || action == list)
    {
        let id = crate::rich_commands::OUTDENT_LIST;
        return crate::rich_commands::run(&doc.gate, &doc.source, id, true).map(|_| ());
    }
    if action == Paragraph && matches!(block.shape, Shape::Paragraph | Shape::Heading) {
        let blocks = &doc.controls.blocks;
        return nsh_core::prelude::batch(|| {
            blocks.begin()?;
            let result = blocks.apply_level(None);
            blocks.cancel();
            result
        });
    }
    // The block menu converts the paragraph that its grip selected.
    let selection = state.selection();
    let from = selection.resolved_from();
    if !matches!(block.shape, Shape::Paragraph) {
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
