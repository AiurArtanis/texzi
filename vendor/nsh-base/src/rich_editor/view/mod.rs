//! `RichEditor`: the native editing view over an [`EditorState`]
//! (`nsh/base`), after ProseMirror's `EditorView`.
//!
//! The view renders the document with primitives: a view per block (its
//! node type's part, which the app styles by name), a text per textblock
//! whose spans are its text with their marks' parts, node views
//! ([`NodeView`]) for the types the app renders itself, and the plugins'
//! decorations. Input becomes transactions natively: typed text goes
//! through plugins' `handle_text_input` (input rules) before it is
//! inserted, keys through their `handle_key_down` (keymaps) before the base
//! keymap and the view's caret movement, presses through their click hooks
//! before they select, and pastes through the clipboard hooks. The text
//! the platforms take keys, text and input methods with is an invisible
//! native input at the caret, as the code `Editor`'s. Changes go through
//! the [`EditorSession`] the view shares with the app, which hears of them
//! afterwards: the main thread never waits for JS.
//!
//! `docs/dev/rich-editor.md` has the design.

mod block_handles;
mod block_heights;
mod code_scroll;
mod controller;
mod folding;
mod gutter;
pub use gutter::source_gutter_width;
mod geometry;
pub use geometry::ReadingAnchor as RichReadingAnchor;
mod keys;
mod node_view;
mod outline;
mod parts;
mod render;
mod session;
mod table;
mod table_anchor;
mod thumb;
mod touch;

use std::collections::BTreeMap;

use nsh_core::prelude::*;
use serde_json::Value;

use self::controller::Rv;
pub use self::table_anchor::{TableAnchor, TableAnchorGeometry};
pub use self::{
    node_view::{MarkView, NodeView, NodeViewCx, NodeViewEvent},
    parts::{PartStyles, RichEditorClasses, RichEditorStyles},
    session::{
        BlockFooter, DispatchTransaction, EditorSession, EventListener, InputEvent, InputGuard,
        NodeViews, SESSION_TS_TYPE, SessionEvent, SessionEventKind, SessionJs, Subscriber,
        SubscriptionId, ViewGeometry, ViewRequest, set_session_js,
    },
};
use crate::rich_editor::state::EditorState;

