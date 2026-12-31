use super::*;
use camera::Camera;

pub(super) fn button(label: &'static str, action: impl Fn() + 'static) -> impl IntoElement {
    center_action(nsh_base::button())
        .accessibility_label(label)
        .h(px(28.))
        .min_w(px(28.))
        .px(px(7.))
        .rounded(px(6.))
        .bg(|| color("pill-hover"))
        .text_color(|| {
            color(
                if nsh_core::element::tokens().number("workbench-high-contrast") == Some(1.) {
                    "selected-text"
                } else {
                    "ink-1"
                },
            )
        })
        .app_class(CONTROL_STATES)
        .child(text(label).text_size(px(font_size("meta"))))
        .on_press(move |_: &()| action())
}

pub(super) enum Canvas {
    Preview,
    /// In the text, where the picture stands for its source.
    Embedded(Object),
    Fullscreen,
}

/// What a press on a picture in the text does, and what a second one does. Its
/// size has the wheel and controls of its own.
pub(super) struct Object {
    pub(super) select: Box<dyn Fn()>,
    pub(super) open: Box<dyn Fn()>,
}

pub(super) fn source_button(action: impl Fn() + 'static) -> impl IntoElement {
    control("code-block", "viewer.source", true, action)
}

fn control(
    glyph: &'static str,
    key: &'static str,
    caption: bool,
    action: impl Fn() + 'static,
) -> impl IntoElement {
    let label = move || tr(key);
    let button = center_action(nsh_base::button())
        .accessibility_label(move || Some(SharedString::from(label())))
        .flex_row()
        .flex_shrink_0()
        .h(px(28.))
        .gap(px(4.))
        .rounded(px(6.))
        .text_color(|| color("ink-1"))
        .app_class(CONTROL_STATES)
        .child(hints::with_label(
            hints::Group::Controls,
            glyph,
            label,
            "",
            || true,
        ))
        .child(crate::origami_icons::control_glyph(glyph, 14.))
        .on_press(move |_: &()| action());
    if caption {
        button
            .px(px(7.))
            .child(text(label).text_size(px(font_size("meta"))))
    } else {
        button.w(px(28.))
    }
}

