//! Translate only the incoming clipboard fragment. The surrounding source,
//! transaction, resource drops and undo remain owned by the mounted editor.
use super::RichOwner;
use nsh_base::editor::{ExternalDocument, ExternalSelections};
use nsh_base::rich_editor::{
    formats::{MarkdownFormat, slice_from_text},
    model::{Fragment, Node, Slice},
    state::{EditorState, KeyEvent, Plugin, PluginKey, PluginSpec, Transaction},
};
use nsh_core::prelude::{clipboard_string, spawn};
use std::{path::Path, sync::Arc};
use texzi_markdown::{edit::Command, formula, html::Clip};

#[cfg(test)]
#[path = "quiet_clipboard/tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "quiet_clipboard/tail_tests.rs"]
mod tail_tests;

#[cfg(all(test, windows))]
#[path = "quiet_clipboard/matrix_tests.rs"]
mod matrix_tests;

pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(QuietClipboard { owner })
}

struct QuietClipboard {
    owner: u64,
}

impl PluginSpec for QuietClipboard {
    fn key(&self) -> PluginKey {
        PluginKey::new("texziQuietClipboard")
    }

    fn handle_key_down(
        &self,
        state: &EditorState,
        key: &KeyEvent,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        let modified = key.mod_key && key.shift && !key.alt;
        // Ctrl+Shift+C is inline code on a PC keyboard.
        let copy = if key.meta { "c" } else { "m" };
        if modified && key.key.eq_ignore_ascii_case(copy) {
            if let Some(owner) = super::owner(self.owner)
                && let Err(message) = owner.send_markdown_clip()
            {
                owner.status.set(message);
            }
            return true;
        }
        if modified && !key.meta && key.key.eq_ignore_ascii_case("c") && state.selection().empty() {
            if let Some(owner) = super::owner(self.owner)
                && !owner.session.composing()
                && !owner.native.is_composing()
                && let Some(mark) = state.schema().mark_type("code")
            {
                return nsh_base::rich_editor::commands::toggle_mark(mark, None, true)(
                    state,
                    Some(dispatch),
                );
            }
            return true;
        }
        if !key.mod_key || !key.shift || key.alt || !key.key.eq_ignore_ascii_case("v") {
            return false;
        }
        if let Some(ticket) = PasteDestination::capture(self.owner) {
            let text = clipboard_string();
            spawn(async move {
                ticket.apply(&text.await);
            });
        }
        true
    }

    fn delete_copied_selection(
        &self,
        state: &EditorState,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if state
            .selection()
            .as_custom::<nsh_base::rich_editor::tables::CellSelection>()
            .is_none()
        {
            // Text of several blocks and a list that is selected as one object go
            // the way that the Delete key takes, and so does the source at the caret.
            return super::owner(self.owner).is_some_and(|owner| {
                let across = super::structure::across_blocks(state);
                owner.erase_blocks()
                    || match across {
                        true => owner.run_structural(state, Command::Delete),
                        false => owner.erase_shown_source(),
                    }
            });
        }
        if let Some(owner) = super::owner(self.owner)
            && !owner.session.composing()
            && !owner.native.is_composing()
        {
            match crate::rich_projection::table_clear::transaction(state) {
                Ok(tr) if tr.doc_changed() => dispatch(tr),
                Err(error) => owner.status.set(error),
                _ => {}
            }
        }
        true
    }

    fn prefer_content_to_bitmap(&self, state: &EditorState, text: &str, html: &str) -> bool {
        // Code accepts literal text. A bitmap with no text leaves it intact.
        if state.selection().resolved_from().parent().ty().spec().code {
            return true;
        }
        if html.is_empty() {
            return false;
        }
        let Some(clip) = Clip::read(html) else {
            return html.contains("data-pm-slice");
        };
        !formula::is_in(text) && !clip.is_empty() && !clip.restates(text) && !clip.is_pictures()
    }

    fn clipboard_text_parser(
        &self,
        state: &EditorState,
        text: &str,
        _: &nsh_base::rich_editor::model::ResolvedPos,
        plain: bool,
    ) -> Option<Slice> {
        if plain {
            return None;
        }
        match crate::rich_projection::table_matrix::tsv_slice(state, text) {
            Ok(slice) => slice,
            Err(error) => {
                if let Some(owner) = super::owner(self.owner) {
                    owner.status.set(error);
                }
                Some(Slice::empty())
            }
        }
    }

    fn transform_copied(&self, state: &EditorState, slice: Slice) -> Slice {
        let owner = super::owner(self.owner);
        crate::rich_projection::wiki_transfer::copy(state, slice, |at| {
            let owner = owner.as_ref()?;
            let projection = owner.projection.borrow();
            let (_, link) = projection.wiki_at(state.doc(), at)?;
            Some(link)
        })
    }