/// A rich text editor over a document the schema defines.
#[derive(Clone, Copy, PartialEq, Props)]
pub struct RichEditorProps {
    /// The editor the view shows and edits, shared with the app's code
    /// (its state, commands, node views). Taken when the view is made: a
    /// new session needs a new view (a `key`).
    pub editor: Prop<Option<EditorSession>>,
    /// Sets the initial vertical scroll offset when this view mounts.
    pub initial_scroll_offset: Prop<Option<Point<Points>>>,
    /// Use the workbench's native overlay indicator for the document viewport.
    #[prop(default)]
    pub native_overlay_scrollbar: Prop<bool>,
    /// Enable per-view Markdown heading and nested list disclosures.
    /// Set when the view mounts. Fold state never enters the document.
    #[prop(default)]
    pub outline_folding: Prop<bool>,
    /// Show a direct drag grip on visible, editable top-level paragraphs.
    #[prop(default)]
    pub block_drag_handles: Prop<bool>,
    /// Without an `editor`: the schema, as JSON (ProseMirror's spec of
    /// `nodes` and `marks`; default the starter schema: paragraphs,
    /// headings, quotes, code, lists, images and the common marks).
    pub schema: Prop<Option<Value>>,
    /// Without an `editor`: the first document, as ProseMirror's JSON
    /// (default an empty document).
    pub content: Prop<Option<Value>>,
    /// Without an `editor`: the built-in behavior, by name: `"starter"`
    /// (the starter's keymap and input rules, the base keymap and the
    /// history), `"history"`, `"baseKeymap"`, `"markdown"` (Markdown
    /// shortcuts, paste and copy). Default `["starter"]`.
    pub plugins: Prop<Option<Vec<SharedString>>>,
    /// Single keystrokes owned by the host application, in `nsh/keymap`
    /// syntax (`"mod+o"`, for example). While focused, this view leaves
    /// equivalent strokes unbound so the host's keymap or native menu can
    /// handle them. The host must install those commands itself. Default
    /// empty preserves the view's own bindings; invalid entries are ignored.
    #[prop(default)]
    pub application_shortcuts: Prop<Vec<SharedString>>,
    /// The document can be edited (default true); plugins can make it
    /// read-only too. A read-only editor still selects and copies.
    #[prop(default = true)]
    pub editable: Prop<bool>,
    /// Shown in an empty textblock while the document has no content
    /// (Tiptap's placeholder extension): the one the selection is in, at
    /// the document's top level, while the document can be edited (`showOnlyCurrent`, `includeChildren`,
    /// `showOnlyWhenEditable`), in the block's own typography and the
    /// `placeholder` part. The block an input method composes in shows
    /// the composition instead.
    pub placeholder: Prop<Option<SharedString>>,
    /// Placeholders by node type name (`{ heading: "Heading", paragraph:
    /// "Write…" }`), over `placeholder` for the blocks of those types.
    pub placeholders: Prop<Option<BTreeMap<String, String>>>,
    /// Placeholders show only while the document can be edited (default
    /// true).
    #[prop(default = true)]
    pub show_only_when_editable: Prop<bool>,
    /// Only the empty block the selection's anchor is in shows its
    /// placeholder (default true); `false`: every empty block.
    #[prop(default = true)]
    pub show_only_current: Prop<bool>,
    /// Empty blocks nested in others (in quotes, list items) show
    /// placeholders too (default false: the document's top level only).
    #[prop(default)]
    pub include_children: Prop<bool>,
    /// Which blocks around the selection take the `focusedNode` part while
    /// the editor has the focus (Tiptap's focus extension): `"all"` (the
    /// default: every block the selection is in), `"deepest"` (the
    /// innermost) or `"shallowest"` (the top-level one).
    pub focus_mode: Prop<Option<SharedString>>,
    /// The editor takes the focus when it appears.
    #[prop(default)]
    pub auto_focus: Prop<bool>,
    /// Optional automation ID of the native input used for keys and IME.
    pub keyboard_input_id: Prop<Option<SharedString>>,
    /// Optional automation ID for the document scroll view in a multi-editor window.
    pub document_scroll_id: Prop<Option<SharedString>>,
    /// Classes of the editor's parts and of the document's nodes and marks
    /// (by type name), after their own styles.
    #[prop(default)]
    pub classes: Prop<RichEditorClasses>,
    /// Preferred display width for top-level tables with unsized columns.
    /// Explicit saved widths and drag previews still take precedence.
    pub table_display_width: Prop<Option<Points>>,
    /// Center Markdown cells, paint their header and body rows separately,
    /// and keep table resize gestures unavailable. Reorder grips still work.
    #[prop(default)]
    pub markdown_table_layout: Prop<bool>,
    /// Keep authored code lines inside their own horizontal viewports.
    #[prop(default)]
    pub code_block_horizontal_scroll: Prop<bool>,
    /// Reserve a leading column for the supported block folding controls.
    #[prop(default)]
    pub leading_block_gutter: Prop<bool>,
    /// Folded model positions captured from this view before a remount.
    #[prop(default)]
    pub initial_collapsed_blocks: Prop<Vec<u32>>,
    /// Rich block positions annotated with their logical source lines.
    #[prop(default)]
    pub source_line_numbers: Prop<Vec<RichEditorLineNumber>>,
    /// Show each labeled block's 1-based index; its source line remains available.
    #[prop(default)]
    pub number_projected_blocks: Prop<bool>,
    /// Number of lines in the displayed coordinate system, for a stable column width.
    #[prop(default)]
    pub source_line_count: Prop<u32>,
    /// Inline styles of the parts, over their classes.
    #[prop(default)]
    pub styles: Prop<RichEditorStyles>,
    /// What screen readers call the editor.
    pub accessibility_label: Prop<Option<SharedString>>,
    /// Shows the input accessory with this `nativeID` over the keyboard
    /// while the editor has the focus (`input_accessory_view`, TS
    /// `InputAccessoryView` of `nsh/mobile`; iOS), as `Input`'s
    /// `input_accessory` (TS `ios={{ inputAccessoryViewID }}`) does. The
    /// platforms without one show nothing.
    #[prop(rename = "inputAccessoryViewID")]
    pub input_accessory: Prop<Option<SharedString>>,
    /// Tiptap's bubble menu: shown next to the selection while the app
    /// fills it (the app decides when, from the session's state: a link
    /// under the caret, a selection of text), above it, below it where
    /// there is no room, in an overlay that follows the text as it
    /// scrolls. It looks like nothing: the app's content is the menu.
    pub bubble_menu: Prop<Option<Slot>>,
    /// Where the bubble menu goes against the selection (default
    /// `"top"`; it flips to the other side without room).
    #[prop(default = Placement::Top)]
    pub bubble_menu_placement: Prop<Placement>,
    /// The gap between the selection and the bubble menu (default 8).
    #[prop(default = px(8.0))]
    pub bubble_menu_offset: Prop<Points>,
    /// The app's own layer over the document, inside the box that scrolls:
    /// what it holds moves with the text in the same frame (a block's
    /// handle in the margin, a marker beside a node). It covers the
    /// content box and takes no press itself; the app places its children
    /// in the content box's points, where `nodeRect` and `coordsAtPos`
    /// answer.
    pub content_layer: Prop<Option<Slot>>,
    /// The host's overlay fixed to this editor's visible viewport. The
    /// layer passes pointer events through outside the host's controls.
    pub viewport_layer: Prop<Option<Slot>>,
    /// The top of the scroll view covered by the host's fixed overlay.
    /// The document still paints there; caret and viewport tools use the
    /// unobstructed area below it.
    #[prop(default = px(0.0))]
    pub viewport_top_inset: Prop<Points>,
    /// Optional padding of the scrolling document, inside the scrollbars and overlays.
    pub content_padding: Prop<Option<EdgeInsets>>,
    /// Let a long document scroll past its last block far enough to center
    /// the caret. The extra space is outside the intrinsic document flow.
    #[prop(default = false)]
    pub centered_caret_scroll_tail: Prop<bool>,
}

