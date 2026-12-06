use super::{controller::Rv, geometry::Geometry};
use crate::rich_editor::state::{Affinity, EditorState};
use nsh_core::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Viewport {
    frame: Bounds<Points>,
    offset: Points,
    handle: ElementRef,
}

impl Geometry {
    pub(super) fn code_viewport(&self, id: u64) -> Option<Bounds<Points>> {
        let viewport = self.code_scroll.get(&id)?.frame;
        let origin = self.origin(id)?;
        (viewport.size.width > px(0.0)).then(|| {
            Bounds::new(
                point(origin.x + viewport.origin.x, origin.y + viewport.origin.y),
                viewport.size,
            )
        })
    }
}

pub(super) fn render(rv: Rv, id: u64, owner: u64, body: View) -> impl IntoElement {
    let handle = element_ref();
    let frames = signal((
        Bounds::<Points>::default(),
        Bounds::<Points>::default(),
        px(0.0),
    ));
    let state = rv.clone();
    let report = move || {
        let (viewport, text, offset) = frames.get_untracked();
        let clip = Viewport {
            frame: viewport,
            offset,
            handle,
        };
        let previous = state.geo.borrow_mut().code_scroll.insert(id, clip);
        let viewport_changed = previous.is_none_or(|previous| previous.frame != viewport);
        let local = point(
            viewport.origin.x + text.origin.x - offset,
            viewport.origin.y + text.origin.y,
        );
        state.set_text_frame(id, owner, Bounds::new(local, text.size));
        if viewport_changed {
            state.layout_rev.update(|revision| *revision += 1);
        }
    };
    let scrolled = report.clone();
    let shaped = report.clone();
    let geo = rv.geo;
    cleanup(move || {
        geo.borrow_mut().code_scroll.remove(&id);
    });
    scroll()
        .element_ref(&handle)
        .horizontal()
        .w_full()
        .min_w(px(0.0))
        .flex_shrink_0()
        .keyboard_taps(KeyboardTaps::Always)
        .test_id("rich-editor-code-scroll")
        .on_layout(move |bounds: &Bounds<Points>| {
            frames.update(|frames| frames.0 = *bounds);
            report();
        })
        .on_scroll(move |event: &ScrollEvent| {
            if frames.with_untracked(|frames| frames.2 != event.offset.x) {
                frames.update(|frames| frames.2 = event.offset.x);
                scrolled();
            }
        })
        .child(
            body.min_w(relative(1.0))
                .flex_shrink_0()
                .pr(px(8.0))
                .whitespace_nowrap()
                .on_layout(move |bounds: &Bounds<Points>| {
                    frames.update(|frames| frames.1 = *bounds);
                    shaped();
                }),
        )
}

pub(super) fn selection_viewport(rv: &Rv) -> Option<Bounds<Points>> {
    let head = rv.st.borrow().selection().head();
    let geo = rv.geo.borrow();
    geo.code_viewport(geo.text_at(head)?)
}

pub(super) fn reveal_selection(rv: &Rv, state: &EditorState, caret: Bounds<Points>) {
    let selection = state.selection();
    let geo = rv.geo.borrow();
    let Some(id) = geo.text_at(selection.head()) else {
        return;
    };
    let Some(viewport) = geo.code_viewport(id) else {
        return;
    };
    let Some(scroll) = geo.code_scroll.get(&id).copied() else {
        return;
    };
    let visible = if !selection.empty()
        && geo.text_at(selection.anchor()) == Some(id)
        && let Some(anchor) = geo.caret_rect(selection.anchor(), Affinity::Downstream)
    {
        let both = anchor.union(&caret);
        if both.size.width <= viewport.size.width {
            both
        } else {
            caret
        }
    } else {
        caret
    };
    let delta = if visible.left() < viewport.left() {
        visible.left() - viewport.left()
    } else if visible.right() > viewport.right() {
        visible.right() - viewport.right()
    } else {
        return;
    };
    drop(geo);
    scroll
        .handle
        .scroll_to(point((scroll.offset + delta).max(px(0.0)), px(0.0)), false);
}
