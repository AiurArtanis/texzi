//! The view's controller: the session it shows, the tree of rendered
//! blocks and their ids, the geometry, the revisions bindings subscribe to,
//! and what typing, keys, presses, drags, the clipboard and input methods
//! do: each becomes a transaction on the session, after the plugins' hooks
//! had their turn.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use nsh_core::{
    element::Answer,
    input::PRESS_SLOP,
    keymap::{Keystroke, Modifiers, When},
    platform::Os,
    prelude::*,
};
use serde_json::Value;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use super::{
    RichEditorChange, RichEditorEvent, RichEditorFile, RichEditorPastedFiles, RichEditorProps,
    RichEditorSelection,
    geometry::{DOC, Geometry, Hit, slot_id},
    keys::{self, Move, Unit},
    node_view::{NodeView, NodeViewEvent},
    session::{
        EditorSession, InputEvent, NodeViews, ViewGeometry, ViewRequest, parse_paste,
        paste_transaction,
    },
    table::{TableGesture, TablePreview},
};
use crate::{
    autoscroll::{self, AutoScroll},
    rich_editor::{
        commands::base_keymap,
        extensions::{HistoryOptions, Keymap, KeymapOptions, history, starter},
        js::{RichClipboardContent, SliceJson, paste_hooks},
        model::{Fragment, Mark, Node, SchemaSpec, Slice, utf16_len, utf16_slice},
        state::{
            Affinity, ClickEvent, Decoration, EditorState, EditorStateConfig, GapCursor, KeyEvent,
            NodeSelection, Plugin, Selection, TextSelection, Transaction, TransactionOrigin,
        },
        tables::{CellSelection, cell_around, find_cell, is_table, table_role},
        transform::drop_point,
    },
    sink_text::{sink_edit, utf16_to_byte},
};

/// The sink is emptied once it holds this many bytes (and no composition
/// is in progress).
const SINK_LIMIT: usize = 256;

/// How long a forward move of the sink's own caret waits for the text it
/// may belong to (`sink_selection`).
const SINK_TEXT_WAIT: Duration = Duration::from_millis(50);

/// The meta prosemirror-view sets on a selection the pointer made (a
/// press, a drag, a touch), which plugins tell it from the keyboard's by.
const POINTER_META: &str = "pointer";

/// How much nearer a drop place that takes a block as it is counts than
/// one that takes it wrapped, between blocks.
const DIRECT_SLACK: f32 = 6.0;
/// How many half-line steps a caret moving up or down probes past a gap
/// between blocks before it takes the document's edge.
const GAP_PROBES: usize = 64;

/// A rendered block: its id (kept while the block is the same block across
/// changes), its node and the box its frame is measured in.
#[derive(Clone, Debug)]
pub(crate) struct BlockItem {
    pub(crate) id: u64,
    pub(crate) node: Node,
    pub(crate) context: super::parts::BlockContext,
    /// From the document parent, which need not be the rendering box.
    pub(super) marked: bool,
    /// The id of the box its frame is measured in.
    pub(crate) parent: u64,
}

impl PartialEq for BlockItem {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.parent == other.parent
            && self.context == other.context
            && self.marked == other.marked
            && self.node.ptr_eq(&other.node)
    }
}

/// The blocks' ids, positions and tables.
#[derive(Default)]
pub(crate) struct Tree {
    pub(super) folds: super::folding::Folds,
    pub(crate) children: HashMap<u64, Vec<BlockItem>>,
    pub(crate) positions: rustc_hash::FxHashMap<u64, usize>,
    pub(crate) by_pos: rustc_hash::FxHashMap<usize, u64>,
    pub(crate) tables: Vec<(u64, Node)>,
    pub(super) regular_tables: rustc_hash::FxHashMap<u64, super::table::RegularGrid>,
    /// The tables in each box around a table (the blocks and node views'
    /// slots it is in, and the document's box, [`DOC`]): what a move of
    /// the box moves.
    pub(crate) table_holders: rustc_hash::FxHashMap<u64, Vec<u64>>,
    /// Top-level views reused for different content during the current walk.
    changed_roots: Vec<u64>,
    /// The boxes the walk is in, outermost first.
    path: Vec<u64>,
    next: u64,
}

impl Tree {
    /// A single replacement in a flat paragraph document keeps the same
    /// block ids and contexts as walk(). Validate the complete shape before
    /// mutating anything; in particular a moved pointer wins over slot reuse.
    fn patch_paragraph(&mut self, geo: &mut Geometry, views: &NodeViews, doc: &Node) -> bool {
        let n = doc.child_count();
        if n < 2
            || !self.folds.is_open()
            || views.get("paragraph").is_some()
            || self.children.len() != 1
            || self.positions.len() != n
            || self.by_pos.len() != n
            || geo.text_order.len() != n
            || geo.texts.len() != n
            || !geo.atoms.is_empty()
        {
            return false;
        }
        let Some(items) = self.children.get_mut(&DOC) else {
            return false;
        };
        if items.len() != n {
            return false;
        }
        let mut changed = None;
        for (i, (item, node)) in items.iter().zip(doc.content().iter()).enumerate() {
            if item.parent != DOC
                || node.ty().name() != "paragraph"
                || geo.text_order[i].1 != item.id
            {
                return false;
            }
            if item.node.ptr_eq(node) {
                continue;
            }
            if changed.is_some()
                || item.node.ty() != node.ty()
                || item.context.image_paragraph
                || super::parts::RichEditorClasses::is_standalone_image_paragraph(node)
                || !node.is_textblock()
                || node.is_leaf()
            {
                return false;
            }
            changed = Some(i);
        }
        let Some(i) = changed else {
            return false;
        };
        let new = doc.child(i);
        if items[i + 1..].iter().any(|b| b.node.ptr_eq(new)) {
            return false;
        }
        let id = items[i].id;
        let old_size = items[i].node.node_size();
        let new_size = new.node_size();
        items[i].node = new.clone();
        self.changed_roots.clear();
        self.changed_roots.push(id);
        if old_size != new_size {
            // Remove the entire old suffix first: even an ordinary paste
            // can move a start exactly onto another block's former start.
            let (prefix, tail) = geo.text_order.split_at_mut(i + 1);
            if prefix.len() < tail.len() {
                self.by_pos.clear();
                for &(start, id) in prefix.iter() {
                    self.by_pos.insert(start - 1, id);
                }
            } else {
                for &(start, _) in tail.iter() {
                    self.by_pos.remove(&(start - 1));
                }
            }
            // All subsequent paragraphs are unchanged, so their starts
            // move by the exact same amount in document coordinates.
            for (start, id) in tail.iter_mut() {
                *start = *start - old_size + new_size;
                *self.positions.get_mut(id).unwrap() = *start - 1;
                self.by_pos.insert(*start - 1, *id);
                geo.texts.get_mut(id).unwrap().start = *start;
            }
        }
        true
    }

    pub(crate) fn pos(&self, id: u64) -> Option<usize> {
        self.positions.get(&id).copied()
    }

    pub(crate) fn id_at(&self, pos: usize) -> Option<u64> {
        self.by_pos.get(&pos).copied()
    }
}

/// What the decorations say about one block.
#[derive(Default, PartialEq)]
pub(crate) struct BlockMarks {
    /// The attributes of its node decorations.
    pub(crate) node: Vec<crate::rich_editor::model::Attrs>,
    /// The decorations of its text, whose content starts at position 1 here.
    pub(crate) text: Vec<Decoration>,
}

impl BlockMarks {
    /// A text attribute of a node decoration.
    pub(crate) fn attr(&self, key: &str) -> Option<String> {
        let found = self.node.iter().find_map(|attrs| attrs.get(key)?.as_str());
        found.map(str::to_owned)
    }
}

/// Tells each block of its own decorations only. A long table has one block
/// per cell, and a key usually changes the decorations of one.
#[derive(Default)]
pub(crate) struct Marked {
    /// Each mounted view has a signal of its own, and a number.
    signals: rustc_hash::FxHashMap<u64, Vec<(u64, Signal<Option<Rc<BlockMarks>>>)>>,
    views: u64,
    now: rustc_hash::FxHashMap<u64, Rc<BlockMarks>>,
}

type BlockActive = (bool, bool);
type BlockRects = Vec<Bounds<Points>>;

#[derive(Default)]
pub(crate) struct ActiveBlocks {
    signals: rustc_hash::FxHashMap<u64, Signal<BlockActive>>,
    selected: Option<u64>,
    focused: rustc_hash::FxHashSet<u64>,
}

#[derive(Default)]
pub(crate) struct SelRects {
    signals: rustc_hash::FxHashMap<u64, Signal<BlockRects>>,
    active: rustc_hash::FxHashSet<u64>,
}

/// The content's offset from the page (content less page) and the scroll
/// offset it was noted at.
type PageOffset = (Point<Points>, Points);

/// A press being dragged.
#[derive(Debug, Clone)]
struct Drag {
    /// The selection's anchor.
    anchor: usize,
    /// The press in the content less the press in the root.
    shift: Point<Points>,
    /// The scroll offset at the press.
    scroll: Points,
    /// Set when the press started inside the selection (or on a draggable
    /// node): the drag moves what is selected rather than selecting.
    moving: Option<Moving>,
    /// Pressed with Mod: a selection the drag makes across blocks covers
    /// them whole on release (Tiptap's NodeRange).
    blocks: bool,
}

/// The pointer's original gesture stays available to the normal drag route
/// if it leaves the native press slop. Until then the caret stays in place.
struct CompletedClick {
    doc: Node,
    revision: u64,
    selection: Selection,
    plugin: Plugin,
    range: Range<usize>,
    press: PointerPress,
    read_only: bool,
}

struct PointerPress {
    at: Point<Points>,
    page: Point<Points>,
    hit: Hit,
    modifiers: Modifiers,
}

impl CompletedClick {
    fn arm(
        state: &EditorState,
        event: &ClickEvent,
        press: PointerPress,
        on_text_range: &dyn Fn(usize, usize) -> bool,
    ) -> Option<Self> {
        let Hit::Text(pos, _) = press.hit else {
            return None;
        };
        let (plugin, range) = state.plugins().iter().find_map(|plugin| {
            let range = plugin.completed_click_target(state, pos, event, on_text_range)?;
            on_text_range(range.start, range.end).then_some((plugin.clone(), range))
        })?;
        Some(Self {
            doc: state.doc().clone(),
            revision: state.revision(),
            selection: state.selection().clone(),
            plugin,
            range,
            press,
            read_only: event.read_only,
        })
    }

    fn within_slop(&self, page: Point<Points>) -> bool {
        (page.x - self.press.page.x)
            .0
            .hypot((page.y - self.press.page.y).0)
            <= PRESS_SLOP.0
    }

    fn take_drag(pending: &mut Option<Self>, page: Point<Points>) -> Option<Self> {
        pending.take_if(|click| !click.within_slop(page))
    }

    fn current(&self, state: &EditorState, read_only: bool) -> bool {
        self.read_only == read_only
            && self.doc.ptr_eq(state.doc())
            && self.revision == state.revision()
            && &self.selection == state.selection()
            && state.plugins().iter().any(|p| Arc::ptr_eq(p, &self.plugin))
    }

    fn finish(
        self,
        state: &EditorState,
        pos: usize,
        page: Point<Points>,
        event: &ClickEvent,
        on_text_range: &dyn Fn(usize, usize) -> bool,
        dispatch: &mut dyn FnMut(Transaction),
    ) {
        if self.within_slop(page)
            && self.current(state, event.read_only)
            && on_text_range(self.range.start, self.range.end)
            && self
                .plugin
                .completed_click_target(state, pos, event, on_text_range)
                == Some(self.range.clone())
        {
            self.plugin
                .handle_completed_click(state, self.range, dispatch);
        }
    }
}

/// What a drag that started inside the selection carries
/// (prosemirror-view's `Dragging`).
#[derive(Debug, Clone)]
struct Moving {
    /// The selection's content.
    slice: Slice,
    /// Whether the source is deleted (a move, not a copy).
    moved: bool,
    /// What a release without a drag selects: a caret at the press.
    click: Option<Selection>,
    /// The dragged range, deleted on a move rather than the selection
    /// (prosemirror-view's `dragging.node`: a plugin may turn a selected
    /// table into its cells while it is dragged).
    source: Option<(usize, usize)>,
}

/// What the native input that takes typed text holds.
#[derive(Debug, Default)]
struct Sink {
    text: String,
    /// Where the editor's caret stands in `text` (bytes), when not at its
    /// end: the platform moved the sink's own caret (an input method that
    /// types a pair of brackets and puts its caret between them).
    caret: Option<usize>,
    /// The sink's own caret as the platform last reported it (UTF-16), to
    /// be read against the text it belongs to (`follow_sink_caret`).
    reported: Option<u32>,
    emptied: Option<String>,
    composing: bool,
    /// The composition whose commit is still to come (its id).
    composition: Option<i64>,
    /// The sink's text last reported while composing, taken when the
    /// composition ends.
    held: Option<String>,
}

#[derive(Clone, Copy)]
enum ParagraphAnchor {
    Text(usize),
    AllSelectionFallback(usize),
}

impl ParagraphAnchor {
    fn from_selection(selection: &Selection) -> Option<Self> {
        let anchor = selection.as_text()?.anchor();
        anchor
            .parent()
            .is_textblock()
            .then_some(Self::Text(anchor.pos))
    }
}

/// The view's controller. Cloned into the closures that need it.
#[derive(Clone)]
pub(crate) struct Rv {
    pub(crate) session: EditorSession,
    pub(crate) props: RichEditorProps,
    pub(crate) cx: Scope<RichEditorEvent>,
    /// The state rendered last.
    pub(crate) st: Rc<RefCell<EditorState>>,
    pub(crate) node_views: Rc<RefCell<NodeViews>>,
    pub(crate) tree: Rc<RefCell<Tree>>,
    pub(crate) geo: Rc<RefCell<Geometry>>,
    pub(crate) decorations: Rc<RefCell<Vec<Decoration>>>,
    pub(super) external_decorations: Rc<RefCell<Vec<Decoration>>>,
    marked: Rc<RefCell<Marked>>,
    pub(super) external_outline: Signal<Option<(std::ops::Range<usize>, Hsla)>>,
    pub(super) external_points: Signal<Rc<[(usize, Hsla)]>>,
    /// The document changed: the blocks.
    pub(crate) doc_rev: Signal<u64>,
    /// The selection changed.
    pub(crate) sel_rev: Signal<u64>,
    /// View-local model position for the active paragraph during Select All.
    paragraph_anchor: Rc<Cell<Option<ParagraphAnchor>>>,
    /// The decorations changed.
    pub(crate) deco_rev: Signal<u64>,
    /// A block's frame or a text's lines changed.
    pub(crate) layout_rev: Signal<u64>,
    pub(crate) block_heights: Rc<RefCell<super::block_heights::BlockHeights>>,
    pub(crate) block_heights_rev: Signal<u64>,
    pub(crate) block_layout: Signal<u64>,
    pub(super) fold_notice: Signal<bool>,
    /// The session has a state the view has not taken yet.
    notified: Signal<u64>,
    pub(crate) focused: Signal<bool>,
    pub(crate) blink: Signal<bool>,
    pub(crate) composition: Signal<Option<String>>,
    pub(crate) sink_value: Signal<String>,
    sink: Rc<RefCell<Sink>>,
    next_composition: Rc<Cell<i64>>,
    drag: Rc<RefCell<Option<Drag>>>,
    completed_click: Rc<RefCell<Option<CompletedClick>>>,
    /// Pastes waiting for the app's JS paste hooks, in order (text, HTML).
    pastes: Rc<RefCell<VecDeque<(String, String)>>>,
    /// A task is pasting the waiting pastes.
    pasting: Rc<Cell<bool>>,
    /// The number of the last cut. Only that one still deletes.
    cuts: Rc<Cell<u64>>,
    /// The content point less the page point of the last pointer over the
    /// content, and the scroll offset then: how a drag the app starts
    /// from a page point (a drag handle's) maps into the content.
    pointer: Rc<Cell<Option<PageOffset>>>,
    link_point: Rc<Cell<Option<Point<Points>>>>,
    pub(crate) link_cursor: Signal<bool>,
    /// A [`Rv::place`] measurement is in flight.
    placing: Rc<Cell<bool>>,
    /// Where a drag that moves the selection would drop it (the drop
    /// cursor).
    pub(super) block_hover: Signal<Vec<(usize, u64)>>,
    pub(crate) drop_at: Signal<Option<usize>>,
    /// The x Up and Down keep to.
    goal_x: Rc<Cell<Option<Points>>>,
    /// The node a node selection holds, as last told to its view.
    selected: Rc<RefCell<Option<(usize, Node)>>>,
    pub(crate) input: ElementRef,
    pub(crate) scroll: ElementRef,
    pub(crate) content: ElementRef,
    pub(crate) scroll_y: Signal<Points>,
    pub(super) initial_y: Signal<crate::initial_scroll::InitialScroll>,
    pub(super) thumb: Rc<super::thumb::ThumbScroll>,
    pub(super) reading_target: Signal<Option<(usize, Option<u64>)>>,
    pub(super) outline: Signal<Option<Rc<super::outline::Navigation>>>,
    pub(super) outline_id: Rc<Cell<u64>>,
    /// `scroll_y` outside the reactive graph, for the page queries JS
    /// asks (`pageCoordsAtPos`, `posAtPageCoords`).
    pub(crate) scrolled: Rc<Cell<Points>>,
    pub(crate) viewport: Signal<Size<Points>>,
    /// The content box's height, how far the scroll view scrolls.
    pub(crate) content_height: Signal<Points>,
    /// Root layout's most recently measured extra scroll extent.
    pub(super) laid_out_scroll_tail: Rc<Cell<Points>>,
    /// Intrinsic flow extent, without the content box's minimum viewport height.
    pub(crate) document_size: Signal<Size<Points>>,
    /// A drag scrolling on its own past the viewport's edge.
    autoscroll: Rc<RefCell<AutoScroll>>,
    /// A scroll request can arrive without moving the selection (e.g. Home
    /// when the caret is already at the start of a scrolled-away document).
    scroll_pending: Signal<bool>,
    selection_viewport_top: Rc<Cell<Option<f32>>>,
    pub(super) owner: Owner,
    blink_task: Rc<RefCell<Option<Spawned<()>>>>,
    base_keymap: Rc<Keymap>,
    /// A press on a table's handle or grip being dragged.
    pub(crate) table_gesture: Rc<RefCell<Option<TableGesture>>>,
    /// What that drag shows: a column's or row's new size, a drop line.
    pub(crate) table_preview: Signal<Option<TablePreview>>,
    pub(crate) hovered_table_cell: Signal<Option<u64>>,
    pub(super) hovered_table_row: super::table::HoveredRow,
    /// The selection a touch made, its handles and edit menu.
    pub(crate) touch: super::touch::Touch,
    /// Per-block `(selected, focused)` state, notified only for changed blocks.
    active_blocks: Rc<RefCell<ActiveBlocks>>,
    /// Per-textblock range selection rectangles, notified only for overlapped blocks.
    sel_rects: Rc<RefCell<SelRects>>,
    /// Per-table layout revisions, of the tables whose controls are drawn
    /// (`Rv::watch_table`), moved only for the tables a layout changes.
    pub(crate) table_revs: Rc<RefCell<rustc_hash::FxHashMap<u64, Signal<u64>>>>,
    /// Position of the current `NodeSelection`, `None` for any other selection.
    pub(crate) node_sel_pos: Signal<Option<usize>>,
}

impl Rv {
    pub(crate) fn new(props: RichEditorProps, cx: Scope<RichEditorEvent>) -> Rv {
        let session = props
            .editor
            .get_untracked()
            .unwrap_or_else(|| own_session(&props));
        let state = session.state();
        let mac = apple_keys();
        let base_keymap = Keymap::new(base_keymap_for(mac), &KeymapOptions { mac: Some(mac) })
            .unwrap_or_default();
        let initial_y = props
            .initial_scroll_offset
            .get_untracked()
            .map_or(px(0.0), |offset| offset.y);
        let initial_y = crate::initial_scroll::InitialScroll::new(initial_y);
        let y = initial_y.offset().unwrap_or_default();
        let rv = Rv {
            node_views: Rc::new(RefCell::new(session.node_views())),
            session,
            props,
            cx,
            st: Rc::new(RefCell::new(state.clone())),
            tree: Rc::default(),
            geo: Rc::default(),
            decorations: Rc::default(),
            external_decorations: Rc::default(),
            marked: Rc::default(),
            external_outline: signal(None),
            external_points: signal(Rc::from([])),
            doc_rev: signal(0),
            sel_rev: signal(0),
            paragraph_anchor: Rc::new(Cell::new(ParagraphAnchor::from_selection(
                state.selection(),
            ))),
            deco_rev: signal(0),
            layout_rev: signal(0),
            block_heights: Rc::default(),
            block_heights_rev: signal(0),
            block_layout: signal(0),
            fold_notice: signal(false),
            notified: signal(0),
            focused: signal(false),
            blink: signal(true),
            composition: signal(None),
            sink_value: signal(String::new()),
            sink: Rc::default(),
            next_composition: Rc::new(Cell::new(1)),
            drag: Rc::default(),
            completed_click: Rc::default(),
            pastes: Rc::default(),
            pasting: Rc::default(),
            cuts: Rc::default(),
            pointer: Rc::default(),
            link_point: Rc::default(),
            link_cursor: signal(false),
            placing: Rc::default(),
            block_hover: signal(Vec::new()),
            drop_at: signal(None),
            goal_x: Rc::default(),
            selected: Rc::default(),
            input: element_ref(),
            scroll: element_ref(),
            content: element_ref(),
            scroll_y: signal(y),
            initial_y: signal(initial_y),
            thumb: super::thumb::ThumbScroll::new(),
            reading_target: signal(None),
            outline: signal(None),
            outline_id: Rc::default(),
            scrolled: Rc::new(Cell::new(y)),
            viewport: signal(Size::default()),
            content_height: signal(px(0.0)),
            laid_out_scroll_tail: Rc::new(Cell::new(px(0.0))),
            document_size: signal(Size::default()),
            autoscroll: Rc::default(),
            scroll_pending: signal(false),
            selection_viewport_top: Rc::default(),
            owner: Owner::current(),
            blink_task: Rc::default(),
            base_keymap: Rc::new(base_keymap),
            table_gesture: Rc::default(),
            table_preview: signal(None),
            hovered_table_cell: signal(None),
            hovered_table_row: Default::default(),
            touch: super::touch::Touch::new(),
            active_blocks: Rc::default(),
            sel_rects: Rc::default(),
            table_revs: Rc::default(),
            node_sel_pos: signal(None),
        };
        rv.sync_tree(&state);
        rv.restore_collapsed_blocks(&state);
        rv.sync_decorations(&state);
        rv.sync_marks();
        rv.sync_active_blocks();
        rv.connect();
        rv
    }