/// A block's starting model position and 1-based authored line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, JsObject)]
pub struct RichEditorLineNumber {
    pub position: u32,
    pub line: u32,
}

/// A change of a `RichEditor`'s document. The document itself is read on
/// demand (`docJson()`), never sent with every change.
#[derive(Debug, Clone, Copy, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct RichEditorChange {
    /// The state's revision after the change (it counts the transactions
    /// applied).
    pub revision: u64,
}

/// A file pasted into a `RichEditor` with its bytes (an image, a screenshot).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct RichEditorFile {
    /// Its name (`image.png` for an image without one).
    pub name: String,
    /// Its MIME type (`image/png`).
    pub mime: String,
    /// Its bytes.
    pub data: Vec<u8>,
}

/// Files pasted into a `RichEditor`, which the app inserts as it likes (an
/// image node, a link to a saved copy): the editor inserts nothing for them,
/// as Tiptap's file handler leaves them to its `onPaste`.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct RichEditorPastedFiles {
    /// Files with their bytes, in the platform's order.
    pub files: Vec<RichEditorFile>,
    /// `file:` URLs of local files copied in a file manager.
    pub uris: Vec<String>,
}

/// A `RichEditor`'s selection, in document positions.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct RichEditorSelection {
    /// The kind: `"text"`, `"node"`, `"all"` or a custom kind's id.
    pub kind: String,
    /// Where it was started.
    pub anchor: u32,
    /// Where it was extended to (the caret).
    pub head: u32,
    /// Its start.
    pub from: u32,
    /// Its end.
    pub to: u32,
    /// Whether it selects nothing (a caret).
    pub empty: bool,
}

