//! The view's elements: a scroll view of the content box, which holds,
//! from back to front, the selection's boxes, the blocks, the placeholder,
//! the caret and the composition; and the sink, the invisible native input
//! that takes keys, text and input methods, at the caret.
//!
//! Each block is a view keyed by its id ([`super::controller::Tree`]), so
//! a change renders again only the blocks it changed: a container's
//! children in a view of their own, a textblock's content as a text whose
//! spans are its texts with their marks' parts (atoms and widgets are
//! attachments in it), a node view's element where the app renders nodes
//! of a type itself.

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc, time::Duration};

use nsh_core::{
    PropertyValue, StyleDecl, StyleKey,
    element::{EventKind, EventPayload, Style},
    prelude::*,
};
use serde_json::Value;

use super::{
    controller::{BlockItem, BlockMarks, Rv},
    geometry::{DOC, InlineMap, Run, slot_id},
    node_view::{MarkView, NodeView, NodeViewCx},
    parts::{self, Part, RichEditorClasses},
    table,
};
use crate::{
    initial_scroll::InitialScroll,
    input,
    link_hint::{HintAt, link_hint},
    rich_editor::{
        model::{DomOutputSpec, Mark, Node, utf16_len, utf16_to_byte},
        state::{Decoration, DecorationKind},
        tables::{TableRole, table_role},
    },
    theme,
};

/// The caret's width.
const CARET_WIDTH: f32 = 1.5;
/// The height of the sink, the native input that takes typed text.
const SINK_HEIGHT: f32 = 16.0;

/// The gap cursor's width (prosemirror-gapcursor's).
const GAP_WIDTH: f32 = 20.0;

/// `el` with part `part`'s classes and style.
pub(crate) fn part<E: Element>(el: E, rv: &Rv, part: Part) -> E {
    let props = rv.props;
    el.app_class(move || props.classes.with(|c| c.part(part).cloned()))
        .inline_style(move || {
            props
                .styles
                .with(|s| s.part(part).cloned().unwrap_or_default())
        })
}

/// `el` with the classes and styles of each part of `list`, in order.
pub(crate) fn parts<E: Element>(el: E, rv: &Rv, list: &'static [Part]) -> E {
    let props = rv.props;
    el.app_class(move || {
        props.classes.with(|c| {
            let joined: Vec<&str> = list
                .iter()
                .filter_map(|p| c.part(*p).map(|s| s.as_str()))
                .collect();
            (!joined.is_empty()).then(|| SharedString::from(joined.join(" ")))
        })
    })
    .inline_style(move || {
        props.styles.with(|s| {
            Style::from_decls(
                list.iter()
                    .filter_map(|p| s.part(*p))
                    .flat_map(|s| s.decls().iter().cloned()),
            )
        })
    })
}

/// A box of the content, absolutely placed.
fn rect(b: Bounds<Points>) -> View {
    view()
        .absolute()
        .left(Length::from(b.origin.x))
        .top(Length::from(b.origin.y))
        .w(Length::from(b.size.width))
        .h(Length::from(b.size.height))
        .pointer_events(PointerEvents::None)
}

/// The editor.
pub(crate) fn render(rv: Rv) -> impl IntoElement {
    let (scroll_rv, layout_rv, tools_rv) = (rv.clone(), rv.clone(), rv.clone());
    let props = rv.props;
    let thumb =
        (os() == nsh_core::platform::Os::Windows).then(|| super::thumb::receiver(rv.clone()));
    let root = part(
        view()
            .relative()
            .overflow_hidden()
            .text_color(move || theme().foreground),
        &rv,
        Part::Root,
    );
    // An unpadded box around the scroll view and the sink, so padding on
    // the root insets both together and the sink stays in the viewport's
    // coordinates. Both use `flex_auto` so an editor without a height is as
    // tall as its document, and past its `max-height` it scrolls.
    let outline = rv.clone();
    let scroller = scroll().on(EventKind::NativeEvent, move |event: &EventPayload| {
        if let EventPayload::Native { name, data } = event {
            outline.outline_receipt(name, data);
        }
    });
    let overlay = props
        .native_overlay_scrollbar
        .get_untracked()
        .then(|| crate::native_overlay_scrollbar(rv.scroll));
    let scroller = if let Some(offset) = rv.initial_y.get_untracked().offset() {
        scroller.content_offset(point(px(0.0), offset))
    } else {
        scroller
    };
    root.child(
        view()
            .relative()
            .flex_auto()
            .overflow_hidden()
            .child(
                scroller
                    .element_ref(&rv.scroll)
                    .test_id(
                        props
                            .document_scroll_id
                            .get_untracked()
                            .as_deref()
                            .unwrap_or("rich-editor-document-scroll"),
                    )
                    .flex_auto()
                    .scrollbar_inset(move || EdgeInsets {
                        top: props.viewport_top_inset.get(),
                        ..EdgeInsets::default()
                    })
                    // The editor's own taps keep its keyboard (Android's scroll
                    // views dismiss it on a tap otherwise).
                    .keyboard_taps(KeyboardTaps::Always)
                    .on_scroll(move |e: &ScrollEvent| {
                        if !InitialScroll::feedback(scroll_rv.initial_y, e.size.height) {
                            return;
                        }
                        scroll_rv.cancel_completed_click();
                        scroll_rv.clear_link_hover();
                        scroll_rv.scroll_y.set(e.offset.y);
                        scroll_rv.scrolled.set(e.offset.y);
                        scroll_rv.viewport.set(e.size);
                    })
                    .on_layout(move |b: &Bounds<Points>| {
                        if let Some(overlay) = &overlay {
                            overlay(b);
                        }
                        layout_rv.viewport.set(b.size);
                        if let Some(offset) =
                            InitialScroll::layout(layout_rv.initial_y, b.size.height)
                        {
                            layout_rv.scroll.scroll_to(point(px(0.0), offset), false);
                        }
                        // The viewport moving moves the content on the page
                        // with no layout of the content's own.
                        layout_rv.place();
                    })
                    .child(content(rv.clone()))
                    .children(thumb),
            )
            .children(rv.props.outline_folding.get_untracked().then(|| {
                let notice = rv.fold_notice;
                when(
                    move || notice.get(),
                    || {
                        let message = "已展开选区中的折叠正文，请确认选区后重新编辑。";
                        view()
                            .absolute()
                            .bottom(px(4.))
                            .left(px(4.))
                            .right(px(4.))
                            .pointer_events(PointerEvents::None)
                            .bg(move || theme().background)
                            .role(AccessibilityRole::Alert)
                            .label(message)
                            .child(text(message))
                    },
                )
            }))
            .child(sink(rv))
            .child(when(
                move || props.viewport_layer.get().is_some(),
                move || {
                    let tools = tools_rv.clone();
                    view()
                        .absolute()
                        .inset(px(0.0))
                        .top(move || tools.visible_viewport().0)
                        .pointer_events(PointerEvents::BoxNone)
                        .child(props.viewport_layer.place(|slot| slot))
                },
            )),
    )
}

/// The content box: what presses and drags select in.
fn content(rv: Rv) -> impl IntoElement {
    let desktop = is_desktop();
    let (down, tap, mov, up, end) = (rv.clone(), rv.clone(), rv.clone(), rv.clone(), rv.clone());
    let (long, lift, armed, sweep) = (rv.clone(), rv.clone(), rv.clone(), rv.clone());
    let mouse_up = rv.clone();
    let over = rv.clone();
    let leave = rv.clone();
    let link_cursor = rv.link_cursor;
    let hovered = rv.hovered_table_cell;
    let dropped = rv.clone();
    let claim = rv.clone();
    let placed = rv.clone();
    let height = rv.content_height;
    let padding = rv.props.content_padding;
    let tail = {
        let rv = rv.clone();
        computed(move || {
            let visible = rv.visible_viewport().1.height;
            if rv.props.centered_caret_scroll_tail.get() && rv.document_size.get().height > visible
            {
                visible / 2.0
            } else {
                px(0.0)
            }
        })
    };
    part(
        view()
            .element_ref(&rv.content)
            .on_layout(move |b: &Bounds<Points>| {
                let current = tail.get_untracked();
                let previous = placed.laid_out_scroll_tail.replace(current);
                height.set(b.size.height);
                let max = (b.size.height - placed.viewport.get_untracked().height).max(px(0.0));
                let scroll = placed.scroll_y.get_untracked();
                if previous > current && scroll > max {
                    placed.set_viewport_scroll(scroll.0);
                }
                placed.place();
            })
            .relative()
            .min_h(relative(1.0))
            .cursor(Cursor::Text)
            .style_when(move || link_cursor.get(), |s| s.cursor(Cursor::Pointer))
            // The presses below are the pointer's: a press focuses the
            // sink, which takes the keys and is the editor's one stop of
            // Tab, not this box.
            .focusable(false),
        &rv,
        Part::Content,
    )
    .style_when(
        move || padding.with(Option::is_some),
        |style| {
            style
                .pl(move || padding.get().unwrap_or_default().left)
                .pr(move || padding.get().unwrap_or_default().right)
                .pt(move || padding.get().unwrap_or_default().top)
                .pb(move || padding.get().unwrap_or_default().bottom)
        },
    )
    .on(EventKind::PressDown, move |p: &EventPayload| {
        match (desktop, p) {
            // A checkbox's press is its own: the caret stays where it is.
            (true, EventPayload::Press(e)) if !down.on_checkbox(e.position) => down.press(
                e.position,
                e.page_position,
                e.modifiers,
                e.clicks.max(1),
                true,
            ),
            (false, _) => down.touch_down(),
            _ => down.cancel_completed_click(),
        }
    })
    // Text dragged in from another app or view goes in where it is let go
    // (backends that deliver text drops: iOS).
    .on(EventKind::TextDrop, move |p: &EventPayload| {
        if let EventPayload::TextDrop(drop) = p {
            dropped.drop_text(&drop.text, &drop.html, drop.page_position);
        }
    })
    // Where the pointer is, for drags the app starts from a page point.
    .on(EventKind::MouseMove, move |p: &EventPayload| {
        if let EventPayload::Mouse(e) = p {
            over.note_pointer(e.position, e.page_position);
            over.clear_table_hover_outside(e.position);
            if desktop {
                over.hover_link(e.position, e.modifiers, e.pressed_button.is_some());
            }
        }
    })
    .on_mouse_leave(move |_: &MouseEvent| {
        leave.clear_link_hover();
        if hovered.get_untracked().is_some() {
            hovered.set(None);
        }
    })
    .on(EventKind::Press, move |p: &EventPayload| {
        if desktop {
            return;
        }
        if let EventPayload::Press(e) = p {
            tap.tap(e.position, e.page_position, e.modifiers, e.clicks.max(1));
        }
    })
    .on(EventKind::MouseUp, move |p: &EventPayload| {
        if desktop && let EventPayload::Mouse(event) = p {
            mouse_up.mouse_release(event);
        }
    })
    .on(EventKind::PressUp, move |_: &EventPayload| {
        if desktop {
            // This also fires for a cancelled press. A real desktop MouseUp
            // was reported first; cancellation alone must never activate.
            lift.cancel_completed_click();
        } else {
            lift.touch_up();
        }
    })
    // A long press selects the word under the finger (touch screens; the
    // mouse drags instead).
    .when(!desktop, |v| {
        v.on(EventKind::LongPress, move |p: &EventPayload| {
            if let EventPayload::Press(e) = p {
                long.long_press(e.position, e.page_position);
            }
        })
    })
    // The mouse selects as it drags; a finger scrolls, unless a long press
    // armed its sweep, which selects by words.
    // Not from a task's checkbox: a responder granted after the pointer
    // moved takes the press from the view under it, and a hand moves as it
    // clicks, so the checkbox would miss presses.
    .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
        let page = request.event.page;
        let on_checkbox = claim
            .page_shift()
            .is_some_and(|shift| claim.on_checkbox(Point::new(page.x + shift.x, page.y + shift.y)));
        if desktop && !on_checkbox {
            request.claim();
        }
    }))
    .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
        if !desktop && armed.sweep_armed() {
            request.claim();
        }
    }))
    .keep_touches(true)
    .on_responder_grant(move |_: &ResponderEvent| {
        if !desktop {
            sweep.begin_sweep();
        }
    })
    .on_responder_move(move |e: &ResponderEvent| match desktop {
        true => mov.drag_to(e.page),
        false => mov.sweep_to(e.page),
    })
    .on_responder_release(move |_: &ResponderEvent| match desktop {
        true => up.release(),
        false => up.end_sweep(),
    })
    .on_responder_terminate(move |_: &ResponderEvent| match desktop {
        true => end.release(),
        false => end.end_sweep(),
    })
    // Keep the intrinsic extent separate from the content box, whose
    // min-height fills the viewport. In particular, a parent must be able
    // to shrink an overestimated height and discover offscreen blocks
    // without progressively enlarging the editor.
    .child(document_flow(rv.clone()))
    .child(when(
        move || tail.get() > px(0.0),
        move || {
            view()
                .h(move || tail.get())
                .flex_shrink_0()
                .pointer_events(PointerEvents::None)
                .accessible(false)
        },
    ))
    .child(super::gutter::layer(rv.clone()))
    .child(table::controls(rv.clone()))
    .child(table::drop_line(rv.clone()))
    .child(gap_cursor(rv.clone()))
    .child(drop_cursor(rv.clone()))
    .child(caret(rv.clone()))
    .child(extra_text_ranges(rv.clone()))
    // The touch selection's handles take touches of their own.
    .child(super::touch::handles(rv.clone()))
    .child(content_layer(rv.clone()))
    .child(bubble_menu(rv))
}