    /// Subscribes to the session and binds the keys while focused.
    fn connect(&self) {
        let viewport = self.viewport;
        let padding = self.props.content_padding;
        let width = computed(move || {
            let padding = padding.get().unwrap_or_default();
            viewport.get().width - padding.left - padding.right
        });
        let rv = self.clone();
        effect(move || {
            width.get();
            let pixel_ratio = nsh_core::element::pixel_ratio();
            nsh_core::element::font_scale();
            rv.props.classes.with(|_| ());
            rv.props.styles.with(|_| ());
            rv.block_heights.borrow_mut().reset_layout(pixel_ratio);
            rv.block_layout.update(|epoch| *epoch += 1);
            rv.block_heights_rev.update(|rev| *rev += 1);
        });
        // Sessions change inside JS's calls (`run`), on other threads and
        // in the view's own handlers, where the components' graph may not
        // be entered: subscribers only mark the change and wake a task,
        // which writes the view's signals on the engine thread.
        let wake = Wake::default();
        let changed = wake.clone();
        let id = self.session.subscribe(Arc::new(move |_| changed.wake()));
        let pending: Arc<std::sync::Mutex<Vec<ViewRequest>>> = Arc::default();
        let queue = pending.clone();
        let requested = wake.clone();
        let hook = self.session.attach_view(Arc::new(move |request| {
            queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(request);
            requested.wake();
        }));
        let notified = self.notified;
        spawn(async move {
            loop {
                wake.wait().await;
                notified.update(|n| *n += 1);
            }
        });
        let geometry = self.session.attach_geometry(Arc::new(GeometryHandle {
            thread: std::thread::current().id(),
            geo: self.geo.clone(),
            tree: self.tree.clone(),
            state: self.st.clone(),
            pointer: self.pointer.clone(),
            scrolled: self.scrolled.clone(),
        }));
        let session = self.session.clone();
        let completed_click = self.completed_click.clone();
        cleanup(move || {
            completed_click.borrow_mut().take();
            session.unsubscribe(id);
            session.unsubscribe(hook);
            session.unsubscribe(geometry);
            session.set_focused(false);
        });
        let rv = self.clone();
        effect(move || {
            rv.notified.get();
            let requests: Vec<ViewRequest> =
                std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
            untracked(|| {
                let state = rv.session.state();
                rv.take_state(state);
                for request in requests {
                    match request {
                        ViewRequest::Focus => rv.focus(),
                        ViewRequest::Blur => rv.blur(),
                        ViewRequest::DragBlock { pos, page } => {
                            rv.drag_block(pos, page);
                        }
                        ViewRequest::DragTo(page) => rv.drag_to(page),
                        ViewRequest::EndDrag => rv.release(),
                        ViewRequest::Place => rv.place(),
                    }
                }
            });
        });
        let rv = self.clone();
        effect(move || {
            if !rv.focused.get() {
                return;
            }
            let host_keys = rv.application_keys();
            for spec in keys::key_table().into_iter().filter(|spec| !spec.copy) {
                if rv.host_owns(&host_keys, &spec.keystroke) {
                    continue;
                }
                let rv = rv.clone();
                let event = spec.event.clone();
                on_key_with(
                    &spec.keystroke,
                    KeyOptions {
                        when: When::Always,
                        repeat: spec.repeat,
                        for_focus: true,
                        ..Default::default()
                    },
                    move |_| rv.key(&event),
                );
            }
        });
        // Copy, bound again as the selection empties or fills: with nothing
        // selected in the editor the key also goes on to the platform, whose
        // Copy takes what is selected around it (a chat's messages above its
        // composer, which keeps the focus while they are selected), as an
        // `Input`'s does. Plugins still hear it.
        let rv = self.clone();
        let copy_keys: Vec<keys::KeySpec> = keys::key_table()
            .into_iter()
            .filter(|spec| spec.copy)
            .collect();
        effect(move || {
            if !rv.focused.get() {
                return;
            }
            rv.sel_rev.get();
            let empty = untracked(|| rv.session.state().selection().empty());
            let host_keys = rv.application_keys();
            for spec in &copy_keys {
                if rv.host_owns(&host_keys, &spec.keystroke) {
                    continue;
                }
                let rv = rv.clone();
                let event = spec.event.clone();
                on_key_with(
                    &spec.keystroke,
                    KeyOptions {
                        when: When::Always,
                        for_focus: true,
                        pass_through: empty,
                        ..Default::default()
                    },
                    move |_| rv.key(&event),
                );
            }
        });
        self.watch_outline();
        // A restored selection predates this view's scroll requests. Only its
        // table needs horizontal reveal; preserve the document reading anchor.
        let initial_cell = Cell::new({
            let state = self.st.borrow();
            let sel = state.selection();
            self.props.markdown_table_layout.get_untracked()
                && sel.empty()
                && sel.as_text().is_some()
                && cell_around(sel.resolved_head()).is_some()
        });
        let rv = self.clone();
        effect(move || {
            rv.layout_rev.get();
            let selection_changed = rv.sel_rev.get() != 0;
            rv.viewport.get();
            if rv.scroll_pending.get() {
                initial_cell.set(false);
                rv.content_height.get();
                rv.block_heights_rev.get();
                untracked(|| rv.scroll_into_view());
            } else if initial_cell.get() {
                if selection_changed || rv.composition.get().is_some() {
                    initial_cell.set(false);
                } else if rv.initial_y.get().offset().is_none() {
                    initial_cell.set(untracked(|| rv.initial_cell_needs_layout()));
                }
            }
        });
        let rv = self.clone();
        effect(move || {
            rv.focused.get();
            rv.props.editable.get();
            rv.props.focus_mode.get();
            untracked(|| rv.sync_active_blocks());
        });
        let rv = self.clone();
        effect(move || {
            rv.props.editable.get();
            rv.props.focus_mode.get();
            rv.cancel_completed_click();
        });
        // Native layout reports many block/text frames in one commit. Apps
        // need a settled size, not an event per paragraph: the change is
        // reported once a frame, and only when the size differs from the
        // last one reported. The owner cancels the pending frame on unmount.
        let rv = self.clone();
        let pending = Rc::new(Cell::new(false));
        let reported = Rc::new(Cell::new(Size::<Points>::default()));
        let owner = Owner::current();
        effect(move || {
            rv.document_size.get();
            if pending.replace(true) {
                return;
            }
            let (rv, pending, reported) = (rv.clone(), pending.clone(), reported.clone());
            owner.run(|| {
                spawn(async move {
                    next_frame().await;
                    pending.set(false);
                    let size = rv.document_size.get_untracked();
                    if size.width.0 <= 0.0 || size.height.0 <= 0.0 || reported.replace(size) == size
                    {
                        return;
                    }
                    rv.cx
                        .emit(RichEditorEvent::ContentSizeChange { content_size: size });
                })
            });
        });
    }

    /// Renders `state`: the blocks when the document changed, the
    /// decorations, the selection; reports the changes.
    pub(crate) fn take_state(&self, state: EditorState) {
        let old = std::mem::replace(&mut *self.st.borrow_mut(), state.clone());
        let doc_changed = !old.doc().ptr_eq(state.doc());
        if let Some(anchor) = ParagraphAnchor::from_selection(state.selection()) {
            self.paragraph_anchor.set(Some(anchor));
        } else if doc_changed
            || (!state.selection().is_all()
                && matches!(
                    self.paragraph_anchor.get(),
                    Some(ParagraphAnchor::AllSelectionFallback(_))
                ))
        {
            self.paragraph_anchor.set(None);
        }
        if doc_changed {
            self.cancel_completed_click();
            self.clear_link_hover();
            self.sync_tree(&state);
            self.doc_rev.update(|r| *r += 1);
        }
        let decorated = self.sync_decorations(&state);
        if doc_changed || decorated {
            self.sync_marks();
        }
        if decorated {
            self.deco_rev.update(|r| *r += 1);
        }
        let selection_changed = doc_changed
            || old.selection().json_id() != state.selection().json_id()
            || old.selection().anchor() != state.selection().anchor()
            || old.selection().head() != state.selection().head()
            || old.selection().affinity() != state.selection().affinity()
            || (state.selection().draw_text_ranges() && old.selection() != state.selection());
        if selection_changed {
            if self.props.outline_folding.get_untracked() {
                let selection = state.selection();
                // Selecting a block reveals its own row. Its end can either
                // touch the next hidden section or enclose its own folded rows.
                let head = if selection.as_node().is_some() {
                    selection.from()
                } else {
                    selection.head()
                };
                self.expand_positions(&state, &[selection.anchor(), head]);
            }
            self.sel_rev.update(|r| *r += 1);
            self.sync_active_blocks();
            self.sync_selection_rects();
            self.sync_node_selection(&state);
            self.touch_follow();
        }
        if state.scroll_to_selection() != old.scroll_to_selection() {
            self.selection_viewport_top.set(None);
            self.scroll_pending.set(true);
        }
        if doc_changed {
            self.cx.emit(RichEditorEvent::Change(RichEditorChange {
                revision: state.revision(),
            }));
        }
        if selection_changed {
            self.cx
                .emit(RichEditorEvent::SelectionChange(RichEditorSelection::of(
                    &state,
                )));
        }
        self.restart_blink();
    }

    /// Gives a document-level selection a textblock to measure, without
    /// changing the selection or caching any layout coordinates.
    pub(super) fn all_selection_paragraph_anchor(
        &self,
        doc: &Node,
        top: Points,
        viewport: Size<Points>,
    ) -> Option<usize> {
        if !self.st.borrow().doc().ptr_eq(doc) {
            return None;
        }
        if let Some(ParagraphAnchor::Text(pos) | ParagraphAnchor::AllSelectionFallback(pos)) =
            self.paragraph_anchor.get()
        {
            return Some(pos);
        }
        let pos = self.geo.borrow().closest_visible_textblock(top, viewport)?;
        if !doc.resolve(pos).ok()?.parent().is_textblock() {
            return None;
        }
        self.paragraph_anchor
            .set(Some(ParagraphAnchor::AllSelectionFallback(pos)));
        Some(pos)
    }

    // The tree of blocks.

    /// Gives the blocks of `state`'s document their ids: a block keeps its
    /// id while it is the same node, or the node at its index with its
    /// type, so a changed block patches its views rather than making them
    /// again.
    pub(super) fn sync_tree(&self, state: &EditorState) {
        let mut tree = self.tree.borrow_mut();
        let mut geo = self.geo.borrow_mut();
        let views = self.node_views.borrow();
        let prev_blocks = tree.positions.len();
        let _sample =
            crate::synthetic_cost::enter(crate::synthetic_cost::Phase::SyncTree, prev_blocks);
        if tree.patch_paragraph(&mut geo, &views, state.doc()) {
            self.invalidate_changed_roots(&tree, &mut geo);
            return;
        }
        let tree_ref = &mut *tree;
        tree_ref.folds.restore(&mut tree_ref.children);
        let prev_texts = geo.texts.len();
        tree.positions.clear();
        tree.by_pos.clear();
        tree.tables.clear();
        tree.regular_tables.clear();
        tree.table_holders.clear();
        tree.path.clear();
        tree.path.push(DOC);
        tree.changed_roots.clear();
        geo.text_order.clear();
        let mut alive = HashSet::with_capacity(prev_blocks);
        let mut texts = HashMap::with_capacity(prev_texts);
        let mut atoms = HashMap::new();
        walk(
            &mut tree,
            &views,
            DOC,
            DOC,
            state.doc(),
            0,
            &mut alive,
            &mut texts,
            &mut geo.text_order,
            &mut atoms,
        );
        tree.path.clear();
        tree.children
            .retain(|id, _| *id == DOC || alive.contains(id));
        if self.props.outline_folding.get_untracked() {
            super::folding::filter_tree(&mut tree, state);
            self.session.set_folded(tree.folds.hidden());
        }
        if !tree.folds.is_open() {
            let visible = |pos| tree.folds.covering(pos).is_none();
            texts.retain(|_, pos| visible(*pos));
            geo.text_order.retain(|(pos, _)| visible(*pos));
            atoms.retain(|_, pos| visible(*pos));
            geo.frames
                .retain(|id, _| tree.pos(*id & !(1 << 62)).is_none_or(visible));
        }
        geo.frames
            .retain(|id, _| alive.contains(&(id & !(1 << 62))));
        let mut old_texts = std::mem::take(&mut geo.texts);
        for (id, start) in texts {
            let mut entry = old_texts.remove(&id).unwrap_or_default();
            entry.start = start;
            geo.texts.insert(id, entry);
        }
        geo.atoms = atoms;
        self.invalidate_changed_roots(&tree, &mut geo);
        self.sync_block_heights(&tree);
    }

    fn invalidate_changed_roots(&self, tree: &Tree, geo: &mut Geometry) {
        for id in &tree.changed_roots {
            let mut heights = self.block_heights.borrow_mut();
            if heights.index(*id).is_some() {
                heights.invalidate(*id);
                geo.frames.remove(id);
            }
        }
    }

    pub(crate) fn block_pos(&self, id: u64) -> Option<usize> {
        self.tree.borrow().pos(id)
    }

    /// The decorations of one block, as long as it is mounted.
    pub(crate) fn watch_marks(&self, id: u64) -> ReadSignal<Option<Rc<BlockMarks>>> {
        let mut marked = self.marked.borrow_mut();
        let sig = signal(marked.now.get(&id).cloned());
        marked.views += 1;
        let view = marked.views;
        marked.signals.entry(id).or_default().push((view, sig));
        let marked = self.marked.clone();
        cleanup(move || {
            let signals = &mut marked.borrow_mut().signals;
            if let Some(views) = signals.get_mut(&id) {
                views.retain(|&(other, _)| other != view);
                if views.is_empty() {
                    signals.remove(&id);
                }
            }
        });
        sig.read_only()
    }

    /// Hands the decorations out to their blocks.
    pub(super) fn sync_marks(&self) {
        let mut next: rustc_hash::FxHashMap<u64, BlockMarks> = Default::default();
        {
            let decorations = self.decorations.borrow();
            let (tree, geo, state) = (self.tree.borrow(), self.geo.borrow(), self.st.borrow());
            for d in decorations.iter() {
                if let crate::rich_editor::state::DecorationKind::Node { attrs } = &d.kind {
                    let node = state.doc().node_at(d.from);
                    if node.is_some_and(|node| d.from + node.node_size() == d.to)
                        && let Some(id) = tree.id_at(d.from)
                    {
                        next.entry(id).or_default().node.push(attrs.clone());
                    }
                    continue;
                }
                let texts = &geo.text_order;
                let first = texts.partition_point(|&(start, _)| start <= d.from);
                let texts = texts[first.saturating_sub(1)..].iter();
                for &(start, id) in texts.take_while(|&&(start, _)| start <= d.to) {
                    let mut own = d.clone();
                    own.from = d.from.max(start) - start + 1;
                    own.to = d.to - start + 1;
                    next.entry(id).or_default().text.push(own);
                }
            }
        }
        let mut changed = Vec::new();
        {
            let mut marked = self.marked.borrow_mut();
            let next: rustc_hash::FxHashMap<_, _> = next
                .into_iter()
                .map(|(id, marks)| (id, Rc::new(marks)))
                .collect();
            for id in marked.now.keys().chain(next.keys()) {
                if marked.now.get(id) != next.get(id)
                    && let Some(views) = marked.signals.get(id)
                {
                    let marks = next.get(id);
                    changed.extend(views.iter().map(|&(_, sig)| (sig, marks.cloned())));
                }
            }
            marked.now = next;
        }
        for (sig, marks) in changed {
            sig.set(marks);
        }
    }

    pub(crate) fn watch_block(&self, id: u64) -> ReadSignal<(bool, bool)> {
        let sig = {
            let mut ab = self.active_blocks.borrow_mut();
            let init = (ab.selected == Some(id), ab.focused.contains(&id));
            let sig = signal(init);
            ab.signals.insert(id, sig);
            sig
        };
        let active = self.active_blocks.clone();
        let geometry = self.geo.clone();
        cleanup(move || {
            active.borrow_mut().signals.remove(&id);
            // Estimated heights survive virtualization. Actual coordinates
            // and glyph layouts belong only to the mounted view.
            let mut geo = geometry.borrow_mut();
            geo.frames.remove(&id);
            geo.frames.remove(&slot_id(id));
            geo.row_origins.remove(&id);
            geo.insets.remove(&id);
            geo.table_scroll.remove(&id);
            geo.table_scroll_handles.remove(&id);
            if let Some(text) = geo.texts.get_mut(&id) {
                text.lines.clear();
                text.geometry = None;
                text.owner = None;
            }
        });
        sig.read_only()
    }

    pub(crate) fn sync_active_blocks(&self) {
        let (new_selected, new_focused, sel_pos) = {
            let state = self.st.borrow();
            let tree = self.tree.borrow();
            let sel = state.selection();
            let sel_pos = sel.as_node().map(|_| sel.from());
            let new_selected = sel_pos.and_then(|pos| tree.id_at(pos));
            let mut new_focused = rustc_hash::FxHashSet::default();
            if self.focused.get_untracked() && self.props.editable.get_untracked() {
                let (from, to) = (sel.from(), sel.to());
                let doc = state.doc();
                let mode = self.props.focus_mode.get_untracked();
                if from == to {
                    if let Ok(rp) = doc.resolve(from) {
                        let deepest = rp.depth.max(1);
                        for d in 1..=rp.depth {
                            let keep = match mode.as_deref() {
                                Some("shallowest") => d == 1,
                                Some("deepest") => d == deepest,
                                _ => true,
                            };
                            if keep && let Some(id) = tree.id_at(rp.before(d)) {
                                new_focused.insert(id);
                            }
                        }
                    }
                } else {
                    let depth = |pos: usize| doc.resolve(pos).map(|r| r.depth).unwrap_or(0);
                    let from_depth = depth(from).max(1);
                    doc.nodes_between(from, to, &mut |n, pos, _, _| {
                        if n.is_inline() {
                            return false;
                        }
                        if let Some(id) = tree.id_at(pos) {
                            let keep = match mode.as_deref() {
                                Some("shallowest") => depth(pos) == 0,
                                Some("deepest") => depth(pos) + 1 == from_depth,
                                _ => true,
                            };
                            if keep {
                                new_focused.insert(id);
                            }
                        }
                        true
                    });
                }
            }
            (new_selected, new_focused, sel_pos)
        };
        self.node_sel_pos.set(sel_pos);
        let updates: Vec<(Signal<BlockActive>, BlockActive)> = {
            let mut ab = self.active_blocks.borrow_mut();
            if ab.selected == new_selected && ab.focused == new_focused {
                return;
            }
            let mut dirty = rustc_hash::FxHashSet::default();
            if ab.selected != new_selected {
                dirty.extend(ab.selected);
                dirty.extend(new_selected);
            }
            for &id in ab.focused.symmetric_difference(&new_focused) {
                dirty.insert(id);
            }
            ab.selected = new_selected;
            ab.focused = new_focused;
            dirty
                .into_iter()
                .filter_map(|id| {
                    let sig = *ab.signals.get(&id)?;
                    Some((sig, (ab.selected == Some(id), ab.focused.contains(&id))))
                })
                .collect()
        };
        for (sig, state) in updates {
            sig.set(state);
        }
    }

    pub(crate) fn text_selection_range(&self) -> Option<(usize, usize)> {
        let state = self.st.borrow();
        let s = state.selection();
        let (from, to) = (s.from(), s.to());
        (from < to && s.as_node().is_none() && s.as_custom::<CellSelection>().is_none())
            .then_some((from, to))
    }

    pub(crate) fn watch_selection_rects(&self, id: u64) -> ReadSignal<Vec<Bounds<Points>>> {
        let init = self
            .text_selection_range()
            .map(|(from, to)| self.geo.borrow().text_range_rects(id, from, to))
            .unwrap_or_default();
        let sig = signal(init.clone());
        {
            let mut sr = self.sel_rects.borrow_mut();
            if !init.is_empty() {
                sr.active.insert(id);
            }
            sr.signals.insert(id, sig);
        }
        let rects = self.sel_rects.clone();
        cleanup(move || {
            let mut sr = rects.borrow_mut();
            sr.signals.remove(&id);
            sr.active.remove(&id);
        });
        sig.read_only()
    }

    pub(crate) fn sync_selection_rects(&self) {
        let Some((from, to)) = self.text_selection_range() else {
            let cleared: Vec<Signal<Vec<Bounds<Points>>>> = {
                let mut sr = self.sel_rects.borrow_mut();
                if sr.active.is_empty() {
                    return;
                }
                let active = std::mem::take(&mut sr.active);
                active
                    .into_iter()
                    .filter_map(|id| sr.signals.get(&id).copied())
                    .collect()
            };
            for sig in cleared {
                sig.set(Vec::new());
            }
            return;
        };
        let computed: Vec<(u64, Vec<Bounds<Points>>)> = {
            let geo = self.geo.borrow();
            geo.text_ids_in(from, to)
                .into_iter()
                .map(|id| (id, geo.text_range_rects(id, from, to)))
                .collect()
        };
        let updates: Vec<(Signal<BlockRects>, BlockRects)> = {
            let mut sr = self.sel_rects.borrow_mut();
            let mut next_active = rustc_hash::FxHashSet::default();
            let mut seen = rustc_hash::FxHashSet::default();
            let mut out = Vec::new();
            for (id, rects) in computed {
                seen.insert(id);
                if !rects.is_empty() {
                    next_active.insert(id);
                }
                if (!rects.is_empty() || sr.active.contains(&id))
                    && let Some(&sig) = sr.signals.get(&id)
                {
                    out.push((sig, rects));
                }
            }
            for &old_id in &sr.active {
                if !seen.contains(&old_id)
                    && let Some(&sig) = sr.signals.get(&old_id)
                {
                    out.push((sig, Vec::new()));
                }
            }
            sr.active = next_active;
            out
        };
        for (sig, rects) in updates {
            sig.set(rects);
        }
    }