impl RichEditorSelection {
    pub(crate) fn of(state: &EditorState) -> Self {
        let s = state.selection();
        Self {
            kind: s.json_id().to_owned(),
            anchor: s.anchor() as u32,
            head: s.head() as u32,
            from: s.from() as u32,
            to: s.to() as u32,
            empty: s.empty(),
        }
    }
}

/// A menu anchored to a visible paragraph in the requesting editor.
#[derive(Debug, Clone, Copy, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct RichEditorBlockMenu {
    /// True for an empty paragraph: show the insertion palette at its caret.
    pub insert_only: bool,
    /// Position before the block in the requesting session's document.
    pub pos: u32,
    /// Revision after selecting the block.
    pub revision: u64,
    /// Horizontal position in this window's content, in DIP.
    pub page_x: f32,
    /// Vertical position in this window's content, in DIP.
    pub page_y: f32,
}

/// The events of a [`RichEditor`].
#[derive(Debug, Clone, PartialEq, Event)]
#[non_exhaustive]
pub enum RichEditorEvent {
    /// The laid-out document's size changed (as `Input`'s
    /// `onContentSizeChange`): its full flow extent in points, offscreen
    /// blocks included, the `content` part's padding excluded.
    ContentSizeChange {
        /// The full flow extent in points.
        content_size: Size<Points>,
    },
    /// A table moved inside its horizontal viewport. Content overlays may need to reposition.
    TableScroll,
    /// The document changed.
    #[args(change)]
    Change(RichEditorChange),
    /// The selection changed.
    #[args(selection)]
    SelectionChange(RichEditorSelection),
    /// Files were pasted (images, files copied in a file manager): the
    /// selection is where the app inserts them.
    #[args(paste)]
    PasteFiles(RichEditorPastedFiles),
    /// The paragraph grip was clicked. A drag never emits this request.
    #[args(request)]
    BlockMenuRequest(RichEditorBlockMenu),
    /// The editor took the focus.
    Focus,
    /// The editor lost the focus.
    Blur,
    /// An input method started or ended composition in this view. Reports
    /// only state transitions, after the session and composition are
    /// updated; a cancel can end composition without a document change.
    #[args(composing)]
    CompositionChange(bool),
    /// A plain Escape at a text caret or gap cursor remained after the editor's own handlers.
    UnhandledEscape,
}

/// The methods of a [`RichEditor`]'s ref.
pub struct RichEditorApi {
    rv: Rv,
}

/// Serialize a selection through the same plugins as the mounted Copy command.
pub fn clipboard_item_for_slice(
    state: &super::state::EditorState,
    mut slice: super::model::Slice,
) -> nsh_core::prelude::ClipboardItem {
    use super::formats::{DomSerializer, slice_to_text};
    let selected = slice.clone();
    for plugin in state.plugins() {
        slice = plugin.transform_copied(state, slice);
    }
    let mut item = nsh_core::prelude::ClipboardItem::default();
    item.text = state
        .some_prop(|p| p.clipboard_text_serializer(state, &slice))
        .unwrap_or_else(|| slice_to_text(&slice));
    let mut html = DomSerializer::from_schema(state.schema()).serialize_for_clipboard(&slice);
    for plugin in state.plugins() {
        html = plugin.transform_copied_html(state, &selected, html);
    }
    item.html = Some(html);
    item
}

impl RichEditorApi {
    /// Observe settled scroll and layout events without running a geometry
    /// search for each intermediate block. At the top the only interested
    /// observer is restoring a pending reading position.
    pub fn observe_reading_top(&self, restoring: bool) -> Option<f32> {
        self.rv.initial_y.get();
        let top = self.rv.scroll_y.get().0;
        if restoring || top > 0.5 {
            self.rv.layout_rev.get();
            self.rv.visible_viewport();
        }
        (!self.initial_scroll_pending()).then_some(top)
    }