pub(super) fn has_block_window(rv: &Rv) -> bool {
    rv.doc_rev.get();
    rv.tree
        .borrow()
        .children
        .get(&DOC)
        .is_some_and(|items| items.len() > WINDOWED_BLOCKS)
}

fn document_flow(rv: Rv) -> AnyElement {
    fn layout(
        root: impl ParentElement + Interactive + Styled,
        rv: Rv,
        rows: Vec<AnyElement>,
    ) -> AnyElement {
        let extent = rv.clone();
        let props = rv.props;
        root.flex_shrink_0()
            .pl(move || super::gutter::width(props))
            .on_layout(move |bounds: &Bounds<Points>| {
                extent.set_inset(DOC, bounds.origin);
                if extent.document_size.get_untracked() != bounds.size {
                    extent.document_size.set(bounds.size);
                }
            })
            .children(rows)
            .into_element()
    }
    let doc = rv.clone();
    let windowed = computed(move || has_block_window(&doc));
    dynamic(move || {
        let windowed = windowed.get();
        let rows = if windowed {
            doc_blocks(rv.clone())
        } else {
            vec![blocks(rv.clone(), DOC)]
        };
        if windowed && os() == nsh_core::platform::Os::Windows {
            // The outer scroll handles all input. This intrinsic-height scope
            // contains the editor's bounded pages. Its native culler can make
            // both pages, even before the outer viewport moves to the second.
            layout(
                scroll()
                    .scrollable(false)
                    .scrollbar(false)
                    .keyboard_taps(KeyboardTaps::Always),
                rv.clone(),
                rows,
            )
        } else {
            layout(view(), rv.clone(), rows)
        }
    })
}

/// The app's layer over the document (`contentLayer`): a box over the
/// whole content box, after everything the editor draws, so it scrolls
/// with the text. The box takes no press; what the app puts in it does.
fn content_layer(rv: Rv) -> impl IntoElement {
    let props = rv.props;
    when(
        move || props.content_layer.get().is_some(),
        move || {
            view()
                .absolute()
                .inset(px(0.0))
                .pointer_events(PointerEvents::BoxNone)
                .child(props.content_layer.place(|slot| slot))
        },
    )
}

/// The app's bubble menu: an overlay against an empty box over the
/// selection, which scrolls with the text, so the menu follows it.
fn bubble_menu(rv: Rv) -> impl IntoElement {
    let props = rv.props;
    when(
        move || props.bubble_menu.get().is_some(),
        move || {
            let rv = rv.clone();
            let anchor = element_ref();
            let place = move || {
                rv.sel_rev.get();
                rv.layout_rev.get();
                rv.doc_rev.get();
                let b = rv.selection_box().unwrap_or_default();
                let at = |key: StyleKey, value: Points| {
                    let value = key.number_value(value.0);
                    (key, value.unwrap_or(PropertyValue::Default))
                };
                Style::from_decls(
                    [
                        at(StyleKey::Left, b.origin.x),
                        at(StyleKey::Top, b.origin.y),
                        at(StyleKey::Width, b.size.width),
                        at(StyleKey::Height, b.size.height),
                    ]
                    .map(|(key, value)| StyleDecl::Set(key, value)),
                )
            };
            let box_ = view()
                .element_ref(&anchor)
                .absolute()
                .pointer_events(PointerEvents::None)
                .inline_style(place);
            let menu = overlay()
                .anchor_content(&anchor)
                .placement(props.bubble_menu_placement)
                .align(Align::Center)
                .offset(props.bubble_menu_offset)
                .child(props.bubble_menu.place(|slot| slot));
            [box_.into_element(), menu.into_element()]
        },
    )
}

/// The blocks of container `parent`, by id.
fn blocks(rv: Rv, parent: u64) -> AnyElement {
    let list_rv = rv.clone();
    let list = computed(move || {
        list_rv.doc_rev.get();
        list_rv
            .tree
            .borrow()
            .children
            .get(&parent)
            .cloned()
            .unwrap_or_default()
    });
    each(
        list,
        |b: &BlockItem| b.id,
        move |item, _| block(rv.clone(), item),
    )
}

/// Documents with more top-level blocks than this mount only those near
/// the viewport (the code `Editor` and `List` do the same); shorter ones
/// mount every block.
const WINDOWED_BLOCKS: usize = 300;

/// The viewport heights mounted above and below the visible part.
const OVERSCAN: f32 = 1.5;

/// Top-level blocks are mounted in steps of this many, so scrolling within
/// a step changes nothing.
const WINDOW_STEP: usize = 16;

/// The top-level blocks' window: the blocks mounted, and the heights of
/// the spacers standing for those before and after them.
#[derive(Clone, PartialEq, Default)]
struct Window {
    start: usize,
    end: usize,
    above: f32,
    below: f32,
}

/// A selection at a shared block boundary belongs to the earlier block.
fn block_at(tree: &super::controller::Tree, items: &[BlockItem], position: usize) -> usize {
    items.partition_point(|it| {
        tree.pos(it.id)
            .is_some_and(|p| p + it.node.node_size() < position)
    })
}

pub(super) fn unmeasured_text(rv: &Rv, position: usize) -> Option<u64> {
    // The dual-window renderer already mounts its destination.
    if rv.tree.borrow().children.get(&DOC)?.len() > WINDOWED_BLOCKS {
        return None;
    }
    let geo = rv.geo.borrow();
    let id = geo.text_at(position)?;
    let text = geo.texts.get(&id)?;
    if text.map.size == 0 || text.geometry.is_some() || !text.lines.is_empty() {
        return None;
    }
    Some(id)
}

/// A cached text frame alone is not proof that the target page has laid out.
pub(super) fn outline_measured(rv: &Rv, position: usize) -> bool {
    let tree = rv.tree.borrow();
    let Some(items) = tree.children.get(&DOC) else {
        return false;
    };
    let at = block_at(&tree, items, position);
    let Some(item) = items.get(at) else {
        return false;
    };
    let geo = rv.geo.borrow();
    geo.frames.contains_key(&item.id)
        && (items.len() <= WINDOWED_BLOCKS || rv.block_heights.borrow().measured(at))
        && geo
            .text_at(position)
            .and_then(|id| geo.texts.get(&id))
            .is_some_and(|text| {
                text.map.size == 0 || text.geometry.is_some() || !text.lines.is_empty()
            })
}

/// Bring a distant caret into the stored block window before reading its layout.
pub(super) fn reveal_unmounted_block(rv: &Rv, position: usize) -> bool {
    let y = {
        let tree = rv.tree.borrow();
        let Some(items) = tree.children.get(&DOC) else {
            return false;
        };
        if items.len() <= WINDOWED_BLOCKS {
            return false;
        }
        let at = block_at(&tree, items, position);
        if at == items.len() {
            return false;
        }
        let window = doc_window(rv, items, rv.scroll_y.get_untracked().0);
        if (window.start..window.end).contains(&at) {
            let geo = rv.geo.borrow();
            return !rv.block_heights.borrow().measured(at)
                || !geo.frames.contains_key(&items[at].id)
                || geo
                    .text_at(position)
                    .and_then(|id| geo.texts.get(&id))
                    .is_some_and(|t| t.map.size > 0 && t.geometry.is_none() && t.lines.is_empty());
        }
        rv.block_heights.borrow().prefix(at) as f32
    };
    rv.set_viewport_scroll(y - rv.viewport.get_untracked().height.0 * 0.5);
    true
}

/// Where the top-level blocks are, from their last measured frames
/// (estimated from the measured ones where never mounted): the window of
/// those within [`OVERSCAN`] viewports of the visible part, and the
/// selection's blocks, so the caret's geometry is always there.
fn doc_window(rv: &Rv, items: &[BlockItem], y: f32) -> Window {
    let n = items.len();
    if n <= WINDOWED_BLOCKS {
        return Window {
            start: 0,
            end: n,
            above: 0.0,
            below: 0.0,
        };
    }
    let heights = rv.block_heights.borrow();
    let viewport = rv.viewport.get().height.0;
    let viewport = if viewport > 0.0 { viewport } else { 1000.0 };
    // Measuring the destination can shrink the estimated document while
    // an older absolute offset is in flight. Windows clamps that offset
    // to its last viewport, so prepare all the rows of that page.
    let max = (heights.prefix(n) as f32 - viewport).max(0.0);
    let y = y.clamp(0.0, max);
    let top = y - viewport * OVERSCAN;
    let bottom = y + viewport * (1.0 + OVERSCAN);
    let start = heights.preceding(f64::from(top), false).min(n - 1);
    let end = (heights.preceding(f64::from(bottom), true) + 1).min(n);
    let mut start = start / WINDOW_STEP * WINDOW_STEP;
    let mut end = end.div_ceil(WINDOW_STEP) * WINDOW_STEP;
    // The selection's blocks stay mounted: the caret, the keys and the
    // input method need their text. A selection far from the viewport
    // widens the window to it only when it is near; otherwise scrolling to
    // the caret (which every edit does) brings it in.
    let selection = rv.st.borrow().selection().clone();
    let tree = rv.tree.borrow();
    for pos in [selection.from(), selection.to()] {
        let i = block_at(&tree, items, pos);
        if i < n && i + WINDOW_STEP * 4 >= start && i <= end + WINDOW_STEP * 4 {
            start = start.min(i / WINDOW_STEP * WINDOW_STEP);
            end = end.max((i + 1).div_ceil(WINDOW_STEP) * WINDOW_STEP);
        }
    }
    let end = end.min(n);
    let above = heights.prefix(start) as f32;
    let below = (heights.prefix(n) - heights.prefix(end)) as f32;
    Window {
        start,
        end,
        above,
        below,
    }
}

/// During thumb or outline navigation, two distant ranges share the same
/// document flow. Represent the blocks between them by one spacer.
#[derive(Clone, PartialEq)]
struct MountedWindows {
    first: Window,
    second: Option<Window>,
    middle: Option<(u64, f32)>,
}

impl MountedWindows {
    fn new(mut first: Window, other: Option<Window>, items: &[BlockItem], rv: &Rv) -> Self {
        let mut second = None;
        let mut middle = None;
        if let Some(mut next) = other {
            if next.start < first.start {
                std::mem::swap(&mut first, &mut next);
            }
            if next.start > first.end {
                let end_y = rv.block_heights.borrow().prefix(first.end) as f32;
                middle = Some((items[next.start].id, (next.above - end_y).max(0.0)));
                second = Some(next);
            } else if next.end > first.end {
                first.end = next.end;
                first.below = next.below;
            }
        }
        Self {
            first,
            second,
            middle,
        }
    }
}

/// The document's blocks: every one, or, in a long document, those near
/// the viewport between two spacers ([`doc_window`]).
fn doc_blocks(rv: Rv) -> Vec<AnyElement> {
    let window_rv = rv.clone();
    let trace = super::thumb::tracing();
    let traced_ranges = Cell::new(None);
    let window = computed(move || {
        window_rv.doc_rev.get();
        window_rv.block_heights_rev.get();
        window_rv.sel_rev.get();
        let tree = window_rv.tree.borrow();
        let items = tree
            .children
            .get(&DOC)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let shown = doc_window(&window_rv, items, window_rv.scroll_y.get().0);
        let destination = window_rv.outline.get();
        let next = window_rv
            .thumb
            .destination_fraction
            .get()
            .map(|fraction| {
                // The thumb is a fraction of the current track. New measurements
                // can change the estimated document length during this handoff.
                let height = window_rv.block_heights.borrow().prefix(items.len()) as f32;
                let max = (height - window_rv.viewport.get().height.0).max(0.0);
                doc_window(&window_rv, items, max * fraction)
            })
            .or_else(|| {
                let position = destination
                    .as_ref()
                    .map(|r| r.head)
                    .or_else(|| window_rv.reading_target.get().map(|(at, _)| at))?;
                if items.len() <= WINDOWED_BLOCKS {
                    return None;
                }
                let at = block_at(&tree, items, position);
                let y = window_rv.block_heights.borrow().prefix(at) as f32;
                Some(doc_window(&window_rv, items, y))
            });
        let ranges = next
            .as_ref()
            .map(|to| (shown.start, shown.end, to.start, to.end));
        if trace
            && destination.is_none()
            && traced_ranges.replace(ranges) != ranges
            && let Some(to) = &next
        {
            eprintln!(
                "TEXZI_THUMB {:?} ranges node={:?} displayed={}..{} target={}..{} of={}",
                std::time::Instant::now(),
                window_rv.scroll.node(),
                shown.start,
                shown.end,
                to.start,
                to.end,
                items.len()
            );
        }
        MountedWindows::new(shown, next, items, &window_rv)
    });
    let list_rv = rv.clone();
    let list = computed(move || {
        list_rv.doc_rev.get();
        let w = window.get();
        let tree = list_rv.tree.borrow();
        let items = tree
            .children
            .get(&DOC)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let part = |span: &Window| &items[span.start.min(items.len())..span.end.min(items.len())];
        let mut rows = part(&w.first).to_vec();
        if let Some(next) = &w.second {
            rows.extend_from_slice(part(next));
        }
        rows
    });
    // A spacer is there only while it stands for blocks, so a short
    // document's box has its blocks alone, as before.
    let spacer = move |above: bool| {
        let height = move || {
            let w = window.get();
            if above {
                w.first.above
            } else {
                w.second.as_ref().unwrap_or(&w.first).below
            }
        };
        let shown = computed(move || height() > 0.0);
        dynamic(move || {
            shown.get().then(|| {
                view()
                    .flex_shrink_0()
                    .h(move || Length::from(px(height())))
                    .into_element()
            })
        })
    };
    let middle = computed(move || window.with(|w| w.middle));
    vec![
        spacer(true),
        each(
            list,
            |b: &BlockItem| b.id,
            move |item, _| {
                let id = item.get_untracked().id;
                let row = element_ref();
                let measured = rv.clone();
                effect(move || {
                    let epoch = measured.block_layout.get();
                    let node = item.get().node;
                    let index = measured.block_heights.borrow();
                    if index.index(id).is_none_or(|at| index.measured(at)) {
                        return;
                    }
                    let measured = measured.clone();
                    spawn(async move {
                        if let Some(bounds) = row.measure().await
                            && row.node().is_some()
                            && measured.block_layout.get_untracked() == epoch
                            && measured.current_top_block(id, &node)
                        {
                            measured.set_row_frame(id, bounds.frame);
                        }
                    });
                });
                // The wrapper's own height includes its block's margins.
                // The spacer between two disjoint pages is outside that box.
                let laid_out = rv.clone();
                view()
                    .element_ref(&row)
                    .flex_shrink_0()
                    .mt(move || {
                        px(middle
                            .get()
                            .filter(|(before, _)| *before == id)
                            .map_or(0.0, |(_, h)| h))
                    })
                    .on_layout(move |bounds: &Bounds<Points>| laid_out.set_row_frame(id, *bounds))
                    .child(block(rv.clone(), item))
            },
        ),
        spacer(false),
    ]
}

