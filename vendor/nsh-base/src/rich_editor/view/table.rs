//! Tables in the view: a table node is a grid whose items are its cells
//! (rows have no view: the walk of the tree flattens them), each placed at
//! its slots of the table's map, the columns as wide as their `colwidth`
//! (else sized by their content, at least `cellMinWidth`), the rows at least
//! their `height`. Over the content box: the handles resizing columns and
//! rows on their right and bottom borders, the current cell's column and
//! row grips (on the table's top and left borders), which select and drag
//! a column or row, and the line showing where it drops. The
//! gestures are the content box's own presses and drags, so they take
//! nothing from its selecting: a press on a handle or a grip starts one.

use nsh_core::prelude::*;
use serde_json::Value;

use super::{
    controller::{BlockItem, Rv, Tree},
    geometry::{DOC, Geometry, Hit},
    parts::Part,
    render::part,
};
use crate::{
    rich_editor::{
        commands::BoxCommand,
        model::{Node, ResolvedPos},
        state::{Selection, TextSelection},
        tables::{
            Axis, CellSelection, TableMap, TableRole, cell_around, column_widths,
            commands::{move_table_grip, set_column_width, set_row_height},
            find_table, is_cell, next_cell, selection_cell, table_role,
        },
    },
    theme,
};

/// Half the width of the band a column's (row's) border is resized from.
const HANDLE: f32 = 3.0;

/// A grip's band: its length along the border and its depth across it.
const GRIP: (f32, f32) = (24.0, 12.0);

/// How far a grip drags before it moves its row or column.
const DRAG_SLOP: f32 = 4.0;

/// The least height a row resizes to.
const MIN_ROW_HEIGHT: f32 = 16.0;

/// A table as laid out: in the content box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TableLayout {
    /// The position before the table.
    pub(crate) pos: usize,
    /// Its box.
    pub(crate) bounds: Bounds<Points>,
    /// The horizontal scroll viewport's left and right in the content box.
    viewport_x: Option<(Points, Points)>,
    /// Each column's left and right.
    pub(crate) cols: Vec<(Points, Points)>,
    /// Each row's top and bottom.
    pub(crate) rows: Vec<(Points, Points)>,
    /// The least width of a column (`cellMinWidth`).
    pub(crate) min_width: Points,
    /// Whether columns and rows resize (`resizable`).
    pub(crate) resizable: bool,
    /// Whether the last column resizes too (`lastColumnResizable`).
    pub(crate) last_column_resizable: bool,
}

/// A gesture on a table, from a press on a handle or a grip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TableDrag {
    /// Resizing column `col`, `start` wide at the press at x `from`.
    ColWidth {
        table: usize,
        col: usize,
        start: Points,
        from: Points,
        min: Points,
    },
    /// Resizing row `row`, `start` high at the press at y `from`.
    RowHeight {
        table: usize,
        row: usize,
        start: Points,
        from: Points,
    },
    /// Moving column `from` (pressed at `press`), over column `to`.
    MoveCol {
        table: usize,
        from: usize,
        press: Point<Points>,
        to: Option<usize>,
    },
    /// Moving row `from`, over row `to`.
    MoveRow {
        table: usize,
        from: usize,
        press: Point<Points>,
        to: Option<usize>,
    },
}

/// A table gesture with what turns the pointer's place in the root into
/// the content box's.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TableGesture {
    pub(crate) drag: TableDrag,
    /// Original cell rectangle and document generation for a reorder gesture.
    grip_owner: Option<(u64, usize, usize)>,
    /// The press in the content less the press in the root.
    pub(crate) shift: Point<Points>,
    /// The scroll offset at the press.
    pub(crate) scroll: Points,
}

/// What a table gesture shows while it lasts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TablePreview {
    /// Column `col` of the table at `table` is `width` wide.
    ColWidth {
        table: usize,
        col: usize,
        width: Points,
    },
    /// Row `row` is `height` high.
    RowHeight {
        table: usize,
        row: usize,
        height: Points,
    },
    /// A dragged row or column drops at this line.
    Drop(Bounds<Points>),
}

/// The table's options from its spec's `extra`: `cellMinWidth`,
/// `resizable`, `lastColumnResizable`.
fn options(table: &Node) -> (Points, bool, bool) {
    let extra = &table.ty().spec().extra;
    let min = extra
        .get("cellMinWidth")
        .and_then(Value::as_f64)
        .unwrap_or(25.0) as f32;
    let flag = |key: &str| extra.get(key).and_then(Value::as_bool).unwrap_or(true);
    (px(min), flag("resizable"), flag("lastColumnResizable"))
}

/// A length for a grid track (`120px`).
fn track_px(value: Points) -> String {
    format!("{}px", (value.0 * 10.0).round() / 10.0)
}

// Includes horizontal cell padding and the border around a 64 DIP text box.
const MARKDOWN_MIN_AUTO_TRACK: Points = px(94.0);

// When no cell specifies widths, only the map width matters. Resolving
// every cell from the table root would scan every preceding row again.
fn measured_widths(table: &Node) -> Vec<Option<Points>> {
    if table.child_count() >= 128
        && table.content().iter().all(|row| {
            row.content()
                .iter()
                .all(|cell| cell.attrs().get("colwidth").is_none_or(Value::is_null))
        })
    {
        let map = TableMap::get(table);
        if map.problems.is_empty() {
            return vec![None; map.width];
        }
    }
    column_widths(table)
}

