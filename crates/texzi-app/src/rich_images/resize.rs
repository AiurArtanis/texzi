use crate::rich_owner::image_resize::{self, Gesture};
use nsh_base::rich_editor::view::NodeViewCx;
use nsh_core::prelude::*;
use nsh_core::{AccessibilityRole, Cursor};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy)]
struct Drag {
    gesture: Gesture,
    x: f32,
    width: f32,
}
fn requested(d: Drag, x: f32) -> f32 {
    (d.width + x - d.x)
        .round()
        .clamp(32., crate::rich_projection::image_width::MAX_WIDTH as f32)
}
pub(super) fn frame(
    cx: &NodeViewCx,
    id: Option<u64>,
    width: Signal<(f32, f32)>,
    loaded: Signal<bool>,
    thumbnail: bool,
    preview: Signal<Option<f32>>,
    body: AnyElement,
) -> AnyElement {
    let Some(id) = id else { return body };
    let selected = cx.selected();
    let pos = cx.get_pos();
    let eligibility = pos.clone();
    let drag = Rc::new(Cell::new(None::<Drag>));
    let start = drag.clone();
    let mov = drag.clone();
    let end = drag.clone();
    let measured = signal(0_f32);
    let generation = signal(0_u64);
    let image = element_ref();
    let column = cx.inline_image_column_width();
    view()
        .element_ref(&image)
        .on_layout(move |bounds: &Bounds<Points>| measured.set(bounds.size.width.0))
        .relative()
        .self_start()
        .max_w(relative(1.))
        .min_w(px(0.))
        .w(move || {
            let desired = if thumbnail && !selected.get() {
                28.
            } else {
                preview.get().unwrap_or_else(|| width.get().0)
            };
            column.map_or(px(desired), |limit| px(desired).min(limit.get()))
        })
        .child(body)
        .child(when(
            move || {
                selected.get()
                    && loaded.get()
                    && eligibility().is_some_and(|p| image_resize::width(id, p).is_some())
            },
            move || {
                let start = start.clone();
                let mov = mov.clone();
                let end = end.clone();
                let drag = drag.clone();
                let pos = pos.clone();
                view()
                    .absolute()
                    .right(px(0.))
                    .bottom(px(0.))
                    .w(px(12.))
                    .h(px(12.))
                    .rounded(px(3.))
                    .bg(|| crate::origami::color("chrome-edge"))
                    .cursor(Cursor::NwseResize)
                    .focusable(false)
                    .role(AccessibilityRole::Button)
                    .label("拖动调整图片宽度")
                    .claim_touches(TouchClaim::on_start())
                    .keep_touches(true)
                    .on_responder_grant(move |e: &ResponderEvent| {
                        generation.update(|v| *v = v.wrapping_add(1));
                        let visible = measured.get_untracked();
                        start.set(
                            pos()
                                .filter(|_| visible.is_finite() && visible > 0.)
                                .and_then(|p| image_resize::begin(id, p))
                                .map(|gesture| Drag {
                                    gesture,
                                    x: e.page.x.0,
                                    width: visible,
                                }),
                        );
                    })
                    .on_responder_move(move |e: &ResponderEvent| {
                        if let Some(d) = mov.get() {
                            preview.set(Some(requested(d, e.page.x.0)));
                        }
                    })
                    .on_responder_release(move |e: &ResponderEvent| {
                        let Some(d) = end.take() else { return };
                        if (e.page.x.0 - d.x).abs() < 1. {
                            preview.set(None);
                            return;
                        }
                        // The percentage maximum belongs to this image's live
                        // container. Measure the layout with the final request,
                        // even when the last Move and Release are coalesced.
                        preview.set(Some(requested(d, e.page.x.0)));
                        let ticket = generation.get_untracked();
                        let final_frame = image.measure();
                        spawn(async move {
                            let bounds = final_frame.await;
                            if generation.get_untracked() != ticket {
                                return;
                            }
                            preview.set(None);
                            let Some(bounds) = bounds else { return };
                            let applied = bounds.frame.size.width.0;
                            if applied.is_finite()
                                && applied >= 32.
                                && applied.round() != d.width.round()
                            {
                                d.gesture.finish(applied.round() as u32);
                            }
                        });
                    })
                    .on_responder_terminate(move |_: &ResponderEvent| {
                        generation.update(|v| *v = v.wrapping_add(1));
                        drag.set(None);
                        preview.set(None);
                    })
            },
        ))
        .into_element()
}