/// What the block's view is.
enum Kind {
    View(Arc<dyn NodeView>),
    Text,
    Image,
    Atom,
    Container,
}

/// Editable text blocks consisting of one inline atom may reserve room for
/// that atom's content-layer action, below the shaped text.
fn standalone_action_space(node: &Node) -> Option<Points> {
    let atom = node.first_child()?;
    if node.child_count() != 1 || !atom.is_inline() || !atom.is_atom() {
        return None;
    }
    let space = atom.ty().spec().extra.get("standaloneActionSpace")?;
    let attribute = space.get("attribute")?.as_str()?;
    let height = space.get("height")?.as_f64()? as f32;
    (height.is_finite() && height > 0.0 && atom.attrs().get(attribute)?.as_bool()?)
        .then(|| px(height))
}

/// A block: its node's part, and its content.
fn block(rv: Rv, item: ReadSignal<BlockItem>) -> AnyElement {
    let first = item.get_untracked();
    let (id, parent) = (first.id, first.parent);
    let kind = match rv.node_view(first.node.ty().name()) {
        Some(v) => Kind::View(v),
        None if first.node.is_textblock() => Kind::Text,
        None if (first.node.is_leaf() || first.node.is_atom())
            && render_kind(&first.node) == Some("image") =>
        {
            Kind::Image
        }
        None if first.node.is_leaf() || first.node.is_atom() => Kind::Atom,
        None => Kind::Container,
    };
    let props = rv.props;
    let terminal = crate::terminal::is_terminal();
    // A terminal's rule is a row of `─` across the editor: the app's
    // hairline (`h-px`) has no row there, so its look stays out.
    if terminal && matches!(kind, Kind::Atom) && dom_tag(&first.node) == Some("hr") {
        return view()
            .on_layout(move |b: &Bounds<Points>| rv.set_frame(id, Some(parent), *b))
            .child(crate::terminal::rule_line())
            .into_element();
    }
    let (class_rv, layout_rv) = (rv.clone(), rv.clone());
    let active = rv.watch_block(id);
    let marks = rv.watch_marks(id);
    // A node view's slot is framed in its block (`slot`): the block's ref
    // measures it there, and its size, which changes when the view's own
    // parts around the slot do, has it measured again.
    let slotted = match &kind {
        Kind::View(v) if v.editable_content_slot() => {
            Some((element_ref(), signal(Size::default())))
        }
        _ => None,
    };
    let scroll_table =
        table_role(first.node.ty()) == Some(TableRole::Table) && !matches!(kind, Kind::View(_));
    let scroll_frame = scroll_table.then(|| {
        signal((
            Bounds::<Points>::default(),
            Bounds::<Points>::default(),
            px(0.),
        ))
    });
    let report_frame = move |rv: &Rv, bounds: Bounds<Points>| {
        if let Some(frame) = scroll_frame {
            frame.update(|parts| parts.1 = bounds);
            update_scrolled_table(rv, id, parent, frame);
        } else {
            rv.set_frame(id, Some(parent), bounds);
        }
    };
    let mut wrapper = view();
    if parent == DOC || slotted.is_some() {
        let block_ref = slotted.map(|(r, _)| r).unwrap_or_else(element_ref);
        wrapper = wrapper.element_ref(&block_ref);
        if parent == DOC {
            let measured = rv.clone();
            effect(move || {
                let epoch = measured.block_layout.get();
                let node = item.get().node;
                let index = measured.block_heights.borrow();
                let Some(at) = index.index(id) else {
                    return;
                };
                if index.measured(at) && measured.geo.borrow().frames.contains_key(&id) {
                    return;
                }
                let measured = measured.clone();
                spawn(async move {
                    let Some(bounds) = block_ref.measure().await else {
                        return;
                    };
                    if block_ref.node().is_some()
                        && measured.block_layout.get_untracked() == epoch
                        && measured.current_top_block(id, &node)
                    {
                        report_frame(&measured, bounds.frame);
                    }
                });
            });
        }
    }
    let wrapper = wrapper
        .on_layout(move |b: &Bounds<Points>| {
            report_frame(&layout_rv, *b);
            if let Some((_, size)) = slotted
                && size.get_untracked() != b.size
            {
                size.set(b.size);
            }
        })
        .app_class(move || {
            let it = item.get();
            let (selected, focused) = active.get();
            let decorations = marks.get().map_or_else(Vec::new, |marks| {
                marks.node.iter().filter_map(class_of).collect()
            });
            props.classes.with(|c| {
                let mut list = parts::node_classes(c, &it.node);
                if it.parent == DOC
                    && it.node.ty().name() == "paragraph"
                    && !it.context.image_paragraph
                    && let Some(class) = c
                        .block_contexts
                        .as_ref()
                        .and_then(|m| m.get("documentParagraph"))
                {
                    list.push(class.clone());
                }
                it.context.extend_classes(c, &mut list);
                if matches!(it.node.ty().name(), "listItem" | "taskItem")
                    && let Some(items) = &c.loose_list_items
                {
                    class_rv.doc_rev.get();
                    if let Some(pos) = class_rv
                        .block_pos(it.id)
                        .and_then(|p| u32::try_from(p).ok())
                        && items.binary_search(&pos).is_ok()
                        && let Some(class) = c
                            .block_contexts
                            .as_ref()
                            .and_then(|m| m.get("afterBlankLine"))
                    {
                        list.push(class.clone());
                    }
                }
                list.extend(decorations);
                if selected && let Some(s) = c.part(Part::SelectedNode) {
                    list.push(s.to_string());
                }
                if focused && let Some(s) = c.part(Part::FocusedNode) {
                    list.push(s.to_string());
                }
                parts::join(list)
            })
        })
        .inline_style(move || {
            let it = item.get();
            let (selected, focused) = active.get();
            props.styles.with(|s| {
                let mut list = parts::node_styles(s, &it.node);
                if selected && let Some(style) = s.part(Part::SelectedNode) {
                    list.push(style.clone());
                }
                if focused && let Some(style) = s.part(Part::FocusedNode) {
                    list.push(style.clone());
                }
                parts::merge(&list)
            })
        });
    // A list's item carries its marker, placed in the indent before it;
    // a terminal's goes in flow before the content instead, as TextView
    // sets its markers, since its Cells round the indent down.
    let marked = first.marked;
    let wrapper = match marked {
        true if terminal => wrapper.flex_row().child(marker(rv.clone(), item, true)),
        true => wrapper.relative().child(marker(rv.clone(), item, false)),
        false => wrapper,
    };
    let wrapper = if rv.props.block_drag_handles.get_untracked()
        && is_desktop()
        && !terminal
        && super::block_handles::kind(&first.node).is_some()
        && !(rv.props.markdown_table_layout.get_untracked()
            && table_role(first.node.ty()) == Some(TableRole::Table))
        && rv.offers_block_handle(id)
    {
        let hovered = rv.block_hover;
        let depth = rv
            .tree
            .borrow()
            .pos(id)
            .and_then(|p| rv.session.state().doc().resolve(p).ok())
            .map_or(0, |p| p.depth);
        let leave = move || {
            if hovered.with_untracked(|hits| hits.iter().any(|(_, hit)| *hit == id)) {
                hovered.update(|hits| hits.retain(|(_, hit)| *hit != id));
            }
        };
        cleanup(leave);
        wrapper
            .relative()
            .pl(px(20.0))
            // An unmeasured image or the default horizontal rule can have zero
            // height. Give its hover target the height of the grip itself.
            .style_when(
                move || super::block_handles::needs_grip_height(&item.get().node),
                |s| s.min_h(px(20.0)),
            )
            .on_mouse_enter(move |_: &MouseEvent| {
                if !hovered.with_untracked(|hits| hits.iter().any(|(_, hit)| *hit == id)) {
                    hovered.update(|hits| hits.push((depth, id)));
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| leave())
            .child(super::block_handles::grip(rv.clone(), item, id))
    } else {
        wrapper
    };
    let wrapper = if rv.props.outline_folding.get_untracked()
        && !rv.props.leading_block_gutter.get_untracked()
        && matches!(first.node.ty().name(), "heading" | "listItem" | "taskItem")
    {
        let info = rv.clone();
        let folded = computed(move || {
            info.doc_rev.get();
            info.fold_button(id)
        });
        let click = rv.clone();
        wrapper
            .relative()
            .pr(move || px(if folded.get().is_some() { 20.0 } else { 0.0 }))
            .child(when(
                move || folded.get().is_some(),
                move || {
                    let click = click.clone();
                    view()
                        .absolute()
                        .top(px(0.))
                        .right(px(0.))
                        .w(px(20.))
                        .h(px(20.))
                        .items_center()
                        .justify_center()
                        .cursor(Cursor::Pointer)
                        .role(AccessibilityRole::Button)
                        .label(move || {
                            super::folding::control_label(
                                &item.get().node,
                                folded.get() == Some(true),
                            )
                        })
                        .accessibility_state(move || AccessibilityState {
                            expanded: folded.get().map(|v| !v),
                            ..Default::default()
                        })
                        .on_press(move |_: &()| click.toggle_fold(id))
                        .child(
                            text(move || {
                                SharedString::from(if folded.get() == Some(true) {
                                    "▸"
                                } else {
                                    "▾"
                                })
                            })
                            .pointer_events(PointerEvents::None),
                        )
                },
            ))
    } else {
        wrapper
    };
    // A separate label keeps selection, copy, text layout and caret offsets
    // relative to the original leaf. set_text_frame records its actual x.
    let wrapper = if first.node.ty().name() == "heading" && !terminal {
        let number_rv = rv.clone();
        wrapper
            .style_when(
                move || {
                    props
                        .classes
                        .with(|classes| classes.heading_numbers.is_some())
                },
                |style| style.flex_row(),
            )
            .child(dynamic(move || {
                props.classes.with(|classes| {
                    let numbers = classes.heading_numbers.as_ref()?;
                    number_rv.doc_rev.get();
                    let key = number_rv.block_pos(id)?.to_string();
                    let label = numbers.get(&key)?;
                    Some(
                        text(label.clone())
                            .pointer_events(PointerEvents::None)
                            .number_of_lines(1)
                            .max_w(relative(0.4))
                            .mr(px(6.)),
                    )
                })
            }))
    } else {
        wrapper
    };
    // Tables are grids of their cells (`table.rs`).
    let wrapper = match (table_role(first.node.ty()), &kind) {
        (_, Kind::View(_)) => wrapper,
        (Some(TableRole::Table), _) => table::grid(wrapper, &rv, item),
        (Some(TableRole::Cell | TableRole::HeaderCell), _) => table::cell(wrapper, &rv, item),
        _ => wrapper,
    };
    let task = render_kind(&first.node) == Some("task");
    let content = match kind {
        Kind::View(view) => {
            let slot_in = slotted.map(|(block_ref, size)| (block_ref, size.read_only()));
            Some(node_view_block(rv.clone(), item, view, slot_in).into_element())
        }
        Kind::Text => Some(text_block(rv.clone(), item, id).into_element()),
        Kind::Image => Some(dynamic(move || image_of(&item.get().node)).into_element()),
        Kind::Atom => None,
        // A terminal's quote has a bar of `│` down its left side, as a
        // Markdown source's `>`: the app's one-sided border has no Cell.
        Kind::Container if terminal && dom_tag(&first.node) == Some("blockquote") => {
            Some(crate::terminal::quoted(blocks(rv.clone(), id)).into_element())
        }
        Kind::Container => Some(blocks(rv.clone(), id).into_element()),
    };
    // A task item is a row: its checkbox, then its content (Tiptap's
    // `<label><input></label><div>`), so the checkbox is inside the item
    // and takes presses.
    // The content's holder is not the item's origin: the blocks in it are
    // framed in the holder, so its offset is noted (`Geometry::insets`).
    let inset_rv = rv.clone();
    let holder = move |content: Option<AnyElement>| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .on_layout(move |b: &Bounds<Points>| inset_rv.set_inset(id, b.origin))
            .children(content)
    };
    if task {
        return wrapper
            .flex_row()
            .child(task_checkbox(rv, item))
            .child(holder(content))
            .into_element();
    }
    if marked && terminal {
        return wrapper.child(holder(content)).into_element();
    }
    let block = wrapper.children(content);
    let block = if !terminal && first.node.is_textblock() {
        block.child(dynamic(move || {
            if !props.editable.get() {
                return None;
            }
            let height = item.with(|item| standalone_action_space(&item.node))?;
            Some(
                view()
                    .h(height)
                    .flex_shrink_0()
                    .pointer_events(PointerEvents::None)
                    .accessible(false),
            )
        }))
    } else {
        block
    };
    if let Some(frame) = scroll_frame {
        let layout_rv = rv.clone();
        let geo = rv.geo.clone();
        let handle = element_ref();
        geo.borrow_mut().table_scroll_handles.insert(id, handle);
        cleanup(move || {
            let mut geo = geo.borrow_mut();
            geo.table_scroll.remove(&id);
            geo.table_scroll_handles.remove(&id);
        });
        return scroll()
            .element_ref(&handle)
            .horizontal()
            .w_full()
            .flex_shrink_0()
            .keyboard_taps(KeyboardTaps::Always)
            .test_id("rich-editor-table-scroll")
            .on_layout(move |b: &Bounds<Points>| {
                frame.update(|parts| parts.0 = *b);
                update_scrolled_table(&layout_rv, id, parent, frame);
            })
            .on_scroll(move |e: &ScrollEvent| {
                if frame.with_untracked(|parts| parts.2 == e.offset.x) {
                    return;
                }
                frame.update(|parts| parts.2 = e.offset.x);
                update_scrolled_table(&rv, id, parent, frame);
                rv.cx.emit(super::RichEditorEvent::TableScroll);
            })
            .child(block)
            .into_element();
    }
    block.into_element()
}

fn update_scrolled_table(
    rv: &Rv,
    id: u64,
    parent: u64,
    frame: Signal<(Bounds<Points>, Bounds<Points>, Points)>,
) {
    let (viewport, grid, offset) = frame.get_untracked();
    let visible = (offset, viewport.size.width);
    if rv.geo.borrow_mut().table_scroll.insert(id, visible) != Some(visible) {
        rv.table_moved(id, Some(parent));
    }
    let origin = Point::new(
        viewport.origin.x + grid.origin.x - offset,
        viewport.origin.y + grid.origin.y,
    );
    rv.set_frame(id, Some(parent), Bounds::new(origin, grid.size));
}

/// The tag of the element the node's spec renders as (`to_dom`), when it
/// is a fixed one: `blockquote`, `hr`.
fn dom_tag(node: &Node) -> Option<&str> {
    match node.ty().spec().to_dom.as_ref()? {
        DomOutputSpec::Element { tag, .. } => Some(tag),
        _ => None,
    }
}

/// How the view renders a node without a node view: its spec's
/// `extra.render` (`"image"`: an `Image` of its `src`; `"task"`: a task
/// item with a checkbox of its `checked`).
fn render_kind(node: &Node) -> Option<&str> {
    node.ty().spec().extra.get("render")?.as_str()
}

/// An image node's `Image`: its `src` (a URL, a file path or `file:` URL,
/// a `data:` URI, as `Image` takes them), `alt` (what screen readers say)
/// and its `width` and `height` in points. A side it leaves out follows
/// the image's natural size once known ([`image_box`]).
fn image_of(node: &Node) -> AnyElement {
    let attrs = node.attrs();
    let src = attrs
        .get("src")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let number = |key: &str| {
        attrs.get(key).and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                .map(|n| n as f32)
        })
    };
    let (width, height) = (number("width"), number("height"));
    // Its natural size, for the sides it leaves out (an image has no size
    // of its own in layout: one without both sides showed nothing).
    let natural = signal(None::<(f32, f32)>);
    if (width.is_none() || height.is_none()) && !src.is_empty() {
        let src = src.clone();
        spawn(async move {
            if let Ok(size) = image_size(src).await {
                natural.set(Some((size.width.0 as f32, size.height.0 as f32)));
            }
        });
    }
    let mut el = image(src);
    if let Some(alt) = attrs.get("alt").and_then(Value::as_str) {
        el = el.label(alt.to_owned());
    }
    let size = move || image_box(width, height, natural.get());
    el.w(move || px(size().0))
        .h(move || px(size().1))
        .into_element()
}

