use super::*;
use nsh_core::prelude::view as box_view;

const BUTTON_STATES: &str = concat!(
    "hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent ",
    "active:text-sidebar-accent-foreground focus-visible:outline-2 ",
    "focus-visible:outline-offset-[-2px] focus-visible:outline-ring"
);

const PAGE: usize = 18;

fn action(key: &'static str, f: impl Fn() + 'static) -> nsh_base::ButtonElement {
    button(tr(key).to_owned(), false, f)
}

fn button(label: String, active: bool, f: impl Fn() + 'static) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .accessibility_label(label.clone())
        .selected(active)
        .app_class(BUTTON_STATES)
        .min_h(px(30.))
        .flex_shrink_0()
        .border(border_width)
        .border_color(move || color(if active { "iris-border" } else { "seam" }))
        .bg(move || {
            color(if active {
                "selected-bg"
            } else {
                "surface-recessed"
            })
        })
        .text_color(move || color(if active { "selected-text" } else { "ink-1" }))
        .rounded(px(7.))
        .px(px(8.))
        .py(px(4.))
        .child(text(label).text_size(px(12.)).font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        }))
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
                        button(label, state.result.get().is_some_and(|r| matches!(&r.request, Request::Peer(current) if current.ptr_eq(&peer))), move || start(&owner, Request::Peer(peer.clone()))),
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
    let result = s.compare.result.get();
    let choosing = s.compare.tabs.get();
    let source = if choosing {
        None
    } else {
        result.as_ref().map(|v| &v.request)
    };
    let mut actions = row().child(button(
        tr("compare.clipboard").to_owned(),
        matches!(
            source,
            Some(Request::Clipboard | Request::FrozenClipboard(_))
        ),
        move || start(&clip, Request::Clipboard),
    ));
    if let Some(doc) = s.compare.document() {
        if doc.path.get().is_some() {
            actions = actions.child(button(
                tr("compare.saved").to_owned(),
                matches!(source, Some(Request::Saved)),
                move || start(&saved, Request::Saved),
            ));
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
        .child(button(
            tr("compare.tabs").to_owned(),
            choosing || matches!(source, Some(Request::Peer(_))),
            move || tabs.compare.tabs.update(|v| *v = !*v),
        ))
        .child(button(
            tr("compare.files").to_owned(),
            matches!(source, Some(Request::Files(_))),
            move || pick(&files),
        ))
}

fn results(s: Rc<Shell>, v: Rc<ResultView>) -> View {
    let mut container = box_view().gap(px(6.));
    if s.compare.expired.get() {
        let refresh = s.clone();
        let request = v.request.clone();
        container = container.child(
            row()
                .border(px(1.))
                .border_color(|| color("warning-fg"))
                .rounded(px(8.))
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

    let swap = s.clone();
    let sides = v.clone();
    let mut controls = row();
    for (key, choice) in [("compare.raw", false), ("compare.visible", true)] {
        let toggle = s.clone();
        let mode = v.clone();
        controls = controls.child(button(tr(key).to_owned(), visible == choice, move || {
            if visible != choice {
                recompute(&toggle, &mode, Reuse::Toggle);
            }
        }));
    }
    controls = controls
        .child(button(
            tr(if spaces.get() {
                "compare.hide"
            } else {
                "compare.spaces"
            })
            .to_owned(),
            spaces.get(),
            move || spaces.update(|v| *v = !*v),
        ))
        .child(action("compare.swap", move || {
            recompute(&swap, &sides, Reuse::Swap)
        }));
    if count > 0 {
        let navigate = |key, which: usize| {
            let position = s.compare.position;
            let first = changes[which].start.saturating_sub(2);
            let arrow = if key == "compare.prev" { "↑" } else { "↓" };
            button(format!("{arrow} {}", tr(key)), false, move || {
                position.set((which, first))
            })
            .accessibility_label(tr(key))
        };
        controls = controls
            .child(navigate("compare.prev", (index + count - 1) % count))
            .child(
                box_view()
                    .rounded(px(12.))
                    .px(px(8.))
                    .py(px(4.))
                    .bg(|| color("selected-bg"))
                    .child(
                        text(format!(
                            "{} {} / {}",
                            tr("compare.changes"),
                            index + 1,
                            count
                        ))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(|| color("selected-text")),
                    ),
            )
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
    let mut labels = box_view()
        .flex_row()
        .bg(|| color("paper-subtle"))
        .border_b(px(1.))
        .border_color(|| color("seam-strong"));
    for (i, key) in ["compare.left", "compare.right"].into_iter().enumerate() {
        if i == 1 {
            labels = labels.child(divider());
        }
        labels = labels.child(
            box_view()
                .flex_1()
                .min_w(px(0.))
                .px(px(9.))
                .py(px(6.))
                .child(text(tr(key)).font_weight(FontWeight::SEMIBOLD))
                .child(text(v.pair[i].label.clone()).text_color(secondary_foreground)),
        );
    }
    let mut grid = box_view()
        .border(px(1.))
        .border_color(|| color("seam-strong"))
        .rounded(px(10.))
        .overflow_hidden()
        .bg(|| color("paper"))
        .child(labels);
    let active = changes.get(index);
    for n in start..end {
        let mut line = box_view().flex_row();
        let marked = active.is_some_and(|span| span.contains(&n));
        let parts = v.diff.parts(n);
        let changed = parts.iter().flatten().any(|(_, changed)| *changed);
        for (i, side) in parts.into_iter().enumerate() {
            if i == 1 {
                line = line.child(divider());
            }
            let mut content = text("").text_size(px(12.));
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
                        .bg(move || diff_color(i, true))
                        .text_color(|| color(if contrast() { "selected-text" } else { "ink-1" }));
                }
                content = content.child(run);
            }
            let num = v.diff.rows[n][i]
                .map(|r| (r + 1).to_string())
                .unwrap_or_default();
            let actual_change = changed && !num.is_empty();
            let sign = if actual_change {
                if i == 0 { "−" } else { "+" }
            } else {
                ""
            };
            let mut cell = box_view()
                .flex_1()
                .min_w(px(0.))
                .flex_row()
                .min_h(px(26.))
                .bg(move || {
                    if actual_change {
                        diff_color(i, false)
                    } else {
                        color("paper")
                    }
                })
                .child(
                    box_view()
                        .min_w(px(34.))
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(4.))
                        .items_end()
                        .border_r(px(1.))
                        .border_color(|| color("divider-hairline"))
                        .child(
                            text(format!("{sign}{num}"))
                                .text_size(px(12.))
                                .text_color(secondary_foreground),
                        ),
                )
                .child(
                    box_view()
                        .flex_1()
                        .min_w(px(0.))
                        .px(px(8.))
                        .py(px(4.))
                        .child(content),
                );
            if marked {
                // Keep the text measure unchanged when the active hunk moves.
                let first = n == start || active.is_some_and(|h| h.start == n);
                let last = n + 1 == end || active.is_some_and(|h| h.end == n + 1);
                cell = cell.child(
                    box_view()
                        .absolute()
                        .inset(px(0.))
                        .pointer_events(PointerEvents::None)
                        .border_l(px(1.5))
                        .border_r(px(1.5))
                        .border_t(px(if first { 1.5 } else { 0. }))
                        .border_b(px(if last { 1.5 } else { 0. }))
                        .border_color(|| color("iris-border")),
                );
            }
            line = line.child(cell);
        }
        grid = grid.child(line);
    }
    container.child(controls).child(grid)
}

fn divider() -> View {
    box_view()
        .w(px(1.))
        .flex_shrink_0()
        .bg(|| color("seam-strong"))
}

fn contrast() -> bool {
    nsh_core::element::tokens().number("workbench-high-contrast") == Some(1.)
}

fn diff_color(side: usize, glyph: bool) -> AdaptiveColor {
    if contrast() {
        return color(if glyph { "selected-bg" } else { "paper" });
    }
    let tint = color(if side == 0 { "error-fg" } else { "success-fg" });
    tint.opacity(if glyph {
        0.24
    } else if side == 0 {
        0.09
    } else {
        0.10
    })
}