pub(super) fn canvas(picture: Picture, fullscreen: impl Fn() + 'static, mode: Canvas) -> View {
    let full = matches!(mode, Canvas::Fullscreen);
    let object = match mode {
        Canvas::Embedded(object) => Some(object),
        _ => None,
    };
    let inline = object.is_some();
    let embedded = inline && nsh_core::element::is_desktop();
    let failed = signal(false);
    let camera = signal(if inline {
        Camera::inline_diagram(picture.natural)
    } else {
        Camera::new(picture.natural)
    });
    let initial = stored(camera.get_untracked());
    let fullscreen = Rc::new(fullscreen);
    let menu = fullscreen.clone();
    let live = Rc::new(Cell::new(true));
    let retire = live.clone();
    cleanup(move || retire.set(false));
    let update = move |event: &ResponderEvent| {
        // Keep normal click jitter out of the camera even when we own the press.
        let delta = event.gesture.delta;
        if embedded && delta.x.0.hypot(delta.y.0) <= 3. && camera.get_untracked() == initial.get() {
            return;
        }
        let mut next = initial.get();
        next.pan([delta.x.0, delta.y.0]);
        camera.set(next);
    };
    let stage = view()
        .test_id("texzi.viewer.stage")
        .when(inline, |v| v.h(px(320.)).flex_shrink_0())
        .when(!inline, |v| v.flex_1())
        .min_w(px(0.))
        .min_h(px(0.))
        .overflow_hidden()
        .relative()
        .accessible(true)
        .label(move || {
            tr(if inline {
                "viewer.diagramHint"
            } else {
                "viewer.hint"
            })
        })
        .bg(|| color("paper-subtle"))
        .on_layout(move |b: &Bounds<Points>| {
            camera.update(|c| c.resize(b.size.width.0, b.size.height.0))
        })
        .on_wheel(move |e: &nsh_core::WheelEvent| {
            let dy = e.delta.points(px(16.)).y.0;
            let anchor = [e.position.x.0, e.position.y.0];
            camera.update(|c| c.zoom_at(Some(anchor), (-dy / 200.).clamp(-1., 1.).exp()));
        })
        .on_context_menu(move |e: &nsh_core::ContextMenuEvent| {
            let act = menu.clone();
            let fit = live.clone();
            let expand = live.clone();
            let at = e.page_position;
            let entries = vec![
                MenuItem::new(tr("viewer.fit")).on_select(move || {
                    if fit.get() {
                        camera.update(Camera::fit)
                    }
                }),
                MenuItem::new(tr(if full { "viewer.exit" } else { "viewer.full" })).on_select(
                    move || {
                        if expand.get() {
                            act()
                        }
                    },
                ),
            ];
            spawn(async move {
                popup_menu_at(entries, at).await;
            });
        })
        .on_press(move |e: &nsh_core::PressEvent| match (&object, e.clicks) {
            (Some(object), 0 | 1) => (object.select)(),
            (Some(object), 2) => (object.open)(),
            (None, 2) => camera.update(Camera::fit),
            _ => {}
        })
        // The enclosing desktop editor keeps a drag it claims at Start.
        // Only presses on the embedded stage must win before it does.
        .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
            if embedded {
                request.claim();
            }
        }))
        .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
            let d = request.event.gesture.delta;
            if d.x.0.hypot(d.y.0) > 3. {
                request.claim()
            }
        }))
        .keep_touches(true)
        .on_responder_grant(move |_: &ResponderEvent| {
            initial.replace(camera.get_untracked());
        })
        .on_responder_move(update)
        .on_responder_release(update)
        .child(
            image(picture.src)
                .on_error(move |_: &str| failed.set(true))
                .absolute()
                .pointer_events(PointerEvents::None)
                .w(move || px(camera.get().size(0)))
                .h(move || px(camera.get().size(1)))
                .left(move || px(camera.get().origin[0]))
                .top(move || px(camera.get().origin[1])),
        )
        .child(when(
            move || failed.get(),
            || {
                view()
                    .absolute()
                    .inset(px(0.))
                    .bg(|| color("paper"))
                    .items_center()
                    .justify_center()
                    .child(text(tr("viewer.bad")).text_color(|| color("ink-2")))
            },
        ));
    let percent = move || format!("{:.1}%", 100. * camera.get().zoom);
    view()
        .when(inline, |v| v.w_full().flex_shrink_0())
        .when(!inline, |v| v.flex_1())
        .min_h(px(0.))
        .min_w(px(0.))
        .bg(|| color("paper"))
        .child(stage)
        .child(
            view()
                .test_id("texzi.viewer.controls")
                .flex_shrink_0()
                .min_w(px(0.))
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .py(px(6.))
                .px(px(8.))
                .border_t(border_width)
                .border_color(divider)
                .child(control("zoom-out", "viewer.zoomOut", false, move || {
                    camera.update(|c| c.zoom_at(None, 0.8))
                }))
                .child(
                    view()
                        .accessible(true)
                        .role(nsh_core::AccessibilityRole::Text)
                        .label(percent)
                        .min_w(px(48.))
                        .items_center()
                        .child(
                            text(percent)
                                .text_size(px(font_size("meta")))
                                .text_color(|| color("ink-2")),
                        ),
                )
                .child(control("zoom-in", "viewer.zoomIn", false, move || {
                    camera.update(|c| c.zoom_at(None, 1.25))
                }))
                .child(control("zoom-reset", "viewer.fit", true, move || {
                    camera.update(Camera::fit)
                }))
                .child(control(
                    if full { "zen-exit" } else { "zen-focus" },
                    if full { "viewer.exit" } else { "viewer.full" },
                    true,
                    move || fullscreen(),
                )),
        )
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::app_shell::reading_column_tests::{inspect, settle_layout};
    use nsh_core::{
        AccessibilityRole, ApproxTextEngine, Core, EventKind, EventPayload, MountItem,
        element::{Environment, ImageSrc, Root},
        platform::Os,
    };
    use std::collections::HashMap;

    thread_local! {
        static EXPANSIONS: Cell<u32> = const { Cell::new(0) };
    }

    #[component]
    fn NarrowDiagram() -> impl IntoElement {
        let picture = Picture {
            src: ImageSrc::rgba(1, 1, vec![255u8; 4]),
            bytes: 4,
            natural: [80., 40.],
        };
        view().size_full().child(canvas(
            picture,
            || EXPANSIONS.set(EXPANSIONS.get() + 1),
            Canvas::Embedded(Object {
                select: Box::new(|| {}),
                open: Box::new(|| {}),
            }),
        ))
    }

    #[test]
    fn narrow_diagram_wraps_controls_below_the_stage_and_reports_zoom() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(180.), px(560.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            dark: true,
            reduce_motion: true,
            ..Default::default()
        });
        core.mount_root(&Root::of::<NarrowDiagram>());
        let mut stage = None;
        let mut controls = None;
        let mut buttons = HashMap::new();
        let mut percent = String::new();
        let mut zoom_label = None;
        let mut picture = None;
        let mut readout = None;
        let mut observe = |item| {
            // The first commit precedes the stage's layout callback. A label-only
            // change on the next commit does not repeat the full ViewProps.
            match &item {
                MountItem::AccessibilityLabel { id, label } if Some(*id) == zoom_label => {
                    percent = label.as_deref().unwrap_or_default().to_owned();
                }
                MountItem::Image {
                    id,
                    source: Some(src),
                    ..
                } if src.data.as_ref().is_some_and(|d| d.rgba().is_some()) => {
                    picture = Some(*id);
                }
                MountItem::Text { id, text, .. } if text.text.ends_with('%') => {
                    readout = Some((*id, text.text.to_string()));
                }
                _ => {}
            }
            if let MountItem::ViewProps { id, props } = item {
                match props.test_id.as_deref() {
                    Some("texzi.viewer.stage") => stage = Some(id),
                    Some("texzi.viewer.controls") => controls = Some(id),
                    _ => {}
                }
                if let Some(label) = props.accessibility.label.as_deref() {
                    if props.accessibility.role == AccessibilityRole::Button {
                        assert!(props.focus_stop(true));
                        buttons.insert(label.to_owned(), id);
                    } else if label.ends_with('%') {
                        zoom_label = Some(id);
                        percent = label.to_owned();
                    }
                }
            }
        };
        settle_layout(&mut core, &mut observe);
        assert_eq!(percent, "125.0%");
        let (text_id, visible) = readout.unwrap();
        assert_eq!(visible, percent);
        let picture = picture.unwrap();
        let initial = core.measure(picture).unwrap().frame;
        assert_eq!(initial.size, Size::new(px(100.), px(50.)));
        assert_eq!(initial.origin, point(px(40.), px(135.)));
        let stage = core.measure(stage.unwrap()).unwrap();
        let bar = core.measure(controls.unwrap()).unwrap();
        assert_eq!(stage.frame.size.height, px(320.));
        assert!(bar.page.y >= stage.page.y + stage.frame.size.height);
        assert!(bar.frame.size.height >= px(56.));
        assert_eq!(buttons.len(), 4);
        for id in buttons.values() {
            let button = core.measure(*id).unwrap();
            assert!(
                button.page.x >= px(0.) && button.page.x + button.frame.size.width <= size.width
            );
            assert!(button.page.y >= bar.page.y);
            assert!(button.page.y + button.frame.size.height <= bar.page.y + bar.frame.size.height);
        }
        let [out, zoom, fit, expand] = inspect(&mut core, || {
            [
                "viewer.zoomOut",
                "viewer.zoomIn",
                "viewer.fit",
                "viewer.full",
            ]
            .map(tr)
        });
        for (name, expected, width) in [
            (out, "100.0%", 80.),
            (zoom, "125.0%", 100.),
            (zoom, "156.2%", 125.),
            (fit, "125.0%", 100.),
        ] {
            assert!(core.component_event(buttons[name], EventKind::Press, &EventPayload::None));
            let mut observed = None;
            let mut visible = None;
            settle_layout(&mut core, |item| match item {
                MountItem::ViewProps { id, props } if Some(id) == zoom_label => {
                    observed = props.accessibility.label.as_deref().map(str::to_owned);
                }
                MountItem::AccessibilityLabel { id, label } if Some(id) == zoom_label => {
                    observed = label.as_deref().map(str::to_owned);
                }
                MountItem::Text { id, text, .. } if id == text_id => {
                    visible = Some(text.text.to_string());
                }
                _ => {}
            });
            assert_eq!(observed.as_deref(), Some(expected));
            assert_eq!(visible.as_deref(), Some(expected));
            assert_eq!(core.measure(picture).unwrap().frame.size.width, px(width));
        }
        assert_eq!(core.measure(picture).unwrap().frame, initial);
        assert_eq!(EXPANSIONS.get(), 0);
        assert!(core.component_event(buttons[expand], EventKind::Press, &EventPayload::None));
        settle_layout(&mut core, |_| {});
        assert_eq!(EXPANSIONS.get(), 1);
    }
}