/// The size an image node shows at, in points: the `width` and `height`
/// it asks for; a side it leaves out from the other and the aspect ratio
/// of its `natural` size; its natural size (a pixel a point, as a browser
/// takes it) when it asks for neither. A side that cannot be known yet is
/// 0.
fn image_box(width: Option<f32>, height: Option<f32>, natural: Option<(f32, f32)>) -> (f32, f32) {
    let natural = natural.filter(|(w, h)| *w > 0.0 && *h > 0.0);
    let aspect = natural.map(|(w, h)| w / h);
    match (width, height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, aspect.map_or(0.0, |a| w / a)),
        (None, Some(h)) => (aspect.map_or(0.0, |a| h * a), h),
        (None, None) => natural.unwrap_or_default(),
    }
}

/// A task item's checkbox, before the item's content: unstyled
/// (`taskCheckbox` part); a press sets the item's `checked` (an
/// `AttrStep`), disabled while the document cannot be edited.
fn task_checkbox(rv: Rv, item: ReadSignal<BlockItem>) -> impl IntoElement {
    let props = rv.props;
    let checked = move || {
        item.get()
            .node
            .attrs()
            .get("checked")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let press_rv = rv.clone();
    // The part is the checkbox's box; the checkbox fills it. The box
    // follows the item's state, so the app's `checked:` classes show it.
    view()
        .project_checked(checked)
        .app_class(move || props.classes.with(|c| c.part(Part::TaskCheckbox).cloned()))
        .inline_style(move || {
            props
                .styles
                .with(|s| s.part(Part::TaskCheckbox).cloned().unwrap_or_default())
        })
        .child(
            crate::checkbox()
                .checked(checked)
                .disabled(move || !props.editable.get())
                .on_change(move |next: &bool| {
                    if let Some(pos) = press_rv.block_pos(item.get_untracked().id) {
                        press_rv.set_checked(pos, *next);
                    }
                })
                .size_full(),
        )
}

/// What marks the children of a node whose spec's `extra.listMarker` is
/// `"bullet"` or `"ordered"`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMarker {
    Bullet,
    Ordered,
}

/// The walk already has the true parent. Resolving every unmarked
/// child from the root would rescan all preceding table rows.
pub(super) fn marks_children(parent: &Node) -> bool {
    marker_kind(parent).is_some()
}

fn marker_kind(node: &Node) -> Option<ListMarker> {
    match node.ty().spec().extra.get("listMarker")?.as_str()? {
        "bullet" => Some(ListMarker::Bullet),
        "ordered" => Some(ListMarker::Ordered),
        _ => None,
    }
}

/// The text of `it`'s marker: a bullet by its depth among bulleted lists
/// (disc, circle, square, around again deeper), or its number from
/// the list's start (`extra.listMarkerStart` names that attribute,
/// `order` by default; 1., a., i. by depth). In a terminal the number is
/// right-aligned to the list's widest and a space follows the marker, so
/// the items' content lines up after it.
fn marker_text(rv: &Rv, it: &BlockItem, terminal: bool) -> Option<String> {
    let pos = rv.block_pos(it.id)?;
    let state = rv.st.borrow();
    let at = state.doc().resolve(pos).ok()?;
    let list = at.parent();
    match marker_kind(list)? {
        ListMarker::Ordered => {
            let mut path = Vec::new();
            for d in 0..=at.depth {
                let parent = at.node(d);
                if marker_kind(parent) != Some(ListMarker::Ordered) {
                    continue;
                }
                let attr = parent
                    .ty()
                    .spec()
                    .extra
                    .get("listMarkerStart")
                    .and_then(Value::as_str)
                    .unwrap_or("start");
                let start = parent
                    .attrs()
                    .get(attr)
                    .and_then(Value::as_i64)
                    .unwrap_or(1);
                path.push(start.saturating_add(at.index(d) as i64));
            }
            let n = path.pop()?;
            let start = n.saturating_sub(at.index(at.depth) as i64);
            let mode = rv.props.classes.with(|c| c.ordered_list_style.clone());
            let label = numbered_marker(mode.as_deref(), &path, n);
            if !terminal {
                return Some(label);
            }
            let widest = (0..list.child_count() as i64)
                .map(|i| {
                    numbered_marker(mode.as_deref(), &path, start.saturating_add(i))
                        .chars()
                        .count()
                })
                .max()
                .unwrap_or(0);
            Some(format!("{label:>widest$} "))
        }
        ListMarker::Bullet => {
            let depth = (0..at.depth)
                .filter(|&d| marker_kind(at.node(d)) == Some(ListMarker::Bullet))
                .count();
            // Disc, circle, square, and around again deeper down.
            let bullet = ["•", "◦", "▪"][depth % 3];
            Some(if terminal {
                format!("{bullet} ")
            } else {
                bullet.to_owned()
            })
        }
    }
}

fn numbered_marker(mode: Option<&str>, parents: &[i64], n: i64) -> String {
    match mode {
        Some("numeric") => format!("{n}."),
        Some("path") => format!(
            "{}.",
            parents
                .iter()
                .chain(std::iter::once(&n))
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join("-")
        ),
        _ => format!("{}.", ordered_label(parents.len(), n)),
    }
}

/// Item `n`'s number in an ordered list `depth` ordered lists deep: 1,
/// then a, then i, and around again.
fn ordered_label(depth: usize, n: i64) -> String {
    match (depth % 3, n) {
        (1, 1..) => alpha(n as u64),
        (2, 1..) => roman(n as u64),
        _ => n.to_string(),
    }
}

/// `n` in lower-case letters: a … z, aa, ab, ….
fn alpha(mut n: u64) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// `n` in lower-case Roman numerals.
fn roman(mut n: u64) -> String {
    const DIGITS: [(u64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, digits) in DIGITS {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

/// A list item's marker: in the indent before its content, its end
/// against it, as a browser places it (the app's classes give the item
/// its indent); in a `terminal`, in flow before the content, where Cells
/// would round the indent below a number's width. The view draws it; the
/// document has no marker.
fn marker(rv: Rv, item: ReadSignal<BlockItem>, terminal: bool) -> impl IntoElement {
    let marks = rv.watch_marks(item.get_untracked().id);
    dynamic(move || {
        rv.doc_rev.get();
        let it = item.get();
        // A node decoration can spell the marker out.
        let marks = marks.get();
        let attr = |key| marks.as_ref().and_then(|marks| marks.attr(key));
        let spelled = attr("data-marker");
        let ink = spelled.as_ref().and(attr("data-marker-class"));
        let label = match spelled {
            Some(label) => label,
            None => marker_text(&rv, &it, terminal)?,
        };
        // The first line's typography (and the space above it), so the
        // marker sits on that line's baseline as a browser's does; the
        // marker's part comes after it.
        let first = it.node.first_child().cloned();
        let props = rv.props;
        let typography = move || {
            props.classes.with(|c| {
                let mut list: Vec<String> = first
                    .as_ref()
                    .map(|n| parts::node_classes(c, n))
                    .unwrap_or_default()
                    .iter()
                    .flat_map(|class| class.split_whitespace())
                    .filter(|t| first_line_class(t))
                    .map(str::to_owned)
                    .collect();
                list.extend(c.part(Part::ListMarker).cloned().map(|s| s.to_string()));
                list.extend(ink.clone());
                parts::join(list)
            })
        };
        let width = (label.chars().count() as f32 * 12. + 8.).max(32.);
        let marker = text(label).app_class(typography);
        // A terminal's is in flow before the content, its own spaces
        // aligning it (`marker_text`).
        let marker = match terminal {
            true => marker.flex_none(),
            false => marker
                .absolute()
                .top(px(0.0))
                .right(relative(1.0))
                // A box wide enough for numbers, the marker at its end, as
                // TextView places its markers.
                .w(px(width))
                .pe(px(6.0))
                .text_right(),
        };
        Some(
            marker
                .pointer_events(PointerEvents::None)
                .inline_style(move || {
                    props
                        .styles
                        .with(|s| s.part(Part::ListMarker).cloned().unwrap_or_default())
                }),
        )
    })
}

/// Whether a class of an item's first block sets how its first line sits:
/// its font, size, line height and the space above it (not its box: a code
/// block's background stays its own).
fn first_line_class(class: &str) -> bool {
    let utility = class.rsplit(':').next().unwrap_or(class);
    [
        "text-",
        "leading-",
        "font-",
        "tracking-",
        "pt-",
        "py-",
        "p-",
        "mt-",
        "my-",
    ]
    .iter()
    .any(|p| utility.starts_with(p))
        && !matches!(
            utility,
            "text-left" | "text-center" | "text-right" | "text-justify" | "text-start" | "text-end"
        )
        || matches!(utility, "italic" | "not-italic")
}

/// What a node decoration draws in front of a textblock, outside of its text:
/// a bar for its whole height (`data-bar`, a class) and a label on the first
/// line (`data-label`). The text does not move, and pointers pass through.
fn hanging(marks: ReadSignal<Option<Rc<BlockMarks>>>) -> impl IntoElement {
    dynamic(move || {
        let marks = marks.get()?;
        let bar = marks.attr("data-bar")?;
        let label = marks.attr("data-label");
        let class = marks.attr("data-label-class");
        // How far the bar is from the text, or from the label.
        let gap = marks
            .attr("data-bar-gap")
            .and_then(|gap| gap.parse().ok())
            .unwrap_or(5.0);
        Some(
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .right(relative(1.0))
                .flex_row()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .w(px(2.0))
                        .mr(px(gap))
                        .flex_none()
                        .app_class(Some(SharedString::from(bar))),
                )
                .when_some(label, |row, label| {
                    row.child(
                        text(label)
                            .flex_none()
                            .pe(px(6.0))
                            .app_class(class.map(SharedString::from)),
                    )
                }),
        )
    })
}

/// What the app draws below a textblock's text (`data-footer`). It takes room
/// in the block. Pointers pass through to the text.
fn footer(rv: Rv, marks: ReadSignal<Option<Rc<BlockMarks>>>) -> impl IntoElement {
    let session = rv.session.clone();
    // Views stay as long as the value does, whatever is typed.
    let value = computed(move || marks.get()?.attr("data-footer"));
    dynamic(move || {
        let value = value.get()?;
        let draw = session.block_footer()?;
        Some(
            view()
                .pointer_events(PointerEvents::None)
                .child(draw(&value)),
        )
    })
}

fn class_of(attrs: &std::collections::BTreeMap<String, Value>) -> Option<String> {
    attrs
        .get("class")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq)]
struct DecorationLink {
    href: SharedString,
    title: Option<SharedString>,
    label: Option<SharedString>,
}

impl DecorationLink {
    fn from_attrs(attrs: &std::collections::BTreeMap<String, Value>) -> Option<Self> {
        let attr = |key| {
            attrs
                .get(key)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(|value| SharedString::from(value.to_owned()))
        };
        Some(Self {
            href: attr("data-link-href")?,
            title: attr("data-link-title"),
            label: attr("aria-label"),
        })
    }
}

struct InlineStyle {
    range: Range<usize>,
    class: Option<String>,
    link: Option<DecorationLink>,
    /// `data-draw`: a character shown in place of each one in the range.
    draw: Option<String>,
}

/// A piece of a textblock's text.
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    /// Text with its marks and its inline decorations' classes.
    Text {
        text: String,
        marks: Vec<Mark>,
        classes: Vec<String>,
        link: Option<DecorationLink>,
    },
    /// An inline leaf node at `offset` of the content, drawn as `text`
    /// where it has one ([`Rv::leaf_text`]).
    Leaf {
        node: Node,
        offset: usize,
        text: Option<String>,
    },
    /// A widget decoration: its `class`, and the `text` it shows.
    Widget {
        class: Option<String>,
        text: Option<String>,
    },
    /// What an input method is composing at the caret, before the
    /// document holds it: drawn in the line, in its block's typography.
    Composition { text: String },
    /// What keeps an empty textblock a line high.
    Filler,
}