    /// Mounted input identity only, without accessing its text.
    pub fn input_node(&self) -> Option<nsh_core::NodeId> {
        self.rv.input.node()
    }
    /// Captures a reading position from the actual visible lines without
    /// changing the editor selection or requesting a second text layout.
    pub fn reading_anchor(&self) -> Option<RichReadingAnchor> {
        self.reading_anchor_at_scroll_top(self.rv.scroll_y.get_untracked())
    }

    /// The first visible reading position, subscribing to scroll, layout and viewport changes.
    pub fn visible_reading_anchor(&self) -> Option<RichReadingAnchor> {
        self.rv.layout_rev.get();
        let top = self.rv.scroll_y.get();
        let (inset, size) = self.rv.visible_viewport();
        self.rv.geo.borrow().reading_anchor(top + inset, size)
    }

    /// Captures a reading position that can be restored without the temporary scroll tail.
    pub fn reading_anchor_without_tail(&self) -> Option<RichReadingAnchor> {
        self.reading_anchor_at_scroll_top(px(self.scroll_top_without_tail()))
    }

    fn reading_anchor_at_scroll_top(&self, scroll_top: Points) -> Option<RichReadingAnchor> {
        let (inset, size) = untracked(|| self.rv.visible_viewport());
        self.rv
            .geo
            .borrow()
            .reading_anchor(scroll_top + inset, size)
    }

    /// Restores a reading anchor after the view has reflowed.
    pub fn restore_reading_anchor(&self, anchor: RichReadingAnchor) -> bool {
        let restored = self.rv.geo.borrow().reading_scroll_top(anchor);
        if let Some(top) = restored {
            let (inset, _) = untracked(|| self.rv.visible_viewport());
            self.rv.set_viewport_scroll(top - inset.0);
        }
        restored.is_some()
    }

    /// Keep only a pending reading destination measurable without moving the
    /// selection or publishing an estimated scroll. None releases the scope.
    pub fn prepare_reading_layout(&self, position: Option<usize>) {
        let rv = &self.rv;
        let target = position.map(|at| (at, render::unmeasured_text(rv, at)));
        if rv.reading_target.get_untracked() != target {
            rv.reading_target.set(target);
        }
    }

    /// Resolves a model-space reading position after the same document is
    /// mounted into a different view.
    pub fn restore_document_reading_position(
        &self,
        position: usize,
        affinity: Option<crate::rich_editor::state::Affinity>,
        offset: f32,
    ) -> bool {
        let anchor = self
            .rv
            .geo
            .borrow()
            .model_reading_anchor(position, affinity, offset);
        anchor.is_some_and(|anchor| self.restore_reading_anchor(anchor))
    }

    /// Transient view-local ranges. These never enter the document or undo history.
    pub fn set_external_decorations(&self, ranges: Vec<crate::rich_editor::state::Decoration>) {
        self.set_external_decorations_with_outline(ranges, None, Vec::new());
    }

    /// Pairs the inline highlights with one independently painted text range.
    /// The outline is local to this view and empty ranges mark a position.
    pub fn set_external_decorations_with_outline(
        &self,
        ranges: Vec<crate::rich_editor::state::Decoration>,
        outline: Option<(std::ops::Range<usize>, Hsla)>,
        mut points: Vec<(usize, Hsla)>,
    ) {
        points.sort_unstable_by_key(|(pos, _)| *pos);
        if self
            .rv
            .external_points
            .with_untracked(|old| old.as_ref() != points.as_slice())
        {
            self.rv.external_points.set(points.into());
        }
        if self.rv.external_outline.get_untracked() != outline {
            self.rv.external_outline.set(outline);
        }
        if *self.rv.external_decorations.borrow() == ranges {
            return;
        }
        *self.rv.external_decorations.borrow_mut() = ranges;
        let decorated = self.rv.sync_decorations(&self.rv.st.borrow());
        if decorated {
            self.rv.sync_marks();
            self.rv.deco_rev.update(|revision| *revision += 1);
        }
    }

