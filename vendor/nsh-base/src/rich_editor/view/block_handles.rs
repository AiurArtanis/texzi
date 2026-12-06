//! The optional paragraph grip uses the editor's existing drop cursor, hit
//! testing and transaction. A cancelled or stale gesture never reorders text.
use nsh_core::{EventKind, EventPayload, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use super::{
    RichEditorBlockMenu, RichEditorEvent,
    controller::{BlockItem, Rv},
};
use crate::rich_editor::{
    model::Node,
    state::{NodeSelection, TextSelection},
};

struct Grab {
    start: Point<Points>,
    doc: Node,
    moving: bool,
}

pub(super) fn grip(rv: Rv, item: ReadSignal<BlockItem>, id: u64) -> impl IntoElement {
    let held = signal(false);
    let owner = rv.clone();
    when(
        move || {
            (held.get()
                || owner.block_hover.with(|hits| {
                    hits.iter()
                        .max_by_key(|(depth, _)| *depth)
                        .is_some_and(|(_, hit)| *hit == id)
                }))
                && owner.watches_editable()
        },
        move || {
            let grab = Rc::new(RefCell::<Option<Grab>>::default());
            let grant = rv.clone();
            let on_grant = grab.clone();
            let mov = rv.clone();
            let on_move = grab.clone();
            let up = rv.clone();
            let on_up = grab.clone();
            let cancel = rv.clone();
            let cleanup_grab = grab.clone();
            cleanup(move || {
                if cleanup_grab.borrow_mut().take().is_some_and(|g| g.moving) {
                    cancel.cancel_handle_drag();
                }
            });
            let stop = rv.clone();
            let menu = rv.clone();
            let dragged = Rc::new(Cell::new(false));
            let press_dragged = dragged.clone();
            let grant_dragged = dragged.clone();
            let move_dragged = dragged.clone();
            let release_dragged = dragged.clone();
            view()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w(px(20.))
                .h(px(20.))
                .items_center()
                .justify_center()
                .cursor(Cursor::Grab)
                .style_when(
                    move || insert_only(&item.get().node),
                    |s| s.cursor(Cursor::Pointer),
                )
                .focusable(false)
                .role(AccessibilityRole::Button)
                .label(move || {
                    if insert_only(&item.get().node) {
                        return SharedString::from("在空段落插入");
                    }
                    let node = item.get().node;
                    let kind = kind(&node).unwrap_or("段落");
                    let first_text = |mut n: &Node| {
                        while !n.is_textblock() {
                            n = n.first_child()?;
                        }
                        Some(
                            n.content()
                                .iter()
                                .filter_map(Node::text)
                                .flat_map(str::chars)
                                .take(32)
                                .collect::<String>(),
                        )
                    };
                    let title = if standalone_image(&node) {
                        node.child(0)
                            .attrs()
                            .get("alt")
                            .and_then(|a| a.as_str())
                            .unwrap_or_default()
                            .chars()
                            .take(32)
                            .collect()
                    } else {
                        first_text(&node).unwrap_or_default()
                    };
                    SharedString::from(if title.is_empty() {
                        format!("拖动{kind}")
                    } else {
                        format!("拖动{kind} · {title}")
                    })
                })
                .on(EventKind::Press, move |p: &EventPayload| {
                    // Semantic activation has no preceding pointer gesture.
                    let page = match p {
                        EventPayload::None => None,
                        EventPayload::Press(e) if e.clicks == 0 => None,
                        EventPayload::Press(e) if !press_dragged.get() => Some(e.page_position),
                        _ => return,
                    };
                    menu.request_block_menu(id, page);
                })
                .claim_touches(TouchClaim::on_start().ask(|r: &ClaimRequest| r.claim()))
                .keep_touches(true)
                .on_responder_grant(move |e: &ResponderEvent| {
                    if !grant.editable() {
                        return;
                    }
                    let Some(origin) = grant.geo.borrow().origin(id) else {
                        return;
                    };
                    grant.note_pointer(
                        Point::new(origin.x + e.location.x, origin.y + e.location.y),
                        e.page,
                    );
                    *on_grant.borrow_mut() = Some(Grab {
                        start: e.page,
                        doc: grant.session.state().doc().clone(),
                        moving: false,
                    });
                    grant_dragged.set(false);
                    held.set(true);
                })
                .on_responder_move(move |e: &ResponderEvent| {
                    let mut slot = on_move.borrow_mut();
                    let Some(g) = slot.as_mut() else { return };
                    if !mov.editable() || !g.doc.ptr_eq(mov.session.state().doc()) {
                        return;
                    }
                    if !g.moving && distance(g.start, e.page) > 2. {
                        move_dragged.set(true);
                        let Some(pos) = mov.tree.borrow().pos(id) else {
                            return;
                        };
                        if !insert_only(&item.get_untracked().node) && mov.offers_block_handle(id) {
                            g.moving = mov.drag_block(pos, g.start);
                        }
                    }
                    if g.moving {
                        mov.drag_to(e.page)
                    }
                })
                .on_responder_release(move |e: &ResponderEvent| {
                    if let Some(g) = on_up.borrow_mut().take() {
                        let current = up.editable() && g.doc.ptr_eq(up.session.state().doc());
                        if !current {
                            release_dragged.set(true);
                        }
                        if g.moving {
                            if current && distance(g.start, e.page) > 10. {
                                up.drag_to(e.page);
                                up.release();
                            } else {
                                up.cancel_handle_drag();
                            }
                        }
                    }
                    held.set(false);
                })
                .on_responder_terminate(move |_: &ResponderEvent| {
                    dragged.set(true);
                    if grab.borrow_mut().take().is_some_and(|g| g.moving) {
                        stop.cancel_handle_drag()
                    }
                    held.set(false);
                })
                .child(text(move || {
                    if insert_only(&item.get().node) {
                        "+"
                    } else {
                        "⠿"
                    }
                }))
        },
    )
}

fn insert_only(n: &Node) -> bool {
    n.ty().name() == "paragraph" && n.content().size() == 0
}
fn standalone_image(n: &Node) -> bool {
    n.ty().name() == "paragraph" && n.child_count() == 1 && n.child(0).ty().name() == "image"
}

pub(super) fn needs_grip_height(n: &Node) -> bool {
    standalone_image(n) || n.ty().name() == "horizontalRule"
}

pub(super) fn kind(n: &Node) -> Option<&'static str> {
    Some(match n.ty().name() {
        "paragraph" if standalone_image(n) => "图片",
        "paragraph" => "段落",
        "heading" => "标题",
        "listItem" => "列表项",
        "taskItem" => "任务项",
        "blockquote" => "引用",
        "codeBlock" => "代码块",
        "table" => "表格",
        "horizontalRule" => "分隔线",
        _ => return None,
    })
}