/// A textblock's content as pieces, and the map of its positions.
#[derive(Debug, Clone, PartialEq, Default)]
struct Inline {
    pieces: Vec<Piece>,
    map: InlineMap,
}

/// The pieces of textblock `node` whose content starts at `start`, under
/// `decorations`, with `composition` (its position and text) where it is
/// in the block; `leaf_text` is the text an inline leaf is drawn as.
fn inline_of(
    node: &Node,
    start: usize,
    decorations: &[Decoration],
    composition: Option<(usize, &str)>,
    leaf_text: impl Fn(&Node) -> Option<String>,
) -> Inline {
    let size = node.content().size();
    let end = start + size;
    // Where inline decorations start and end, and widgets sit.
    let mut cuts: Vec<usize> = Vec::new();
    let mut inline = Vec::new();
    // A widget's class and text, or the composition's text.
    type Shown = Result<(Option<String>, Option<String>), String>;
    let mut widgets: Vec<(usize, i32, Shown)> = Vec::new();
    for d in decorations {
        match &d.kind {
            DecorationKind::Inline { attrs, .. }
                if d.from < end && d.to > start && d.from < d.to =>
            {
                let (a, b) = (d.from.max(start) - start, d.to.min(end) - start);
                cuts.extend([a, b]);
                inline.push(InlineStyle {
                    range: a..b,
                    class: class_of(attrs),
                    link: DecorationLink::from_attrs(attrs),
                    draw: attrs
                        .get("data-draw")
                        .and_then(Value::as_str)
                        .filter(|text| utf16_len(text) == 1)
                        .map(str::to_owned),
                });
            }
            DecorationKind::Widget { side, .. } if d.from >= start && d.from <= end => {
                let at = d.from - start;
                cuts.push(at);
                let spec = |key| d.spec.get(key).and_then(Value::as_str).map(str::to_owned);
                let text = spec("text").filter(|text| !text.is_empty());
                widgets.push((at, *side, Ok((spec("class"), text))));
            }
            _ => {}
        }
    }
    // After the caret's position, so the caret (and the input method's
    // candidates at it) stays at the composition's start.
    if let Some((pos, text)) = composition
        && pos >= start
        && pos <= end
        && !text.is_empty()
    {
        cuts.push(pos - start);
        widgets.push((pos - start, i32::MAX, Err(text.to_owned())));
    }
    crate::sort::sort_by_key(&mut widgets, |w| (w.0, w.1));
    let mut out = Inline::default();
    let mut text_at = 0u32;
    let mut emitted = 0usize;
    let mut emit_widgets = |out: &mut Inline, text_at: &mut u32, upto: usize, inclusive: bool| {
        while emitted < widgets.len()
            && (widgets[emitted].0 < upto || (inclusive && widgets[emitted].0 == upto))
        {
            let (at, side, kind) = widgets[emitted].clone();
            let len = match &kind {
                Ok((_, None)) => 1,
                Ok((_, Some(text))) | Err(text) => utf16_len(text) as u32,
            };
            out.pieces.push(match kind {
                Ok((class, text)) => Piece::Widget { class, text },
                Err(text) => Piece::Composition { text },
            });
            out.map.runs.push(Run {
                doc: at,
                doc_len: 0,
                text: *text_at,
                text_len: len,
                side,
            });
            *text_at += len;
            emitted += 1;
        }
    };
    let mut offset = 0usize;
    for child in node.content().iter() {
        let len = child.node_size();
        match child.text() {
            Some(text) => {
                // Split at the cuts inside it.
                let mut points: Vec<usize> = cuts
                    .iter()
                    .copied()
                    .filter(|c| *c > offset && *c < offset + len)
                    .collect();
                points.sort_unstable();
                points.dedup();
                let mut from = offset;
                // The text that is left, and where it begins. To count from the
                // start for each piece takes the square of a long text.
                let (mut rest, mut rest_at) = (text, offset);
                for to in points.into_iter().chain([offset + len]) {
                    emit_widgets(&mut out, &mut text_at, from, true);
                    let (piece, behind) = rest.split_at(utf16_to_byte(rest, to - rest_at));
                    rest_at += utf16_len(piece);
                    rest = behind;
                    let piece = piece.to_owned();
                    let mut covering = inline
                        .iter()
                        .filter(|style| style.range.start <= from && style.range.end >= to);
                    let classes = covering
                        .clone()
                        .filter_map(|style| style.class.clone())
                        .collect();
                    let link = covering.find_map(|style| {
                        let mut link = style.link.clone()?;
                        // A URL can cross styled pieces. Announce it only at
                        // the start while each visible piece remains hoverable.
                        if from != style.range.start {
                            link.label = None;
                        }
                        Some(link)
                    });
                    let n = (to - from) as u32;
                    let drawn = inline
                        .iter()
                        .filter(|style| style.range.start <= from && style.range.end >= to)
                        .find_map(|style| style.draw.as_deref());
                    let piece = drawn.map_or(piece, |text| text.repeat(to - from));
                    out.map.runs.push(Run {
                        doc: from,
                        doc_len: to - from,
                        text: text_at,
                        text_len: n,
                        side: 0,
                    });
                    text_at += n;
                    out.pieces.push(Piece::Text {
                        text: piece,
                        marks: child.marks().to_vec(),
                        classes,
                        link,
                    });
                    from = to;
                }
            }
            None => {
                emit_widgets(&mut out, &mut text_at, offset, true);
                let text = leaf_text(child);
                let units = text.as_deref().map_or(len, utf16_len) as u32;
                out.map.runs.push(Run {
                    doc: offset,
                    doc_len: len,
                    text: text_at,
                    text_len: units,
                    side: 0,
                });
                text_at += units;
                out.pieces.push(Piece::Leaf {
                    node: child.clone(),
                    offset,
                    text,
                });
            }
        }
        offset += len;
    }
    emit_widgets(&mut out, &mut text_at, size, true);
    if text_at == 0 {
        out.pieces.push(Piece::Filler);
        out.map.runs.push(Run {
            doc: 0,
            doc_len: 0,
            text: 0,
            text_len: 1,
            side: -1,
        });
        text_at = 1;
    }
    out.map.size = size;
    out.map.len = text_at;
    out
}

fn selected_heading_ink(
    node: &Node,
    highlighted: bool,
    resolve: impl FnOnce(&str) -> Option<AdaptiveColor>,
) -> Option<AdaptiveColor> {
    if !highlighted || node.ty().name() != "heading" {
        return None;
    }
    let level = node.attrs().get("level")?.as_u64()?;
    resolve(&format!("rich-selected-h{level}"))
}

/// A textblock's text, its lines and frame reported to the geometry
/// (`owner`: the box its frame is in).
fn text_block(rv: Rv, item: ReadSignal<BlockItem>, owner: u64) -> AnyElement {
    let block = item.get_untracked();
    let id = block.id;
    let code_scroller = rv.props.code_block_horizontal_scroll.get_untracked()
        && !crate::terminal::is_terminal()
        && block.node.ty().name() == "codeBlock";
    let probe = crate::synthetic_rows::OBSERVER.get().map(|observe| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1 << 63);
        (NEXT.fetch_add(1, Ordering::Relaxed), *observe)
    });
    let inline_rv = rv.clone();
    let marks = rv.watch_marks(id);
    let content = computed(move || {
        let own = marks.get();
        let it = item.get();
        if let Some((token, observe)) = probe {
            let state = inline_rv.st.borrow();
            let sel = state.selection();
            let location = inline_rv.block_pos(id).and_then(|before| {
                let caret = sel.head().checked_sub(before + 1)?;
                if !sel.empty() || caret > it.node.content().size() {
                    return None;
                }
                let pos = sel.resolved_head();
                Some(crate::synthetic_rows::Location::Rich {
                    block: pos.index(0),
                    cell: (pos.depth >= 3).then(|| (pos.index(1), pos.index(2))),
                    caret,
                })
            });
            observe(token, location);
        }
        let composition = inline_rv.composition.get();
        // Only a composition is at a place of the document. The decorations
        // of a block count from its own start.
        let (start, decorations) = if composition.is_some() {
            inline_rv.deco_rev.get();
            inline_rv.doc_rev.get();
            let start = inline_rv.block_pos(id).unwrap_or(0) + 1;
            let end = start + it.node.content().size();
            (start, inline_rv.decorations_in(start, end))
        } else {
            (1, own.map_or_else(Vec::new, |own| own.text.clone()))
        };
        let head = composition
            .as_ref()
            .map(|_| inline_rv.st.borrow().selection().head());
        let inline = inline_of(
            &it.node,
            start,
            &decorations,
            head.zip(composition.as_deref()),
            |n| inline_rv.leaf_text(n),
        );
        if let Some(geo) = inline_rv.geo.borrow_mut().texts.get_mut(&id) {
            geo.map = inline.map.clone();
        }
        inline
    });
    let ph_rv = rv.clone();
    let placeholder = computed(move || {
        let it = item.get();
        placeholder_text(&ph_rv, &it)
    });
    let sel_rv = rv.clone();
    let leaf_rv = rv.clone();
    let make_text = move || {
        let (lines_rv, spans_rv) = (leaf_rv.clone(), leaf_rv.clone());
        // The text's box: its selection boxes, then the text over them.
        let mut leaf = text("");
        if let Some((token, _)) = probe {
            leaf = leaf.native_id(&format!("{}{token}", crate::synthetic_rows::RICH_PREFIX));
        }
        leaf
            // The engine's layout: its lines without the placeholders of
            // spans' padding, so their offsets are the text's, and its own hit
            // testing, caret edges and range boxes.
            .on_text_layout(move |g: &nsh_core::TextGeometry| {
                lines_rv.set_lines(id, g.lines(), g.clone());
            })
            .child(dynamic(move || {
                let inline = content.get();
                let image_card =
                    item.with(|item| RichEditorClasses::is_image_paragraph(&item.node));
                let mut list = spans(&spans_rv, inline.pieces.clone(), id, image_card);
                if inline.pieces == [Piece::Filler]
                    && let Some(label) = placeholder.get()
                {
                    list.push(
                        part(
                            text(label).text_color(move || theme().muted_foreground),
                            &spans_rv,
                            Part::Placeholder,
                        )
                        .into_element(),
                    );
                }
                list
            }))
    };
    let text = if os() == nsh_core::platform::Os::Windows {
        let heading = block.node.ty().name() == "heading";
        let outline = rv.outline;
        let reading = rv.reading_target;
        let destination = computed(move || {
            let navigation = if heading {
                outline.get().filter(|request| request.measure == Some(id))
            } else {
                None
            };
            (
                navigation,
                reading.get().is_some_and(|(_, leaf)| leaf == Some(id)),
            )
        });
        dynamic(move || {
            let (request, measuring) = destination.get();
            if request.is_none() && !measuring {
                return make_text().into_element();
            };
            // An offscreen command creates this text, but Core can reclaim
            // it before flush_text beyond three viewports. Give only this
            // leaf an intrinsic culling scope until the navigation ends.
            // The block, selection, input and outer scroller stay mounted.
            let leaf = element_ref();
            if let Some(request) = request {
                request.leaf.set(Some(leaf));
            } else {
                spawn(async move {
                    next_frame().await;
                    if leaf.node().is_some()
                        && reading
                            .get_untracked()
                            .is_some_and(|(_, target)| target == Some(id))
                    {
                        leaf.command("texziReadingMeasure", Value::Null);
                    }
                });
            }
            scroll()
                .accessible(false)
                .scrollable(false)
                .scrollbar(false)
                .keyboard_taps(KeyboardTaps::Always)
                .flex_shrink_0()
                .child(make_text().element_ref(&leaf))
                .into_element()
        })
    } else {
        make_text().into_element()
    };
    let rects = sel_rv.watch_selection_rects(id);
    let terminal = crate::terminal::is_terminal();
    let body = view()
        .relative()
        .child(selection_rects(sel_rv.clone(), rects))
        .child((!terminal).then(|| hanging(marks)))
        .child(text)
        .child((!terminal).then(|| footer(sel_rv.clone(), marks)))
        .child(dynamic(move || {
            let current = sel_rv.external_outline.get();
            let points = sel_rv.external_points.get();
            if current.is_none() && points.is_empty() {
                return Vec::new();
            }
            sel_rv.layout_rev.get();
            let top = sel_rv.scroll_y.get();
            let bottom = top + sel_rv.viewport.get().height;
            let geo = sel_rv.geo.borrow();
            let viewport = top..bottom;
            let mut strokes = Vec::new();
            if !points.is_empty()
                && let Some((from, to)) = geo.visible_offsets(id, &viewport)
            {
                let start = points.partition_point(|(p, _)| *p < from);
                let end = points.partition_point(|(p, _)| *p <= to);
                for &(p, color) in &points[start..end] {
                    strokes.extend(
                        geo.visible_outline(id, &(p..p), viewport.clone())
                            .into_iter()
                            .map(|b| rect(b).border_1().border_color(color)),
                    );
                }
            }
            if let Some((range, color)) = current {
                strokes.extend(
                    geo.visible_outline(id, &range, viewport)
                        .into_iter()
                        .map(|b| rect(b).border_1().border_color(color)),
                );
            }
            strokes
        }));
    let body = if block.node.ty().name() == "heading" && !crate::terminal::is_terminal() {
        let classes = rv.props.classes;
        // Use the existing highlight geometry, never just the caret or
        // focus. Other themes keep the inherited foreground by default.
        body.style_with(move |style| {
            let highlighted = rects.with(|boxes| !boxes.is_empty());
            let ink = item.with(|it| {
                selected_heading_ink(&it.node, highlighted, |token| theme().color(token))
            });
            match ink {
                Some(ink) => style.text_color(ink),
                None => style,
            }
        })
        .style_when(
            move || classes.with(|classes| classes.heading_numbers.is_some()),
            |style| style.flex_1().min_w(px(0.)),
        )
    } else {
        body
    };
    if code_scroller {
        super::code_scroll::render(rv, id, owner, body).into_element()
    } else {
        body.on_layout(move |bounds: &Bounds<Points>| rv.set_text_frame(id, owner, *bounds))
            .into_element()
    }
}