    pub(crate) fn refresh_block_selection_rects(&self, id: u64) {
        let Some((from, to)) = self.text_selection_range() else {
            return;
        };
        let rects = self.geo.borrow().text_range_rects(id, from, to);
        let sig = {
            let mut sr = self.sel_rects.borrow_mut();
            let was_active = sr.active.contains(&id);
            if rects.is_empty() && !was_active {
                return;
            }
            if rects.is_empty() {
                sr.active.remove(&id);
            } else {
                sr.active.insert(id);
            }
            sr.signals.get(&id).copied()
        };
        if let Some(sig) = sig {
            sig.set(rects);
        }
    }

    /// The plugins' decorations of `state`: whether they changed.
    pub(super) fn sync_decorations(&self, state: &EditorState) -> bool {
        let mut all = Vec::new();
        for plugin in state.plugins() {
            if let Some(set) = plugin.decorations(state) {
                all.extend(set.iter().cloned());
            }
        }
        let mut current = self.decorations.borrow_mut();
        all.extend(self.external_decorations.borrow().iter().cloned());
        if *current == all {
            return false;
        }
        *current = all;
        true
    }

    /// Tells node views a node selection took or left their node.
    fn sync_node_selection(&self, state: &EditorState) {
        let now = state
            .selection()
            .as_node()
            .map(|n| (state.selection().from(), n.node().clone()));
        let mut selected = self.selected.borrow_mut();
        let same = match (&*selected, &now) {
            (Some((a, x)), Some((b, y))) => a == b && x.ptr_eq(y),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some((_, node)) = selected.take()
            && let Some(view) = self.node_view(node.ty().name())
        {
            view.deselect();
        }
        if let Some((_, node)) = &now
            && let Some(view) = self.node_view(node.ty().name())
        {
            view.select();
        }
        *selected = now;
    }

    /// The node view of type `name`: the session's, else a plugin's.
    pub(crate) fn node_view(&self, name: &str) -> Option<Arc<dyn NodeView>> {
        if let Some(view) = self.node_views.borrow().get(name) {
            return Some(view.clone());
        }
        let state = self.st.borrow();
        for plugin in state.plugins() {
            for (n, factory) in plugin.node_views() {
                if n == name
                    && let Some(view) = factory.downcast_ref::<Arc<dyn NodeView>>()
                {
                    return Some(view.clone());
                }
            }
        }
        None
    }

    /// The decorations over `from..to`.
    pub(crate) fn decorations_in(&self, from: usize, to: usize) -> Vec<Decoration> {
        self.decorations
            .borrow()
            .iter()
            .filter(|d| d.from <= to && d.to >= from)
            .cloned()
            .collect()
    }

    // Committing.

    pub(crate) fn dispatch(&self, tr: Transaction) {
        let Some((tr, protected)) = self.folded_edit(tr) else {
            return;
        };
        let tracked = if self.props.outline_folding.get_untracked() && tr.doc_changed() {
            self.folded_owners_after(&tr)
        } else {
            Vec::new()
        };
        let before = (!protected.is_empty()).then(|| self.session.state().doc().clone());
        match self.session.dispatch(tr) {
            Ok(()) => self.accept_folded_owners(tracked),
            Err(e) => log::warn!("RichEditor: a transaction was refused: {e}"),
        }
        if before.is_some_and(|old| old.ptr_eq(self.session.state().doc())) {
            // A custom Store may refuse a valid view transaction to safeguard
            // its source mapping. Its dispatch callback has no Result.
            self.reveal_refused_edit(protected);
        }
    }

    /// Whether the document can be edited: the prop and every plugin.
    pub(crate) fn editable(&self) -> bool {
        if !self.props.editable.get_untracked() || !self.session.is_editable() {
            return false;
        }
        let state = self.session.state();
        state
            .plugins()
            .iter()
            .all(|p| p.editable(&state) != Some(false))
    }

    /// Asks each plugin's hook in turn until one handles the event,
    /// dispatching what it does.
    fn some_hook(
        &self,
        state: &EditorState,
        hook: impl Fn(&Plugin, &mut dyn FnMut(Transaction)) -> bool,
    ) -> bool {
        let mut trs = Vec::new();
        let handled = state
            .plugins()
            .iter()
            .any(|p| hook(p, &mut |tr| trs.push(tr)));
        for tr in trs {
            self.dispatch(tr);
        }
        handled
    }

    // Text.

    /// Text typed at the selection: the plugins' `handle_text_input`
    /// first (input rules), then inserted with the stored marks.
    pub(crate) fn text_input(&self, text: &str, composed: bool) {
        if text.is_empty() || !self.editable() {
            return;
        }
        if !self.session.guard(InputEvent::Text { text, composed }) {
            self.insert_typed(text, composed);
        }
        self.session.guard(InputEvent::Done);
    }

    fn insert_typed(&self, text: &str, composed: bool) {
        let state = self.session.state();
        // At a gap cursor, the default textblock comes first (as
        // prosemirror-gapcursor's `beforeinput`), then the text.
        if state.selection().is_gap_cursor() {
            if let Some(mut tr) = fill_gap(&state) {
                tr.insert_text(text, None, None);
                tr.set_origin(TransactionOrigin::Input);
                tr.scroll_into_view();
                self.dispatch(tr);
            }
            return;
        }
        let (from, to) = (state.selection().from(), state.selection().to());
        let composition = if composed {
            self.sink.borrow().composition
        } else {
            None
        };
        if self.some_hook(&state, |plugin, dispatch| {
            plugin.handle_text_input(&state, from, to, text, &mut |mut tr| {
                if let Some(id) = composition
                    && tr.doc_changed()
                {
                    tr.set_meta("composition", Value::from(id));
                }
                dispatch(tr);
            })
        }) {
            return;
        }
        let mut tr = state.tr();
        tr.insert_text(text, None, None);
        tr.set_origin(TransactionOrigin::Input);
        tr.scroll_into_view();
        if let Some(id) = composition {
            tr.set_meta("composition", Value::from(id));
        }
        self.dispatch(tr);
    }

    /// The sink's text changed: what was deleted and typed since.
    pub(crate) fn sink_changed(&self, text: &str) {
        // Platforms report the uncommitted text (pinyin, kana) as the sink's
        // while it lasts; the document takes only the commit.
        if self.sink.borrow().composing {
            self.sink.borrow_mut().held = Some(text.to_owned());
            self.sink_value.set(text.to_owned());
            return;
        }
        self.sink_edited(text);
    }

    /// Applies the sink's `text`: what was deleted and typed since, at the
    /// place in it the editor's caret stands for.
    fn sink_edited(&self, text: &str) {
        let (edit, composed) = {
            let mut sink = self.sink.borrow_mut();
            let (base, caret) = match sink.emptied.take() {
                // The platform dropped the empty value: the text still extends
                // what it held. A text equal to what it held was typed again
                // into the emptied sink: platforms report each edit, so an
                // edit to the text the platform kept would show. Linux reports
                // the edits made before it is idle as one: there, the text
                // deleted and typed again before the empty value arrives reads
                // the same, and is inserted a second time.
                Some(old) if text != old && text.starts_with(old.as_str()) => {
                    let len = old.len();
                    (old, len)
                }
                Some(_) => (String::new(), 0),
                None => {
                    let caret = sink.caret.take();
                    let old = std::mem::take(&mut sink.text);
                    let caret = caret.unwrap_or(old.len());
                    (old, caret)
                }
            };
            let edit = sink_edit(&base, caret, text);
            sink.reported = None;
            sink.text = text.to_owned();
            sink.caret = (edit.caret < text.len()).then_some(edit.caret);
            (edit, sink.composition.is_some())
        };
        self.sink_value.set(text.to_owned());
        for _ in 0..edit.backspaces {
            self.key(&KeyEvent::new("Backspace"));
        }
        for _ in 0..edit.deletes {
            self.key(&KeyEvent::new("Delete"));
        }
        let mut parts = edit.inserted.split('\n').peekable();
        while let Some(part) = parts.next() {
            for piece in typed_pieces(part, composed) {
                self.text_input(piece, composed);
            }
            if parts.peek().is_some() {
                self.key(&KeyEvent::new("Enter"));
            }
        }
        {
            let mut sink = self.sink.borrow_mut();
            if !sink.composing {
                sink.composition = None;
            }
        }
        if self.sink.borrow().text.len() > SINK_LIMIT {
            self.empty_sink();
        }
    }

    /// The sink's own caret moved to `selection` (UTF-16 offsets in its
    /// text): one the platform placed itself, without a key the editor
    /// hears (an input method that types "（）" and puts its caret between
    /// them). The editor's caret moves by as much, so what is typed next
    /// goes in where the caret is drawn. While an input method composes
    /// its caret is the composition's; a selection in the sink, a move past
    /// what the sink is known to hold (its text is reported after it) or
    /// across text the document does not show the same way is left alone.
    pub(crate) fn sink_selection(&self, selection: &nsh_core::element::Selection) {
        let forward = {
            let mut sink = self.sink.borrow_mut();
            sink.reported = None;
            if sink.composing || selection.start != selection.end {
                return;
            }
            // Where the editor's caret already stands for (typing at it), or
            // past what the sink holds: nothing to follow.
            let Some(to) = utf16_to_byte(&sink.text, selection.end as usize) else {
                return;
            };
            let from = sink.caret.unwrap_or(sink.text.len());
            if to == from {
                return;
            }
            sink.reported = Some(selection.end);
            to > from
        };
        // AppKit reports the caret an insertion leaves before the insertion's
        // text, which may come a turn later: a change of the text drops the
        // report (it puts the caret there itself), and a move forward, as an
        // insertion's report reads, waits for one. A move back (an input
        // method stepping into the pair it typed) is read next turn.
        let delay = if forward {
            SINK_TEXT_WAIT
        } else {
            Duration::ZERO
        };
        let rv = self.clone();
        drop(set_timeout(delay, move || rv.follow_sink_caret()));
    }

    /// Moves the editor's caret to where the sink's own caret was last
    /// reported, read against the text the sink holds now.
    fn follow_sink_caret(&self) {
        let (from, to) = {
            let mut sink = self.sink.borrow_mut();
            let Some(reported) = sink.reported.take() else {
                return;
            };
            if sink.composing {
                return;
            }
            let Some(to) = utf16_to_byte(&sink.text, reported as usize) else {
                return;
            };
            (sink.caret.unwrap_or(sink.text.len()), to)
        };
        if from == to {
            return;
        }
        let moved = {
            let sink = self.sink.borrow();
            let (a, b) = (from.min(to), from.max(to));
            sink.text[a..b].to_owned()
        };
        if moved.contains('\n') {
            return;
        }
        let state = self.session.state();
        if state.selection().as_text().is_none() || !state.selection().empty() {
            return;
        }
        let head = state.selection().head();
        let units = utf16_len(&moved);
        let Ok(at) = state.doc().resolve(head) else {
            return;
        };
        if !at.parent().inline_content() {
            return;
        }
        let start = at.start(at.depth);
        let off = head - start;
        let line = inline_text(at.parent());
        let (target, shown) = if to < from {
            if units > off {
                return;
            }
            (head - units, utf16_slice(&line, off - units, off))
        } else {
            if off + units > utf16_len(&line) {
                return;
            }
            (head + units, utf16_slice(&line, off, off + units))
        };
        if shown != moved {
            return;
        }
        let Ok(target) = state.doc().resolve(target) else {
            return;
        };
        let mut tr = state.tr();
        tr.set_selection(TextSelection::new(target.clone(), target).into());
        tr.set_origin(TransactionOrigin::Input);
        self.dispatch(tr);
        let mut sink = self.sink.borrow_mut();
        sink.caret = (to < sink.text.len()).then_some(to);
    }

    /// Empties the sink, unless an input method is composing there.
    fn empty_sink(&self) {
        let mut sink = self.sink.borrow_mut();
        if sink.composing || sink.text.is_empty() {
            return;
        }
        sink.caret = None;
        sink.reported = None;
        sink.emptied = Some(std::mem::take(&mut sink.text));
        drop(sink);
        self.sink_value.set(String::new());
    }

    /// An input method's composition started, changed or ended: its text
    /// shows at the caret, the document waits for the commit (one
    /// transaction, grouped in the history with the composition's).
    pub(crate) fn composition_changed(&self, composing: bool, text: &str) {
        if composing {
            self.cancel_completed_click();
            self.cancel_handle_drag();
            self.cancel_table_drag();
            self.touch_down();
        }
        let (held, changed) = {
            let mut sink = self.sink.borrow_mut();
            let changed = sink.composing != composing;
            if composing && sink.composition.is_none() {
                let id = self.next_composition.get();
                self.next_composition.set(id + 1);
                sink.composition = Some(id);
            }
            sink.composing = composing;
            let held = if composing { None } else { sink.held.take() };
            if changed && !composing && held.is_none() && os() == Os::Windows {
                // RichEdit sends committed text before the end. A bare end
                // cancelled the composition, so the next input is ordinary.
                sink.composition = None;
            }
            (held, changed)
        };
        self.session.set_composing(composing);
        if let Some(held) = held {
            self.sink_edited(&held);
        }
        self.composition
            .set((composing && !text.is_empty()).then(|| text.to_owned()));
        // Observers can unmount the editor, so publish the transition only
        // after its sink and composition state have reached their final values.
        if changed {
            self.cx.emit(RichEditorEvent::CompositionChange(composing));
        }
    }

    /// A key the sink reports itself (soft keyboards: Backspace in an
    /// empty sink).
    pub(crate) fn sink_key(&self, key: &str) {
        if key == "Backspace" && self.sink.borrow().text.is_empty() {
            self.key(&KeyEvent::new("Backspace"));
        }
    }

    // Keys.

    /// A key: the selected node's view, the plugins' `handle_key_down`
    /// (keymaps), the base keymap, the clipboard keys, then the view's
    fn application_keys(&self) -> HashSet<Keystroke> {
        self.props
            .application_shortcuts
            .get()
            .iter()
            .filter_map(|stroke| Keystroke::parse_with(stroke.as_str(), apple_keys()).ok())
            .collect()
    }

    fn host_owns(&self, keys: &HashSet<Keystroke>, stroke: &str) -> bool {
        !keys.is_empty()
            && Keystroke::parse_with(stroke, apple_keys())
                .is_ok_and(|stroke| keys.contains(&stroke))
    }

    /// caret movement.
    pub(crate) fn key(&self, event: &KeyEvent) {
        self.cancel_completed_click();
        if self.sink.borrow().composing {
            return;
        }
        if self.editable() && self.session.guard(InputEvent::Key(event)) {
            self.after_key(event);
        } else {
            self.handle_key(event);
        }
        self.session.guard(InputEvent::Done);
    }

    fn handle_key(&self, event: &KeyEvent) {
        let state = self.session.state();
        if let Some(node) = state.selection().as_node()
            && let Some(view) = self.node_view(node.node().ty().name())
            && view.handle_event(&NodeViewEvent::Key(event.clone()))
        {
            return;
        }
        let editable = self.editable();
        let plain = !(event.mod_key || event.ctrl || event.alt || event.meta || event.shift);
        if editable && plain {
            // Enter at a gap cursor opens a textblock there.
            if event.key == "Enter"
                && state.selection().is_gap_cursor()
                && let Some(mut tr) = fill_gap(&state)
            {
                tr.scroll_into_view();
                self.dispatch(tr);
                self.after_key(event);
                return;
            }
            // Tiptap's exitable marks: ArrowRight at the end of one at its
            // textblock's end leaves the mark, not the place.
            if event.key == "ArrowRight" && self.exit_mark(&state) {
                self.after_key(event);
                return;
            }
            // Up and Down from a cell's first or last line: the cell above
            // or below, at the x the caret keeps (the table keys only know
            // positions, not lines).
            let dir = match event.key.as_str() {
                "ArrowUp" => -1,
                "ArrowDown" => 1,
                _ => 0,
            };
            if dir != 0
                && let Some(next) = self.cell_vertical(state.selection(), dir)
            {
                self.set_selection(next, true);
                self.after_key(event);
                return;
            }
        }
        if editable {
            if self.some_hook(&state, |p, d| {
                p.handle_key_down(&state, event, &mut |tr| {
                    // A menu or input rule can consume Enter first. Only
                    // redirect the ordinary block split at a closed heading.
                    if !plain || event.key != "Enter" || !self.redirect_folded_split(&state, &tr) {
                        d(tr);
                    }
                })
            }) {
                self.after_key(event);
                return;
            }
            if plain && event.key == "Enter" && self.enter_after_folded_heading(&state) {
                self.after_key(event);
                return;
            }
            let mut trs = Vec::new();
            if self
                .base_keymap
                .handle(&state, event, &mut |tr| trs.push(tr))
            {
                for mut tr in trs {
                    tr.scroll_into_view();
                    self.dispatch(tr);
                }
                self.after_key(event);
                return;
            }
        }
        if event.mod_key && !event.alt && !event.shift {
            match event.key.as_str() {
                "c" => {
                    self.copy();
                    return;
                }
                "x" => return self.cut(),
                "a" => return self.select_all(),
                _ => {}
            }
        }
        if editable && self.delete_by_key(event) {
            self.after_key(event);
            return;
        }
        // Escape no plugin, node view or keymap took collapses a selection
        // to its head. With nothing to collapse, a terminal's focus leaves
        // the editor, so it is no trap there (Tab then goes on after it);
        // elsewhere the host can handle an unused Escape at a caret.
        if plain && event.key == "Escape" {
            let sel = state.selection();
            if sel.empty() {
                if crate::terminal::is_terminal() {
                    self.blur();
                } else if sel.cursor().is_some() || sel.is_gap_cursor() {
                    self.cx.emit(RichEditorEvent::UnhandledEscape);
                }
            } else if let Ok(p) = state.doc().resolve(sel.head()) {
                self.set_selection(Selection::near(&p, 1), false);
            }
            return;
        }
        if let Some(m) = keys::movement(event) {
            self.move_caret(m);
        }
    }

    /// Backspace and Delete in a textblock's text, which the keymaps leave
    /// to the platform's editing (ProseMirror leaves them to the
    /// browser's): the grapheme before or after the caret, the word with
    /// Control (Option on Apple's), the rest of the line with Command.
    fn delete_by_key(&self, event: &KeyEvent) -> bool {
        let dir = match event.key.as_str() {
            "Backspace" => -1,
            "Delete" => 1,
            _ => return false,
        };
        let state = self.session.state();
        let sel = state.selection();
        if !sel.empty() || sel.as_node().is_some() {
            return false;
        }
        let doc = state.doc().clone();
        let head = sel.head();
        let Ok(at) = doc.resolve(head) else {
            return false;
        };
        if !at.parent().inline_content() {
            return false;
        }
        let apple = apple_keys();
        let (start, end) = (at.start(at.depth), at.end(at.depth));
        let target = if apple && event.meta {
            let geo = self.geo.borrow();
            geo.line_edge(head, sel.affinity(), dir > 0)
        } else if (apple && event.alt) || (!apple && event.ctrl) {
            self.word_step(&doc, head, dir)
        } else {
            self.char_step(&doc, sel, dir).map(|s| s.head())
        };
        // Within the textblock: what lies past its edges is the keymaps'.
        let Some(target) = target.map(|t| t.clamp(start, end)) else {
            return false;
        };
        if target == head {
            return false;
        }
        let (from, to) = (head.min(target), head.max(target));
        let mut tr = state.tr();
        if tr.delete(from, to).is_err() {
            return false;
        }
        tr.scroll_into_view();
        self.dispatch(tr);
        true
    }

    /// Leaves an exitable mark the caret is at the end of, at the end of
    /// its textblock (Tiptap's `Mark.handleExit`): the mark is removed
    /// from the stored marks, so what is typed next is outside it.
    fn exit_mark(&self, state: &EditorState) -> bool {
        let Some(cursor) = state.selection().cursor() else {
            return false;
        };
        if cursor.pos != cursor.end(cursor.depth) || !cursor.parent().inline_content() {
            return false;
        }
        let marks = state
            .stored_marks()
            .map(<[Mark]>::to_vec)
            .unwrap_or_else(|| cursor.marks());
        let Some(mark) = marks.iter().find(|m| mark_exitable(m)) else {
            return false;
        };
        let mut tr = state.tr();
        tr.remove_stored_mark(mark);
        self.dispatch(tr);
        true
    }

    fn after_key(&self, event: &KeyEvent) {
        if !matches!(event.key.as_str(), "ArrowUp" | "ArrowDown") {
            self.goal_x.set(None);
        }
        self.empty_sink();
    }

    pub(crate) fn delete_copied_selection(&self) {
        let state = self.session.state();
        if state.selection().empty()
            || self.some_hook(&state, |plugin, dispatch| {
                plugin.delete_copied_selection(&state, dispatch)
            })
        {
            return;
        }
        let mut tr = state.tr();
        tr.delete_selection();
        tr.scroll_into_view();
        self.dispatch(tr);
    }

    pub(crate) fn select_all(&self) {
        let state = self.session.state();
        let mut tr = state.tr();
        tr.set_selection(crate::rich_editor::state::AllSelection::new(state.doc()).into());
        self.dispatch(tr);
    }

    /// Moves (or extends) the selection.
    fn move_caret(&self, m: Move) {
        let state = self.session.state();
        let doc = state.doc().clone();
        let sel = state.selection().clone();
        let vertical = matches!(m.unit, Unit::Line | Unit::Page);
        let head = sel.head();
        let affinity = sel.affinity();
        if (vertical || m.unit == Unit::LineEdge)
            && sel.as_text().is_some()
            && super::render::reveal_unmounted_block(self, head)
        {
            // The scroll may have removed the current caret's view. Resume
            // the key after the row has had time to report its geometry.
            let rv = self.clone();
            self.owner.run(|| {
                spawn(async move {
                    for _ in 0..2 {
                        next_frame().await;
                        let current = rv.session.state();
                        if !current.doc().ptr_eq(&doc) || current.selection() != &sel {
                            return;
                        }
                        if rv.geo.borrow().caret_rect(head, affinity).is_some() {
                            rv.move_caret(m);
                            return;
                        }
                    }
                })
            });
            return;
        }
        if !vertical {
            self.goal_x.set(None);
        }
        if !m.extend
            && matches!(m.unit, Unit::Char | Unit::Line)
            && let Some(gap) = self.gap_step(&doc, &sel, m)
        {
            return self.set_selection(gap, true);
        }
        // Without Shift a range collapses to its side first.
        if !m.extend && !sel.empty() && m.unit == Unit::Char {
            let pos = if m.dir < 0 { sel.from() } else { sel.to() };
            let next = match doc.resolve(pos) {
                Ok(p) => Selection::near(&p, m.dir),
                Err(_) => return,
            };
            return self.set_selection(next, false);
        }
        // Up and down from a selected node leave it on that side, as
        // ProseMirror moves out of a node selection.
        if vertical && !m.extend && sel.as_node().is_some() {
            let pos = if m.dir > 0 { sel.to() } else { sel.from() };
            if let Ok(p) = doc.resolve(pos) {
                self.set_selection(Selection::near(&p, m.dir), true);
            }
            return;
        }
        let target: Option<(usize, Affinity, Option<Selection>)> = match m.unit {
            Unit::Char => self
                .char_step(&doc, &sel, m.dir)
                .map(|s| (s.head(), Affinity::Downstream, Some(s))),
            Unit::Word => self
                .word_step(&doc, head, m.dir)
                .map(|p| (p, Affinity::Downstream, None)),
            Unit::LineEdge => {
                let geo = self.geo.borrow();
                geo.line_edge(head, affinity, m.dir > 0).map(|p| {
                    let side = if m.dir > 0 {
                        Affinity::Upstream
                    } else {
                        Affinity::Downstream
                    };
                    (p, side, None)
                })
            }
            Unit::Doc => {
                let s = if m.dir < 0 {
                    Selection::at_start(&doc)
                } else {
                    Selection::at_end(&doc)
                };
                Some((s.head(), Affinity::Downstream, Some(s)))
            }
            Unit::Line | Unit::Page => self.vertical(head, affinity, m),
        };
        let Some((pos, side, whole)) = target else {
            return;
        };
        let next = if m.extend {
            let anchor = sel.anchor();
            match (doc.resolve(anchor), doc.resolve(pos)) {
                (Ok(a), Ok(h))
                    if m.unit == Unit::LineEdge
                        && a.parent().inline_content()
                        && h.parent().inline_content() =>
                {
                    // A wrapped row's end shares its offset with the next row's start.
                    TextSelection::with_affinity(a, h, side).into()
                }
                (Ok(a), Ok(h)) => TextSelection::between(&a, &h, Some(m.dir)),
                _ => return,
            }
        } else if let Some(whole) = whole {
            whole
        } else {
            match doc.resolve(pos) {
                Ok(p) if p.parent().inline_content() => {
                    TextSelection::with_affinity(p.clone(), p, side).into()
                }
                Ok(p) => Selection::near(&p, m.dir),
                Err(_) => return,
            }
        };
        self.set_selection(self.visible_move(&state, next, m.dir, m.extend), true);
    }

    /// prosemirror-gapcursor's arrow handler: from the edge of a textblock
    /// (its last or first line, for Up and Down), a selected node or a gap
    /// cursor, the next place a gap cursor can stand, if it comes before
    /// any other selection.
    fn gap_step(&self, doc: &Node, sel: &Selection, m: Move) -> Option<Selection> {
        let dir = m.dir;
        let mut start = if dir > 0 {
            sel.resolved_to().clone()
        } else {
            sel.resolved_from().clone()
        };
        let mut must_move = sel.empty();
        if sel.as_text().is_some() {
            if start.depth == 0 || !self.end_of_textblock(sel, m) {
                return None;
            }
            must_move = false;
            let edge = if dir > 0 {
                start.after(start.depth)
            } else {
                start.before(start.depth)
            };
            start = doc.resolve(edge).ok()?;
        } else if sel.is_all() {
            return None;
        }
        GapCursor::find_from(&start, dir, must_move).map(GapCursor::create)
    }

    /// Whether the head is at its textblock's edge toward the move: its
    /// end or start (graphemes), its last or first line (lines).
    fn end_of_textblock(&self, sel: &Selection, m: Move) -> bool {
        let head = sel.resolved_head();
        if !head.parent().inline_content() {
            return false;
        }
        match m.unit {
            Unit::Char => {
                if m.dir > 0 {
                    head.pos == head.end(head.depth)
                } else {
                    head.pos == head.start(head.depth)
                }
            }
            _ => match self.geo.borrow().line_index(head.pos, sel.affinity()) {
                Some((index, count)) => {
                    if m.dir > 0 {
                        index + 1 == count
                    } else {
                        index == 0
                    }
                }
                None => true,
            },
        }
    }

    /// Up or Down (`dir`) from a caret on its cell's first or last line:
    /// the cell above or below ([`Rv::table_vertical`]).
    fn cell_vertical(&self, sel: &Selection, dir: i32) -> Option<Selection> {
        if sel.as_text().is_none() || !sel.empty() {
            return None;
        }
        let m = Move {
            unit: Unit::Line,
            dir,
            extend: false,
        };
        if !self.end_of_textblock(sel, m) {
            return None;
        }
        let caret = self.geo.borrow().caret_rect(sel.head(), sel.affinity())?;
        let x = self.goal_x.get().unwrap_or(caret.origin.x);
        let next = self.table_vertical(sel.resolved_head(), x, dir)?;
        self.goal_x.set(Some(x));
        Some(next)
    }

    /// One grapheme toward `dir` from the head, out of the textblock at
    /// its ends (to the next cursor or selectable node).
    fn char_step(&self, doc: &Node, sel: &Selection, dir: i32) -> Option<Selection> {
        if let Some(node) = sel.as_node() {
            let _ = node;
            let pos = if dir > 0 { sel.to() } else { sel.from() };
            return Selection::find_from(&doc.resolve(pos).ok()?, dir, false);
        }
        let head = sel.head();
        let p = doc.resolve(head).ok()?;
        if p.parent().inline_content() {
            let start = p.start(p.depth);
            if let Some(next) = char_boundary(p.parent(), head - start, dir > 0) {
                let at = doc.resolve(start + next).ok()?;
                return Some(TextSelection::new(at.clone(), at).into());
            }
            if p.depth == 0 {
                return None;
            }
            let edge = if dir > 0 {
                p.after(p.depth)
            } else {
                p.before(p.depth)
            };
            return Selection::find_from(&doc.resolve(edge).ok()?, dir, false);
        }
        Selection::find_from(&p, dir, false)
    }

    /// The next word's edge toward `dir`, within the head's textblock
    /// (its edge, then the next block's).
    fn word_step(&self, doc: &Node, head: usize, dir: i32) -> Option<usize> {
        let p = doc.resolve(head).ok()?;
        if !p.parent().inline_content() {
            return None;
        }
        let start = p.start(p.depth);
        let text = inline_text(p.parent());
        let off = head - start;
        let words = word_bounds(&text);
        let found = if dir > 0 {
            words.iter().map(|w| w.1).find(|end| *end > off)
        } else {
            words.iter().rev().map(|w| w.0).find(|s| *s < off)
        };
        match found {
            Some(o) => Some(start + o),
            None => self
                .char_step(doc, &TextSelection::new(p.clone(), p).into(), dir)
                .map(|s| s.head()),
        }
    }

    /// The position a line (or a page) up or down, at the goal x.
    #[allow(clippy::cast_precision_loss)]
    fn vertical(
        &self,
        head: usize,
        affinity: Affinity,
        m: Move,
    ) -> Option<(usize, Affinity, Option<Selection>)> {
        let geo = self.geo.borrow();
        let caret = geo.caret_rect(head, affinity)?;
        let x = self.goal_x.get().unwrap_or(caret.origin.x);
        self.goal_x.set(Some(x));
        let distance = match m.unit {
            Unit::Page => untracked(|| self.visible_viewport().1.height).max(caret.size.height),
            _ => caret.size.height * 0.5 + px(1.0),
        };
        // A gap between blocks (margins, a divider) can be taller than a
        // line: a probe landing in it hits the caret's own block again, so
        // the probe steps on by half a line until it reaches another
        // position or runs out of document.
        let step = caret.size.height * 0.5;
        let mut hit = None;
        let mut moved = false;
        for i in 0..GAP_PROBES {
            let reach = distance + step * i as f32;
            let y = if m.dir < 0 {
                caret.origin.y - reach - px(1.0)
            } else {
                caret.origin.y + caret.size.height + reach - caret.size.height * 0.5
            };
            let Some(found) = geo.hit(Point::new(x, y)) else {
                break;
            };
            // Only a position past the caret, the way it goes, is a move:
            // a probe in a block's padding hits its own line again.
            moved = match found {
                Hit::Text(pos, _) => {
                    if m.dir < 0 {
                        pos < head
                    } else {
                        pos > head
                    }
                }
                Hit::Node(_) => true,
            };
            hit = Some(found);
            if moved || m.unit == Unit::Page {
                break;
            }
        }
        let (pos, side) = match hit? {
            // Nothing past the caret: the first or last line.
            Hit::Text(..) if !moved => (head, affinity),
            Hit::Text(pos, side) => (pos, side),
            Hit::Node(pos) => {
                drop(geo);
                let doc = self.session.state().doc().clone();
                return Some((
                    pos,
                    Affinity::Downstream,
                    Some(NodeSelection::create(&doc, pos)),
                ));
            }
        };
        if pos == head {
            // Past the first or last line: to the document's edge.
            let doc = self.session.state().doc().clone();
            let s = if m.dir < 0 {
                Selection::at_start(&doc)
            } else {
                Selection::at_end(&doc)
            };
            return Some((s.head(), Affinity::Downstream, None));
        }
        Some((pos, side, None))
    }

    /// Selects `selection` (a move: it scrolls into view).
    pub(crate) fn set_selection(&self, selection: Selection, scroll: bool) {
        self.select(selection, scroll, false);
    }

    /// Selects `selection`, which the pointer made: with the `pointer`
    /// meta.
    pub(crate) fn set_pointer_selection(&self, selection: Selection, scroll: bool) {
        self.select(selection, scroll, true);
    }

    fn select(&self, selection: Selection, scroll: bool, pointer: bool) {
        let state = self.session.state();
        let mut tr = state.tr();
        tr.set_selection(selection);
        if scroll {
            tr.scroll_into_view();
        }
        if pointer {
            tr.set_meta(POINTER_META, Value::Bool(true));
        }
        self.dispatch(tr);
        self.empty_sink();
    }

    /// Selects `anchor..head` (the ref's `setSelection`).
    pub(crate) fn select_range(&self, anchor: usize, head: usize) {
        let state = self.session.state();
        let doc = state.doc();
        let size = doc.content().size();
        // A ref's command runs at the commit and cannot throw: positions
        // outside the document leave the selection as it is, logged.
        if anchor > size || head > size {
            log::warn!(
                "RichEditor.setSelection: {anchor}..{head} out of range (the document's positions are 0 to {size})"
            );
            return;
        }
        let (Ok(a), Ok(h)) = (doc.resolve(anchor), doc.resolve(head)) else {
            return;
        };
        let selection = if anchor == head
            && let Some(node) = h.node_after()
            && !node.is_inline()
            && NodeSelection::is_selectable(&node)
        {
            NodeSelection::create(doc, head)
        } else {
            TextSelection::between(&a, &h, None)
        };
        self.set_selection(selection, true);
    }

    /// Replaces the document (the ref's `setDocJson`): why not, when it
    /// cannot.
    pub(crate) fn set_doc_json(&self, json: &Value) -> Result<(), String> {
        let state = self.session.state();
        let doc = state
            .schema()
            .node_from_json(json)
            .map_err(|e| format!("setDocJson: not a document of the editor's schema: {e}"))?;
        let mut tr = state.tr();
        let size = state.doc().content().size();
        tr.replace_with(0, size, doc.content().clone())
            .map_err(|e| format!("setDocJson: the document does not fit: {e}"))?;
        tr.set_origin(TransactionOrigin::Api);
        self.session
            .dispatch(tr)
            .map(|_| ())
            .map_err(|e| format!("setDocJson: {e}"))
    }

    // The clipboard.

    /// A copy of the selection (ProseMirror's), also what a cut and the
    /// touch edit menu's Copy and Cut put on the clipboard: through the
    /// plugins' `transform_copied`, as plain text (the
    /// `clipboard_text_serializer`'s, else the slice's text) and, in the
    /// same write, as HTML (the schema's `to_dom`), marked with the
    /// slice's open depths so a paste into an editor gets the same nodes
    /// back. The answer says whether the clipboard took it.
    pub(crate) fn copy(&self) -> Option<Answer<ClipboardWrite>> {
        let state = self.session.state();
        if state.selection().empty() {
            return None;
        }
        let slice = self.visible_clipboard_slice(&state)?;
        let item = super::clipboard_item_for_slice(&state, slice);
        Some(set_clipboard_item(item))
    }

    /// A copy of a selection that goes once the clipboard has it. Another
    /// program can hold the clipboard, which then refuses the text, and that
    /// stays where it is. So does everything if something else is selected by
    /// then. A platform that cannot tell counts as one that took it.
    pub(crate) fn cut(&self) {
        let Some(written) = self.copy() else { return };
        if !self.editable() {
            return;
        }
        let cut = self.cuts.get() + 1;
        self.cuts.set(cut);
        let hosted = self.session.guard(InputEvent::Cut);
        let before = self.session.state();
        let rv = self.clone();
        spawn(async move {
            let written = written.await != ClipboardWrite::Failed;
            if rv.cuts.get() != cut || rv.sink.borrow().composing || !rv.editable() {
                return;
            }
            let goes = if hosted {
                rv.session.guard(InputEvent::CutWritten(written))
            } else {
                let now = rv.session.state();
                let same = now.doc().ptr_eq(before.doc()) && now.selection() == before.selection();
                written && same
            };
            if goes {
                rv.delete_copied_selection();
            }
            rv.session.guard(InputEvent::Done);
        });
    }

    /// A paste of `text` and, when the clipboard had it, the same content as
    /// `html` (ProseMirror's order): HTML goes through the plugins'
    /// `transform_pasted_html` and the clipboard parser (the schema's parse
    /// rules), plain text through `transform_pasted_text` and
    /// `clipboard_text_parser`; then `transform_pasted`, and `handle_paste`
    /// or a replace of the selection. Into code, the plain text is pasted
    /// as it is; HTML that parses to nothing falls back to the text.
    /// A paste: files go to the app (`onPasteFiles`), text and HTML into
    /// the document.
    pub(crate) fn paste_event(&self, p: &nsh_core::PasteEvent) {
        if self.editable() && (!p.files.is_empty() || !p.uris.is_empty()) {
            if p.uris.is_empty() && p.files.iter().all(|f| f.mime.starts_with("image/")) {
                let state = self.session.state();
                if state
                    .plugins()
                    .iter()
                    .any(|plugin| plugin.prefer_content_to_bitmap(&state, &p.text, &p.html))
                {
                    self.paste(&p.text, &p.html);
                    return;
                }
            }
            let files = p
                .files
                .iter()
                .map(|f| RichEditorFile {
                    name: f.name.clone(),
                    mime: f.mime.clone(),
                    data: f.data.clone(),
                })
                .collect();
            self.cx
                .emit(RichEditorEvent::PasteFiles(RichEditorPastedFiles {
                    files,
                    uris: p.uris.clone(),
                }));
            return;
        }
        self.paste(&p.text, &p.html);
    }

    pub(crate) fn paste(&self, text: &str, html: &str) {
        if !self.editable() || (text.is_empty() && html.is_empty()) {
            return;
        }
        if self.session.guard(InputEvent::Paste { text, html }) {
            self.empty_sink();
        } else {
            self.handle_paste(text, html);
        }
        self.session.guard(InputEvent::Done);
    }

    fn handle_paste(&self, text: &str, html: &str) {
        let state = self.session.state();
        if let Some(slice) =
            state.some_prop(|p| p.clipboard_content_parser(&state, text, html, false))
        {
            if slice.content.size() != 0 {
                self.insert_paste(&state, slice);
            }
            return;
        }
        // The app's JS hooks answer in a JS turn: the pastes wait in order
        // and go in one after another once they did.
        if state.plugins().iter().any(|p| paste_hooks(p).is_some()) {
            self.pastes
                .borrow_mut()
                .push_back((text.to_owned(), html.to_owned()));
            if !self.pasting.replace(true) {
                let rv = self.clone();
                spawn(async move { rv.drain_pastes().await });
            }
            return;
        }
        let Some(mut slice) = parse_paste(&state, text, html, false) else {
            return;
        };
        for plugin in state.plugins() {
            slice = plugin.transform_pasted(&state, slice);
        }
        if self.some_hook(&state, |p, d| p.handle_paste(&state, &slice, d)) {
            return;
        }
        self.insert_paste(&state, slice);
    }

    /// Text dropped on the editor at `page` (the root view's coordinates):
    /// the caret goes where it was let go, then the text goes in as a paste
    /// of it would (the paste hooks see it), one undo step, as editors such
    /// as ProseMirror insert dropped text.
    pub(crate) fn drop_text(&self, text: &str, html: &str, page: Point<Points>) {
        if !self.editable() || self.pointer_rests() || (text.is_empty() && html.is_empty()) {
            return;
        }
        let state = self.session.state();
        if let Some(pos) = self.session.pos_at_page_coords(page)
            && let Ok(at) = state.doc().resolve(pos)
        {
            self.set_selection(Selection::near(&at, 1), false);
        }
        self.focus();
        self.paste(text, html);
    }

    /// Replaces the selection of `state` (the current one) with `slice`.
    fn insert_paste(&self, state: &EditorState, slice: Slice) {
        self.dispatch(paste_transaction(state, slice));
        self.empty_sink();
    }

    /// Pastes the waiting pastes in order, each once its JS hooks answered.
    async fn drain_pastes(&self) {
        loop {
            let next = self.pastes.borrow_mut().pop_front();
            let Some((text, html)) = next else { break };
            self.paste_through_js(&text, &html).await;
        }
        self.pasting.set(false);
    }

    /// [`Rv::paste`] through plugins some of whose hooks are the app's JS
    /// functions (`transformPasted`, `handlePaste`): the same steps in the
    /// same order, each JS hook awaited (what it throws or answers wrong is
    /// logged, and the step goes on as without it). A JS turn passes while
    /// a hook answers: when the document or the selection changed
    /// meanwhile (typing, another change of the app's), the content was
    /// made for a place that is not the paste's any more, and the paste
    /// starts over from the current state; one that keeps changing is
    /// dropped after a few tries.
    async fn paste_through_js(&self, text: &str, html: &str) {
        const TRIES: usize = 3;
        'paste: for _ in 0..TRIES {
            let state = self.session.state();
            if !self.editable() {
                return;
            }
            let changed = |rv: &Rv| {
                let now = rv.session.state();
                !now.doc().ptr_eq(state.doc()) || !now.selection().eq(state.selection())
            };
            let schema = state.schema().clone();
            let slice_of = |json: &Value| match Slice::from_json(&schema, json) {
                Ok(slice) => Some(slice),
                Err(e) => {
                    log::warn!(
                        "RichEditor: transformPasted's slice is not one of the schema's: {e}"
                    );
                    None
                }
            };
            let Some(mut slice) = parse_paste(&state, text, html, false) else {
                return;
            };
            let plugins: Vec<Plugin> = state.plugins().to_vec();
            for plugin in &plugins {
                slice = match paste_hooks(plugin).and_then(|h| h.transform) {
                    Some(hook) => {
                        let answered = hook.call_async(SliceJson(slice.to_json())).await;
                        if changed(self) {
                            continue 'paste;
                        }
                        answer(answered, "transformPasted")
                            .and_then(|json| slice_of(&json.0))
                            .unwrap_or(slice)
                    }
                    None => plugin.transform_pasted(&state, slice),
                };
            }
            let clipboard = RichClipboardContent {
                text: text.to_owned(),
                html: html.to_owned(),
            };
            for plugin in &plugins {
                let handled = match paste_hooks(plugin).and_then(|h| h.handle) {
                    Some(hook) => {
                        let answered = hook
                            .call_async((SliceJson(slice.to_json()), clipboard.clone()))
                            .await;
                        let handled = answer(answered, "handlePaste").unwrap_or(false);
                        // What a hook that handled the paste changed is its
                        // own; one that did not leaves the paste to the
                        // state now.
                        if !handled && changed(self) {
                            continue 'paste;
                        }
                        handled
                    }
                    // The state is the current one: every await above
                    // checked it.
                    None => {
                        let mut trs = Vec::new();
                        let handled = plugin.handle_paste(&state, &slice, &mut |tr| trs.push(tr));
                        for tr in trs {
                            self.dispatch(tr);
                        }
                        handled
                    }
                };
                if handled {
                    return;
                }
            }
            self.insert_paste(&state, slice);
            return;
        }
        log::warn!(
            "RichEditor: a paste was dropped: the document kept changing while its hooks ran"
        );
    }