/// Saved or dragged widths take precedence. A preferred display width is
/// divided among automatic tracks, which can overflow the table viewport
/// when their minimum widths no longer fit.
pub(crate) fn column_tracks(
    table: &Node,
    preview: Option<(usize, Points)>,
    display_width: Option<Points>,
    markdown: bool,
) -> String {
    let (min, _, _) = options(table);
    let widths = measured_widths(table)
        .into_iter()
        .enumerate()
        .map(|(i, width)| {
            match preview {
                Some((col, w)) if col == i => Some(w),
                _ => width,
            }
            .map(|width| width.max(min))
        })
        .collect::<Vec<_>>();
    let automatic_columns = widths.iter().filter(|width| width.is_none()).count();
    let automatic = display_width.filter(|_| automatic_columns > 0).map_or_else(
        || "fit-content(20rem)".to_owned(),
        |display| {
            let fixed: f32 = widths.iter().flatten().map(|width| width.0).sum();
            let share = px((display.0 - fixed) / automatic_columns as f32).max(min);
            if markdown && share < MARKDOWN_MIN_AUTO_TRACK {
                let limit = display.0.clamp(MARKDOWN_MIN_AUTO_TRACK.0, px(320.0).0);
                format!("fit-content({})", track_px(px(limit)))
            } else {
                track_px(share)
            }
        },
    );
    widths
        .into_iter()
        .map(|width| width.map_or_else(|| automatic.clone(), track_px))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The grid's rows: at least each row's `height` (the preview's for the
/// row being resized), else as high as their content.
pub(crate) fn row_tracks(table: &Node, preview: Option<(usize, Points)>) -> String {
    (0..table.child_count())
        .map(|i| {
            let height = match preview {
                Some((row, h)) if row == i => Some(h),
                _ => table
                    .child(i)
                    .attrs()
                    .get("height")
                    .and_then(Value::as_f64)
                    .filter(|h| *h > 0.0)
                    .map(|h| px(h as f32)),
            };
            match height {
                Some(h) => format!("minmax({},auto)", track_px(h)),
                None => "auto".to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where a cell sits in its table's grid: its first column and row lines
/// and the lines it ends at (1-based, as CSS counts them).
pub(crate) fn placement(doc: &Node, cell_pos: usize) -> Option<(i16, i16, i16, i16)> {
    let at = doc.resolve(cell_pos).ok()?;
    let depth = at.depth.checked_sub(1)?;
    let table = at.node(depth);
    let map = TableMap::get(table);
    let rect = map.try_find_cell(cell_pos - at.start(depth))?;
    Some(grid_lines(rect))
}

fn grid_lines(rect: crate::rich_editor::tables::Rect) -> (i16, i16, i16, i16) {
    let line = |n: usize| i16::try_from(n + 1).unwrap_or(i16::MAX);
    (
        line(rect.left),
        line(rect.right),
        line(rect.top),
        line(rect.bottom),
    )
}

/// A regular top-level table's existing TableMap already is a sorted
/// offset index. Validate once per walk, rather than resolving each row
/// and searching every preceding slot separately for every cell.
pub(super) struct RegularGrid {
    doc: Node,
    table: Node,
    start: usize,
    map: std::sync::Arc<TableMap>,
}
impl RegularGrid {
    pub(super) fn index(
        doc: &Node,
        table: &Node,
        start: usize,
        tree: &Tree,
        id: u64,
    ) -> Option<Self> {
        let cells = tree.children.get(&id)?;
        if cells.len() < 256 {
            return None;
        }
        let map = TableMap::get(table);
        if map.width == 0
            || !map.problems.is_empty()
            || map.map.len() != cells.len()
            || map.width.checked_mul(map.height) != Some(cells.len())
            || !map.map.windows(2).all(|pair| pair[0] < pair[1])
            || !cells
                .iter()
                .zip(&map.map)
                .all(|(c, &offset)| c.parent == id && tree.pos(c.id) == start.checked_add(offset))
        {
            return None;
        }
        Some(Self {
            doc: doc.clone(),
            table: table.clone(),
            start,
            map,
        })
    }

    /// Resolve a mounted cell or its first block via the existing validated
    /// table offsets. Row boundaries and other descendants use the normal path.
    pub(super) fn marker_node(&self, doc: &Node, pos: usize) -> Option<Node> {
        if !self.doc.ptr_eq(doc) {
            return None;
        }
        let offset = pos.checked_sub(self.start)?;
        let i = self
            .map
            .map
            .partition_point(|&p| p <= offset)
            .checked_sub(1)?;
        let row = self.table.maybe_child(i / self.map.width)?;
        let cell = row.maybe_child(i % self.map.width)?;
        match offset - self.map.map[i] {
            0 => Some(cell.clone()),
            1 => cell.first_child().cloned(),
            _ => None,
        }
    }

    fn rect(&self, i: usize) -> crate::rich_editor::tables::Rect {
        let (x, y) = (i % self.map.width, i / self.map.width);
        crate::rich_editor::tables::Rect::new(x, y, x + 1, y + 1)
    }

    pub(super) fn at(&self, doc: &Node, pos: usize) -> Option<(i16, i16, i16, i16)> {
        if !self.doc.ptr_eq(doc) {
            return None;
        }
        let i = self
            .map
            .map
            .binary_search(&pos.checked_sub(self.start)?)
            .ok()?;
        Some(grid_lines(self.rect(i)))
    }
}

/// A table's block: a grid, its top and left borders the theme's (every
/// side in a terminal).
pub(crate) fn grid(wrapper: View, rv: &Rv, item: ReadSignal<BlockItem>) -> View {
    let display_width = rv.props.table_display_width;
    let markdown_layout = rv.props.markdown_table_layout;
    let (cols_rv, rows_rv) = (rv.clone(), rv.clone());
    let preview = computed(move || {
        let it = item.get();
        match cols_rv.table_preview.get() {
            Some(TablePreview::ColWidth { table, col, width })
                if cols_rv.block_pos(it.id) == Some(table) =>
            {
                Some((col, width))
            }
            _ => None,
        }
    });
    wrapper
        .grid()
        .self_start()
        .grid_template_columns(move || {
            let item = item.get();
            let preferred = (item.parent == DOC).then(|| display_width.get()).flatten();
            SharedString::from(column_tracks(
                &item.node,
                preview.get(),
                preferred,
                markdown_layout.get(),
            ))
        })
        .grid_template_rows(move || {
            let it = item.get();
            let preview = match rows_rv.table_preview.get() {
                Some(TablePreview::RowHeight { table, row, height })
                    if rows_rv.block_pos(it.id) == Some(table) =>
                {
                    Some((row, height))
                }
                _ => None,
            };
            SharedString::from(row_tracks(&it.node, preview))
        })
        .border_t(px(1.0))
        .border_l(px(1.0))
        // A terminal draws no cell's line (only a box's): the table's
        // own box is closed on every side.
        .when(crate::terminal::is_terminal(), |v| {
            v.border_r(px(1.0)).border_b(px(1.0))
        })
        .border_color(move || theme().border)
}

/// All cell backgrounds in one editor share the hovered row. Resolving
/// the same cell from each background scans the table once per cell.
pub(super) type HoveredRow = std::rc::Rc<std::cell::OnceCell<Memo<Option<(u64, usize)>>>>;

fn hovered_row(rv: &Rv) -> Memo<Option<(u64, usize)>> {
    *rv.hovered_table_row.get_or_init(|| {
        // Belongs to the editor, not the first cell (which can be deleted).
        let owner = rv.owner;
        let rv = rv.clone();
        owner.run(|| {
            computed(move || {
                rv.hovered_table_cell.get()?;
                rv.doc_rev.get();
                rv.sel_rev.get();
                rv.active_grips().map(|grip| (grip.table, grip.row))
            })
        })
    })
}

fn markdown_body_stripe(grid_row: i16, has_header: bool) -> bool {
    let first_body = 1 + i16::from(has_header);
    grid_row > first_body && (grid_row - first_body) % 2 == 1
}

/// A cell's block: placed at its slots, its right and bottom borders the
/// theme's, header cells on the theme's `muted`, and over its content
/// while a cell selection holds it, the `selectedCell` part (the theme's
/// selection color).
pub(crate) fn cell(wrapper: View, rv: &Rv, item: ReadSignal<BlockItem>) -> View {
    let first = item.get_untracked();
    let header = table_role(first.node.ty()) == Some(TableRole::HeaderCell);
    let markdown = rv.props.markdown_table_layout;
    let table_pos = rv.block_pos(first.parent);
    let state = rv.st.borrow();
    let min_width = table_pos
        .and_then(|pos| state.doc().node_at(pos))
        .map_or(px(0.0), |table| options(&table).0);
    let top_level_table = table_pos
        .and_then(|pos| state.doc().resolve(pos).ok())
        .is_some_and(|parent| parent.depth == 0);
    drop(state);
    let display_width = rv.props.table_display_width;
    let place_rv = rv.clone();
    let at = computed(move || {
        place_rv.doc_rev.get();
        let it = item.get();
        let Some(pos) = place_rv.block_pos(it.id) else {
            return (1, 2, 1, 2);
        };
        let state = place_rv.st.borrow();
        place_rv
            .tree
            .borrow()
            .regular_tables
            .get(&it.parent)
            .and_then(|grid| grid.at(state.doc(), pos))
            .or_else(|| placement(state.doc(), pos))
            .unwrap_or((1, 2, 1, 2))
    });
    let header_rv = rv.clone();
    let has_header = computed(move || {
        header_rv.doc_rev.get();
        let table = header_rv
            .block_pos(first.parent)
            .and_then(|pos| header_rv.st.borrow().doc().node_at(pos));
        table
            .as_ref()
            .and_then(Node::first_child)
            .and_then(Node::first_child)
            .is_some_and(|cell| table_role(cell.ty()) == Some(TableRole::HeaderCell))
    });
    let selected_rv = rv.clone();
    let selected = move || {
        selected_rv.sel_rev.get();
        let it = item.get();
        let state = selected_rv.st.borrow();
        let Some(cells) = state.selection().as_custom::<CellSelection>() else {
            return false;
        };
        selected_rv.doc_rev.get();
        selected_rv
            .block_pos(it.id)
            .is_some_and(|pos| cells.contains_cell(pos))
    };
    let overlay_rv = rv.clone();
    let hovered_row = hovered_row(rv);
    let table_id = first.parent;
    let cell_id = item.get_untracked().id;
    let hover = rv.hovered_table_cell;
    wrapper
        .when(is_desktop(), |v| {
            v.on_mouse_enter(move |_: &MouseEvent| {
                if hover.get_untracked() != Some(cell_id) {
                    hover.set(Some(cell_id));
                }
            })
        })
        .relative()
        .min_w(move || {
            let (start, end, _, _) = at.get();
            let no_saved_width =
                item.with(|item| item.node.attrs().get("colwidth").is_none_or(Value::is_null));
            let min = if markdown.get()
                && top_level_table
                && display_width.get().is_some()
                && no_saved_width
            {
                min_width.max(MARKDOWN_MIN_AUTO_TRACK)
            } else {
                min_width
            };
            min * f32::from(end - start)
        })
        .col_start(move || at.get().0)
        .col_end(move || at.get().1)
        .row_start(move || at.get().2)
        .row_end(move || at.get().3)
        .px(px(8.0))
        .py(px(4.0))
        .border_r(px(1.0))
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .style_when(
            move || markdown.get(),
            |style| {
                style.text_center().bg(move || {
                    let paper = tokens()
                        .color("paper")
                        .unwrap_or_else(|| theme().background);
                    let recessed = tokens()
                        .color("surface-recessed")
                        .unwrap_or_else(|| theme().muted);
                    if header {
                        return recessed;
                    }
                    let row = at.get().2;
                    if hovered_row.get().is_some_and(|(table, active_row)| {
                        table == table_id && i16::try_from(active_row + 1).ok() == Some(row)
                    }) && let Some(fill) = tokens().color("pill-hover")
                    {
                        return AdaptiveColor::new(
                            paper.light.blend(fill.light),
                            paper.dark.blend(fill.dark),
                        );
                    }
                    if markdown_body_stripe(row, has_header.get()) {
                        AdaptiveColor::new(
                            paper.light.blend(recessed.light.alpha(0.62)),
                            paper.dark.blend(recessed.dark.alpha(0.62)),
                        )
                    } else {
                        paper
                    }
                })
            },
        )
        .style_when(
            move || header && !markdown.get(),
            |style| style.bg(move || theme().muted),
        )
        .style_when(
            move || {
                !markdown.get()
                    && !header
                    && at.get().2 % 2 == 0
                    && tokens().color("paper-subtle").is_some()
            },
            |style| style.bg(move || tokens().color("paper-subtle").unwrap_or(theme().background)),
        )
        .child(when(selected, move || {
            part(
                view()
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .size_full()
                    .pointer_events(PointerEvents::None)
                    .bg(move || theme().selection()),
                &overlay_rv,
                Part::SelectedCell,
            )
        }))
}

/// A table the controls are drawn for: its block and its node.
#[derive(Clone)]
struct TableItem {
    id: u64,
    node: Node,
}

impl PartialEq for TableItem {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.node.ptr_eq(&other.node)
    }
}

/// The handles and grips of the tables, over the content, the inner
/// tables' over the outer's. Each table's are a region of their own that
/// runs again when that table moves or changes: every block's layout comes
/// as an event of its own, and one region over all the tables would lay
/// every table out again for each block.
pub(crate) fn controls(rv: Rv) -> impl IntoElement {
    let props = rv.props;
    let list_rv = rv.clone();
    let tables = computed(move || {
        list_rv.doc_rev.get();
        if !props.editable.get() {
            return Vec::new();
        }
        list_rv
            .tree
            .borrow()
            .tables
            .iter()
            .map(|(id, node)| TableItem {
                id: *id,
                node: node.clone(),
            })
            .collect::<Vec<_>>()
    });
    // Only the tables losing or gaining grips need to update as the
    // pointer or selection moves between cells.
    let active_rv = rv.clone();
    let active = computed(move || {
        active_rv.sel_rev.get();
        active_rv.doc_rev.get();
        active_rv.hovered_table_cell.get();
        active_rv.active_grips()
    });
    each(
        tables,
        |t: &TableItem| t.id,
        move |item, _| table_controls(rv.clone(), item, active),
    )
}

/// The line showing where a dragged row or column drops, over the tables'
/// controls.
pub(crate) fn drop_line(rv: Rv) -> impl IntoElement {
    dynamic(move || {
        if !rv.props.editable.get() {
            return None;
        }
        let Some(TablePreview::Drop(line)) = rv.table_preview.get() else {
            return None;
        };
        Some(part(
            view()
                .absolute()
                .left(Length::from(line.origin.x))
                .top(Length::from(line.origin.y))
                .w(Length::from(line.size.width))
                .h(Length::from(line.size.height))
                .pointer_events(PointerEvents::None)
                .bg(move || theme().primary),
            &rv,
            Part::TableDropIndicator,
        ))
    })
}

// Layout events arrive one block at a time. Keep the per-block geometry
// current for hit testing, but publish the revision for expensive, purely
// visual overlays once after the layout callbacks for a large grid.
pub(super) fn overlay_revision(
    rv: &Rv,
    source: ReadSignal<u64>,
    table: Option<u64>,
) -> ReadSignal<u64> {
    let output = signal(source.get_untracked());
    let pending = std::rc::Rc::new(std::cell::Cell::new(false));
    let owner = Owner::current();
    let tree = rv.tree.clone();
    effect(move || {
        let value = source.get();
        if value == output.get_untracked() || pending.get() {
            return;
        }
        let large = {
            let tree = tree.borrow();
            table.map_or_else(
                || !tree.regular_tables.is_empty(),
                |id| tree.regular_tables.contains_key(&id),
            )
        };
        if large {
            pending.set(true);
            let queued = pending.clone();
            owner.run(|| {
                after_answer(move || {
                    queued.set(false);
                    output.set(source.get_untracked());
                })
            });
        } else {
            output.set(value);
        }
    });
    output.read_only()
}

/// A table's resize handles (desktops) and its current cell's grips,
/// placed from its layout: they follow its frame, its cells'
/// and the boxes around it ([`Rv::watch_table`]), not every block's.
fn table_controls(
    rv: Rv,
    item: ReadSignal<TableItem>,
    active: Memo<Option<ActiveGrips>>,
) -> impl IntoElement {
    let id = item.get_untracked().id;
    let moved = overlay_revision(&rv, rv.watch_table(id), Some(id));
    let grips = computed(move || active.get().filter(|g| g.table == id));
    // Its own resize's preview: another table's resize does not wake it.
    let preview_rv = rv.clone();
    let preview = computed(move || {
        let preview = preview_rv.table_preview.get()?;
        let table = match preview {
            TablePreview::ColWidth { table, .. } | TablePreview::RowHeight { table, .. } => table,
            TablePreview::Drop(_) => return None,
        };
        preview_rv.doc_rev.get();
        (preview_rv.block_pos(id) == Some(table)).then_some(preview)
    });
    dynamic(move || {
        let it = item.get();
        let grips = grips.get();
        let (_, resizable, _) = options(&it.node);
        let handles = resizable && !rv.props.markdown_table_layout.get() && is_desktop();
        // Nothing to draw: its layout is not followed either.
        if !handles && grips.is_none() {
            return Vec::new();
        }
        moved.get();
        let preview = preview.get();
        let Some(layout) = rv.table_layout(id, &it.node) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if handles {
            out.extend(resize_handles(&rv, &layout, preview));
        }
        if let Some(grips) = grips {
            out.extend(grip_bars(&rv, &layout, grips.col, grips.row));
        }
        out
    })
}

/// A band at `b` with `cursor`, its line (`line`, in the band) showing
/// on hover and while `active`.
fn band(
    rv: &Rv,
    b: Bounds<Points>,
    line: Bounds<Points>,
    cursor: Cursor,
    active: bool,
) -> AnyElement {
    view()
        .absolute()
        .left(Length::from(b.origin.x))
        .top(Length::from(b.origin.y))
        .w(Length::from(b.size.width))
        .h(Length::from(b.size.height))
        .cursor(cursor)
        .group()
        .child(part(
            view()
                .absolute()
                .left(Length::from(line.origin.x))
                .top(Length::from(line.origin.y))
                .w(Length::from(line.size.width))
                .h(Length::from(line.size.height))
                .pointer_events(PointerEvents::None)
                .bg(move || theme().primary)
                .opacity(if active { 1.0 } else { 0.0 })
                .group_hover(|s| s.opacity(1.0)),
            rv,
            Part::TableResizeHandle,
        ))
        .into_element()
}

fn resize_handles(rv: &Rv, t: &TableLayout, preview: Option<TablePreview>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let b = t.bounds;
    for (c, (_, right)) in t.cols.iter().enumerate() {
        if c + 1 == t.cols.len() && !t.last_column_resizable {
            continue;
        }
        let active = matches!(preview, Some(TablePreview::ColWidth { table, col, .. })
            if table == t.pos && col == c);
        out.push(band(
            rv,
            Bounds::new(
                Point::new(*right - px(HANDLE), b.origin.y),
                Size::new(px(HANDLE * 2.0), b.size.height),
            ),
            Bounds::new(
                Point::new(px(HANDLE - 1.0), px(0.0)),
                Size::new(px(2.0), b.size.height),
            ),
            Cursor::ColResize,
            active,
        ));
    }
    for (r, (_, bottom)) in t.rows.iter().enumerate() {
        let active = matches!(preview, Some(TablePreview::RowHeight { table, row, .. })
            if table == t.pos && row == r);
        out.push(band(
            rv,
            Bounds::new(
                Point::new(b.origin.x, *bottom - px(HANDLE)),
                Size::new(b.size.width, px(HANDLE * 2.0)),
            ),
            Bounds::new(
                Point::new(px(0.0), px(HANDLE - 1.0)),
                Size::new(b.size.width, px(2.0)),
            ),
            Cursor::RowResize,
            active,
        ));
    }
    out
}

/// The grip bands of a column (on the table's top border, centered over
/// it) and of a row (on its left border).
fn col_grip(t: &TableLayout, col: usize) -> Option<Bounds<Points>> {
    let (left, right) = *t.cols.get(col)?;
    let center = (left + right) * 0.5;
    let mut start = center - px(GRIP.0 / 2.0);
    let mut end = start + px(GRIP.0);
    if let Some((left, right)) = t.viewport_x {
        start = start.max(left);
        end = end.min(right);
    }
    (start < end).then(|| {
        Bounds::new(
            Point::new(start, t.bounds.origin.y - px(GRIP.1 / 2.0)),
            Size::new(end - start, px(GRIP.1)),
        )
    })
}

fn row_grip(t: &TableLayout, row: usize) -> Bounds<Points> {
    let (top, bottom) = t.rows[row];
    let center = (top + bottom) * 0.5;
    Bounds::new(
        Point::new(
            t.viewport_x.map_or(t.bounds.origin.x, |(left, _)| left) - px(GRIP.1 / 2.0),
            center - px(GRIP.0 / 2.0),
        ),
        Size::new(px(GRIP.1), px(GRIP.0)),
    )
}

/// The grips: a small bar on each, in the theme's `muted-foreground` (the
/// `tableGrip` part).
fn grip_bars(rv: &Rv, t: &TableLayout, col: usize, row: usize) -> Vec<AnyElement> {
    let bar = |b: Bounds<Points>, horizontal: bool| {
        let (w, h) = if horizontal { (16.0, 4.0) } else { (4.0, 16.0) };
        view()
            .absolute()
            .left(Length::from(b.origin.x))
            .top(Length::from(b.origin.y))
            .w(Length::from(b.size.width))
            .h(Length::from(b.size.height))
            .items_center()
            .justify_center()
            .cursor(Cursor::Grab)
            .child(part(
                view()
                    .w(px(w).min(b.size.width))
                    .h(px(h))
                    .rounded(px(2.0))
                    .pointer_events(PointerEvents::None)
                    .bg(move || theme().muted_foreground.opacity(0.6)),
                rv,
                Part::TableGrip,
            ))
            .into_element()
    };
    let mut out: Vec<AnyElement> = col_grip(t, col).map(|b| bar(b, true)).into_iter().collect();
    out.push(bar(row_grip(t, row), false));
    out
}

fn contains(b: &Bounds<Points>, p: Point<Points>) -> bool {
    p.x >= b.origin.x
        && p.x < b.origin.x + b.size.width
        && p.y >= b.origin.y
        && p.y < b.origin.y + b.size.height
}

/// The cells of column `col` (row `row`) of the table at `table`, as a
/// column (row) selection.
fn line_selection(
    doc: &Node,
    table: usize,
    axis: Axis,
    anchor: usize,
    head: usize,
) -> Option<Selection> {
    let node = doc.node_at(table)?;
    let map = TableMap::get(&node);
    let start = table + 1;
    let (first, last) = match axis {
        Axis::Horizontal => (
            map.map.get(anchor)?,
            map.map.get((map.height - 1) * map.width + head)?,
        ),
        Axis::Vertical => (
            map.map.get(anchor * map.width)?,
            map.map.get(head * map.width + map.width - 1)?,
        ),
    };
    let (a, b) = (
        doc.resolve(start + first).ok()?,
        doc.resolve(start + last).ok()?,
    );
    match axis {
        Axis::Horizontal => CellSelection::col_selection(a, b),
        Axis::Vertical => CellSelection::row_selection(a, b),
    }
    .map(Into::into)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ActiveGrips {
    table: u64,
    col: usize,
    row: usize,
}

impl Rv {
    fn grips_for_cell(&self, cell: &ResolvedPos) -> Option<ActiveGrips> {
        let depth = cell.depth.checked_sub(1)?;
        let start = cell.start(depth);
        let table = cell.node(depth);
        let id = self.tree.borrow().id_at(start.checked_sub(1)?)?;
        let rect = TableMap::get(table).try_find_cell(cell.pos.checked_sub(start)?)?;
        Some(ActiveGrips {
            table: id,
            col: rect.left,
            row: rect.top,
        })
    }

    fn active_grips(&self) -> Option<ActiveGrips> {
        let state = self.st.borrow();
        if let Some(cell) = self
            .hovered_table_cell
            .get_untracked()
            .and_then(|id| self.block_pos(id))
            .and_then(|pos| state.doc().resolve(pos).ok())
            .and_then(|pos| self.grips_for_cell(&pos))
        {
            return Some(cell);
        }
        find_table(state.selection().resolved_head())?;
        self.grips_for_cell(&selection_cell(&state)?)
    }

    pub(crate) fn clear_table_hover_outside(&self, at: Point<Points>) {
        let Some(id) = self.hovered_table_cell.get_untracked() else {
            return;
        };
        let geo = self.geo.borrow();
        if let Some(origin) = geo.origin(id)
            && let Some((_, frame)) = geo.frames.get(&id)
            && contains(&Bounds::new(origin, frame.size), at)
        {
            return;
        }
        drop(geo);
        // The grips sit across the outside border of the cell's table.
        if let Some(ActiveGrips { table, col, row }) = self.active_grips()
            && let Some(node) = self
                .block_pos(table)
                .and_then(|p| self.st.borrow().doc().node_at(p))
            && let Some(t) = self.table_layout(table, &node)
            && (col_grip(&t, col).is_some_and(|b| contains(&b, at))
                || contains(&row_grip(&t, row), at))
        {
            return;
        }
        self.hovered_table_cell.set(None);
    }

    /// The place at `at` (content box): in the innermost cell it is in,
    /// that cell's (a neighbor's text beside it may be nearer), else the
    /// nearest anywhere.
    pub(crate) fn hit(&self, at: Point<Points>) -> Option<Hit> {
        let range = {
            let tree = self.tree.borrow();
            let geo = self.geo.borrow();
            tree.tables
                .iter()
                .filter_map(|(id, _)| tree.children.get(id))
                .flatten()
                .filter(|b| is_cell(&b.node))
                .filter(|b| {
                    let (Some(o), Some((_, f))) = (geo.origin(b.id), geo.frames.get(&b.id)) else {
                        return false;
                    };
                    contains(&Bounds::new(o, f.size), at)
                })
                .min_by_key(|b| b.node.node_size())
                .and_then(|b| {
                    let pos = tree.pos(b.id)?;
                    Some((pos, pos + b.node.node_size()))
                })
        };
        let geo = self.geo.borrow();
        range
            .and_then(|range| geo.hit_in(at, Some(range)))
            .or_else(|| geo.hit(at))
    }

    /// The tables as laid out, from their cells' frames.
    pub(crate) fn table_layouts(&self) -> Vec<TableLayout> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let mut out: Vec<TableLayout> = tree
            .tables
            .iter()
            .filter_map(|(id, node)| layout_of(&tree, &geo, *id, node))
            .collect();
        crate::sort::sort_by_key(&mut out, |t| t.pos);
        out
    }

    /// Table `id` (`node`) as laid out.
    fn table_layout(&self, id: u64, node: &Node) -> Option<TableLayout> {
        layout_of(&self.tree.borrow(), &self.geo.borrow(), id, node)
    }

    /// Table `id`'s revision of its layout, which [`Self::table_moved`]
    /// moves, for as long as the scope it is watched in lasts.
    pub(crate) fn watch_table(&self, id: u64) -> ReadSignal<u64> {
        let rev = signal(0_u64);
        self.table_revs.borrow_mut().insert(id, rev);
        let revs = self.table_revs.clone();
        cleanup(move || {
            let mut revs = revs.borrow_mut();
            // A scope watching it again since keeps its own.
            if revs.get(&id) == Some(&rev) {
                revs.remove(&id);
            }
        });
        rev.read_only()
    }

    /// Box `id`, in box `parent`, moved or resized, or where its children
    /// start did: the layouts of the tables it is part of change. They are
    /// the table it is, the table whose cell it is, and the tables in it.
    pub(crate) fn table_moved(&self, id: u64, parent: Option<u64>) {
        let moved: Vec<Signal<u64>> = {
            let revs = self.table_revs.borrow();
            if revs.is_empty() {
                return;
            }
            let tree = self.tree.borrow();
            let inner = tree.table_holders.get(&id).map_or(&[][..], Vec::as_slice);
            [id].into_iter()
                .chain(parent)
                .chain(inner.iter().copied())
                .filter_map(|table| revs.get(&table).copied())
                .collect()
        };
        for rev in moved {
            rev.update(|r| *r += 1);
        }
    }

    /// The table gesture a press at `at` (content box) starts: on a grip
    /// of the current cell, else on a column's or row's border.
    pub(crate) fn table_target(&self, at: Point<Points>) -> Option<TableDrag> {
        let layouts = self.table_layouts();
        let active = self.active_grips();
        // Inner tables first: their grips and borders lie over the outer's.
        for t in layouts.iter().rev() {
            if let Some(grips) = active.filter(|g| self.block_pos(g.table) == Some(t.pos)) {
                if col_grip(t, grips.col).is_some_and(|b| contains(&b, at)) {
                    return Some(TableDrag::MoveCol {
                        table: t.pos,
                        from: grips.col,
                        press: at,
                        to: None,
                    });
                }
                if contains(&row_grip(t, grips.row), at) {
                    return Some(TableDrag::MoveRow {
                        table: t.pos,
                        from: grips.row,
                        press: at,
                        to: None,
                    });
                }
            }
            if self.props.markdown_table_layout.get_untracked()
                || !t.resizable
                || !is_desktop()
                || !contains(&t.bounds, at)
            {
                continue;
            }
            let near = |edge: Points, v: Points| (edge - v).0.abs() <= HANDLE;
            for (c, (left, right)) in t.cols.iter().enumerate() {
                if c + 1 == t.cols.len() && !t.last_column_resizable {
                    continue;
                }
                if near(*right, at.x) {
                    return Some(TableDrag::ColWidth {
                        table: t.pos,
                        col: c,
                        start: *right - *left,
                        from: at.x,
                        min: t.min_width,
                    });
                }
            }
            for (r, (top, bottom)) in t.rows.iter().enumerate() {
                if near(*bottom, at.y) {
                    return Some(TableDrag::RowHeight {
                        table: t.pos,
                        row: r,
                        start: *bottom - *top,
                        from: at.y,
                    });
                }
            }
        }
        None
    }

    /// A press starting table gesture `drag`: a grip selects its column or
    /// row at once; the rest happens as it drags (desktops: a finger's
    /// press is a tap).
    pub(crate) fn start_table_drag(
        &self,
        drag: TableDrag,
        at: Point<Points>,
        page: Point<Points>,
        extend: bool,
    ) {
        let state = self.session.state();
        let grip = match drag {
            TableDrag::MoveCol { table, from, .. } => Some((table, from, Axis::Horizontal)),
            TableDrag::MoveRow { table, from, .. } => Some((table, from, Axis::Vertical)),
            _ => None,
        };
        if let Some((table, line, axis)) = grip {
            let active = state
                .selection()
                .as_custom::<CellSelection>()
                .and_then(|s| s.grip_lines(table, axis));
            if extend
                || !active
                    .as_ref()
                    .is_some_and(|(_, span)| span.contains(&line))
            {
                let anchor = active.filter(|_| extend).map_or(line, |(anchor, _)| anchor);
                if let Some(selection) = line_selection(state.doc(), table, axis, anchor, line) {
                    self.set_pointer_selection(selection, false);
                }
            }
            // Shift-click extends a selection without picking it up.
            if extend {
                return;
            }
        }
        if is_desktop() {
            let grip_owner = grip.and_then(|_| self.grip_owner());
            *self.table_gesture.borrow_mut() = Some(TableGesture {
                drag,
                grip_owner,
                shift: Point::new(at.x - page.x, at.y - page.y),
                scroll: self.scroll_y.get_untracked(),
            });
        }
    }

    fn grip_owner(&self) -> Option<(u64, usize, usize)> {
        let state = self.session.state();
        let cells = state.selection().as_custom::<CellSelection>()?;
        Some((
            self.doc_rev.get_untracked(),
            cells.anchor_cell().pos,
            cells.head_cell().pos,
        ))
    }

    /// Ends a table gesture without any effect, and what it showed of it.
    pub(super) fn cancel_table_drag(&self) {
        self.table_gesture.borrow_mut().take();
        if self.table_preview.get_untracked().is_some() {
            self.table_preview.set(None);
        }
    }

    /// Whether a table gesture is under way.
    pub(crate) fn table_dragging(&self) -> bool {
        self.table_gesture.borrow().is_some()
    }

    /// The pointer of a table gesture moved to `page` (root).
    pub(crate) fn table_drag_to(&self, page: Point<Points>) {
        let Some(mut gesture) = *self.table_gesture.borrow() else {
            return;
        };
        let scrolled = self.scroll_y.get_untracked() - gesture.scroll;
        let at = Point::new(
            page.x + gesture.shift.x,
            page.y + gesture.shift.y + scrolled,
        );
        let preview = match &mut gesture.drag {
            TableDrag::ColWidth {
                table,
                col,
                start,
                from,
                min,
            } => Some(TablePreview::ColWidth {
                table: *table,
                col: *col,
                width: (*start + at.x - *from).max(*min),
            }),
            TableDrag::RowHeight {
                table,
                row,
                start,
                from,
            } => Some(TablePreview::RowHeight {
                table: *table,
                row: *row,
                height: (*start + at.y - *from).max(px(MIN_ROW_HEIGHT)),
            }),
            TableDrag::MoveCol {
                table,
                from,
                press,
                to,
            } => {
                if to.is_none() && (at.x - press.x).0.abs() < DRAG_SLOP {
                    return;
                }
                let layout = self.table_layouts().into_iter().find(|t| t.pos == *table);
                layout.and_then(|t| {
                    let target = index_at(&t.cols, at.x)?;
                    *to = Some(target);
                    let x = if target < *from {
                        t.cols[target].0
                    } else {
                        t.cols[target].1
                    };
                    Some(TablePreview::Drop(Bounds::new(
                        Point::new(x - px(1.0), t.bounds.origin.y),
                        Size::new(px(2.0), t.bounds.size.height),
                    )))
                })
            }
            TableDrag::MoveRow {
                table,
                from,
                press,
                to,
            } => {
                if to.is_none() && (at.y - press.y).0.abs() < DRAG_SLOP {
                    return;
                }
                let layout = self.table_layouts().into_iter().find(|t| t.pos == *table);
                layout.and_then(|t| {
                    let target = index_at(&t.rows, at.y)?;
                    *to = Some(target);
                    let y = if target < *from {
                        t.rows[target].0
                    } else {
                        t.rows[target].1
                    };
                    Some(TablePreview::Drop(Bounds::new(
                        Point::new(t.bounds.origin.x, y - px(1.0)),
                        Size::new(t.bounds.size.width, px(2.0)),
                    )))
                })
            }
        };
        *self.table_gesture.borrow_mut() = Some(gesture);
        if self.table_preview.get_untracked() != preview {
            self.table_preview.set(preview);
        }
    }

    /// A table gesture ended: the width, height or move it previewed, as
    /// one change.
    pub(crate) fn table_release(&self) {
        let gesture = self.table_gesture.borrow_mut().take();
        let preview = self.table_preview.get_untracked();
        if preview.is_some() {
            self.table_preview.set(None);
        }
        let Some(gesture) = gesture else {
            return;
        };
        if !self.editable()
            || (matches!(
                gesture.drag,
                TableDrag::MoveCol { .. } | TableDrag::MoveRow { .. }
            ) && (gesture.grip_owner.is_none() || gesture.grip_owner != self.grip_owner()))
        {
            return;
        }
        let command: Option<BoxCommand> = match (gesture.drag, preview) {
            (
                TableDrag::ColWidth {
                    table, col, start, ..
                },
                Some(TablePreview::ColWidth { width, .. }),
            ) if width != start => Some(set_column_width(Some(table), col, Some(width))),
            (
                TableDrag::RowHeight {
                    table, row, start, ..
                },
                Some(TablePreview::RowHeight { height, .. }),
            ) if height != start => Some(set_row_height(Some(table), row, Some(height))),
            (
                TableDrag::MoveCol {
                    table,
                    from,
                    to: Some(to),
                    ..
                },
                _,
            ) if to != from => Some(move_table_grip(table, from, to, Axis::Horizontal)),
            (
                TableDrag::MoveRow {
                    table,
                    from,
                    to: Some(to),
                    ..
                },
                _,
            ) if to != from => Some(move_table_grip(table, from, to, Axis::Vertical)),
            _ => None,
        };
        if let Some(command) = command {
            self.run_command(&command);
        }
    }

    /// Runs `command` on the session's state, dispatching what it does.
    pub(crate) fn run_command(&self, command: &BoxCommand) -> bool {
        let state = self.session.state();
        let mut trs = Vec::new();
        let applied = command(&state, Some(&mut |tr| trs.push(tr)));
        for tr in trs {
            self.dispatch(tr);
        }
        applied
    }

    /// The box around a cell selection's cells (none for other
    /// selections).
    pub(crate) fn cells_box(&self) -> Option<Bounds<Points>> {
        let positions = {
            let state = self.st.borrow();
            state
                .selection()
                .as_custom::<CellSelection>()?
                .cell_positions()
        };
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        positions
            .iter()
            .filter_map(|pos| {
                let id = tree.id_at(*pos)?;
                let origin = geo.origin(id)?;
                let (_, frame) = geo.frames.get(&id)?;
                Some(Bounds::new(origin, frame.size))
            })
            .reduce(|a, b| a.union(&b))
    }

    /// Up or Down (`dir`) from the first or last line of a cell's first or
    /// last textblock: into the cell above or below, at the x the caret
    /// keeps (none when there is no such cell, or the caret is not there).
    pub(crate) fn table_vertical(
        &self,
        head: &ResolvedPos,
        x: Points,
        dir: i32,
    ) -> Option<Selection> {
        let cell = cell_around(head)?;
        // The head's textblock is the cell's first (last) block, all the
        // way down.
        for d in (cell.depth + 1)..head.depth {
            let index = head.index(d);
            let edge = if dir < 0 {
                0
            } else {
                head.node(d).child_count().checked_sub(1)?
            };
            if index != edge {
                return None;
            }
        }
        let next = next_cell(&cell, Axis::Vertical, dir)?;
        let frame = {
            let tree = self.tree.borrow();
            let geo = self.geo.borrow();
            tree.id_at(next.pos)
                .and_then(|id| Some(Bounds::new(geo.origin(id)?, geo.frames.get(&id)?.1.size)))
        };
        let doc = head.doc();
        if let Some(frame) = frame {
            let y = if dir > 0 {
                frame.origin.y + px(1.0)
            } else {
                frame.origin.y + frame.size.height - px(1.0)
            };
            let x = x
                .max(frame.origin.x)
                .min(frame.origin.x + frame.size.width - px(1.0));
            let range = next
                .node_after()
                .map(|cell| (next.pos, next.pos + cell.node_size()));
            if let Some(Hit::Text(pos, side)) = self.geo.borrow().hit_in(Point::new(x, y), range)
                && let Ok(at) = doc.resolve(pos)
            {
                return Some(TextSelection::with_affinity(at.clone(), at, side).into());
            }
        }
        if dir > 0 {
            Some(Selection::near(&next, 1))
        } else {
            let node = next.node_after()?;
            let end = doc.resolve(next.pos + node.node_size() - 1).ok()?;
            Some(Selection::near(&end, -1))
        }
    }
}

/// The index of the line (column or row) spanning `v`, the nearest end's
/// past them.
fn index_at(lines: &[(Points, Points)], v: Points) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    if let Some(i) = lines.iter().position(|(a, b)| v >= *a && v < *b) {
        return Some(i);
    }
    Some(if v < lines[0].0 { 0 } else { lines.len() - 1 })
}

/// Table `table_id` (`table_node`) as laid out, from its cells' frames.
fn layout_of(tree: &Tree, geo: &Geometry, table_id: u64, table_node: &Node) -> Option<TableLayout> {
    let table_pos = tree.pos(table_id)?;
    let (Some(origin), Some((_, frame))) = (geo.origin(table_id), geo.frames.get(&table_id)) else {
        return None;
    };
    let bounds = Bounds::new(origin, frame.size);
    let map = TableMap::get(table_node);
    let start = table_pos + 1;
    let mut lefts = vec![None; map.width];
    let mut rights = vec![None; map.width];
    let mut tops = vec![None; map.height];
    let mut bottoms = vec![None; map.height];
    let grid = tree
        .regular_tables
        .get(&table_id)
        .filter(|g| g.table.ptr_eq(table_node) && g.start == start);
    for (i, cell) in tree
        .children
        .get(&table_id)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let Some(rect) = tree
            .pos(cell.id)
            .and_then(|p| p.checked_sub(start))
            .and_then(|p| {
                grid.filter(|g| g.map.map.get(i) == Some(&p))
                    .map(|g| g.rect(i))
                    .or_else(|| map.try_find_cell(p))
            })
        else {
            continue;
        };
        let (Some(o), Some((_, f))) = (geo.origin(cell.id), geo.frames.get(&cell.id)) else {
            continue;
        };
        lefts[rect.left] = Some(o.x);
        rights[rect.right - 1] = Some(o.x + f.size.width);
        tops[rect.top] = Some(o.y);
        bottoms[rect.bottom - 1] = Some(o.y + f.size.height);
    }
    let cols = edges(
        &lefts,
        &rights,
        bounds.origin.x,
        bounds.origin.x + bounds.size.width,
    );
    let rows = edges(
        &tops,
        &bottoms,
        bounds.origin.y,
        bounds.origin.y + bounds.size.height,
    );
    let (min_width, resizable, last_column_resizable) = options(table_node);
    Some(TableLayout {
        pos: table_pos,
        bounds,
        viewport_x: geo.table_scroll.get(&table_id).map(|(offset, width)| {
            let left = origin.x + *offset;
            (left, left + *width)
        }),
        cols,
        rows,
        min_width,
        resizable,
        last_column_resizable,
    })
}

/// Each line's start and end from the cells starting and ending at it,
/// the neighbors' where no cell does, the table's edges at its ends.
fn edges(
    starts: &[Option<Points>],
    ends: &[Option<Points>],
    first: Points,
    last: Points,
) -> Vec<(Points, Points)> {
    let n = starts.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let start = starts[i]
            .or_else(|| i.checked_sub(1).and_then(|j| ends[j]))
            .unwrap_or(if i == 0 { first } else { px(f32::NAN) });
        let end = ends[i]
            .or_else(|| starts.get(i + 1).copied().flatten())
            .unwrap_or(if i + 1 == n { last } else { px(f32::NAN) });
        out.push((start, end));
    }
    // What is still unknown shares the room between what is.
    for i in 0..n {
        if out[i].0.0.is_nan() {
            out[i].0 = if i > 0 && !out[i - 1].1.0.is_nan() {
                out[i - 1].1
            } else {
                first + (last - first) * (i as f32 / n as f32)
            };
        }
        if out[i].1.0.is_nan() {
            out[i].1 = first + (last - first) * ((i + 1) as f32 / n as f32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::{
        model::{Attrs, Fragment},
        tables::test_util::{cell_pos, doc, p, schema, table, td, tds, tr},
    };

    #[test]
    fn marker_lookup_preserves_table_and_document_boundaries() {
        let t = table((0..256).map(|_| tr(vec![td("a"), td("b")])).collect());
        let before = p("prefix");
        let start = before.node_size() + 1;
        let d = doc(vec![before, t.clone(), p("after")]);
        let grid = RegularGrid {
            doc: d.clone(),
            table: t.clone(),
            start,
            map: TableMap::get(&t),
        };
        let other = doc(vec![p("prefix"), t.clone(), p("after")]);
        for &offset in &grid.map.map {
            let pos = start + offset;
            for at in [pos, pos + 1] {
                let found = grid.marker_node(&d, at).unwrap();
                assert!(found.ptr_eq(&d.node_at(at).unwrap()));
                assert!(grid.marker_node(&other, at).is_none());
            }
            assert!(grid.marker_node(&d, pos + 2).is_none());
        }
        for pos in [0, start - 1, start, start + t.node_size()] {
            assert!(grid.marker_node(&d, pos).is_none());
        }
    }

    #[test]
    fn large_grid_tracks_keep_explicit_widths_and_spans() {
        let mut attrs = Attrs::new();
        attrs.insert("colwidth".into(), serde_json::json!([120]));
        let wide = schema()
            .node(
                "tableCell",
                Some(attrs),
                Fragment::from(vec![p("a")]),
                vec![],
            )
            .unwrap();
        for last in [
            tr(vec![wide, td("y")]),
            tr(vec![td("x"), td("y")]),
            tr(vec![tds("both", 2, 1)]),
            tr(vec![td("ragged")]),
        ] {
            let t = table(
                (0..127)
                    .map(|_| tr(vec![td("a"), td("b")]))
                    .chain([last])
                    .collect(),
            );
            assert_eq!(measured_widths(&t), column_widths(&t));
        }
    }

    #[test]
    fn tracks_follow_widths_and_heights() {
        let s = schema();
        let mut attrs = Attrs::new();
        attrs.insert("colwidth".into(), serde_json::json!([120]));
        let wide = s
            .node(
                "tableCell",
                Some(attrs),
                Fragment::from(vec![p("a")]),
                vec![],
            )
            .unwrap();
        let mut row_attrs = Attrs::new();
        row_attrs.insert("height".into(), serde_json::json!(40));
        let row = s
            .node(
                "tableRow",
                Some(row_attrs),
                Fragment::from(vec![wide, td("b")]),
                vec![],
            )
            .unwrap();
        let t = table(vec![row, tr(vec![td("c"), td("d")])]);
        assert_eq!(
            column_tracks(&t, None, None, false),
            "120px fit-content(20rem)"
        );
        assert_eq!(
            column_tracks(&t, Some((1, px(10.0))), None, false),
            "120px 25px"
        );
        assert_eq!(
            column_tracks(&t, None, Some(px(600.0)), true),
            "120px 480px"
        );
        assert_eq!(
            column_tracks(&t, None, Some(px(160.0)), true),
            "120px fit-content(160px)"
        );
        assert_eq!(
            column_tracks(&t, Some((1, px(180.0))), Some(px(600.0)), true),
            "120px 180px"
        );
        assert_eq!(row_tracks(&t, None), "minmax(40px,auto) auto");
        assert_eq!(
            row_tracks(&t, Some((1, px(30.0)))),
            "minmax(40px,auto) minmax(30px,auto)"
        );
    }

    #[test]
    fn the_first_markdown_body_row_is_plain_with_or_without_a_header() {
        assert_eq!(
            [2, 3, 4].map(|row| markdown_body_stripe(row, true)),
            [false, true, false]
        );
        assert_eq!(
            [1, 2, 3].map(|row| markdown_body_stripe(row, false)),
            [false, true, false]
        );
    }

    #[test]
    fn cells_are_placed_at_their_slots() {
        let d = doc(vec![table(vec![
            tr(vec![tds("a", 2, 1), tds("b", 1, 2)]),
            tr(vec![td("c"), td("d")]),
        ])]);
        let at = |text| placement(&d, cell_pos(&d, text)).unwrap();
        assert_eq!(at("a"), (1, 3, 1, 2));
        assert_eq!(at("b"), (3, 4, 1, 3));
        assert_eq!(at("c"), (1, 2, 2, 3));
        assert_eq!(at("d"), (2, 3, 2, 3));
    }

    #[test]
    fn edges_fill_what_no_cell_gives() {
        let e = edges(
            &[Some(px(0.0)), None, Some(px(200.0))],
            &[None, Some(px(200.0)), Some(px(300.0))],
            px(0.0),
            px(300.0),
        );
        assert_eq!(
            e[0],
            (px(0.0), px(0.0) + (px(300.0) - px(0.0)) * (1.0 / 3.0))
        );
        assert_eq!(e[1].1, px(200.0));
        assert_eq!(e[2], (px(200.0), px(300.0)));
        assert_eq!(index_at(&e, px(250.0)), Some(2));
        assert_eq!(index_at(&e, px(-5.0)), Some(0));
    }
}