/// The placeholder of an empty textblock that shows one (Tiptap's
/// placeholder extension: `placeholders` by type, else `placeholder`;
/// while editable, in the anchor's block, at the top level, unless the
/// flags say otherwise). The block an input method composes in shows
/// none: the composition, drawn at the caret before the document holds
/// it, would sit over it (a native input hides its placeholder once it
/// has marked text).
fn placeholder_text(rv: &Rv, it: &BlockItem) -> Option<String> {
    let props = rv.props;
    if !it.node.is_textblock() || it.node.content().size() != 0 {
        return None;
    }
    if props.show_only_when_editable.get() && !props.editable.get() {
        return None;
    }
    let by_type = props
        .placeholders
        .with(|m| m.as_ref().and_then(|m| m.get(it.node.ty().name()).cloned()));
    let general = by_type.is_none();
    let label = by_type.or_else(|| props.placeholder.get().map(|s| s.to_string()))?;
    let include_children = props.include_children.get();
    let only_current = props.show_only_current.get();
    let composing = rv.composition.with(Option::is_some);
    if only_current || composing || !include_children {
        rv.doc_rev.get();
    }
    if only_current || composing {
        rv.sel_rev.get();
    }
    if general {
        rv.doc_rev.get();
    }
    let state = rv.st.borrow();
    // `placeholder` is the empty document's: an empty line in a document
    // with content (text or an inline node) stays blank.
    if general {
        let mut content = false;
        state.doc().descendants(&mut |n, _, _, _| {
            content |= n.is_inline();
            !content
        });
        if content {
            return None;
        }
    }
    let pos = rv.block_pos(it.id)?;
    if !include_children && state.doc().resolve(pos).ok()?.depth != 0 {
        return None;
    }
    let inside = |at: usize| at >= pos && at <= pos + it.node.node_size();
    if only_current && !inside(state.selection().anchor()) {
        return None;
    }
    if composing && inside(state.selection().head()) {
        return None;
    }
    Some(label)
}

/// The spans of textblock `id`'s pieces.
fn spans(rv: &Rv, pieces: Vec<Piece>, id: u64, image_card: bool) -> Vec<AnyElement> {
    let props = rv.props;
    // Inline leaves by their order in the block: a node view's key that
    // typing before it does not change.
    let mut leaves = 0usize;
    pieces
        .into_iter()
        .map(|piece| match piece {
            Piece::Text {
                text: t,
                marks,
                classes,
                link,
            } => {
                if let Some((mark, view)) = marks
                    .iter()
                    .find_map(|m| rv.mark_view(m.ty().name()).map(|v| (m, v)))
                {
                    return view.create(mark, &t);
                }
                let style_marks = marks.clone();
                // The built-in link mark's destination, shown while the
                // pointer rests on it, as `TextView`'s links show theirs (a
                // terminal links the text itself). Hover only: the span
                // takes no presses, so the editor's touches still place the
                // caret, select and open the link (`handleClickLink`). An
                // app's `MarkView` of a mark here renders the piece itself,
                // above, and owns its hint.
                let explicit = link_destination(&marks);
                let label = link.as_ref().and_then(|link| link.label.clone());
                let hint = if crate::terminal::is_terminal() {
                    None
                } else if let Some(DecorationLink { href, title, .. }) = link {
                    Some(
                        link_hint(
                            move || Some(href.clone()),
                            move || title.clone(),
                            HintAt::CompactPointer,
                        )
                        .hint(Duration::from_millis(180)),
                    )
                } else {
                    explicit.map(|(href, title)| {
                        link_hint(
                            move || Some(href.clone()),
                            move || title.clone(),
                            HintAt::Pointer,
                        )
                    })
                };
                text(t)
                    .app_class(move || {
                        props.classes.with(|c| {
                            let mut list: Vec<String> = marks
                                .iter()
                                .flat_map(|m| parts::mark_classes(c, m))
                                .collect();
                            list.extend(classes.iter().cloned());
                            parts::join(list)
                        })
                    })
                    .inline_style(move || {
                        props.styles.with(|s| {
                            let list: Vec<Style> = style_marks
                                .iter()
                                .flat_map(|m| parts::mark_styles(s, m))
                                .collect();
                            parts::merge(&list)
                        })
                    })
                    .when_some(label, |t, label| t.accessible(true).label(label))
                    .when_some(hint, |t, hint| t.child(hint))
                    .into_element()
            }
            Piece::Leaf { node, offset, text } => {
                leaves += 1;
                let key = SharedString::from(format!("i{id}.{leaves}"));
                leaf(rv, node, (id, offset), text, key, image_card && offset == 0)
            }
            Piece::Widget { class, text: None } => view()
                .app_class(class.map(SharedString::from))
                .into_element(),
            Piece::Widget {
                class,
                text: Some(shown),
            } => text(shown)
                .app_class(class.map(SharedString::from))
                .into_element(),
            Piece::Composition { text: t } => {
                part(text(t).underline(), rv, Part::Composition).into_element()
            }
            Piece::Filler => text("\u{200B}").into_element(),
        })
        .collect()
}

/// The destination and title of the built-in link mark (`link`, Tiptap's
/// `Link`) among `marks`, when it has a destination.
fn link_destination(marks: &[Mark]) -> Option<(SharedString, Option<SharedString>)> {
    let link = marks.iter().find(|m| m.ty().name() == "link")?;
    let attr = |name: &str| {
        link.attrs()
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| SharedString::from(s.to_owned()))
    };
    Some((attr("href")?, attr("title")))
}

/// An inline leaf: its one-character text (a line break), its node view,
/// the text it is drawn as (`drawn`, [`Rv::leaf_text`]), else a box of its
/// part. Its position is its textblock's current one plus its offset: an
/// edit in a block before it moves it without drawing it again.
fn leaf(
    rv: &Rv,
    node: Node,
    at: (u64, usize),
    drawn: Option<String>,
    key: SharedString,
    image_card: bool,
) -> AnyElement {
    let props = rv.props;
    let classes_node = node.clone();
    let styled = move |el: View| {
        let style_node = classes_node.clone();
        let class_node = classes_node.clone();
        el.app_class(move || {
            props
                .classes
                .with(|c| parts::join(parts::node_classes(c, &class_node)))
        })
        .inline_style(move || {
            props
                .styles
                .with(|s| parts::merge(&parts::node_styles(s, &style_node)))
        })
    };
    if let Some(view) = rv.node_view(node.ty().name()) {
        let (block_id, offset) = at;
        let live = Rc::new(Cell::new(true));
        let get_pos: Rc<dyn Fn() -> Option<usize>> = {
            let live = live.clone();
            let pos_rv = rv.clone();
            Rc::new(move || {
                live.get()
                    .then(|| Some(pos_rv.block_pos(block_id)? + 1 + offset))?
            })
        };
        let selected = signal(false);
        {
            let rv = rv.clone();
            effect(move || {
                let is_sel = match rv.node_sel_pos.get() {
                    Some(sel_pos) => {
                        rv.doc_rev.get();
                        rv.block_pos(block_id)
                            .is_some_and(|p| p + 1 + offset == sel_pos)
                    }
                    None => false,
                };
                selected.set(is_sel);
            });
        }
        cleanup(move || live.set(false));
        let mut cx = NodeViewCx::new(
            rv.session.clone(),
            get_pos,
            signal(node.clone()).read_only(),
            selected.read_only(),
            signal(Vec::new()).read_only(),
            None,
        )
        .rendered_at(rv.cx.__host(), key, rv.doc_rev.read_only());
        if node.ty().name() == "image" {
            let rv = rv.clone();
            cx.column_width = Some(computed(move || {
                rv.layout_rev.get();
                let viewport = rv.viewport.get().width;
                let geo = rv.geo.borrow();
                geo.texts
                    .get(&block_id)
                    .map_or(viewport, |text| text.frame.size.width.min(viewport))
            }));
        }
        let el = view.create(&cx, &node);
        cleanup(move || view.destroy());
        // DirectWrite sizes the inline wrapper. Its child's style does not
        // participate in the paragraph's attachment alignment.
        return styled(view_box())
            .style_when(
                move || {
                    image_card
                        && !selected.get()
                        && props.classes.with(|c| c.image_paragraph.is_some())
                },
                |style| style.align_middle(),
            )
            .child(el)
            .into_element();
    }
    if render_kind(&node) == Some("image") {
        return styled(view_box()).child(image_of(&node)).into_element();
    }
    // Use one aligned attachment so the caret crosses the whole superscript
    // in one step even when its visible label contains several characters.
    if dom_tag(&node) == Some("sup")
        && let Some(render) = &node.ty().spec().render_text
    {
        let label = render.text(&node);
        return styled(view_box())
            .align_text_top()
            .child(text(label).text_size(relative(0.75)))
            .into_element();
    }
    if let Some(drawn) = drawn {
        let (class_node, style_node) = (node.clone(), node);
        return text(drawn)
            .app_class(move || {
                props
                    .classes
                    .with(|c| parts::join(parts::node_classes(c, &class_node)))
            })
            .inline_style(move || {
                props
                    .styles
                    .with(|s| parts::merge(&parts::node_styles(s, &style_node)))
            })
            .into_element();
    }
    match node.ty().spec().leaf_text.as_deref() {
        Some(t) if utf16_len(t) == 1 => {
            let class_node = node.clone();
            text(t.to_owned())
                .app_class(move || {
                    props
                        .classes
                        .with(|c| parts::join(parts::node_classes(c, &class_node)))
                })
                .into_element()
        }
        _ => styled(view_box()).into_element(),
    }
}

fn view_box() -> View {
    view()
}