    // Presses.

    /// What an input method composes goes where it was begun. Until it is done
    /// the pointer changes neither the selection nor the document.
    pub(super) fn pointer_rests(&self) -> bool {
        self.session.composing()
    }

    /// A press at `at` in the content box.
    pub(crate) fn press(
        &self,
        at: Point<Points>,
        page: Point<Points>,
        modifiers: Modifiers,
        clicks: u32,
        await_mouse_release: bool,
    ) {
        self.cancel_completed_click();
        if self.pointer_rests() {
            return self.focus();
        }
        let kept = self.session.guard(InputEvent::PointerDown { clicks });
        self.focus();
        self.goal_x.set(None);
        // A table's handle or grip: resizing, or selecting and moving a
        // row or column.
        if self.editable()
            && clicks == 1
            && let Some(target) = self.table_target(at)
        {
            self.start_table_drag(target, at, page, modifiers.shift);
            return;
        }
        let Some(hit) = self.hit(at) else { return };
        // The first click can change what is drawn under a resting pointer.
        let hit = match (hit, self.session.state().selection().cursor()) {
            (Hit::Text(_, side), Some(caret)) if kept => Hit::Text(caret.pos, side),
            _ => hit,
        };
        let mod_key = if apple_keys() {
            modifiers.cmd
        } else {
            modifiers.ctrl
        };
        // A press on an inline node view's own area selects its node, as one
        // on a block's does (prosemirror-view's `selectClickedLeaf`); Shift
        // and Mod keep their meaning (extend the selection, drag blocks).
        let hit = match hit {
            Hit::Text(..) if !modifiers.shift && !mod_key => {
                self.inline_view_at(at).map_or(hit, Hit::Node)
            }
            hit => hit,
        };
        let state = self.session.state();
        let doc = state.doc().clone();
        let click = self.primary_click(modifiers);
        let pos = match hit {
            Hit::Text(pos, _) | Hit::Node(pos) => pos,
        };
        if let Hit::Node(node_pos) = hit
            && let Some(node) = doc.node_at(node_pos)
            && let Some(view) = self.node_view(node.ty().name())
        {
            let origin = self.node_origin(node_pos);
            let local = Point::new(at.x - origin.x, at.y - origin.y);
            if view.handle_event(&NodeViewEvent::Press {
                at: local,
                click: click.clone(),
            }) {
                return;
            }
        }
        let on_text_range = |from, to| {
            matches!(hit, Hit::Text(..)) && self.pointer_on_text_range(&doc, at, from, to)
        };
        if self.click_hooks(&state, pos, &click, clicks, &on_text_range) {
            return;
        }
        self.note_pointer(at, page);
        if await_mouse_release
            && clicks == 1
            && !self.session.composing()
            && self.drag.borrow().is_none()
            && let Some(target) = CompletedClick::arm(
                &state,
                &click,
                PointerPress {
                    at,
                    page,
                    hit,
                    modifiers,
                },
                &on_text_range,
            )
        {
            self.completed_click.replace(Some(target));
            return;
        }
        self.start_pointer_gesture(&state, at, page, modifiers, clicks, hit);
    }