    /// Folded block positions in this mounted view, for a same-revision remount.
    pub fn collapsed_block_positions(&self) -> Vec<u32> {
        self.rv.collapsed_block_positions()
    }

    /// Opens the existing block action menu from a toolbar for the selected
    /// node or the nearest editable block around the selection head.
    pub fn request_current_block_menu(&self) {
        let rv = &self.rv;
        let state = rv.session.state();
        let selection = state.selection();
        let head = selection.resolved_head();
        let positions = selection
            .as_node()
            .map(|_| selection.from())
            .into_iter()
            .chain((1..=head.depth).rev().map(|depth| head.before(depth)));
        let block = positions
            .filter_map(|pos| rv.tree.borrow().id_at(pos))
            .find(|&id| rv.offers_block_handle(id));
        if let Some(id) = block {
            rv.request_block_menu(id, None);
        }
    }

    /// The state of the mounted view, subscribing to its document and selection.
    pub fn selection_state(&self) -> EditorState {
        self.rv.doc_rev.get();
        self.rv.sel_rev.get();
        self.rv.session.state()
    }

    /// Rendered-document positions at the corners of this mounted viewport.
    /// Subscribes the caller to scroll, geometry and viewport-size changes.
    pub fn visible_document_range(&self) -> Option<std::ops::Range<usize>> {
        self.rv.layout_rev.get();
        let (inset, size) = self.rv.visible_viewport();
        let top = self.rv.scroll_y.get() + inset;
        if size.height.0 <= 0.0 || size.width.0 <= 0.0 {
            return None;
        }
        let geo = self.rv.geo.borrow();
        let pos = |x, y| match geo.hit(nsh_core::geometry::point(x, y))? {
            geometry::Hit::Text(p, _) | geometry::Hit::Node(p) => Some(p),
        };
        let from = pos(px(0.0), top)?;
        let to = pos(size.width, top + size.height)?;
        Some(from.min(to)..from.max(to))
    }

    /// The active paragraph relative to the unobstructed viewport, which
    /// may extend beyond either edge, and the viewport height in DIP.
    /// Document-wide selection keeps the last text anchor in this view.
    pub fn paragraph_viewport(&self) -> Option<(f32, f32, f32)> {
        self.rv.layout_rev.get();
        self.rv.sel_rev.get();
        let (inset, size) = self.rv.visible_viewport();
        let top = self.rv.scroll_y.get() + inset;
        let height = size.height.0;
        if height <= 0.0 {
            return None;
        }
        let state = self.rv.session.state();
        // An extended selection keeps its original paragraph in focus.
        let selection = state.selection();
        let all_anchor;
        let anchor = if selection.is_all() {
            let pos = self
                .rv
                .all_selection_paragraph_anchor(state.doc(), top, size)?;
            all_anchor = state.doc().resolve(pos).ok()?;
            &all_anchor
        } else {
            selection.resolved_anchor()
        };
        if !anchor.parent().is_textblock() {
            return None;
        }
        // Use the mounted paragraph's layout, not its endpoint carets.
        // The caret at a composition's start intentionally stays before
        // its preedit span, including when the span wraps at the end.
        let bounds = {
            let geo = self.rv.geo.borrow();
            geo.text_at(anchor.start(anchor.depth))
                .and_then(|id| geo.text_box(id))
                .map(|(origin, text)| (origin.y.0, text.frame.size.height.0))
                .filter(|(_, height)| *height > 0.0)
        };
        let Some((y, paragraph_height)) = bounds else {
            // A remote anchor can be outside the mounted block window.
            // Its logical side of the viewport remains exact.
            let visible = self.visible_document_range()?;
            let pos = anchor.pos;
            return if pos < visible.start {
                Some((-1.0, 0.0, height))
            } else if pos >= visible.end {
                Some((height, height + 1.0, height))
            } else {
                None
            };
        };
        Some((y - top.0, y + paragraph_height - top.0, height))
    }