/// A node view's element for a block, made again when the view's
/// `update` refuses a new node. `slot_in`: the block's ref and size, for
/// a view with an editable content slot (`slot`).
fn node_view_block(
    rv: Rv,
    item: ReadSignal<BlockItem>,
    view: Arc<dyn NodeView>,
    slot_in: Option<(ElementRef, ReadSignal<Size<Points>>)>,
) -> AnyElement {
    let first = item.get_untracked();
    let id = first.id;
    let node = signal(first.node.clone());
    let active = rv.watch_block(id);
    let selected = signal(active.get_untracked().0);
    let decorations = signal(Vec::<Decoration>::new());
    let generation = signal(0u64);
    let live = Rc::new(Cell::new(true));
    {
        let (rv, view) = (rv.clone(), view.clone());
        effect(move || {
            let it = item.get();
            rv.deco_rev.get();
            let list = if rv.decorations.borrow().is_empty() {
                Vec::new()
            } else {
                rv.doc_rev.get();
                let pos = rv.block_pos(id).unwrap_or(0);
                rv.decorations_in(pos, pos + it.node.node_size())
            };
            let current = node.get_untracked();
            if !it.node.ptr_eq(&current) {
                if !untracked(|| view.update(&it.node, &list)) {
                    generation.update(|g| *g += 1);
                }
                node.set(it.node.clone());
            }
            decorations.set(list);
        });
    }
    {
        effect(move || {
            selected.set(active.get().0);
        });
    }
    {
        let live = live.clone();
        cleanup(move || live.set(false));
    }
    dynamic(move || {
        generation.get();
        let rv = rv.clone();
        let view = view.clone();
        let live = live.clone();
        untracked(move || {
            let current = node.get_untracked();
            let content = slot_in
                .map(|(block, resized)| slot(rv.clone(), item, id, &current, block, resized));
            let pos_rv = rv.clone();
            let get_pos: Rc<dyn Fn() -> Option<usize>> =
                Rc::new(move || live.get().then(|| pos_rv.block_pos(id))?);
            let cx = NodeViewCx::new(
                rv.session.clone(),
                get_pos,
                node.read_only(),
                selected.read_only(),
                decorations.read_only(),
                content,
            )
            .rendered_at(
                rv.cx.__host(),
                SharedString::from(format!("b{id}")),
                rv.doc_rev.read_only(),
            );
            let el = view.create(&cx, &current);
            let destroyed = view.clone();
            cleanup(move || destroyed.destroy());
            el
        })
    })
}

/// The editable content of a node view's node, framed in its block (the
/// view's element is the app's, so the slot is measured there, `block`):
/// a block moved by an edit before it carries its slot along, though the
/// slot's frame in its own parent is unchanged and reports nothing. The
/// slot is measured again when its frame in its parent changes and when
/// the block's size does (`resized`); a move inside the block that changes
/// neither is not seen (`NodeView::editable_content_slot`).
fn slot(
    rv: Rv,
    item: ReadSignal<BlockItem>,
    id: u64,
    node: &Node,
    block: ElementRef,
    resized: ReadSignal<Size<Points>>,
) -> AnyElement {
    let sid = slot_id(id);
    let r = element_ref();
    // Once a tick, however many layouts ask (the slot's and the block's
    // report in the same one), under the slot's owner: the effect's would
    // end the task when it runs again and leave `pending` set.
    let measure = {
        let (rv, owner, pending) = (rv.clone(), Owner::current(), Rc::new(Cell::new(false)));
        move || {
            if pending.replace(true) {
                return;
            }
            let (rv, pending) = (rv.clone(), pending.clone());
            owner.run(|| {
                spawn(async move {
                    pending.set(false);
                    // Both asked before either is awaited: one commit's layout.
                    let (slot, block) = (r.measure(), block.measure());
                    let (Some(slot), Some(block)) = (slot.await, block.await) else {
                        return;
                    };
                    let origin = Point::new(slot.page.x - block.page.x, slot.page.y - block.page.y);
                    rv.set_frame(sid, Some(id), Bounds::new(origin, slot.frame.size));
                })
            });
        }
    };
    {
        // The slot's own first layout measures it; the block's size counts
        // from its next change.
        let (measure, seen) = (measure.clone(), Cell::new(false));
        effect(move || {
            resized.get();
            if seen.replace(true) {
                measure();
            }
        });
    }
    let inner = if node.is_textblock() {
        text_block(rv, item, sid).into_element()
    } else {
        blocks(rv, id)
    };
    view()
        .element_ref(&r)
        .on_layout(move |_: &Bounds<Points>| measure())
        .child(inner)
        .into_element()
}

/// The selection rectangles in a text block's own box. Drawn in
/// the block, under its text and over its background: a block with a
/// background of its own (a code block) would hide boxes drawn under all
/// the blocks.
fn selection_rects(rv: Rv, rects: ReadSignal<Vec<Bounds<Points>>>) -> impl IntoElement {
    dynamic(move || {
        rects
            .get()
            .into_iter()
            .map(|b| {
                part(
                    rect(b).bg(move || theme().selection()),
                    &rv,
                    Part::Selection,
                )
            })
            .collect::<Vec<_>>()
    })
}

/// The gap cursor: a horizontal caret at the gap, blinking as the caret.
fn gap_cursor(rv: Rv) -> impl IntoElement {
    let (blink, focused) = (rv.blink, rv.focused);
    dynamic(move || {
        rv.sel_rev.get();
        rv.layout_rev.get();
        rv.doc_rev.get();
        let pos = {
            let state = rv.st.borrow();
            let sel = state.selection();
            sel.is_gap_cursor().then(|| sel.head())?
        };
        let line = rv.block_edge_rect(pos)?;
        Some(part(
            rect(Bounds::new(
                Point::new(line.origin.x, line.origin.y - px(CARET_WIDTH / 2.0)),
                Size::new(px(GAP_WIDTH), px(CARET_WIDTH)),
            ))
            .bg(move || theme().foreground)
            .opacity(move || {
                if focused.get() && blink.get() {
                    1.0_f32
                } else {
                    0.0
                }
            }),
            &rv,
            Part::GapCursor,
        ))
    })
}

/// The drop cursor, while a drag moves the selection: a caret where the
/// drop lands in text, else a line between the blocks there.
fn drop_cursor(rv: Rv) -> impl IntoElement {
    dynamic(move || {
        let pos = rv.drop_at.get()?;
        rv.layout_rev.get();
        let in_text = {
            let state = rv.st.borrow();
            state
                .doc()
                .resolve(pos)
                .is_ok_and(|r| r.parent().inline_content())
        };
        let b = if in_text {
            let c = rv.geo.borrow().caret_rect(pos, Default::default())?;
            Bounds::new(
                Point::new(c.origin.x - px(CARET_WIDTH / 2.0), c.origin.y),
                Size::new(px(CARET_WIDTH), c.size.height),
            )
        } else {
            let line = rv.block_edge_rect(pos)?;
            Bounds::new(
                Point::new(line.origin.x, line.origin.y - px(CARET_WIDTH / 2.0)),
                Size::new(line.size.width, px(CARET_WIDTH)),
            )
        };
        // Tests find the line mid-drag by its id (`nsh/test`'s `dragAndHold`).
        Some(part(
            rect(b)
                .test_id("rich-editor-drop-cursor")
                .bg(move || theme().foreground),
            &rv,
            Part::DropCursor,
        ))
    })
}

/// The ordinary per-block renderer already covers the primary selection.
/// Additional spans use the same content coordinates and layout revisions.
fn extra_text_ranges(rv: Rv) -> impl IntoElement {
    let (blink, focused) = (rv.blink, rv.focused);
    dynamic(move || {
        rv.sel_rev.get();
        let state = rv.st.borrow();
        let selection = state.selection();
        let mut parts = Vec::new();
        if !selection.draw_text_ranges()
            || !rv.props.editable.get()
            || rv.composition.get().is_some()
        {
            return parts;
        }
        rv.layout_rev.get();
        rv.doc_rev.get();
        let geo = rv.geo.borrow();
        for (i, r) in selection.ranges().iter().enumerate() {
            if r.from.pos == r.to.pos {
                let Some(b) = geo.caret_glyph_rect(r.from.pos, selection.affinity()) else {
                    continue;
                };
                let snap = nsh_core::element::round_to_nearest_pixel;
                let width =
                    snap(px(CARET_WIDTH)).max(px(1.0 / nsh_core::element::pixel_ratio().max(1.0)));
                let bounds = Bounds::new(
                    Point::new(snap(b.origin.x - width * 0.5), snap(b.origin.y)),
                    Size::new(width, snap(b.size.height)),
                );
                parts.push(part(
                    rect(bounds)
                        .test_id("rich-editor-multi-caret")
                        .bg(move || theme().foreground)
                        .opacity(move || {
                            if focused.get() && blink.get() {
                                1.0_f32
                            } else {
                                0.0
                            }
                        }),
                    &rv,
                    Part::Caret,
                ));
            } else if i != 0 {
                for b in geo.range_rects(r.from.pos, r.to.pos) {
                    parts.push(part(
                        rect(b)
                            .test_id("rich-editor-extra-selection")
                            .bg(move || theme().selection()),
                        &rv,
                        Part::Selection,
                    ));
                }
            }
        }
        parts
    })
}

/// The caret, blinking while the editor has the focus.
fn caret(rv: Rv) -> impl IntoElement {
    let (blink, focused) = (rv.blink, rv.focused);
    dynamic(move || {
        rv.sel_rev.get();
        rv.layout_rev.get();
        rv.doc_rev.get();
        if rv.composition.get().is_some() || !rv.props.editable.get() {
            return None;
        }
        let empty_text = {
            let state = rv.st.borrow();
            state.selection().empty() && state.selection().as_text().is_some()
        };
        if !empty_text {
            return None;
        }
        let visible = move || {
            if focused.get() && blink.get() {
                1.0_f32
            } else {
                0.0
            }
        };
        // A terminal shows its own cursor at the sink, which sits on the
        // caret's Cell (`sink`): nothing of the editor's is drawn there.
        if crate::terminal::is_terminal() {
            return None;
        }
        let b = rv.caret_glyph_rect()?;
        if super::code_scroll::selection_viewport(&rv)
            .is_some_and(|clip| b.origin.x < clip.left() || b.origin.x > clip.right())
        {
            return None;
        }
        if let Some(table) =
            crate::rich_editor::tables::find_table(rv.st.borrow().selection().resolved_head())
            && let Some(visible) = rv.session.table_viewport(table.pos)
            && (b.origin.x < visible.origin.x || b.origin.x > visible.origin.x + visible.size.width)
        {
            return None;
        }
        // On whole device pixels: a caret between pixels is drawn smeared
        // over two, wider or narrower as it moves (gpui-kit's fix).
        let snap = nsh_core::element::round_to_nearest_pixel;
        let width = snap(px(CARET_WIDTH)).max(px(1.0 / nsh_core::element::pixel_ratio().max(1.0)));
        Some(part(
            rect(Bounds::new(
                Point::new(snap(b.origin.x - width * 0.5), snap(b.origin.y)),
                Size::new(width, snap(b.size.height)),
            ))
            .test_id("rich-editor-caret")
            .bg(move || theme().foreground)
            .opacity(visible),
            &rv,
            Part::Caret,
        ))
    })
}

/// The native input that takes typed text and input methods, kept at the
/// caret (where the input method's candidates open), invisible. It lies
/// over the scroll view, not in it: the platforms scroll a focused field
/// into view, which the editor does itself for its caret.
fn sink(rv: Rv) -> impl IntoElement {
    let at = {
        let rv = rv.clone();
        computed(move || {
            rv.sel_rev.get();
            rv.layout_rev.get();
            // A selected block atom has no caret: the sink is at its box, or
            // the platform would scroll the page to the editor's top as
            // it focuses the sink.
            let caret = rv
                .caret_rect()
                .or_else(|| rv.node_selection_box())
                .unwrap_or_default();
            let (inset, size) = rv.visible_viewport();
            // At the bottom of the caret's line: input methods open their
            // candidates under the field's line, which would cover the
            // lower part of a taller line (a heading's).
            // A terminal's line is one row: the sink on the caret's own
            // Cell, where the terminal draws its cursor.
            let bottom = match crate::terminal::is_terminal() {
                true => px(0.0),
                false => (caret.size.height - px(SINK_HEIGHT)).max(px(0.0)),
            };
            let y = caret.origin.y + bottom - rv.scroll_y.get();
            let x = super::code_scroll::selection_viewport(&rv).map_or(caret.origin.x, |clip| {
                caret
                    .origin
                    .x
                    .clamp(clip.left(), (clip.right() - px(1.0)).max(clip.left()))
            });
            Point::new(
                x.min(size.width - px(1.0)).max(px(0.0)),
                y.min(inset + size.height - px(1.0)).max(inset),
            )
        })
    };
    let sink_width = {
        let rv = rv.clone();
        computed(move || (rv.viewport.get().width - at.get().x).max(px(1.0)))
    };
    let props = rv.props;
    let (change, composition, key, paste, focus, blur) = (
        rv.clone(),
        rv.clone(),
        rv.clone(),
        rv.clone(),
        rv.clone(),
        rv.clone(),
    );
    let menu = rv.clone();
    let moved = rv.clone();
    let modifier_down = rv.clone();
    let modifier_up = rv.clone();
    let value = rv.sink_value;
    let mut keyboard_input = input();
    if let Some(id) = props.keyboard_input_id.get_untracked() {
        keyboard_input = keyboard_input.test_id(&id);
    }
    keyboard_input
        .element_ref(&rv.input)
        .absolute()
        .left(move || Length::from(at.get().x))
        .top(move || Length::from(at.get().y))
        .w(move || sink_width.get())
        .h(px(SINK_HEIGHT))
        .pointer_events(PointerEvents::None)
        .p_0()
        .border(px(0.0))
        .bg(AdaptiveColor::TRANSPARENT)
        .text_color(AdaptiveColor::TRANSPARENT)
        .caret(false)
        .multiline(true)
        // The app's scroll bars (`Scrollbar.setTheme`) are for what people
        // see: a thumb here would show at the caret once the text it
        // holds overflows.
        .scrollbar(false)
        .auto_focus(props.auto_focus)
        .auto_correct(false)
        .auto_capitalize(AutoCapitalize::None)
        .paste_behavior(PasteBehavior::Report)
        .value(move || value.get())
        .label(move || props.accessibility_label.get().unwrap_or_default())
        // The keyboard is the sink's, so the editor's accessory is too;
        // unset, the empty id (as the label's).
        .input_accessory(move || {
            props
                .input_accessory
                .with(|id| id.as_deref().unwrap_or_default().to_owned())
        })
        .on_change(move |text: &str| change.sink_changed(text))
        .on_selection_change(move |selection: &nsh_core::element::Selection| {
            moved.sink_selection(selection)
        })
        .on_composition_change(move |c: &Composition| {
            composition.composition_changed(c.composing, &c.text)
        })
        .on_key_press(move |k: &str| key.sink_key(k))
        .on_key_down(move |event: &KeyEvent| {
            modifier_down.cancel_completed_click();
            if matches!(event.key.as_ref(), "Control" | "Alt" | "Shift" | "Meta") {
                modifier_down.refresh_link_hover(event.modifiers);
            }
        })
        .on_key_up(move |event: &KeyEvent| {
            modifier_up.cancel_completed_click();
            if matches!(event.key.as_ref(), "Control" | "Alt" | "Shift" | "Meta") {
                modifier_up.refresh_link_hover(event.modifiers);
            }
        })
        .on_paste(move |p: &PasteEvent| paste.paste_event(p))
        // The touch selection's edit menu, which the sink opens.
        .on(EventKind::EditAction, move |p: &EventPayload| {
            menu.edit_action(p)
        })
        .on_focus(move || focus.focus_changed(true))
        .on_blur(move || blur.focus_changed(false))
}