    fn start_pointer_gesture(
        &self,
        state: &EditorState,
        at: Point<Points>,
        page: Point<Points>,
        modifiers: Modifiers,
        clicks: u32,
        hit: Hit,
    ) {
        let doc = state.doc();
        let shift = Point::new(at.x - page.x, at.y - page.y);
        let scroll = self.scroll_y.get_untracked();
        // A press inside the selection (or on a draggable node) may drag
        // it somewhere else, as prosemirror-view's: it selects only when
        // released without a drag.
        if clicks == 1
            && !modifiers.shift
            && self.editable()
            && let Some((selection, click_sel)) = self.drag_source(state, hit)
        {
            if !selection.eq(state.selection()) {
                self.set_pointer_selection(selection.clone(), false);
            } else if !self.focused.get_untracked() {
                // Refocusing inside the selection arms a possible move. Mark
                // its origin without setting the selection or clearing input.
                let mut tr = state.tr();
                tr.set_meta(POINTER_META, Value::Bool(true));
                self.dispatch(tr);
            }
            let copy = if apple_keys() {
                modifiers.alt
            } else {
                modifiers.ctrl
            };
            *self.drag.borrow_mut() = Some(Drag {
                anchor: selection.anchor(),
                shift,
                scroll,
                moving: Some(Moving {
                    slice: selection.content(),
                    moved: !copy,
                    click: click_sel,
                    source: None,
                }),
                blocks: false,
            });
            return;
        }
        // A press on a container's own area (its padding, a list item's
        // marker), off its children's text, selects the container.
        if clicks == 1
            && !modifiers.shift
            && let Some(p) = self.container_at(at)
            && let Some(node) = doc.node_at(p)
            && NodeSelection::is_selectable(&node)
            && table_role(node.ty()).is_none()
        {
            self.set_pointer_selection(NodeSelection::create(doc, p), false);
            return;
        }
        let selection = match (hit, clicks) {
            (Hit::Node(p), _) => {
                let Some(node) = doc.node_at(p) else { return };
                if !NodeSelection::is_selectable(&node) {
                    return;
                }
                NodeSelection::create(doc, p)
            }
            (Hit::Text(p, side), 1) => {
                let Ok(head) = doc.resolve(p) else { return };
                if modifiers.shift {
                    let Ok(anchor) = doc.resolve(state.selection().anchor()) else {
                        return;
                    };
                    self.between(state, &anchor, &head)
                } else {
                    TextSelection::with_affinity(head.clone(), head, side).into()
                }
            }
            (Hit::Text(p, _), 2) => match word_at(doc, p) {
                Some((a, b)) => TextSelection::create(doc, a, Some(b)),
                None => return,
            },
            (Hit::Text(p, _), _) => {
                let Ok(r) = doc.resolve(p) else { return };
                if r.depth == 0 {
                    return;
                }
                TextSelection::create(doc, r.start(r.depth), Some(r.end(r.depth)))
            }
        };
        let anchor = selection.anchor();
        self.set_pointer_selection(selection, false);
        *self.drag.borrow_mut() = Some(Drag {
            anchor,
            shift,
            scroll,
            moving: None,
            blocks: if apple_keys() {
                modifiers.cmd
            } else {
                modifiers.ctrl
            },
        });
    }

    fn primary_click(&self, modifiers: Modifiers) -> ClickEvent {
        ClickEvent {
            button: 0,
            mod_key: if apple_keys() {
                modifiers.cmd
            } else {
                modifiers.ctrl
            },
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            meta: modifiers.cmd,
            read_only: !self.editable(),
        }
    }

    pub(crate) fn cancel_completed_click(&self) {
        self.completed_click.borrow_mut().take();
    }

    pub(crate) fn mouse_release(&self, event: &MouseEvent) {
        let Some(pending) = self.completed_click.take() else {
            return;
        };
        if event.button != Some(nsh_core::MouseButton::Left)
            || !self.focused.get_untracked()
            || self.session.composing()
        {
            return;
        }
        let Some(Hit::Text(pos, _)) = self.hit(event.position) else {
            return;
        };
        let state = self.session.state();
        let mut transactions = Vec::new();
        pending.finish(
            &state,
            pos,
            event.page_position,
            &self.primary_click(event.modifiers),
            &|from, to| self.pointer_on_text_range(state.doc(), event.position, from, to),
            &mut |transaction| transactions.push(transaction),
        );
        for transaction in transactions {
            self.dispatch(transaction);
        }
    }

    /// What a press at `hit` drags, if it starts a drag of the selection:
    /// the selection to drag (the pressed draggable node's, else the
    /// current one) and what a release without a drag selects.
    fn drag_source(&self, state: &EditorState, hit: Hit) -> Option<(Selection, Option<Selection>)> {
        let sel = state.selection();
        let doc = state.doc();
        match hit {
            Hit::Node(p) => {
                if sel.as_node().is_some() && sel.from() == p {
                    return Some((sel.clone(), None));
                }
                let node = doc.node_at(p)?;
                (node.ty().spec().draggable && NodeSelection::is_selectable(&node))
                    .then(|| (NodeSelection::create(doc, p), None))
            }
            Hit::Text(p, side) => {
                if sel.empty()
                    || sel.is_all()
                    || sel.is_gap_cursor()
                    || sel.as_custom::<CellSelection>().is_some()
                    || p <= sel.from()
                    || p >= sel.to()
                {
                    return None;
                }
                let at = doc.resolve(p).ok()?;
                Some((
                    sel.clone(),
                    Some(TextSelection::with_affinity(at.clone(), at, side).into()),
                ))
            }
        }
    }