impl Rv {
    pub(super) fn offers_block_handle(&self, id: u64) -> bool {
        let Some(pos) = self.tree.borrow().pos(id) else {
            return false;
        };
        let state = self.session.state();
        let Ok(at) = state.doc().resolve(pos) else {
            return false;
        };
        let Some(node) = at.node_after() else {
            return false;
        };
        if kind(&node).is_none()
            || (1..=at.depth).any(|d| super::folding::excludes_descendants(&state, at.node(d)))
        {
            return false;
        }
        // A list item's primary paragraph paints its content and has no second grip.
        match at.parent().ty().name() {
            "doc" | "blockquote" => true,
            "bulletList" | "orderedList" | "taskList" => {
                matches!(node.ty().name(), "listItem" | "taskItem")
            }
            _ => false,
        }
    }

    pub(super) fn request_block_menu(&self, id: u64, page: Option<Point<Points>>) {
        if !self.editable() || self.session.composing() {
            return;
        }
        let Some(pos) = self.tree.borrow().pos(id) else {
            return;
        };
        let state = self.session.state();
        let Some(node) = state.doc().node_at(pos) else {
            return;
        };
        if !self.offers_block_handle(id) {
            return;
        }
        let Some(page) = page.or_else(|| self.session.page_node_rect(pos).map(|r| r.origin)) else {
            return;
        };
        let insert_only = insert_only(&node);
        let selection = if insert_only {
            TextSelection::create(state.doc(), pos + 1, None)
        } else {
            NodeSelection::create(state.doc(), pos)
        };
        self.set_pointer_selection(selection.clone(), false);
        let accepted = self.session.state();
        if !accepted.doc().ptr_eq(state.doc()) || accepted.selection() != &selection {
            return;
        }
        let Ok(pos) = u32::try_from(pos) else { return };
        self.cx
            .emit(RichEditorEvent::BlockMenuRequest(RichEditorBlockMenu {
                pos,
                insert_only,
                revision: accepted.revision(),
                page_x: page.x.0,
                page_y: page.y.0,
            }));
    }
}

fn distance(a: Point<Points>, b: Point<Points>) -> f32 {
    (a.x.0 - b.x.0).hypot(a.y.0 - b.y.0)
}