impl Rv {
    /// The text inline leaf `node` is drawn as: its type's `display_text`
    /// or `render_text`, unless its node view, an image or a
    /// one-character `leaf_text` draws it. It stays one position, however
    /// many characters it shows.
    fn leaf_text(&self, node: &Node) -> Option<String> {
        let spec = node.ty().spec();
        if self.node_view(node.ty().name()).is_some()
            || render_kind(node) == Some("image")
            || dom_tag(node) == Some("sup")
            || spec.leaf_text.as_deref().is_some_and(|t| utf16_len(t) == 1)
        {
            return None;
        }
        spec.display_text
            .as_ref()
            .or(spec.render_text.as_ref())
            .map(|render| render.text(node))
            .filter(|t| !t.is_empty())
    }

    /// Refresh the index when document membership changes. Stored frame IDs
    /// are the same stable keys used by the upstream renderer.
    pub(crate) fn sync_block_heights(&self, tree: &super::controller::Tree) {
        let items = tree
            .children
            .get(&DOC)
            .filter(|v| v.len() > WINDOWED_BLOCKS)
            .map(Vec::as_slice)
            .unwrap_or_default();
        self.block_heights
            .borrow_mut()
            .sync(items.iter().map(|it| it.id));
    }

    /// Block (or slot) `id`'s frame in box `parent` (`None`: the content
    /// box).
    pub(crate) fn set_frame(&self, id: u64, parent: Option<u64>, frame: Bounds<Points>) {
        let mut geo = self.geo.borrow_mut();
        if geo.frames.get(&id) == Some(&(parent, frame)) {
            return;
        }
        geo.frames.insert(id, (parent, frame));
        drop(geo);
        self.table_moved(id, parent);
        self.layout_rev.update(|r| *r += 1);
    }

    fn current_top_block(&self, id: u64, node: &Node) -> bool {
        self.block_heights.borrow().index(id).is_some_and(|at| {
            self.tree
                .borrow()
                .children
                .get(&DOC)
                .and_then(|items| items.get(at))
                .is_some_and(|item| item.node.ptr_eq(node))
        })
    }

    /// A mounted top-level row's position serves hit testing. Only its
    /// footprint participates in the height index and changes the spacers.
    fn set_row_frame(&self, id: u64, frame: Bounds<Points>) {
        if self
            .block_heights
            .borrow_mut()
            .measure(id, frame.size.height.0)
        {
            self.block_heights_rev.update(|r| *r += 1);
        }
        if self.geo.borrow_mut().row_origins.insert(id, frame.origin) != Some(frame.origin) {
            self.table_moved(id, Some(DOC));
            self.layout_rev.update(|r| *r += 1);
        }
    }

    /// Where block `id`'s children start in its box (see
    /// `Geometry::insets`).
    fn set_inset(&self, id: u64, origin: Point<Points>) {
        let mut geo = self.geo.borrow_mut();
        if geo.insets.get(&id) == Some(&origin) {
            return;
        }
        geo.insets.insert(id, origin);
        drop(geo);
        self.table_moved(id, None);
        self.layout_rev.update(|r| *r += 1);
    }

    /// Textblock `id`'s text frame, in box `owner`.
    pub(super) fn set_text_frame(&self, id: u64, owner: u64, frame: Bounds<Points>) {
        let mut geo = self.geo.borrow_mut();
        let Some(text) = geo.texts.get_mut(&id) else {
            return;
        };
        if text.frame == frame && text.owner == Some(owner) {
            return;
        }
        text.frame = frame;
        text.owner = Some(owner);
        drop(geo);
        self.refresh_block_selection_rects(id);
        self.layout_rev.update(|r| *r += 1);
    }

    /// Sets the `checked` attribute of the task item at `pos`.
    fn set_checked(&self, pos: usize, checked: bool) {
        if !self.editable() || self.pointer_rests() {
            return;
        }
        let state = self.session.state();
        if state.doc().node_at(pos).is_none() {
            return;
        }
        let mut tr = state.tr();
        if tr
            .set_node_attribute(pos, "checked", Value::Bool(checked))
            .is_ok()
        {
            tr.set_origin(crate::rich_editor::state::TransactionOrigin::User);
            if let Err(e) = self.session.dispatch(tr) {
                log::warn!("RichEditor: a transaction was refused: {e}");
            }
        }
    }

    /// The mark view of type `name`: a plugin's.
    fn mark_view(&self, name: &str) -> Option<Arc<dyn MarkView>> {
        let state = self.st.borrow();
        for plugin in state.plugins() {
            for (n, factory) in plugin.mark_views() {
                if n == name
                    && let Some(view) = factory.downcast_ref::<Arc<dyn MarkView>>()
                {
                    return Some(view.clone());
                }
            }
        }
        None
    }

    /// Textblock `id`'s final layout and lines (`Text::on_text_layout`).
    fn set_lines(&self, id: u64, lines: Vec<nsh_core::TextLine>, geometry: nsh_core::TextGeometry) {
        {
            let mut geo = self.geo.borrow_mut();
            let Some(text) = geo.texts.get_mut(&id) else {
                return;
            };
            text.lines = lines;
            text.geometry = Some(geometry);
        }
        self.refresh_block_selection_rects(id);
        self.layout_rev.update(|r| *r += 1);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rich_editor::extensions::starter;

    #[test]
    fn an_image_takes_the_sides_it_leaves_out_from_its_natural_size() {
        let natural = Some((400.0, 200.0));
        assert_eq!(image_box(Some(30.0), Some(40.0), natural), (30.0, 40.0));
        assert_eq!(image_box(Some(100.0), None, natural), (100.0, 50.0));
        assert_eq!(image_box(None, Some(100.0), natural), (200.0, 100.0));
        assert_eq!(image_box(None, None, natural), (400.0, 200.0));
        // Unknown yet (or never: it failed): what it asks for, else 0.
        assert_eq!(image_box(Some(100.0), None, None), (100.0, 0.0));
        assert_eq!(image_box(None, None, None), (0.0, 0.0));
        assert_eq!(image_box(None, None, Some((0.0, 10.0))), (0.0, 0.0));
    }

    #[test]
    fn selected_heading_ink_requires_a_highlight_and_an_opted_in_theme() {
        let doc = starter::schema()
            .node_from_json(&json!({"type":"doc", "content":[
                {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Heading"}]},
                {"type":"paragraph","content":[{"type":"text","text":"Body"}]}
            ]}))
            .unwrap();
        let ink = AdaptiveColor::rgb(0x111111, 0xeeeeee);
        let theme = |key: &str| (key == "rich-selected-h2").then_some(ink);
        assert_eq!(selected_heading_ink(doc.child(0), true, theme), Some(ink));
        assert_eq!(selected_heading_ink(doc.child(0), false, theme), None);
        assert_eq!(selected_heading_ink(doc.child(0), true, |_| None), None);
        assert_eq!(selected_heading_ink(doc.child(1), true, theme), None);
    }

    #[test]
    fn decorations_split_text_and_widgets_take_a_unit() {
        let schema = starter::schema();
        let doc = schema
            .node_from_json(&json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "hello"}]}
            ]}))
            .unwrap();
        let p = doc.child(0).clone();
        let mut attrs = std::collections::BTreeMap::new();
        attrs.insert("class".into(), json!("hl"));
        let decorations = vec![
            Decoration::inline(2, 4, attrs),
            Decoration::widget(4, "w", -1),
        ];
        let inline = inline_of(&p, 1, &decorations, None, |_| None);
        let texts: Vec<_> = inline
            .pieces
            .iter()
            .map(|p| match p {
                Piece::Text { text, classes, .. } => format!("{text}{classes:?}"),
                Piece::Widget { .. } => "W".into(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["h[]", "el[\"hl\"]", "W", "lo[]"]);
        // Position 4 (offset 3) is after the widget that sticks before it.
        assert_eq!(inline.map.to_text(3), 4);
        assert_eq!(inline.map.len, 6);
    }

    /// Each piece goes on where the last one ended, also if that was inside of
    /// a character of two units.
    #[test]
    fn many_cuts_give_the_same_pieces_as_one_at_a_time() {
        use crate::rich_editor::model::utf16_slice;
        let text = "甲💡a\n💡💡é";
        let doc = starter::schema()
            .node_from_json(&json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": text}]}
            ]}))
            .unwrap();
        let end = utf16_len(text);
        for cuts in 0..1usize << (end - 1) {
            let cuts = (1..end).filter(|at| cuts >> (at - 1) & 1 == 1);
            let cuts: Vec<_> = [0].into_iter().chain(cuts).chain([end]).collect();
            let class = [("class".into(), json!("x"))];
            let marks: Vec<_> = cuts
                .windows(2)
                .step_by(2)
                .map(|cut| Decoration::inline(cut[0] + 1, cut[1] + 1, class.clone().into()))
                .collect();
            let inline = inline_of(doc.child(0), 1, &marks, None, |_| None);
            let pieces = inline.pieces.iter().map(|piece| match piece {
                Piece::Text { text, .. } => text.as_str(),
                other => panic!("{other:?}"),
            });
            let same = cuts.windows(2).map(|cut| utf16_slice(text, cut[0], cut[1]));
            assert!(pieces.eq(same), "{cuts:?}");
        }
    }

    #[test]
    fn decorated_link_hints_follow_utf16_pieces_without_repeating_the_label() {
        let schema = starter::schema();
        let doc = schema
            .node_from_json(&json!({"type":"doc", "content":[
                {"type":"paragraph", "content":[
                    {"type":"text", "text":"甲💡a"},
                    {"type":"text", "text":"bc", "marks":[{"type":"bold"}]},
                    {"type":"text", "text":"，"}
                ]}
            ]}))
            .unwrap();
        let decoration = Decoration::inline(
            4,
            7,
            [
                ("class".into(), json!("link-style")),
                ("data-link-href".into(), json!("https://test.invalid/abc")),
                ("data-link-title".into(), json!("Ctrl + 单击打开")),
                ("aria-label".into(), json!("自动链接：abc")),
            ]
            .into(),
        );
        let inline = inline_of(doc.child(0), 1, &[decoration], None, |_| None);
        let [prefix, first, second, suffix] = inline.pieces.as_slice() else {
            panic!("expected an intact prefix and suffix with two link pieces");
        };
        assert!(matches!(prefix, Piece::Text { link: None, .. }));
        assert!(matches!(suffix, Piece::Text { link: None, .. }));
        let inspect = |piece: &Piece| {
            let Piece::Text {
                link: Some(link),
                classes,
                ..
            } = piece
            else {
                panic!("the link missing from its rendered range");
            };
            assert_eq!(classes, &["link-style"]);
            assert_eq!(link.href, "https://test.invalid/abc");
            assert_eq!(link.title.as_deref(), Some("Ctrl + 单击打开"));
            link.label.clone()
        };
        assert_eq!(inspect(first).as_deref(), Some("自动链接：abc"));
        assert!(inspect(second).is_none());
        assert_eq!(inline.map.len, 7);
    }

    #[test]
    fn an_empty_textblock_has_a_filler() {
        let schema = starter::schema();
        let p = schema
            .node("paragraph", None, Default::default(), vec![])
            .unwrap();
        let inline = inline_of(&p, 1, &[], None, |_| None);
        assert_eq!(inline.pieces, [Piece::Filler]);
        assert_eq!(inline.map.to_text(0), 1);
    }
}

#[cfg(test)]
mod marker_tests {
    use super::{alpha, roman};

    #[test]
    fn nested_numbers_count_in_letters_and_roman_numerals() {
        assert_eq!(alpha(1), "a");
        assert_eq!(alpha(26), "z");
        assert_eq!(alpha(28), "ab");
        assert_eq!(roman(4), "iv");
        assert_eq!(roman(14), "xiv");
    }
}