    /// The container block whose own area (not its children's) `at` is
    /// on: where it starts. A point in a container's indent beside one of
    /// its children (a list item's marker) is that child's.
    fn container_at(&self, at: Point<Points>) -> Option<usize> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let inside = |id: u64| -> Option<Bounds<Points>> {
            let origin = geo.origin(id)?;
            let (_, frame) = geo.frames.get(&id)?;
            Some(Bounds::new(origin, frame.size))
        };
        let contains = |b: &Bounds<Points>| {
            at.x >= b.origin.x
                && at.x < b.origin.x + b.size.width
                && at.y >= b.origin.y
                && at.y < b.origin.y + b.size.height
        };
        let mut parent = DOC;
        let mut found: Option<usize> = None;
        loop {
            let children = tree.children.get(&parent)?;
            let mut next = None;
            for item in children {
                if let Some(b) = inside(item.id)
                    && contains(&b)
                {
                    next = Some(item);
                    break;
                }
            }
            let Some(item) = next else {
                // Beside a child, in the indent before it.
                if found.is_some() {
                    for item in children {
                        if let Some(b) = inside(item.id)
                            && at.y >= b.origin.y
                            && at.y < b.origin.y + b.size.height
                            && at.x < b.origin.x
                        {
                            return tree.pos(item.id);
                        }
                    }
                }
                return found;
            };
            let container = !item.node.is_textblock()
                && !geo.atoms.contains_key(&item.id)
                && tree.children.contains_key(&item.id);
            if !container {
                return None;
            }
            found = tree.pos(item.id);
            parent = item.id;
        }
    }

    /// The plugins' click hooks of a `clicks`-fold press at `pos`: each
    /// node around it, innermost first, then the position.
    fn click_hooks(
        &self,
        state: &EditorState,
        pos: usize,
        click: &ClickEvent,
        clicks: u32,
        on_text_range: &dyn Fn(usize, usize) -> bool,
    ) -> bool {
        let Ok(r) = state.doc().resolve(pos) else {
            return false;
        };
        let direct_node = state.doc().node_at(pos).filter(|n| !n.is_text());
        let mut nodes: Vec<(Node, usize, bool)> = Vec::new();
        if let Some(n) = &direct_node
            && !n.is_inline()
        {
            nodes.push((n.clone(), pos, true));
        }
        for depth in (1..=r.depth).rev() {
            nodes.push((r.node(depth).clone(), r.before(depth), false));
        }
        for (node, node_pos, direct) in &nodes {
            let handled = self.some_hook(state, |p, d| match clicks {
                1 => p.handle_click_on(state, pos, node, *node_pos, click, *direct, d),
                2 => p.handle_double_click_on(state, pos, node, *node_pos, click, *direct, d),
                _ => p.handle_triple_click_on(state, pos, node, *node_pos, click, *direct, d),
            });
            if handled {
                return true;
            }
        }
        self.some_hook(state, |p, d| match clicks {
            1 => p.handle_precise_click(state, pos, click, on_text_range, d),
            2 => p.handle_double_click(state, pos, click, d),
            _ => p.handle_triple_click(state, pos, click, d),
        })
    }

    fn pointer_on_text_range(
        &self,
        doc: &Node,
        point: Point<Points>,
        from: usize,
        to: usize,
    ) -> bool {
        if from >= to || !self.session.state().doc().ptr_eq(doc) {
            return false;
        }
        let (Ok(start), Ok(end)) = (doc.resolve(from), doc.resolve(to)) else {
            return false;
        };
        if !start.parent().is_textblock() || !start.same_parent(&end) {
            return false;
        }
        let geo = self.geo.borrow();
        // The approximate, evenly spaced fallback is useful for caret
        // placement but cannot safely hit-test a link in proportional text.
        if !geo
            .text_at(from)
            .and_then(|id| geo.texts.get(&id))
            .is_some_and(|text| text.geometry.is_some())
        {
            return false;
        }
        let tree = self.tree.borrow();
        // The editor can measure text in the horizontally clipped part of a
        // table. A hit is allowed only in each containing table's visible box.
        if (1..=start.depth)
            .filter(|&depth| is_table(start.node(depth)))
            .filter_map(|depth| tree.id_at(start.before(depth)))
            .filter_map(|id| geo.table_viewport(id))
            .any(|bounds| !bounds.contains(&point))
        {
            return false;
        }
        geo.range_rects(from, to)
            .into_iter()
            .any(|bounds| bounds.contains(&point))
    }

    /// The selection a pointer makes from `anchor` to `head`: a plugin's,
    /// else a text selection.
    pub(crate) fn between(
        &self,
        state: &EditorState,
        anchor: &crate::rich_editor::model::ResolvedPos,
        head: &crate::rich_editor::model::ResolvedPos,
    ) -> Selection {
        state
            .some_prop(|p| p.create_selection_between(state, anchor, head))
            .unwrap_or_else(|| TextSelection::between(anchor, head, None))
    }

    /// Whether the content point `at` is on a task item's checkbox: its
    /// press is the checkbox's, and neither moves the caret nor starts a
    /// selection.
    pub(crate) fn on_checkbox(&self, at: Point<Points>) -> bool {
        self.geo.borrow().before_holder(at)
    }

    /// The pointer is over the content at `at` and the page at `page`: the
    /// offset a drag the app starts from the page (a handle's) maps by.
    pub(crate) fn note_pointer(&self, at: Point<Points>, page: Point<Points>) {
        self.pointer.set(Some((
            Point::new(at.x - page.x, at.y - page.y),
            self.scroll_y.get_untracked(),
        )));
    }

    fn set_link_cursor(&self, link: bool) {
        if self.link_cursor.get_untracked() != link {
            self.link_cursor.set(link);
        }
    }

    pub(crate) fn clear_link_hover(&self) {
        self.link_point.set(None);
        self.set_link_cursor(false);
    }

    pub(crate) fn refresh_link_hover(&self, modifiers: Modifiers) {
        if let Some(at) = self.link_point.get() {
            self.hover_link(at, modifiers, false);
        }
    }

    pub(crate) fn hover_link(&self, at: Point<Points>, modifiers: Modifiers, dragging: bool) {
        self.link_point.set((!dragging).then_some(at));
        let eligible = modifiers.ctrl && !modifiers.alt && !modifiers.shift && !modifiers.cmd;
        let link = !dragging
            && eligible
            && self.composition.get_untracked().is_none()
            && self.hit(at).is_some_and(|hit| {
                let Hit::Text(pos, _) = hit else { return false };
                let state = self.session.state();
                state.plugins().iter().any(|plugin| {
                    plugin.shows_link_cursor(&state, pos, &|from, to| {
                        self.pointer_on_text_range(state.doc(), at, from, to)
                    })
                })
            });
        self.set_link_cursor(link);
    }

    /// The content point less the root view's point now: the offset the
    /// pointer (or the last layout) showed, moved by the scroll since.
    pub(crate) fn page_shift(&self) -> Option<Point<Points>> {
        let (shift, scroll) = self.pointer.get()?;
        Some(Point::new(
            shift.x,
            shift.y + (self.scroll_y.get_untracked() - scroll),
        ))
    }

    /// Measures where the content is on the page (after a layout of the
    /// editor or its content, after a page query, and as a handle drag
    /// starts): the offset page queries and handle drags map by, before
    /// any pointer has been over the content. What is around the editor
    /// can move it (an outer scroll view, a sibling's layout) with no
    /// layout of its own, so each page query measures again; one
    /// measurement is in flight at a time.
    pub(crate) fn place(&self) {
        if self.placing.replace(true) {
            return;
        }
        let content = self.content;
        let pointer = self.pointer.clone();
        let scroll = self.scroll_y;
        let drag = self.drag.clone();
        let placing = self.placing.clone();
        spawn(async move {
            let measured = content.measure().await;
            placing.set(false);
            if let Some(m) = measured {
                let at = scroll.get_untracked();
                let shift = Point::new(-m.page.x, -m.page.y);
                pointer.set(Some((shift, at)));
                // A drag begun on an older offset (the content moved on the
                // page without a layout of its own) maps by the new one.
                if let Some(drag) = drag.borrow_mut().as_mut() {
                    drag.shift = Point::new(shift.x, shift.y - (at - drag.scroll));
                }
            }
        });
    }

    /// Visibility can change when a host makes an existing session read-only.
    pub(super) fn watches_editable(&self) -> bool {
        self.notified.get();
        self.props.editable.get();
        self.editable()
    }

    pub(super) fn cancel_handle_drag(&self) {
        self.autoscroll.borrow_mut().stop();
        self.drag.borrow_mut().take();
        self.drop_at.set(None);
    }

    /// Starts moving the block at `pos` from the page point `page`
    /// (prosemirror-view's `dragging` as Tiptap's drag handle sets it): the
    /// block is selected and carried; a release that never moves it keeps
    /// it selected.
    pub(crate) fn drag_block(&self, pos: usize, page: Point<Points>) -> bool {
        if !self.editable() || self.pointer_rests() {
            return false;
        }
        let Some((shift, scroll)) = self.pointer.get() else {
            return false;
        };
        let state = self.session.state();
        let doc = state.doc().clone();
        let Some(node) = doc.node_at(pos) else {
            return false;
        };
        // A handle carries any block, a table too: what a press may
        // select (`selectable`) does not limit what the handle moves.
        if node.is_inline() {
            return false;
        }
        // Pressed inside a selection over several of its siblings, the
        // handle carries them all (Tiptap's drag handle with a range
        // selected); else the block alone, closed (a selection's content
        // would carry a list item inside its open list).
        let (from, to) = self
            .sibling_range(state.selection(), pos)
            .unwrap_or((pos, pos + node.node_size()));
        let selection: Selection = if to - from == node.node_size() {
            NodeSelection::create(&doc, pos)
        } else {
            state.selection().clone()
        };
        let Ok(carried) = doc.slice(from, to, false) else {
            return false;
        };
        // The handle owns the pointer: a table's grip under it (a row's,
        // on the table's left border) does not drag along.
        self.cancel_table_drag();
        self.set_pointer_selection(selection.clone(), false);
        // The press is where the pointer is now; the scroll since the
        // offset was noted moves the content under it.
        let scrolled = self.scroll_y.get_untracked() - scroll;
        *self.drag.borrow_mut() = Some(Drag {
            anchor: pos,
            shift: Point::new(shift.x, shift.y - scrolled),
            scroll: self.scroll_y.get_untracked(),
            moving: Some(Moving {
                slice: Slice::new(carried.content, 0, 0),
                moved: true,
                click: None,
                source: Some((from, to)),
            }),
            blocks: false,
        });
        // The content may have moved on the page since its last layout.
        self.place();
        // The press is the handle's, off the content; it starts no
        // move of its own, so the drop cursor waits for the first `page`.
        self.drag_at(page);
        true
    }

    /// The blocks a non-empty `selection` spans beside the block at `pos`,
    /// when it covers that block and at least one sibling: `from..to`.
    fn sibling_range(&self, selection: &Selection, pos: usize) -> Option<(usize, usize)> {
        if selection.empty() {
            return None;
        }
        let doc = self.session.state().doc().clone();
        let (from, to) = (
            doc.resolve(selection.from()).ok()?,
            doc.resolve(selection.to()).ok()?,
        );
        let depth = doc.resolve(pos).ok()?.depth;
        let range = from.block_range(&to, None)?;
        (range.depth == depth
            && range.end_index() - range.start_index() > 1
            && range.start() <= pos
            && pos < range.end())
        .then(|| (range.start(), range.end()))
    }

    /// The pointer dragged to `page` (root): the selection extends there.
    pub(crate) fn drag_to(&self, page: Point<Points>) {
        let deferred = {
            let mut pending = self.completed_click.borrow_mut();
            let deferred = CompletedClick::take_drag(&mut pending, page);
            if pending.is_some() {
                return;
            }
            deferred
        };
        if let Some(deferred) = deferred {
            let state = self.session.state();
            if !deferred.current(&state, !self.editable()) {
                return;
            }
            let press = deferred.press;
            self.start_pointer_gesture(&state, press.at, press.page, press.modifiers, 1, press.hit);
        }
        if self.table_dragging() {
            return self.table_drag_to(page);
        }
        self.follow_drag_edge(page);
        self.drag_at(page);
    }

    /// Extends the selection (or moves the drop cursor) to `page`.
    fn drag_at(&self, page: Point<Points>) {
        let Some(drag) = self.drag.borrow().clone() else {
            return;
        };
        let scrolled = self.scroll_y.get_untracked() - drag.scroll;
        let at = Point::new(page.x + drag.shift.x, page.y + drag.shift.y + scrolled);
        if let Some(moving) = &drag.moving {
            let state = self.session.state();
            // A whole block goes between blocks, by the half of the block
            // the pointer is over (ProseMirror's drop point, as Tiptap's
            // drag handle sees it), wherever the pointer is across: a
            // handle sits in the gutter, off the text; other content
            // where it is dropped.
            let slice = &moving.slice;
            // Blocks carried together share a parent: the first stands for
            // them all in where they fit.
            let block =
                (slice.open_start == 0 && slice.open_end == 0 && slice.content.child_count() > 0)
                    .then(|| slice.content.child(0))
                    .filter(|n| n.is_block());
            // ProseMirror's drop point looks for a place the slice fits as
            // it is: a place that takes the block wrapped (an item out of
            // its list) stays where the pointer chose.
            let target = block
                .and_then(|node| {
                    let p = self.block_drop(at, node)?;
                    let rp = state.doc().resolve(p).ok()?;
                    let index = rp.index(rp.depth);
                    if rp.parent().can_replace_with(index, index, node.ty(), None) {
                        return drop_point(state.doc(), p, slice);
                    }
                    // Next to a list that takes the item, it joins that list
                    // (at its start or end) rather than making another.
                    let takes = |n: &Node, i: usize| n.can_replace_with(i, i, node.ty(), None);
                    if let Some(after) = rp.node_after()
                        && takes(&after, 0)
                    {
                        return Some(p + 1);
                    }
                    if let Some(before) = rp.node_before()
                        && takes(&before, before.child_count())
                    {
                        return Some(p - 1);
                    }
                    Some(p)
                })
                .or_else(|| {
                    self.hit_clamped(at)
                        .and_then(|p| drop_point(state.doc(), p, slice))
                });
            if let Some(target) = target
                && self.drop_at.get_untracked() != Some(target)
            {
                self.drop_at.set(Some(target));
            }
            return;
        }
        let Some(pos) = self.hit_clamped(at) else {
            return;
        };
        let state = self.session.state();
        let doc = state.doc();
        let (Ok(a), Ok(h)) = (doc.resolve(drag.anchor), doc.resolve(pos)) else {
            return;
        };
        let selection = self.between(&state, &a, &h);
        let current = state.selection();
        if selection.anchor() == current.anchor() && selection.head() == current.head() {
            return;
        }
        let mut tr = state.tr();
        tr.set_selection(selection);
        tr.set_meta(POINTER_META, Value::Bool(true));
        self.dispatch(tr);
    }

    /// The position at content point `at`; above or below the content, on
    /// the first or last line (a block dropped past the end goes last).
    fn hit_clamped(&self, at: Point<Points>) -> Option<usize> {
        let bottom = (self.content_height.get_untracked() - px(1.0)).max(px(0.0));
        match self
            .hit(at)
            .or_else(|| self.hit(Point::new(at.x, at.y.min(bottom).max(px(0.0)))))?
        {
            Hit::Text(p, _) | Hit::Node(p) => Some(p),
        }
    }

    /// Where block `node` dropped at content point `at` goes: before or
    /// after the innermost block at that height whose parent takes the
    /// node, by the half the pointer is over; else beside the nearest
    /// block whose parent takes it.
    fn block_drop(&self, at: Point<Points>, node: &Node) -> Option<usize> {
        let state = self.session.state();
        let doc = state.doc();
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let mut inside: Option<(usize, usize)> = None;
        let mut nearest: Option<(Points, usize)> = None;
        for b in tree.children.values().flatten() {
            let Some(b_pos) = tree.pos(b.id) else {
                continue;
            };
            let (Some(origin), Some((_, frame))) = (geo.origin(b.id), geo.frames.get(&b.id)) else {
                continue;
            };
            let Ok(rp) = doc.resolve(b_pos) else {
                continue;
            };
            // The right side of a list item's own text row enters its child
            // list, matching Quiet's FirstChild drop zone. Child rows use their
            // own geometry and a closed item cannot receive a hidden drop.
            if self.props.block_drag_handles.get_untracked()
                && matches!(node.ty().name(), "listItem" | "taskItem")
                && matches!(b.node.ty().name(), "listItem" | "taskItem")
                && let Some(first) = b.node.first_child()
                && let Some(id) = tree.id_at(b_pos + 1)
                && let Some(top) = geo.origin(id)
                && let Some((_, row)) = geo.frames.get(&id)
                && at.y >= top.y + row.size.height * 0.5
                && at.y < top.y + row.size.height
            {
                if at.x > origin.x + px(36.) && self.fold_button(b.id) != Some(true) {
                    return Some(b_pos + 1 + first.node_size());
                }
                // The last child's left gutter drops beside its parent,
                // including when this was its only child.
                if at.x < origin.x - px(5.)
                    && rp.depth >= 2
                    && rp.index(rp.depth) + 1 == rp.parent().child_count()
                    && matches!(rp.node(rp.depth - 1).ty().name(), "listItem" | "taskItem")
                {
                    return Some(rp.after(rp.depth - 1));
                }
            }
            let index = rp.index(rp.depth);
            // A node the parent takes wrapped goes there too (a list item
            // dropped between paragraphs lands in a list of its own).
            let direct = rp.parent().can_replace_with(index, index, node.ty(), None);
            let fits = direct
                || rp
                    .parent()
                    .content_match_at(index)
                    .and_then(|m| m.find_wrapping(node.ty()))
                    .is_some();
            if !fits {
                continue;
            }
            let (top, bottom) = (origin.y, origin.y + frame.size.height);
            let boundary = if at.y < top + frame.size.height * 0.5 {
                b_pos
            } else {
                b_pos + b.node.node_size()
            };
            if at.y >= top && at.y < bottom {
                if inside.is_none_or(|(depth, _)| rp.depth > depth) {
                    inside = Some((rp.depth, boundary));
                }
            } else {
                // Past a list's last item, the item still goes in the list.
                let distance = if at.y < top {
                    top - at.y
                } else {
                    at.y - bottom
                };
                // Between blocks, places that take the node as it is win
                // a near tie: an item just past its list's end stays in it,
                // one dragged into the gap above a paragraph leaves it.
                let rank = if direct {
                    distance - px(DIRECT_SLACK)
                } else {
                    distance
                };
                if nearest.is_none_or(|(r, _)| rank < r) {
                    nearest = Some((rank, boundary));
                }
            }
        }
        inside.map(|(_, pos)| pos).or(nearest.map(|(_, pos)| pos))
    }

    /// The press ended: a drag that moves the selection drops it where
    /// the drop cursor is, or selects as a press when it never moved.
    pub(crate) fn release(&self) {
        self.end_pointer_gesture();
        self.session.guard(InputEvent::PointerUp);
    }

    fn end_pointer_gesture(&self) {
        self.cancel_completed_click();
        if self.table_dragging() {
            return self.table_release();
        }
        self.autoscroll.borrow_mut().stop();
        let drag = self.drag.borrow_mut().take();
        let target = self.drop_at.get_untracked();
        if target.is_some() {
            self.drop_at.set(None);
        }
        let Some(Drag {
            moving: Some(moving),
            ..
        }) = drag
        else {
            if drag.is_some_and(|d| d.blocks) {
                self.snap_to_blocks();
            }
            return;
        };
        match target {
            Some(target) => self.drop(&moving.slice, target, moving.moved, moving.source),
            None => {
                if let Some(click) = moving.click {
                    self.set_pointer_selection(click, false);
                }
            }
        }
    }

    /// Widens a selection across sibling blocks to cover them whole.
    fn snap_to_blocks(&self) {
        let state = self.session.state();
        if let Some(selection) = blocks_selection(state.doc(), state.selection()) {
            let mut tr = state.tr();
            tr.set_selection(selection);
            tr.set_meta(POINTER_META, Value::Bool(true));
            self.dispatch(tr);
        }
    }

    /// Starts, changes or stops scrolling on its own as a drag at `page`
    /// (in the root view) nears or leaves the viewport's top or bottom, as
    /// the code `Editor` does, so a selection grows past what shows.
    fn follow_drag_edge(&self, page: Point<Points>) {
        let Some(drag) = self.drag.borrow().clone() else {
            self.autoscroll.borrow_mut().stop();
            return;
        };
        let scroll_y = self.scroll_y.get_untracked();
        let y = page.y + drag.shift.y + (scroll_y - drag.scroll) - scroll_y;
        let (inset, viewport) = untracked(|| self.visible_viewport());
        let dy = autoscroll::edge_speed(
            y - inset,
            viewport.height,
            autoscroll::AUTOSCROLL_INNER_ZONE,
        );
        let mut auto = self.autoscroll.borrow_mut();
        auto.page = page;
        if dy.0 == 0.0 {
            auto.stop();
            return;
        }
        auto.speed = Point::new(px(0.0), dy);
        if auto.task.is_none() {
            let rv = self.clone();
            let period = Duration::from_millis(autoscroll::AUTOSCROLL_PERIOD_MS);
            auto.task = Some(set_interval(period, move || rv.autoscroll_tick()));
        }
    }

    /// A period of scrolling while dragging: the scroll view moves by the
    /// speed (within its content) and the selection follows the pointer.
    fn autoscroll_tick(&self) {
        if self.drag.borrow().is_none() {
            self.autoscroll.borrow_mut().stop();
            return;
        }
        let (page, speed) = {
            let auto = self.autoscroll.borrow();
            (auto.page, auto.speed)
        };
        let max = (self.content_height.get_untracked() - self.viewport.get_untracked().height)
            .max(px(0.0));
        let from = self.scroll_y.get_untracked();
        let to = (from + speed.y).min(max).max(px(0.0));
        if to != from {
            self.scroll_y.set(to);
            self.scrolled.set(to);
            self.scroll.scroll_to(Point::new(px(0.0), to), false);
            self.drag_at(page);
        }
    }

    /// Drops `slice` at `pos` (prosemirror-view's drop): the plugins'
    /// `handle_drop` first, else the source deleted when `moved` and the
    /// slice inserted, selected (origin `Drop`, meta `uiEvent: "drop"`).
    pub(crate) fn drop(
        &self,
        slice: &Slice,
        pos: usize,
        moved: bool,
        source: Option<(usize, usize)>,
    ) {
        if !self.editable() {
            return;
        }
        let state = self.session.state();
        if self.some_hook(&state, |p, d| p.handle_drop(&state, slice, pos, moved, d)) {
            return;
        }
        if moved && source.is_some_and(|range| self.drop_closed_heading(&state, range, pos)) {
            self.focus();
            return;
        }
        if let Some(tr) = drop_transaction(&state, slice, pos, moved, source) {
            self.dispatch(tr);
        }
        self.focus();
    }

    /// A horizontal line at block position `pos` (a gap cursor, a drop
    /// between blocks): along the top of the block starting there, else
    /// the bottom of the block ending there; as wide as that block.
    pub(crate) fn block_edge_rect(&self, pos: usize) -> Option<Bounds<Points>> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let place = |id: u64| -> Option<Bounds<Points>> {
            let origin = geo.origin(id)?;
            let (_, frame) = geo.frames.get(&id)?;
            Some(Bounds::new(origin, frame.size))
        };
        if let Some(id) = tree.id_at(pos)
            && let Some(b) = place(id)
        {
            return Some(Bounds::new(b.origin, Size::new(b.size.width, px(0.0))));
        }
        let b = tree
            .children
            .values()
            .flatten()
            .filter(|b| {
                tree.pos(b.id)
                    .is_some_and(|p| p + b.node.node_size() == pos)
            })
            .find_map(|b| place(b.id))?;
        Some(Bounds::new(
            Point::new(b.origin.x, b.origin.y + b.size.height),
            Size::new(b.size.width, px(0.0)),
        ))
    }

    /// Block `pos`'s top left in the content box.
    fn node_origin(&self, pos: usize) -> Point<Points> {
        let tree = self.tree.borrow();
        let id = tree.id_at(pos);
        let geo = self.geo.borrow();
        // An inline node's box is where its one position is drawn.
        id.and_then(|id| geo.origin(id))
            .or_else(|| geo.range_rects(pos, pos + 1).first().map(|b| b.origin))
            .unwrap_or_default()
    }

    /// The inline node view whose box holds the content point `at`: its
    /// node's position.
    pub(crate) fn inline_view_at(&self, at: Point<Points>) -> Option<usize> {
        let Some(Hit::Text(p, _)) = self.hit(at) else {
            return None;
        };
        let state = self.session.state();
        let doc = state.doc();
        [p.checked_sub(1), Some(p)]
            .into_iter()
            .flatten()
            .find(|&q| {
                let viewed = doc.node_at(q).is_some_and(|n| {
                    n.is_inline()
                        && !n.is_text()
                        && NodeSelection::is_selectable(&n)
                        && self.node_view(n.ty().name()).is_some()
                });
                viewed
                    && self.geo.borrow().range_rects(q, q + 1).iter().any(|b| {
                        at.x >= b.origin.x
                            && at.x < b.origin.x + b.size.width
                            && at.y >= b.origin.y
                            && at.y < b.origin.y + b.size.height
                    })
            })
    }

    // Focus and the caret.

    pub(crate) fn focus(&self) {
        self.input.focus();
    }

    pub(crate) fn blur(&self) {
        self.cancel_completed_click();
        self.input.blur();
    }

    pub(crate) fn focus_changed(&self, focused: bool) {
        if self.focused.get_untracked() == focused {
            return;
        }
        self.focused.set(focused);
        self.session.set_focused(focused);
        self.cx.emit(if focused {
            RichEditorEvent::Focus
        } else {
            RichEditorEvent::Blur
        });
        if !focused {
            self.cancel_completed_click();
            self.clear_link_hover();
            self.drag.borrow_mut().take();
            self.drop_at.set(None);
            self.close_edit_menu();
        }
        self.restart_blink();
    }

    fn restart_blink(&self) {
        if let Some(task) = self.blink_task.borrow_mut().take() {
            task.cancel();
        }
        self.blink.set(true);
        if !self.focused.get_untracked() {
            return;
        }
        let blink = self.blink;
        let task = set_interval(Duration::from_millis(530), move || {
            blink.update(|b| *b = !*b);
        });
        *self.blink_task.borrow_mut() = Some(task);
    }

    /// The caret's box in the content box (the selection's head).
    pub(crate) fn caret_rect(&self) -> Option<Bounds<Points>> {
        let state = self.st.borrow();
        let sel = state.selection();
        self.geo.borrow().caret_rect(sel.head(), sel.affinity())
    }

    /// The caret as drawn: the glyphs' height of its line.
    pub(crate) fn caret_glyph_rect(&self) -> Option<Bounds<Points>> {
        let state = self.st.borrow();
        let sel = state.selection();
        self.geo
            .borrow()
            .caret_glyph_rect(sel.head(), sel.affinity())
    }

    /// The box around the selection in the content box: its cells' (a
    /// cell selection), its node's (a node selection), its text's lines,
    /// else the caret's box.
    pub(crate) fn selection_box(&self) -> Option<Bounds<Points>> {
        if let Some(cells) = self.cells_box() {
            return Some(cells);
        }
        if let Some(node) = self.node_selection_box() {
            return Some(node);
        }
        let state = self.st.borrow();
        let sel = state.selection();
        let geo = self.geo.borrow();
        geo.range_rects(sel.from(), sel.to())
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .or_else(|| geo.caret_rect(sel.head(), sel.affinity()))
    }

    /// The box of the node at `pos` in the content box: a block's, else an
    /// inline leaf's (image, node view, mention) on its line.
    pub(crate) fn node_box(&self, pos: usize) -> Option<Bounds<Points>> {
        node_box(
            &self.tree.borrow(),
            &self.geo.borrow(),
            &self.st.borrow(),
            pos,
        )
    }

    /// The selected node's box in the content box, for a node selection:
    /// a block atom has no text and no caret to place things by.
    pub(crate) fn node_selection_box(&self) -> Option<Bounds<Points>> {
        let pos = {
            let state = self.st.borrow();
            let sel = state.selection();
            sel.as_node()?;
            sel.from()
        };
        self.node_box(pos)
    }

    // Return true only while waiting for real frames and line geometry.
    // Never materialize an offscreen block or retry after user scrolling.
    fn initial_cell_needs_layout(&self) -> bool {
        let state = self.st.borrow();
        let sel = state.selection();
        let current = self.session.state();
        if !current.doc().ptr_eq(state.doc()) || current.selection() != sel {
            return false;
        }
        let Some(cell) = cell_around(sel.resolved_head()) else {
            return false;
        };
        let Some(table) = self.tree.borrow().id_at(cell.before(cell.depth - 1)) else {
            return false;
        };
        let geo = self.geo.borrow();
        let Some((offset, width)) = geo.table_scroll.get(&table) else {
            return true;
        };
        if *offset != px(0.) {
            return false;
        }
        if *width <= px(0.)
            || self.viewport.get_untracked().height <= px(0.)
            || geo
                .table_scroll_handles
                .get(&table)
                .and_then(|h| h.node())
                .is_none()
        {
            return true;
        }
        let Some(bounds) = node_box(&self.tree.borrow(), &geo, &state, cell.pos) else {
            return true;
        };
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return true;
        }
        // Offscreen columns can have real cell frames but no shaped lines
        // until they enter the horizontal viewport. Reveal the whole cell
        // when it fits; reserve exact caret geometry for oversized cells.
        let target = if bounds.size.width <= *width {
            bounds
        } else {
            if !geo
                .text_at(sel.head())
                .and_then(|id| geo.text_box(id))
                .is_some_and(|(_, t)| t.owner.is_some() && t.geometry.is_some())
            {
                return true;
            }
            let Some(caret) = geo.caret_rect(sel.head(), sel.affinity()) else {
                return true;
            };
            caret
        };
        drop(geo);
        let (inset, size) = self.visible_viewport();
        let top = self.scroll_y.get_untracked() + inset;
        if target.origin.y < top + size.height && target.bottom() > top {
            self.scroll_selected_cell(&state, target);
        }
        false
    }

    fn scroll_selected_cell(&self, state: &EditorState, caret: Bounds<Points>) {
        let Some(cell) = cell_around(state.selection().resolved_head()) else {
            return;
        };
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let Some(table_id) = tree.id_at(cell.before(cell.depth - 1)) else {
            return;
        };
        let (Some(viewport), Some((offset, _)), Some(handle)) = (
            geo.table_viewport(table_id),
            geo.table_scroll.get(&table_id),
            geo.table_scroll_handles.get(&table_id),
        ) else {
            return;
        };
        let selection = state.selection();
        let mut visible = caret;
        if !selection.empty()
            && selection
                .resolved_anchor()
                .same_parent(selection.resolved_head())
            && let Some(anchor) = geo.caret_rect(selection.anchor(), Affinity::Downstream)
        {
            let both = anchor.union(&caret);
            if both.size.width <= viewport.size.width {
                visible = both;
            }
        }
        let fits = |bounds: Bounds<Points>| {
            bounds.origin.x >= viewport.origin.x && bounds.right() <= viewport.right()
        };
        let markdown = self.props.markdown_table_layout.get_untracked();
        let target = if !markdown && fits(visible) {
            return;
        } else {
            node_box(&tree, &geo, state, cell.pos)
                .map(|mut bounds| {
                    if markdown
                        && find_cell(&cell).is_some_and(|rect| rect.left == 0)
                        && let Some(origin) = geo.origin(table_id)
                        && origin.x < bounds.origin.x
                    {
                        // Include the table's leading border in the first
                        // column's reveal, even if its caret already fits.
                        bounds.size.width += bounds.origin.x - origin.x;
                        bounds.origin.x = origin.x;
                    }
                    bounds
                })
                .filter(|cell| cell.size.width <= viewport.size.width)
                .unwrap_or(visible)
        };
        let left = target.origin.x - viewport.origin.x;
        let right = left + target.size.width - viewport.size.width;
        let delta = if left < px(0.) {
            left
        } else if right > px(0.) {
            right
        } else {
            return;
        };
        handle.scroll_to(Point::new((*offset + delta).max(px(0.)), px(0.)), false);
    }

    pub(crate) fn visible_viewport(&self) -> (Points, Size<Points>) {
        let mut size = self.viewport.get();
        let inset = self
            .props
            .viewport_top_inset
            .get()
            .max(px(0.0))
            .min(size.height);
        size.height -= inset;
        (inset, size)
    }

    fn viewport_caret_rect(&self) -> Option<Bounds<Points>> {
        let gap = {
            let state = self.st.borrow();
            let selection = state.selection();
            selection.is_gap_cursor().then(|| selection.head())
        };
        if let Some(pos) = gap {
            self.block_edge_rect(pos)
        } else {
            self.caret_rect()
        }
    }

    pub(crate) fn viewport_caret_top(&self) -> Option<f32> {
        let caret = self.viewport_caret_rect()?;
        let (inset, size) = untracked(|| self.visible_viewport());
        let offset = caret.origin.y - self.scroll_y.get_untracked() - inset;
        (offset >= px(0.0) && offset + caret.size.height <= size.height).then_some(offset.0)
    }

    pub(crate) fn reveal_primary_caret(&self, viewport_top: Option<f32>) {
        let midpoint = untracked(|| self.visible_viewport().1.height).0 / 2.0;
        self.selection_viewport_top
            .set(Some(viewport_top.unwrap_or(midpoint)));
        self.scroll_pending.set(true);
        self.scroll_into_view();
    }

    pub(crate) fn set_viewport_scroll(&self, y: f32) {
        self.cancel_outline();
        self.cancel_thumb();
        let max = (self.content_height.get_untracked() - self.viewport.get_untracked().height)
            .0
            .max(0.0);
        let to = px(y.clamp(0.0, max));
        if (self.scroll_y.get_untracked() - to).0.abs() > 0.5 {
            self.scroll_y.set(to);
            self.scrolled.set(to);
            self.scroll.scroll_to(Point::new(px(0.0), to), false);
        }
    }

    /// Scrolls the head into view, once it is laid out: a selected node
    /// whole, as ProseMirror scrolls its DOM node, else the caret.
    fn scroll_into_view(&self) {
        self.cancel_outline();
        let state = self.session.state();
        let (inset, size) = untracked(|| self.visible_viewport());
        let height = size.height;
        if height <= px(0.0) {
            return;
        }
        if state
            .plugins()
            .iter()
            .any(|p| p.handle_scroll_to_selection(&state))
        {
            self.selection_viewport_top.set(None);
            self.scroll_pending.set(false);
            return;
        }
        // A previously visited block can still have cached geometry after
        // unmounting. Materialize the destination before trusting its rectangle.
        if super::render::reveal_unmounted_block(self, state.selection().head()) {
            return;
        }
        let Some(caret) = self
            .node_selection_box()
            .or_else(|| self.viewport_caret_rect())
        else {
            return;
        };
        self.scroll_pending.set(false);
        self.scroll_selected_cell(&state, caret);
        super::code_scroll::reveal_selection(self, &state, caret);
        if let Some(offset) = self.selection_viewport_top.take() {
            let room = (height - caret.size.height).0.max(0.0);
            self.set_viewport_scroll((caret.origin.y - inset).0 - offset.clamp(0.0, room));
            return;
        }
        let top = self.scroll_y.get_untracked() + inset;
        let y = if caret.origin.y < top {
            caret.origin.y - inset
        } else if caret.origin.y + caret.size.height > top + height {
            caret.origin.y + caret.size.height - height - inset
        } else {
            return;
        };
        self.scroll
            .scroll_to(Point::new(px(0.0), y.max(px(0.0))), false);
    }
}

