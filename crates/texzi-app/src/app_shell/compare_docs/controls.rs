use super::*;
use nsh_core::prelude::view as box_view;

const PAGE: usize = 18;

fn action(key: &'static str, f: impl Fn() + 'static) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .accessibility_label(tr(key))
        .bg(|| color("control-face"))
        .rounded(px(6.))
        .px(px(8.))
        .py(px(5.))
        .child(text(tr(key)))
        .on_press(move |_: &()| f())
}
fn row() -> View {
    box_view().flex_row().items_center().flex_wrap().gap(px(5.))
}

pub(super) fn card(s: Rc<Shell>) -> View {
    let target = s.compare.document();
    let close = s.clone();
    let first = element_ref();
    let focus = first.clone();
    let panel = s.panel;
    spawn(async move {
        let _ = next_frame().await;
        if panel.get_untracked() == PANEL && focus.node().is_some() {
            focus.focus();
        }
    });
    let header = row()
        .child(crate::origami_icons::glyph("compare-docs", 18.))
        .child(text(tr("compare.title")).font_weight(FontWeight::SEMIBOLD))
        .child(
            text(
                target
                    .as_ref()
                    .map(|d| tab_actions::file_list_title(&s, d))
                    .unwrap_or_default(),
            )
            .flex_1()
            .min_w(px(0.))
            .number_of_lines(1),
        )
        .child(action("compare.close", move || close.close_panel()).element_ref(&first));
    let body = s.clone();
    box_view()
        .absolute()
        .top(px(42.))
        .bottom(px(6.))
        .left(px(6.))
        .right(px(6.))
        .z_index(5)
        .role(AccessibilityRole::Dialog)
        .label(tr("compare.title"))
        .window_drag(false)
        .bg(|| color("paper"))
        .p(px(9.))
        .gap(px(7.))
        .rounded(px(10.))
        .overflow_hidden()
        .child(header)
        .child(scroll().flex_1().min_h(px(0.)).child(dynamic(move || {
            let state = &body.compare;
            let mut panel = box_view().w_full().gap(px(8.)).child(sources(body.clone()));
            if state.tabs.get() {
                let mut count = 0;
                for doc in body.docs.get() {
                    if state.document().is_some_and(|d| d.id == doc.id)
                        || !doc.editable_body_ready()
                    {
                        continue;
                    }
                    let label = tab_actions::file_list_title(&body, &doc);
                    let owner = body.clone();
                    let peer = Rc::downgrade(&doc);
                    panel = panel.child(
                        nsh_base::button()
                            .accessibility_label(label.clone())
                            .child(text(label))
                            .on_press(move |_: &()| start(&owner, Request::Peer(peer.clone()))),
                    );
                    count += 1;
                }
                if count == 0 {
                    panel = panel.child(text(tr("compare.empty")));
                }
            } else if let Some(v) = state.result.get() {
                panel = panel.child(results(body.clone(), v));
            } else {
                panel = panel.child(text(tr(state.status.get())));
            }
            panel
        })))
}

fn sources(s: Rc<Shell>) -> View {
    let clip = s.clone();
    let saved = s.clone();
    let tabs = s.clone();
    let files = s.clone();
    let mut actions = row().child(action("compare.clipboard", move || {
        start(&clip, Request::Clipboard)
    }));
    if let Some(doc) = s.compare.document() {
        if doc.path.get().is_some() {
            actions = actions.child(action("compare.saved", move || {
                start(&saved, Request::Saved)
            }));
        }
        if selected(&doc).is_some() || s.compare.selection.get() {
            let select = s.clone();
            actions = actions.child(action(
                if s.compare.selection.get() {
                    "compare.whole"
                } else {
                    "compare.selection"
                },
                move || {
                    select.compare.selection.update(|v| *v = !*v);
                    select.compare.clear_result("compare.choose");
                },
            ));
        }
    }
    actions
        .child(action("compare.tabs", move || {
            tabs.compare.tabs.update(|v| *v = !*v)
        }))
        .child(action("compare.files", move || pick(&files)))
}

