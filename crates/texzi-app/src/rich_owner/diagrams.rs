//! A diagram is an object that stands for its source (#330). A press and an
//! arrow key select it first. Enter, a second press and its button open the
//! source in its place, above the picture, and all three come through here.
use super::{EditorState, ModeGate, NodeSelection, RichOwner, Transaction, owner};
use crate::rich_projection::{Block, focus::Place};
use nsh_base::rich_editor::{
    model::Node,
    state::{ClickEvent, Plugin, PluginKey, PluginSpec},
};
use std::{ops::Range, rc::Rc, sync::Arc};
use texzi_markdown::edit::tree::{Kind, line_end};

pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(Diagrams(owner))
}

struct Diagrams(u64);

impl PluginSpec for Diagrams {
    fn key(&self) -> PluginKey {
        PluginKey::new("texzi.diagrams")
    }

    /// A second press on the text of a diagram is like one on its picture.
    fn handle_double_click_on(
        &self,
        _: &EditorState,
        _: usize,
        node: &Node,
        at: usize,
        _: &ClickEvent,
        _: bool,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        let Some(owner) = owner(self.0).filter(|_| is_diagram(node)) else {
            return false;
        };
        let Some(block) = owner.closed_diagram(at) else {
            return false;
        };
        owner.show_diagram(block);
        true
    }
}

pub(crate) fn is_diagram(node: &Node) -> bool {
    let language = |node: &Node| {
        let language = node.attrs().get("language")?.as_str()?;
        Some(language.split_ascii_whitespace().next()?.to_owned())
    };
    node.ty().name() == "codeBlock"
        && language(node).is_some_and(|name| name.eq_ignore_ascii_case("mermaid"))
}

impl RichOwner {
    /// The source of the diagram that begins at a position, if it is closed.
    /// Without pictures or without the source at the caret, a diagram is code.
    fn closed_diagram(&self, at: usize) -> Option<Range<usize>> {
        if !self.diagrams.get() || !self.live_source() || !self.session.is_editable() {
            return None;
        }
        let p = self.projection.try_borrow().ok()?;
        let place = p.doc.resolve(at).ok()?;
        let block = p.blocks.get(place.index(0))?;
        (place.depth == 0 && !block.opaque && is_diagram(&block.node))
            .then(|| block.source.clone())
            .filter(|source| !shows_source_of(p.focused().map(|focus| &focus.place), source))
    }

    /// The diagram that is selected as one object.
    pub(super) fn selected_diagram(&self) -> Option<Range<usize>> {
        let state = self.session.state();
        state.selection().as_node()?;
        self.closed_diagram(state.selection().from())
    }

    /// A press or a key that would put the caret into the text of a diagram
    /// selects the diagram. Its source opens with the next step.
    pub(super) fn select_diagram_first(&self, mut tr: Transaction, pointer: bool) -> Transaction {
        let by_hand = pointer || self.live.keyed.get();
        if !by_hand || !tr.selection_set() || tr.doc_changed() {
            return tr;
        }
        let selection = tr.selection();
        let caret = selection.cursor().filter(|at| at.depth == 1);
        let Some(at) = caret.map(|at| at.before(1)) else {
            return tr;
        };
        if self.closed_diagram(at).is_some() {
            let object = NodeSelection::create(tr.doc(), at);
            tr.set_selection(object);
        }
        tr
    }

    /// Enter on a selected diagram.
    pub(super) fn open_diagram(&self) -> bool {
        let Some(source) = self.selected_diagram() else {
            return false;
        };
        self.show_diagram(source);
        true
    }

    fn show_diagram(&self, source: Range<usize>) {
        let revision = self.revision.get_untracked();
        if let Err(reason) = self.open_diagram_source(revision, source) {
            self.status.set(reason);
        }
    }

    /// The caret goes to the first line below the opening fence, and the fence
    /// shows. Writes nothing.
    fn open_diagram_source(&self, revision: u64, source: Range<usize>) -> Result<(), String> {
        let at = {
            let p = self.projection.borrow();
            let first = (line_end(&p.source, source.start) + 1).min(source.end);
            p.nearest_rich_position(first)
        };
        let at = at.ok_or(crate::i18n::text("viewer.diagramChanged"))?;
        // From here on the caret goes where it is put.
        self.live.keyed.set(false);
        self.begin_command()?;
        let shown = self.select_rich_range(revision, at..at, true);
        self.finish_command();
        shown?;
        self.status.set(String::new());
        Ok(())
    }
}

fn shows_source_of(place: Option<&Place>, block: &Range<usize>) -> bool {
    matches!(place, Some(Place::Leaf { kind: Kind::Code { .. }, lines })
        if lines.first().is_some_and(|line| line.start >= block.start)
            && lines.last().is_some_and(|line| line.end <= block.end))
}

impl ModeGate {
    /// Whether the pictures of diagrams are drawn.
    pub(crate) fn set_diagrams(&self, on: bool) {
        self.diagrams.set(on);
        if let Some(owner) = self.active.borrow().as_ref() {
            owner.diagrams.set(on);
        }
    }

    /// The view with this very block, if nothing changed since `revision`.
    fn view_of_diagram(
        &self,
        revision: u64,
        range: &Range<usize>,
    ) -> Result<(Rc<RichOwner>, usize), String> {
        self.view_of_block(revision, range, |block: &Block| {
            !block.opaque && is_diagram(&block.node)
        })
    }

    /// A press on the picture. A diagram whose source is open stays open.
    pub(crate) fn select_diagram(&self, revision: u64, range: Range<usize>) -> Result<(), String> {
        let (owner, at) = self.view_of_diagram(revision, &range)?;
        if owner.closed_diagram(at).is_none() {
            return Ok(());
        }
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.set_selection(NodeSelection::create(state.doc(), at));
        self.status.set(String::new());
        owner.dispatch(&owner.session, tr)
    }

    /// The source of a diagram opens in its place, above the picture. Where the
    /// source never shows at the caret, the whole view changes to it.
    pub(crate) fn edit_mermaid_block(
        &self,
        revision: u64,
        range: Range<usize>,
    ) -> Result<(), String> {
        let (owner, at) = self.view_of_diagram(revision, &range)?;
        if !owner.live_source() {
            drop(owner);
            return self.edit_block_in_source(revision, range);
        }
        let open = owner.closed_diagram(at).is_none() && owner.diagrams.get();
        if open && owner.session.is_editable() {
            return Ok(());
        }
        owner.open_diagram_source(revision, range)
    }
}