/// The walk of [`Rv::sync_tree`] over `node`'s children (content starting
/// at `start`), rendered in box `parent`.
#[allow(clippy::too_many_arguments, reason = "the walk's accumulators")]
fn walk(
    tree: &mut Tree,
    views: &NodeViews,
    id: u64,
    parent: u64,
    node: &Node,
    start: usize,
    alive: &mut HashSet<u64>,
    texts: &mut HashMap<u64, usize>,
    text_order: &mut Vec<(usize, u64)>,
    atoms: &mut HashMap<u64, usize>,
) {
    let old = tree.children.remove(&id).unwrap_or_default();
    let mut used = vec![false; old.len()];
    let mut by_ptr: Option<rustc_hash::FxHashMap<usize, VecDeque<usize>>> = None;
    // A table's children are its cells, row after row: rows have no view,
    // the table is the grid its cells are placed in.
    let children: Vec<(Node, usize, bool)> = if is_table(node) {
        let mut cells = Vec::new();
        let mut row_pos = start;
        for row in node.content().iter() {
            // Rows have no box but their spec still governs cell markers.
            let marked = super::render::marks_children(row);
            let mut cell_pos = row_pos + 1;
            for cell in row.content().iter() {
                cells.push((cell.clone(), cell_pos, marked));
                cell_pos += cell.node_size();
            }
            row_pos += row.node_size();
        }
        cells
    } else {
        let marked = super::render::marks_children(node);
        let mut pos = start;
        node.content()
            .iter()
            .map(|child| {
                let at = pos;
                pos += child.node_size();
                (child.clone(), at, marked)
            })
            .collect()
    };
    let mut items = Vec::with_capacity(children.len());
    let in_list_item = matches!(node.ty().name(), "listItem" | "taskItem");
    let mut previous_was_h1 = false;
    let mut previous_was_paragraph = false;
    for (index, (child, pos, marked)) in children.iter().enumerate() {
        let (child, pos) = (child, *pos);
        let kind = child.ty().name();
        let paragraph = kind == "paragraph";
        let image_paragraph = super::parts::RichEditorClasses::is_standalone_image_paragraph(child);
        let heading_level = (kind == "heading")
            .then(|| child.attrs().get("level").and_then(Value::as_u64))
            .flatten();
        let last = index + 1 == children.len();
        let context = super::parts::BlockContext {
            image_paragraph,
            nested_list: in_list_item && matches!(kind, "bulletList" | "orderedList" | "taskList"),
            list_paragraph: in_list_item && paragraph,
            subsequent_list_paragraph: in_list_item && paragraph && previous_was_paragraph,
            last_list_item: last && matches!(kind, "listItem" | "taskItem"),
            heading_two_after_one: heading_level == Some(2) && previous_was_h1,
            first_document_block: id == DOC && index == 0,
            last_document_paragraph: id == DOC && last && paragraph && !image_paragraph,
        };
        previous_was_h1 = heading_level == Some(1);
        previous_was_paragraph = paragraph;
        // The same node first (at the same index in O(1), else indexed by
        // pointer), then the node at its index with its type.
        let same_ptr = if old
            .get(index)
            .is_some_and(|b| !used[index] && b.node.ptr_eq(child))
        {
            Some(index)
        } else {
            let map = by_ptr.get_or_insert_with(|| {
                let mut m: rustc_hash::FxHashMap<usize, VecDeque<usize>> =
                    rustc_hash::FxHashMap::default();
                for (i, b) in old.iter().enumerate() {
                    if !used[i] {
                        m.entry(b.node.as_ptr()).or_default().push_back(i);
                    }
                }
                m
            });
            map.get_mut(&child.as_ptr()).and_then(|q| {
                while let Some(i) = q.pop_front() {
                    if !used[i] {
                        return Some(i);
                    }
                }
                None
            })
        };
        let matched = same_ptr.or_else(|| {
            old.get(index)
                .filter(|b| !used[index] && b.node.ty() == child.ty())
                .map(|_| index)
        });
        let child_id = match matched {
            Some(i) => {
                used[i] = true;
                old[i].id
            }
            None => {
                tree.next += 1;
                tree.next
            }
        };
        if parent == DOC
            && matched.is_some_and(|index| same_ptr.is_none() || old[index].context != context)
        {
            tree.changed_roots.push(child_id);
        }
        alive.insert(child_id);
        tree.positions.insert(child_id, pos);
        tree.by_pos.insert(pos, child_id);
        items.push(BlockItem {
            id: child_id,
            node: child.clone(),
            marked: *marked,
            context,
            parent,
        });
        let view = views.get(child.ty().name());
        if is_table(child) && view.is_none() {
            tree.tables.push((child_id, child.clone()));
            let Tree {
                path,
                table_holders,
                ..
            } = &mut *tree;
            for holder in path.iter() {
                table_holders.entry(*holder).or_default().push(child_id);
            }
        }
        let atom = match view {
            Some(v) => !v.editable_content_slot(),
            None => child.is_leaf() || child.is_atom() && !child.is_textblock(),
        };
        if atom {
            atoms.insert(child_id, pos);
        } else if child.is_textblock() {
            texts.insert(child_id, pos + 1);
            text_order.push((pos + 1, child_id));
        } else {
            let box_id = if view.is_some() {
                slot_id(child_id)
            } else {
                child_id
            };
            let depth = tree.path.len();
            tree.path.push(child_id);
            if box_id != child_id {
                tree.path.push(box_id);
            }
            walk(
                tree,
                views,
                child_id,
                box_id,
                child,
                pos + 1,
                alive,
                texts,
                text_order,
                atoms,
            );
            tree.path.truncate(depth);
            if id == DOC
                && view.is_none()
                && is_table(child)
                && let Some(grid) =
                    super::table::RegularGrid::index(node, child, pos + 1, tree, child_id)
            {
                tree.regular_tables.insert(child_id, grid);
            }
        }
    }
    tree.children.insert(id, items);
}

/// The session of a view without one: from the `schema`, `content` and
/// `plugins` props.
fn own_session(props: &RichEditorProps) -> EditorSession {
    let schema = props
        .schema
        .get_untracked()
        .and_then(|json| match SchemaSpec::from_json(&json) {
            Ok(schema) => Some(schema),
            Err(e) => {
                log::warn!("RichEditor: the schema cannot be read ({e}); the starter's is used");
                None
            }
        })
        .unwrap_or_else(starter::schema);
    let names: Vec<String> = props
        .plugins
        .get_untracked()
        .map(|list| list.iter().map(|s| s.to_string()).collect())
        .unwrap_or_else(|| vec!["starter".into()]);
    let starter_on = names.iter().any(|n| n == "starter");
    let mut plugins: Vec<Plugin> = Vec::new();
    for name in &names {
        match name.as_str() {
            "starter" => plugins.extend(starter::plugins(&schema)),
            "history" if !starter_on => plugins.push(history(HistoryOptions::default())),
            "baseKeymap" if !starter_on => {
                plugins.push(crate::rich_editor::extensions::keymap(base_keymap()))
            }
            "markdown" => plugins.extend(crate::rich_editor::extensions::markdown::markdown(
                Default::default(),
            )),
            "history" | "baseKeymap" => {}
            other => log::warn!("RichEditor: no built-in plugins named {other:?}"),
        }
    }
    let mut config = EditorStateConfig::new(schema.clone()).plugins(plugins.clone());
    if let Some(json) = props.content.get_untracked() {
        match schema.node_from_json(&json) {
            Ok(doc) => config = config.doc(doc),
            Err(e) => log::warn!("RichEditor: the content cannot be read: {e}"),
        }
    }
    let state = EditorState::create(config).unwrap_or_else(|e| {
        log::warn!("RichEditor: the state cannot be made ({e}); an empty one is used");
        EditorState::create(EditorStateConfig::new(schema))
            .expect("an empty state of a valid schema")
    });
    EditorSession::new(state, NodeViews::new())
}

/// The base keymap of the platform the view runs on.
fn base_keymap_for(mac: bool) -> Vec<(String, crate::rich_editor::commands::BoxCommand)> {
    if mac {
        crate::rich_editor::commands::mac_base_keymap()
    } else {
        crate::rich_editor::commands::pc_base_keymap()
    }
}

/// Whether a mark leaves at the end of its textblock with ArrowRight
/// (Tiptap's `exitable`).
pub(crate) fn mark_exitable(mark: &Mark) -> bool {
    mark.ty().spec().exitable
}

/// The transaction inserting the default textblock at a gap cursor (the
/// types the parent's content needs around text there), with the caret in
/// it.
pub(crate) fn fill_gap(state: &EditorState) -> Option<Transaction> {
    let from = state.selection().resolved_from().clone();
    let wrapping = from
        .parent()
        .content_match_at(from.index(from.depth))?
        .find_wrapping(&state.schema().text_type())?;
    let mut fragment = Fragment::empty();
    for ty in wrapping.iter().rev() {
        fragment = Fragment::from(ty.create_and_fill(None, fragment, Vec::new())?);
    }
    let mut tr = state.tr();
    tr.replace(from.pos, from.pos, Slice::new(fragment, 0, 0))
        .ok()?;
    let inside = tr.doc().resolve(from.pos + 1).ok()?;
    tr.set_selection(Selection::near(&inside, 1));
    Some(tr)
}

/// prosemirror-view's drop of `slice` at `insert`: the selection deleted
/// first when `moved`, the slice inserted where `insert` maps to (a single
/// closed node as that node), then selected; `None` when nothing changes.
/// `node` as it goes at `pos` in `doc`: as it is where it fits, else in
/// a copy of `home` (the parent it left) when that fits, else in the
/// schema's first wrapping; none where nothing does.
fn wrapped(doc: &Node, pos: usize, node: Node, home: Option<&Node>) -> Option<Node> {
    let rp = doc.resolve(pos).ok()?;
    let (parent, index) = (rp.parent(), rp.index(rp.depth));
    if parent.can_replace_with(index, index, node.ty(), None) {
        return Some(node);
    }
    if let Some(home) = home
        && home.ty().content_match().match_type(node.ty()).is_some()
        && parent.can_replace_with(index, index, home.ty(), None)
    {
        return home
            .ty()
            .create(Some(home.attrs().clone()), Fragment::from(node), vec![])
            .ok();
    }
    let wrappers = parent.content_match_at(index)?.find_wrapping(node.ty())?;
    wrappers.iter().rev().try_fold(node, |inner, ty| {
        ty.create(None, Fragment::from(inner), vec![]).ok()
    })
}

pub(crate) fn drop_transaction(
    state: &EditorState,
    slice: &Slice,
    insert: usize,
    moved: bool,
    source: Option<(usize, usize)>,
) -> Option<Transaction> {
    if moved && source.is_some_and(|(from, to)| from < insert && insert < to) {
        return None;
    }
    let mut tr = state.tr();
    // The parent the moved block leaves, which wraps it again where the
    // drop's place takes it only wrapped (an item dropped out of its list).
    let home = source
        .and_then(|(from, _)| state.doc().resolve(from).ok())
        .filter(|rp| rp.depth > 0)
        .map(|rp| rp.parent().clone());
    match (moved, source) {
        (true, Some((from, to))) => {
            // A parent left empty goes with its last child (a list whose
            // only item moves away).
            let (mut from, mut to) = (from, to);
            while let Ok(rp) = state.doc().resolve(from) {
                if rp.depth == 0 || rp.start(rp.depth) != from || rp.end(rp.depth) != to {
                    break;
                }
                (from, to) = (rp.before(rp.depth), rp.after(rp.depth));
            }
            tr.delete(from, to).ok()?;
        }
        (true, None) => {
            tr.delete_selection();
        }
        (false, _) => {}
    }
    let pos = tr.mapping.map(insert, 1);
    let single = (slice.open_start == 0 && slice.open_end == 0 && slice.content.child_count() == 1)
        .then(|| slice.content.first_child().cloned())
        .flatten();
    let single = single.and_then(|node| wrapped(tr.doc(), pos, node, home.as_ref()));
    let before = tr.doc().clone();
    match &single {
        Some(node) => {
            tr.replace_range_with(pos, pos, node.clone()).ok()?;
        }
        None => {
            tr.replace_range(pos, pos, slice.clone()).ok()?;
        }
    }
    if *tr.doc() == before {
        return None;
    }
    let at = tr.doc().resolve(pos).ok()?;
    let selection = match &single {
        Some(node)
            if moved
                && source.is_some()
                && slice.content.child_count() == 1
                && matches!(node.ty().name(), "bulletList" | "taskList" | "orderedList")
                && node
                    .first_child()
                    .is_some_and(|item| item.ptr_eq(slice.content.child(0))) =>
        {
            NodeSelection::create(tr.doc(), pos + 1)
        }
        Some(node)
            if (NodeSelection::is_selectable(node) || (moved && source.is_some()))
                && at.node_after().is_some_and(|n| n.same_markup(node)) =>
        {
            NodeSelection::new(at).into()
        }
        _ => {
            let mut end = tr.mapping.map(insert, 1);
            if let Some(last) = tr.mapping.maps.last() {
                last.for_each(|_, _, _, new_to| end = new_to);
            }
            let end = tr.doc().resolve(end).ok()?;
            TextSelection::between(&at, &end, None)
        }
    };
    tr.set_selection(selection);
    if moved && source.is_some() {
        tr.set_meta("nshBlockHandleDrop", Value::Bool(true));
        tr.set_meta("nshBlockInsertTarget", Value::from(insert));
    }
    tr.set_origin(TransactionOrigin::Drop);
    tr.set_meta("uiEvent", Value::from("drop"));
    tr.scroll_into_view();
    Some(tr)
}

/// A textblock's content as text: its texts, and U+FFFC for each inline
/// leaf, so offsets are the content's.
pub(crate) fn inline_text(block: &Node) -> String {
    let mut out = String::new();
    for child in block.content().iter() {
        match child.text() {
            Some(t) => out.push_str(t),
            None => {
                for _ in 0..child.node_size() {
                    out.push('\u{FFFC}');
                }
            }
        }
    }
    out
}

fn char_boundary(block: &Node, off: usize, forward: bool) -> Option<usize> {
    if let [leaf] = block.content().children()
        && let Some(text) = leaf.text()
    {
        let len = leaf.utf16_len();
        if (forward && off == len) || (!forward && off == 0) {
            return None;
        }
        if let Some(target) = adjacent_grapheme(text, len, off, forward) {
            return Some(target);
        }
    }
    // A cluster can span marks. Keep the original flattened text and atomic
    // placeholders for mixed runs and the strict < / > rules for interior offsets.
    let text = inline_text(block);
    if forward {
        next_boundary(&text, off)
    } else {
        prev_boundary(&text, off)
    }
}

/// Borrow the only run. Seek from the nearer end using its cached UTF-16
/// length, then let the cursor inspect the full string for Unicode context.
fn adjacent_grapheme(text: &str, len: usize, off: usize, forward: bool) -> Option<usize> {
    let byte = if off <= len / 2 {
        utf16_to_byte(text, off)?
    } else {
        let mut at = len;
        let mut byte = text.len();
        for ch in text.chars().rev() {
            if at <= off {
                break;
            }
            at = at.checked_sub(ch.len_utf16())?;
            byte -= ch.len_utf8();
        }
        (at == off).then_some(byte)?
    };
    let mut cursor = GraphemeCursor::new(byte, text.len(), true);
    if !cursor.is_boundary(text, 0).ok()? {
        return None;
    }
    if forward {
        let end = cursor.next_boundary(text, 0).ok()??;
        Some(off + utf16_len(&text[byte..end]))
    } else {
        let start = cursor.prev_boundary(text, 0).ok()??;
        Some(off - utf16_len(&text[start..byte]))
    }
}

/// The grapheme boundaries of `text` as UTF-16 offsets.
fn boundaries(text: &str) -> Vec<usize> {
    let mut out = vec![0];
    let mut at = 0;
    for g in text.graphemes(true) {
        at += g.encode_utf16().count();
        out.push(at);
    }
    out
}

fn next_boundary(text: &str, off: usize) -> Option<usize> {
    boundaries(text).into_iter().find(|b| *b > off)
}

fn prev_boundary(text: &str, off: usize) -> Option<usize> {
    boundaries(text).into_iter().rev().find(|b| *b < off)
}

/// The words of `text` (UTF-16 ranges).
fn word_bounds(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    for w in text.split_word_bounds() {
        let len = w.encode_utf16().count();
        if w.chars().any(|c| c.is_alphanumeric()) {
            out.push((at, at + len));
        }
        at += len;
    }
    out
}

/// The word at `pos` (document positions), for a double press.
pub(crate) fn word_at(doc: &Node, pos: usize) -> Option<(usize, usize)> {
    let p = doc.resolve(pos).ok()?;
    if !p.parent().inline_content() {
        return None;
    }
    let start = p.start(p.depth);
    let text = inline_text(p.parent());
    let off = pos - start;
    let mut at = 0;
    for w in text.split_word_bounds() {
        let len = w.encode_utf16().count();
        if off >= at && off < at + len
            || (off == at + len && at + len == text.encode_utf16().count())
        {
            return Some((start + at, start + at + len));
        }
        at += len;
    }
    Some((pos, pos))
}

/// The insertions a change of the sink's text makes: an input method's
/// commit as one, otherwise one extended grapheme at a time. A platform
/// can coalesce several keys into one change. Input rules still see the
/// distinct keys, without publishing a partial grapheme into history.
fn typed_pieces(text: &str, composed: bool) -> Vec<&str> {
    if composed {
        return vec![text];
    }
    text.graphemes(true).collect()
}