    fn transform_copied_html(&self, state: &EditorState, slice: &Slice, html: String) -> String {
        match super::owner(self.owner) {
            Some(owner) if state.selection().content() == *slice => owner.stamped_copy(state, html),
            _ => html,
        }
    }

    fn handle_paste(
        &self,
        state: &EditorState,
        slice: &Slice,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if let Some(result) = crate::rich_projection::wiki_transfer::paste(state, slice) {
            if let Some(owner) = super::owner(self.owner)
                && !owner.session.composing()
                && !owner.native.is_composing()
            {
                match result {
                    Ok(tr) => dispatch(tr),
                    Err(error) => owner.status.set(error),
                }
            }
            return true;
        }
        if slice.content.size() == 0 && nsh_base::rich_editor::tables::is_in_table(state) {
            // A refused clipboard parser cannot turn an empty slice into a delete.
            return true;
        }
        let Some(result) = crate::rich_projection::table_matrix::paste(state, slice) else {
            return false;
        };
        if let Some(owner) = super::owner(self.owner)
            && !owner.session.composing()
            && !owner.native.is_composing()
        {
            match result {
                Ok(tr) => dispatch(tr),
                Err(error) => owner.status.set(error),
            }
        }
        true
    }

    fn clipboard_content_parser(
        &self,
        state: &EditorState,
        text: &str,
        html: &str,
        plain: bool,
    ) -> Option<Slice> {
        let selection = state.selection();
        let from = selection.resolved_from();
        let parent = from.parent();
        let text_target = selection.as_text().is_some() && parent.is_textblock();
        let literal = |text: &str| slice_from_text(state.schema(), &lines(text), from);
        if plain || parent.ty().spec().code {
            return (text_target && !text.is_empty()).then(|| literal(text));
        }

        // Parse table destinations with the native schema so external and
        // internal HTML retain their cell structure for handle_paste.
        let table_cell = |pos: &nsh_base::rich_editor::model::ResolvedPos| {
            (1..=pos.depth).any(|depth| {
                matches!(
                    pos.node(depth).ty().name(),
                    "table" | "tableCell" | "tableHeader"
                )
            })
        };
        let native_target = !text_target || table_cell(from) || table_cell(selection.resolved_to());
        if native_target && html.is_empty() {
            return (text_target && selection.empty() && table_cell(from))
                .then(|| cell_link_slice(state, text))
                .flatten();
        }
        let clip = if html.is_empty() {
            None
        } else {
            // None delegates native slices (including their private metadata).
            Some(Clip::read(html)?)
        };
        if clip.as_ref().is_some_and(|clip| clip.is_cut_short(text)) {
            // None would let the native parser insert the same short fragment.
            // Consume the paste without dispatching even a selection deletion.
            if let Some(owner) = super::owner(self.owner) {
                owner.status.set(
                    crate::i18n::text(
                        "richCommand.cannotPreserveTheOriginalSourceOriginalUnchanged",
                    )
                    .into(),
                );
            }
            return Some(Slice::empty());
        }
        if native_target {
            return None;
        }
        let clip = clip.filter(|clip| !clip.is_empty() && !clip.restates(text));
        // Pasting one URL onto selected text is the existing link command.
        // Its options and URI checks remain authoritative.
        if !selection.empty()
            && clip.is_none()
            && !text.chars().any(char::is_whitespace)
            && nsh_base::rich_editor::extensions::link::find_links(text, "https", &[])
                .iter()
                .any(|link| link.value == text)
        {
            return None;
        }
        let markdown = match &clip {
            Some(clip) => clip.markdown(self.indent())?,
            None if text.is_empty() => return Some(Slice::empty()),
            None => lines(text),
        };
        let fragment = MarkdownFormat::default()
            .keep_bare_web_urls_as_text()
            .parse_fragment(state.schema(), &markdown)
            .ok()?;
        let is_paragraph = |node: &Node| node.ty().name() == "paragraph";
        let only = match fragment.children() {
            [node] if is_paragraph(node) => Some(node),
            _ => None,
        };
        if clip.is_none() {
            // Plain words keep the blanks at their ends, which are no content
            // in Markdown. Blocks need a line of their own to start on.
            let words = only.is_some_and(|node| {
                node.text_content() == text.trim()
                    && node.content().iter().all(|text| text.marks().is_empty())
            });
            let in_line = parent.content().size() > 0 || !selection.empty();
            if words || in_line && !fragment.iter().all(is_paragraph) {
                return Some(literal(text));
            }
        }
        if let Some(node) = only {
            return Some(Slice::new(node.content().clone(), 0, 0));
        }
        let open = |node: Option<&Node>| usize::from(node.is_some_and(is_paragraph));
        let (start, end) = (open(fragment.first_child()), open(fragment.last_child()));
        Some(Slice::new(fragment, start, end))
    }