fn results(s: Rc<Shell>, v: Rc<ResultView>) -> View {
    let mut container = box_view().gap(px(6.));
    if s.compare.expired.get() {
        let refresh = s.clone();
        let request = v.request.clone();
        container = container.child(
            row()
                .bg(|| color("apricot-soft"))
                .p(px(6.))
                .child(text(tr("compare.stale")).text_color(|| color("warning-fg")))
                .child(action("compare.refresh", move || {
                    start(&refresh, request.clone())
                })),
        );
    }
    let spaces = s.compare.spaces;
    let (index, start) = s.compare.position.get();
    let changes = &v.diff.changes;
    let count = changes.len();
    let visible = v.visible;
    let toggle = s.clone();
    let swap = s.clone();
    let mode = v.clone();
    let sides = v.clone();
    let mut controls = row()
        .child(action(
            if visible {
                "compare.raw"
            } else {
                "compare.visible"
            },
            move || recompute(&toggle, &mode, Reuse::Toggle),
        ))
        .child(action(
            if spaces.get() {
                "compare.hide"
            } else {
                "compare.spaces"
            },
            move || spaces.update(|v| *v = !*v),
        ))
        .child(action("compare.swap", move || {
            recompute(&swap, &sides, Reuse::Swap)
        }));
    if count > 0 {
        let navigate = |key, which: usize| {
            let position = s.compare.position;
            let first = changes[which].start.saturating_sub(2);
            action(key, move || position.set((which, first)))
        };
        controls = controls
            .child(navigate("compare.prev", (index + count - 1) % count))
            .child(text(format!(
                "{} {}/{}",
                tr("compare.changes"),
                index + 1,
                count
            )))
            .child(navigate("compare.next", (index + 1) % count));
    } else {
        controls = controls.child(text(tr("compare.same")));
    }
    let total = v.diff.rows.len();
    let end = (start + PAGE).min(total);
    let position = s.compare.position;
    if start > 0 {
        controls = controls.child(action("compare.up", move || {
            position.set((index, start.saturating_sub(PAGE)))
        }));
    }
    if end < total {
        controls = controls.child(action("compare.down", move || position.set((index, end))));
    }
    let mut labels = box_view().flex_row().gap(px(6.));
    for (i, key) in ["compare.left", "compare.right"].into_iter().enumerate() {
        labels = labels.child(
            box_view()
                .flex_1()
                .min_w(px(0.))
                .child(text(tr(key)).font_weight(FontWeight::SEMIBOLD))
                .child(text(v.pair[i].label.clone()).text_color(secondary_foreground)),
        );
    }
    container = container.child(controls).child(labels);
    for n in start..end {
        let mut line = box_view().flex_row().gap(px(6.));
        let marked = changes.get(index).is_some_and(|span| span.contains(&n));
        let parts = v.diff.parts(n);
        let changed = parts.iter().flatten().any(|(_, changed)| *changed);
        for (i, side) in parts.into_iter().enumerate() {
            let mut content = text("");
            for (part, different) in side {
                let mut display = model::display(&part, spaces.get());
                if different && display.is_empty() {
                    display = "↵".into();
                }
                let mut run = text(display);
                if different {
                    run = run
                        .font_weight(FontWeight::SEMIBOLD)
                        .underline()
                        .bg(move || color(if i == 0 { "apricot-soft" } else { "iris-soft" }));
                }
                content = content.child(run);
            }
            let num = v.diff.rows[n][i]
                .map(|r| (r + 1).to_string())
                .unwrap_or_default();
            let sign = if changed && !num.is_empty() {
                if i == 0 { "−" } else { "+" }
            } else {
                ""
            };
            line = line.child(
                box_view()
                    .flex_1()
                    .min_w(px(0.))
                    .flex_row()
                    .p(px(4.))
                    .gap(px(5.))
                    .bg(move || color(if marked { "paper-subtle" } else { "paper" }))
                    .child(text(format!("{sign}{num}")).text_color(secondary_foreground))
                    .child(content.flex_1().min_w(px(0.))),
            );
        }
        container = container.child(line);
    }
    container
}