/// `selection` widened to the whole sibling blocks it spans, when it spans
/// more than one parent.
fn blocks_selection(doc: &Node, selection: &Selection) -> Option<Selection> {
    let (a, h) = (
        doc.resolve(selection.anchor()).ok()?,
        doc.resolve(selection.head()).ok()?,
    );
    if a.same_parent(&h) {
        return None;
    }
    let range = a.block_range(&h, None)?;
    let (start, end) = (
        doc.resolve(range.start()).ok()?,
        doc.resolve(range.end()).ok()?,
    );
    let (anchor, head) = if h.pos >= a.pos {
        (start, end)
    } else {
        (end, start)
    };
    Some(TextSelection::between(&anchor, &head, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesced_typing_goes_in_character_by_character() {
        assert_eq!(typed_pieces("a**b", false), ["a", "*", "*", "b"]);
        assert_eq!(typed_pieces("中文", false), ["中", "文"]);
        assert_eq!(typed_pieces("中文", true), ["中文"]);
        assert_eq!(
            typed_pieces("e\u{301}👨‍👩‍👧👍🏾🇨🇳Q", false),
            ["e\u{301}", "👨‍👩‍👧", "👍🏾", "🇨🇳", "Q"]
        );
        assert!(typed_pieces("", false).is_empty());
    }

    #[test]
    fn graphemes_step_whole() {
        let text = "ae\u{301}👍🏽b";
        let b = boundaries(text);
        assert_eq!(b, [0, 1, 3, 7, 8]);
        assert_eq!(next_boundary(text, 1), Some(3));
        assert_eq!(prev_boundary(text, 7), Some(3));
    }

    fn state_of(json: serde_json::Value) -> EditorState {
        let schema = starter::schema();
        let doc = schema.node_from_json(&json).unwrap();
        EditorState::create(EditorStateConfig::new(schema).doc(doc)).unwrap()
    }

    fn para(t: &str) -> serde_json::Value {
        serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": t}]})
    }

    #[test]
    fn character_steps_match_full_segmentation_at_every_utf16_offset() {
        let long_cluster = format!("A中e{}👩🏽‍💻Z", "\u{301}".repeat(257));
        for text in [
            "a\r\nb𠀀e\u{301}👍🏽c",
            "👨‍👩‍👧‍👦🏳️‍🌈🇨🇳🇺🇸🇦",
            "aש\u{5b8}לוםعَرَبِيّ\u{200f}b",
            "क्षि한\u{600}2क्‍ष",
            &long_cluster,
        ] {
            let state = state_of(serde_json::json!({"type":"doc","content":[para(text)]}));
            let block = state.doc().child(0);
            let len = utf16_len(text);
            let edges = boundaries(text);
            for off in 0..=len {
                let left = edges.iter().rev().copied().find(|&x| x < off);
                let right = edges.iter().copied().find(|&x| x > off);
                for (forward, expected) in [(false, left), (true, right)] {
                    assert_eq!(char_boundary(block, off, forward), expected, "{off}");
                    // At a valid caret the borrowed run itself must suffice.
                    if edges.contains(&off) {
                        assert_eq!(
                            adjacent_grapheme(text, len, off, forward),
                            expected,
                            "{off}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn character_steps_preserve_clusters_across_marks_and_inline_placeholders() {
        let state = state_of(serde_json::json!({"type":"doc","content":[
            {"type":"paragraph","content":[
                {"type":"text","text":"e"},
                {"type":"text","text":"\u{301}","marks":[{"type":"bold"}]},
                {"type":"hardBreak"},
                {"type":"text","text":"𠀀"}
            ]},
            {"type":"paragraph"}
        ]}));
        let block = state.doc().child(0);
        for (left, right) in [(0, 2), (2, 3), (3, 5)] {
            assert_eq!(char_boundary(block, left, true), Some(right));
            assert_eq!(char_boundary(block, right, false), Some(left));
        }
        for forward in [false, true] {
            assert_eq!(char_boundary(state.doc().child(1), 0, forward), None);
        }
    }

    #[test]
    fn a_completed_click_arms_without_opening_and_a_drag_cannot_rearm_on_return() {
        use crate::rich_editor::state::PluginSpec;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Probe(Arc<AtomicUsize>);

        impl PluginSpec for Probe {
            fn completed_click_target(
                &self,
                _: &EditorState,
                pos: usize,
                event: &ClickEvent,
                ink: &dyn Fn(usize, usize) -> bool,
            ) -> Option<Range<usize>> {
                let range = if pos < 4 { 2..4 } else { 4..6 };
                (event.ctrl && range.contains(&pos) && ink(range.start, range.end)).then_some(range)
            }

            fn handle_completed_click(
                &self,
                _: &EditorState,
                _: Range<usize>,
                _: &mut dyn FnMut(Transaction),
            ) -> bool {
                self.0.fetch_add(1, Ordering::Relaxed);
                true
            }
        }

        let count = Arc::new(AtomicUsize::new(0));
        let probe: Plugin = Arc::new(Probe(count.clone()));
        let doc = state_of(serde_json::json!({"type":"doc", "content":[para("aa bb")]}))
            .doc()
            .clone();
        let state = EditorState::create(
            EditorStateConfig::new(doc.schema().clone())
                .doc(doc.clone())
                .plugins(vec![probe.clone()]),
        )
        .unwrap();
        let event = ClickEvent {
            ctrl: true,
            ..ClickEvent::default()
        };
        let start = point(px(4.), px(5.));
        let arm = |event: &ClickEvent| {
            CompletedClick::arm(
                &state,
                event,
                PointerPress {
                    at: start,
                    page: start,
                    hit: Hit::Text(2, Affinity::Downstream),
                    modifiers: Modifiers::default(),
                },
                &|from, to| from == 2 && to == 4,
            )
        };
        let mut write = |_: Transaction| panic!("link gesture must not dispatch");
        assert!(arm(&ClickEvent::default()).is_none());
        let mut pending = arm(&event);
        assert!(pending.is_some());
        assert_eq!(count.load(Ordering::Relaxed), 0);
        assert!(CompletedClick::take_drag(&mut pending, point(px(10.), px(11.))).is_none());
        let drag = CompletedClick::take_drag(&mut pending, point(px(12.), px(13.))).unwrap();
        assert_eq!(drag.press.page, start);
        assert_eq!(drag.press.hit, Hit::Text(2, Affinity::Downstream));
        assert!(
            pending.take().is_none(),
            "the captured drag consumes the click even on return"
        );
        assert_eq!(count.load(Ordering::Relaxed), 0);

        arm(&event)
            .unwrap()
            .finish(&state, 4, start, &event, &|_, _| true, &mut write);
        arm(&event)
            .unwrap()
            .finish(&state, 2, start, &event, &|_, _| false, &mut write);
        arm(&event).unwrap().finish(
            &state,
            2,
            start,
            &ClickEvent::default(),
            &|_, _| true,
            &mut write,
        );
        let other_doc = state_of(serde_json::json!({"type":"doc", "content":[para("aa bb")]}))
            .doc()
            .clone();
        let other_state = EditorState::create(
            EditorStateConfig::new(doc.schema().clone())
                .doc(other_doc)
                .plugins(vec![probe]),
        )
        .unwrap();
        arm(&event)
            .unwrap()
            .finish(&other_state, 2, start, &event, &|_, _| true, &mut write);
        let mut selected = state.tr();
        selected.set_selection(TextSelection::create(state.doc(), 3, None));
        let changed = state.apply(selected).unwrap();
        assert!(changed.doc().ptr_eq(state.doc()));
        arm(&event)
            .unwrap()
            .finish(&changed, 2, start, &event, &|_, _| true, &mut write);
        let mut select_back = changed.tr();
        select_back.set_selection(state.selection().clone());
        let restored = changed.apply(select_back).unwrap();
        assert_eq!(restored.selection(), state.selection());
        arm(&event)
            .unwrap()
            .finish(&restored, 2, start, &event, &|_, _| true, &mut write);
        assert_eq!(count.load(Ordering::Relaxed), 0);
        arm(&event).unwrap().finish(
            &state,
            3,
            start,
            &event,
            &|from, to| from == 2 && to == 4,
            &mut write,
        );
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_drop_moves_the_selection_and_selects_it() {
        let state =
            state_of(serde_json::json!({"type": "doc", "content": [para("abcd"), para("xy")]}));
        // Select "bc" (2..4) and drop it after "x" (8).
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), 2, Some(4)));
        let state = state.apply(tr).unwrap();
        let slice = state.selection().content();
        let tr = drop_transaction(&state, &slice, 8, true, None).unwrap();
        assert_eq!(
            tr.doc()
                .text_between(0, tr.doc().content().size(), Some("|"), None),
            "ad|xbcy"
        );
        assert_eq!((tr.selection().from(), tr.selection().to()), (6, 8));
        assert_eq!(tr.get_meta("uiEvent"), Some(&Value::from("drop")));
        // A copy keeps the source.
        let tr = drop_transaction(&state, &slice, 8, false, None).unwrap();
        assert_eq!(
            tr.doc()
                .text_between(0, tr.doc().content().size(), Some("|"), None),
            "abcd|xbcy"
        );
    }

    #[test]
    fn a_mod_drag_across_blocks_selects_them_whole() {
        let state = state_of(serde_json::json!({
            "type": "doc",
            "content": [para("one"), para("two"), para("three")],
        }));
        let doc = state.doc();
        // From inside "one" to inside "two": both blocks whole.
        let picked = blocks_selection(doc, &TextSelection::create(doc, 2, Some(7))).unwrap();
        assert_eq!((picked.from(), picked.to()), (1, 9));
        // Backwards keeps its direction.
        let back = blocks_selection(doc, &TextSelection::create(doc, 12, Some(2))).unwrap();
        assert_eq!((back.anchor(), back.head()), (16, 1));
        // Inside one block, nothing changes.
        assert!(blocks_selection(doc, &TextSelection::create(doc, 1, Some(3))).is_none());
    }

    #[test]
    fn filling_a_gap_inserts_the_default_textblock() {
        let state =
            state_of(serde_json::json!({"type": "doc", "content": [{"type": "horizontalRule"}]}));
        let mut tr = state.tr();
        tr.set_selection(GapCursor::create(state.doc().resolve(1).unwrap()));
        let state = state.apply(tr).unwrap();
        let tr = fill_gap(&state).unwrap();
        assert_eq!(tr.doc().child_count(), 2);
        assert!(tr.doc().child(1).is_textblock());
        assert_eq!(tr.selection().head(), 2);
    }

    #[test]
    fn words_skip_punctuation() {
        assert_eq!(word_bounds("hi, you"), [(0, 2), (4, 7)]);
    }

    #[test]
    fn a_caret_hit_outside_the_rendered_text_range_does_not_hit_the_link() {
        use super::super::geometry::{InlineMap, Run, TextGeo};
        use nsh_core::TextLine;

        let mut geo = Geometry::default();
        let frame = Bounds::new(Point::default(), Size::new(px(200.), px(60.)));
        geo.frames.insert(1, (Some(DOC), frame));
        geo.texts.insert(
            1,
            TextGeo {
                start: 1,
                map: InlineMap {
                    runs: vec![Run {
                        doc: 0,
                        doc_len: 4,
                        text: 0,
                        text_len: 4,
                        side: 0,
                    }],
                    size: 4,
                    len: 4,
                },
                lines: vec![TextLine {
                    start: 0,
                    end: 4,
                    text: "abcd".into(),
                    width: px(40.),
                    height: px(20.),
                    ..Default::default()
                }],
                frame,
                ..Default::default()
            },
        );
        // The last glyph and whitespace to its right can share the same
        // nearest caret, but only the actual character range can open.
        let last_glyph = Point::new(px(39.), px(10.));
        let beyond = Point::new(px(90.), px(10.));
        assert!(matches!(geo.hit(last_glyph), Some(Hit::Text(5, _))));
        assert!(matches!(geo.hit(beyond), Some(Hit::Text(5, _))));
        let bounds = geo.range_rects(2, 5);
        assert!(bounds.iter().any(|r| r.contains(&last_glyph)));
        for point in [
            beyond,
            Point::new(px(8.), px(10.)),
            Point::new(px(39.), px(24.)),
        ] {
            assert!(!bounds.iter().any(|r| r.contains(&point)));
        }
    }

    #[test]
    fn flat_paragraph_patch_matches_full_walk_and_rejects_moves() {
        use crate::rich_editor::tables::test_util::{doc, p, table, td, tr};
        let views = NodeViews::default();
        let full = |tree: &mut Tree, d: &Node| {
            let mut geo = Geometry::default();
            let mut texts = HashMap::new();
            tree.positions.clear();
            tree.by_pos.clear();
            tree.changed_roots.clear();
            walk(
                tree,
                &views,
                DOC,
                DOC,
                d,
                0,
                &mut HashSet::new(),
                &mut texts,
                &mut geo.text_order,
                &mut geo.atoms,
            );
            for (id, start) in texts {
                geo.texts.entry(id).or_default().start = start;
            }
            geo
        };
        let mut blocks = vec![p("a"), p("b"), p("c"), p("d"), p("中"), p("😀")];
        let mut tree = Tree::default();
        let mut reference = Tree::default();
        let d = doc(blocks.clone());
        let mut geo = full(&mut tree, &d);
        full(&mut reference, &d);
        let original = blocks[1].clone();
        let edited = p("中😀e\u{301}");
        // Prefix reconstruction with a nonzero prefix, then undo and redo
        // with the identical nodes. Exercise suffix removal at the midpoint.
        for (i, replacement) in [
            (0, p("abcd")),
            (1, edited.clone()),
            (1, original),
            (1, edited),
            (2, p("中😀")),
            (3, p("e")),
            (5, p("")),
            (0, p("")),
            (1, p("XY")),
        ] {
            blocks[i] = replacement;
            let next = doc(blocks.clone());
            assert!(tree.patch_paragraph(&mut geo, &views, &next));
            let expected = full(&mut reference, &next);
            assert_eq!(tree.children, reference.children);
            assert_eq!(tree.positions, reference.positions);
            assert_eq!(tree.by_pos, reference.by_pos);
            assert_eq!(tree.changed_roots, reference.changed_roots);
            assert_eq!(geo.text_order, expected.text_order);
            for (&id, t) in &geo.texts {
                assert_eq!(t.start, expected.texts[&id].start);
            }
        }
        let mut mixed = blocks.clone();
        mixed[0] = p("longer");
        mixed[4] = table(vec![tr(vec![td("nested")])]);
        let mut inserted = blocks.clone();
        inserted.insert(1, p("extra"));
        for invalid in [blocks.clone(), mixed, inserted] {
            assert!(!tree.patch_paragraph(&mut geo, &views, &doc(invalid)));
            assert_eq!(tree.positions, reference.positions);
            assert_eq!(tree.by_pos, reference.by_pos);
            assert_eq!(tree.children, reference.children);
        }
        let mut duplicate = blocks.clone();
        duplicate[0] = blocks[2].clone();
        assert!(!tree.patch_paragraph(&mut geo, &views, &doc(duplicate)));
        blocks.swap(0, 1);
        assert!(!tree.patch_paragraph(&mut geo, &views, &doc(blocks.clone())));
        blocks.pop();
        assert!(!tree.patch_paragraph(&mut geo, &views, &doc(blocks)));
        assert_eq!(tree.children, reference.children);
    }

    #[test]
    fn regular_table_lookup_agrees_with_resolution_and_skips_spans() {
        use crate::rich_editor::tables::test_util::{doc, p, table, td, tds, tr};
        let row = || tr(vec![td("a"), td("b")]);
        let make = |first| {
            table(
                std::iter::once(first)
                    .chain((0..255).map(|_| row()))
                    .collect(),
            )
        };
        let d = doc(vec![
            p("before"),
            make(row()),
            make(tr(vec![tds("merged", 2, 1)])),
            make(tr(vec![td("ragged")])),
        ]);
        let mut tree = Tree::default();
        walk(
            &mut tree,
            &NodeViews::default(),
            DOC,
            DOC,
            &d,
            0,
            &mut HashSet::new(),
            &mut HashMap::new(),
            &mut Vec::new(),
            &mut HashMap::new(),
        );
        let id = tree.children[&DOC][1].id;
        assert_eq!(tree.regular_tables.len(), 1);
        let grid = &tree.regular_tables[&id];
        let other = doc(vec![p("after")]);
        for cell in &tree.children[&id] {
            let pos = tree.pos(cell.id).unwrap();
            assert_eq!(grid.at(&d, pos), super::super::table::placement(&d, pos));
            assert!(grid.at(&other, pos).is_none());
            assert!(grid.at(&d, pos + 1).is_none());
        }
    }

    #[test]
    fn marker_presence_matches_document_parents_including_flattened_rows() {
        use crate::rich_editor::{
            model::Schema,
            tables::test_util::{doc, grid, p, schema, table, td, tds, tr},
        };
        let build = |d: &Node| {
            let mut tree = Tree::default();
            walk(
                &mut tree,
                &NodeViews::default(),
                DOC,
                DOC,
                d,
                0,
                &mut HashSet::new(),
                &mut HashMap::new(),
                &mut Vec::new(),
                &mut HashMap::new(),
            );
            tree
        };
        let compare = |d: &Node| {
            let tree = build(d);
            let mut marked = 0;
            for block in tree.children.values().flatten() {
                // Reference path before the walk carried the marker bit.
                let at = d.resolve(tree.pos(block.id).unwrap()).unwrap();
                assert_eq!(
                    block.marked,
                    super::super::render::marks_children(at.parent())
                );
                marked += usize::from(block.marked);
            }
            marked
        };
        let wrap = |name, children: Vec<Node>| {
            schema()
                .node(name, None, Fragment::from(children), vec![])
                .unwrap()
        };
        let nested = wrap("orderedList", vec![wrap("listItem", vec![p("nested")])]);
        let list = wrap(
            "bulletList",
            vec![wrap("listItem", vec![p("item"), nested])],
        );
        let cell = wrap("tableCell", vec![list, grid(&[&["inner"]])]);
        let sample = doc(vec![
            p("before"),
            table(vec![
                tr(vec![cell, td("right")]),
                tr(vec![tds("merged", 2, 1)]),
            ]),
        ]);
        assert_eq!(compare(&sample), 2);
        // A custom row marks its cells. The table itself does not.
        let mut spec = schema().spec();
        let row = spec
            .nodes
            .iter_mut()
            .find(|(name, _)| name == "tableRow")
            .unwrap();
        row.1
            .extra
            .insert("listMarker".into(), Value::from("bullet"));
        let custom = Schema::new(spec)
            .unwrap()
            .node_from_json(&sample.to_json())
            .unwrap();
        assert_eq!(compare(&custom), 6);

        let large = doc(vec![table(
            (0..20_001).map(|_| tr(vec![td("a"), td("b")])).collect(),
        )]);
        let tree = build(&large);
        let cells = &tree.children[&tree.children[&DOC][0].id];
        assert_eq!(cells.len(), 40_002);
        assert!(
            cells
                .iter()
                .all(|cell| !cell.marked && !tree.children[&cell.id][0].marked)
        );
        // Exercise the old resolution at both ends and in the middle only.
        for index in [0, 1, 20_000, 20_001, 40_000, 40_001] {
            let cell = &cells[index];
            for item in [cell, &tree.children[&cell.id][0]] {
                let parent = large.resolve(tree.pos(item.id).unwrap()).unwrap();
                assert!(!super::super::render::marks_children(parent.parent()));
            }
        }
    }

    #[test]
    fn a_tables_cells_are_its_children() {
        use crate::rich_editor::tables::test_util::{cell_pos, doc, grid, p};
        let d = doc(vec![p("x"), grid(&[&["a", "b"], &["c", "d"]])]);
        let mut tree = Tree::default();
        let (mut alive, mut texts, mut text_order, mut atoms) =
            (HashSet::new(), HashMap::new(), Vec::new(), HashMap::new());
        let views = NodeViews::default();
        walk(
            &mut tree,
            &views,
            DOC,
            DOC,
            &d,
            0,
            &mut alive,
            &mut texts,
            &mut text_order,
            &mut atoms,
        );
        let table = tree.children[&DOC][1].clone();
        let cells = &tree.children[&table.id];
        // Rows have no blocks: the cells, row after row, at their positions.
        assert_eq!(
            cells
                .iter()
                .filter_map(|c| tree.pos(c.id))
                .collect::<Vec<_>>(),
            ["a", "b", "c", "d"].map(|t| cell_pos(&d, t))
        );
        assert!(cells.iter().all(|c| c.parent == table.id));
        // Each cell's paragraph is a textblock of the cell.
        let first = &tree.children[&cells[0].id][0];
        assert_eq!(texts[&first.id], cell_pos(&d, "a") + 2);
    }

    #[test]
    fn the_boxes_around_a_table_hold_it() {
        use crate::rich_editor::{
            model::Fragment,
            tables::test_util::{doc, grid, p, schema, table, tr},
        };
        let s = schema();
        let cell = s
            .node(
                "tableCell",
                None,
                Fragment::from(vec![grid(&[&["inner"]])]),
                vec![],
            )
            .unwrap();
        let quote = s
            .node(
                "blockquote",
                None,
                Fragment::from(vec![table(vec![tr(vec![cell])])]),
                vec![],
            )
            .unwrap();
        let d = doc(vec![p("x"), grid(&[&["top"]]), quote]);
        let mut tree = Tree::default();
        let (mut alive, mut texts, mut text_order, mut atoms) =
            (HashSet::new(), HashMap::new(), Vec::new(), HashMap::new());
        // As `sync_tree` starts it: in the document's box.
        tree.path.push(DOC);
        walk(
            &mut tree,
            &NodeViews::default(),
            DOC,
            DOC,
            &d,
            0,
            &mut alive,
            &mut texts,
            &mut text_order,
            &mut atoms,
        );
        let ids: Vec<u64> = tree.tables.iter().map(|(id, _)| *id).collect();
        let [top, outer, inner] = ids[..] else {
            panic!("three tables: {ids:?}")
        };
        let quote = tree.children[&DOC][2].id;
        let cell = tree.children[&outer][0].id;
        // A box's move moves the tables in it, however deep, and nothing
        // else: a table holds only the tables in its cells.
        assert_eq!(tree.table_holders[&DOC], [top, outer, inner]);
        assert_eq!(tree.table_holders[&quote], [outer, inner]);
        assert_eq!(tree.table_holders[&outer], [inner]);
        assert_eq!(tree.table_holders[&cell], [inner]);
        assert!(!tree.table_holders.contains_key(&top));
        assert!(!tree.table_holders.contains_key(&inner));
        assert_eq!(tree.table_holders.len(), 4);
    }
}

/// A wake-up that any thread or call may signal and one task awaits:
/// several signals before the task runs count as one.
#[derive(Clone, Default)]
struct Wake(Arc<std::sync::Mutex<(bool, Option<std::task::Waker>)>>);

impl Wake {
    fn wake(&self) {
        let waker = {
            let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
            inner.0 = true;
            inner.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    async fn wait(&self) {
        std::future::poll_fn(|cx| {
            let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if std::mem::take(&mut inner.0) {
                std::task::Poll::Ready(())
            } else {
                inner.1 = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

/// The view's geometry, answering the session's queries
/// ([`ViewGeometry`]) in the content box's points. The geometry lives on
/// the engine thread the view runs on; asked from any other, it answers
/// nothing.
struct GeometryHandle {
    thread: std::thread::ThreadId,
    geo: Rc<RefCell<Geometry>>,
    tree: Rc<RefCell<Tree>>,
    state: Rc<RefCell<EditorState>>,
    pointer: Rc<Cell<Option<PageOffset>>>,
    scrolled: Rc<Cell<Points>>,
}

// SAFETY: the `Rc`s are only touched on `thread`, the engine thread that
// made them (every method checks it first); other threads only move the
// handle and drop the session's `Arc` of it, and the view, which owns the
// other references, unregisters it on that thread before it goes.
unsafe impl Send for GeometryHandle {}
// SAFETY: as for `Send`: shared access reads the `Rc`s on `thread` only.
unsafe impl Sync for GeometryHandle {}

impl GeometryHandle {
    fn here(&self) -> bool {
        std::thread::current().id() == self.thread
    }

    /// The content point less the page point now: the offset the pointer
    /// last showed, moved by the scroll since.
    fn page_shift(&self) -> Option<Point<Points>> {
        let (shift, scroll) = self.pointer.get()?;
        Some(Point::new(
            shift.x,
            shift.y + (self.scrolled.get() - scroll),
        ))
    }
}

impl ViewGeometry for GeometryHandle {
    fn coords_at_pos(&self, pos: usize) -> Option<Bounds<Points>> {
        if !self.here() {
            return None;
        }
        self.geo.borrow().caret_rect(pos, Affinity::Downstream)
    }

    fn pos_at_coords(&self, point: Point<Points>) -> Option<usize> {
        if !self.here() {
            return None;
        }
        match self.geo.borrow().hit(point)? {
            Hit::Text(pos, _) | Hit::Node(pos) => Some(pos),
        }
    }

    fn selection_rect(&self) -> Option<Bounds<Points>> {
        if !self.here() {
            return None;
        }
        let (from, to, node) = {
            let state = self.state.borrow();
            let sel = state.selection();
            (sel.from(), sel.to(), sel.as_node().is_some())
        };
        // A node selection's box is its node's: a block atom has no text.
        if node {
            return self.node_rect(from);
        }
        let geo = self.geo.borrow();
        if from == to {
            return geo.caret_rect(from, Affinity::Downstream);
        }
        geo.range_rects(from, to)
            .into_iter()
            .reduce(|a, b| a.union(&b))
    }

    fn page_shift(&self) -> Option<Point<Points>> {
        if !self.here() {
            return None;
        }
        GeometryHandle::page_shift(self)
    }

    fn table_viewport(&self, pos: usize) -> Option<Bounds<Points>> {
        if !self.here() {
            return None;
        }
        let id = self.tree.borrow().id_at(pos)?;
        self.geo.borrow().table_viewport(id)
    }

    fn node_rect(&self, pos: usize) -> Option<Bounds<Points>> {
        if !self.here() {
            return None;
        }
        node_box(
            &self.tree.borrow(),
            &self.geo.borrow(),
            &self.state.borrow(),
            pos,
        )
    }
}

/// The box of the node at `pos` in the content box: a block's, else an
/// inline leaf's (image, node view, mention) on its line.
fn node_box(
    tree: &Tree,
    geo: &Geometry,
    state: &EditorState,
    pos: usize,
) -> Option<Bounds<Points>> {
    let Some(id) = tree.id_at(pos) else {
        let node = state.doc().node_at(pos)?;
        if !node.is_inline() || node.is_text() {
            return None;
        }
        return geo.inline_rect(pos);
    };
    let origin = geo.origin(id)?;
    let (_, frame) = geo.frames.get(&id)?;
    Some(Bounds::new(origin, frame.size))
}

/// What a paste hook of the app's answered, or `None` (logged) when it
/// threw or answered something else.
fn answer<T>(result: Result<T, String>, hook: &str) -> Option<T> {
    result
        .map_err(|e| log::warn!("RichEditor: {hook} threw or answered wrong: {e}"))
        .ok()
}