    /// Document coordinate at the top of the unobstructed viewport layer.
    pub fn viewport_scroll_origin(&self) -> Points {
        self.rv.scroll_y.get() + self.rv.visible_viewport().0
    }
}

#[methods]
impl RichEditorApi {
    /// Takes the focus.
    pub fn focus(&self) {
        self.rv.focus();
    }

    /// Gives the focus up.
    pub fn blur(&self) {
        self.rv.blur();
    }

    /// The document, as ProseMirror's JSON.
    pub fn doc_json(&self) -> Value {
        self.rv.session.state().doc().to_json()
    }

    /// The whole state (document, selection, plugins' states), as JSON.
    pub fn state_json(&self) -> Value {
        self.rv.session.state().to_json()
    }

    /// The selection.
    pub fn selection(&self) -> RichEditorSelection {
        RichEditorSelection::of(&self.rv.session.state())
    }

    /// The visible primary caret's distance from the top of the viewport.
    pub fn viewport_caret_top(&self) -> Option<f32> {
        self.rv.viewport_caret_top()
    }

    /// Reveals the primary caret after its block is laid out, without
    /// dispatching an edit or replacing the selection.
    pub fn reveal_primary_caret(&self, viewport_top: Option<f32>) {
        self.rv.reveal_primary_caret(viewport_top);
    }

    /// How far the rich document is scrolled vertically.
    pub fn scroll_top(&self) -> f32 {
        self.rv.scroll_y.get_untracked().0
    }

    /// The offset that can be restored without the temporary scroll tail.
    pub fn scroll_top_without_tail(&self) -> f32 {
        let tail = self.rv.laid_out_scroll_tail.get();
        if tail == px(0.0) {
            return self.scroll_top();
        }
        let max = (self.rv.content_height.get_untracked()
            - tail
            - self.rv.viewport.get_untracked().height)
            .max(px(0.0));
        self.scroll_top().min(max.0)
    }

    /// True until the laid-out scroll view reports its startup offset.
    pub fn initial_scroll_pending(&self) -> bool {
        self.rv.initial_y.get_untracked().offset().is_some()
    }

    /// Restores a saved vertical position in the current rich layout.
    pub fn set_scroll_top(&self, top: f32) {
        if top.is_finite() {
            self.rv.set_viewport_scroll(top);
        }
    }

    /// Replaces the document with `doc` (ProseMirror's JSON), as a change
    /// undo takes back; an error (a rejection in TSX) when `doc` is not a
    /// document of the editor's schema.
    pub fn set_doc_json(&self, doc: Value) -> Result<(), String> {
        self.rv.set_doc_json(&doc)
    }

    /// Types `text` at the selection, as typing it would (input rules
    /// included).
    pub fn insert_text(&self, text: String) {
        self.rv.text_input(&text, false);
    }

    /// Selects `anchor..head` (document positions; a node or the nearest
    /// valid place where they are no text positions).
    pub fn set_selection(&self, anchor: u32, head: u32) {
        self.rv.select_range(anchor as usize, head as usize);
    }
}

/// A rich text editor: the document of an [`EditorSession`] rendered with
/// native views (every node and mark a part the app styles by name, node
/// views for the types the app renders itself, the plugins' decorations),
/// a caret and selection, the platform's typing, input methods, keys,
/// presses, drags and clipboard turned into transactions natively.
#[component(methods = RichEditorApi)]
pub fn RichEditor(props: RichEditorProps, cx: Scope<RichEditorEvent>) -> impl IntoElement {
    let rv = Rv::new(props, cx);
    cx.methods(RichEditorApi { rv: rv.clone() });
    render::render(rv)
}