    /// Words as they read, a line for each block. Slices with other content
    /// (tables, attachments, hard breaks) keep their native serializers.
    fn clipboard_text_serializer(&self, _: &EditorState, slice: &Slice) -> Option<String> {
        let words = |nodes: &Fragment| {
            nodes
                .iter()
                .all(Node::is_text)
                .then(|| nodes.iter().map(Node::text_content).collect::<String>())
        };
        if slice.content.first_child()?.is_text() {
            return words(&slice.content);
        }
        let blocks = slice.content.iter();
        let blocks = blocks.map(|node| words(node.content()).filter(|_| node.is_textblock()));
        let text = blocks.collect::<Option<Vec<_>>>()?.join("\n");
        Some(text.trim_start_matches('\n').to_owned())
    }
}

impl QuietClipboard {
    /// How far a nested list goes in.
    fn indent(&self) -> usize {
        super::owner(self.owner).map_or(2, |owner| owner.settings(&[]).tab_width)
    }
}

fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// What the HTML of another program is worth beside its plain text.
pub(super) enum External {
    /// It only repeats the text.
    Restated,
    /// One line of text with styles, as Markdown.
    Line(String),
    /// Whole blocks, as Markdown.
    Blocks(String),
}

/// `None` leaves the paste to the native parser and its own refusals. Nested
/// lists go in by `indent` blanks.
pub(super) fn external(text: &str, html: &str, indent: usize) -> Option<External> {
    let clip = Clip::read(html)?;
    if clip.is_cut_short(text) {
        return None;
    }
    if clip.is_empty() || clip.restates(text) {
        return (!text.is_empty()).then_some(External::Restated);
    }
    let markdown = clip.markdown(indent)?;
    Some(if clip.is_line() && !markdown.contains('\n') {
        External::Line(markdown)
    } else {
        External::Blocks(markdown)
    })
}

/// The clipboard answers later. Bind that to the source view and actual
/// selection that asked, including when two views share a document. The
/// selection is the one of the Store: until the answer comes this view can show
/// the caret's block in another way, where the same place has another number.
#[derive(PartialEq)]
pub(super) struct Selected {
    owner: u64,
    revision: u64,
    epoch: u64,
    selections: ExternalSelections,
}

impl Selected {
    /// `None` while an input method composes.
    pub(super) fn of(owner: &RichOwner) -> Option<Self> {
        if owner.composing() {
            return None;
        }
        let source = owner.native.snapshot().ok()?;
        Some(Self {
            owner: owner.id,
            revision: source.revision,
            epoch: source.view_epoch,
            selections: source.selections,
        })
    }
}

/// Where a pasted text goes, if the view still has the focus by then.
#[derive(PartialEq)]
struct PasteDestination(Selected);

impl PasteDestination {
    fn capture(id: u64) -> Option<Self> {
        let owner = super::owner(id)?;
        let selected = Selected::of(&owner)?;
        owner.session.is_focused().then_some(Self(selected))
    }

    fn apply(&self, text: &str) -> bool {
        if text.is_empty() || Self::capture(self.0.owner).as_ref() != Some(self) {
            return false;
        }
        super::owner(self.0.owner).is_some_and(|owner| owner.paste_plain(text))
    }
}

/// Native paste rules can turn bold into a mark yet leave relative Markdown
/// links in the same line as literal text. Accept a single inline paragraph
/// only when the native Markdown writer can reproduce it byte for byte.
/// TSV, private/HTML slices and literal paste keep their own dispatch paths.
fn cell_link_slice(state: &EditorState, text: &str) -> Option<Slice> {
    use nsh_base::rich_editor::extensions::link;

    if !text.contains("](") || text.contains(['\t', '\r', '\n', '|']) {
        return None;
    }
    let format = MarkdownFormat::default().keep_bare_web_urls_as_text();
    let blocks = format.parse_fragment(state.schema(), text).ok()?;
    let [paragraph] = blocks.children() else {
        return None;
    };
    if paragraph.ty().name() != "paragraph" || !paragraph.content().iter().all(Node::is_text) {
        return None;
    }
    let mut relative = false;
    for mark in paragraph.content().iter().flat_map(Node::marks) {
        if mark.ty.name() == "link" {
            let href = mark.attrs.get("href")?.as_str()?;
            if !is_relative(href)
                || !link::is_allowed_uri(href, &[])
                || link::link_options(state).is_some_and(|options| !options.allows(href))
            {
                return None;
            }
            relative = true;
        }
    }
    (relative && format.serialize_fragment(paragraph.content()) == text)
        .then(|| Slice::new(paragraph.content().clone(), 0, 0))
}

/// A file beside the document, or a place in a file.
fn is_relative(target: &str) -> bool {
    let file = target.split('#').next().unwrap_or_default();
    let names_one = target.starts_with(['.', '#'])
        || target.contains('/')
        || Path::new(file).extension().is_some();
    names_one
        && !target.starts_with('/')
        && !target.contains(|ch: char| ch.is_control() || ":\\".contains(ch))
}
