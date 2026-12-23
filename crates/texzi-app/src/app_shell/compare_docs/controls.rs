use super::*;
use nsh_core::prelude::view as box_view;

const BUTTON_STATES: &str = concat!(
    "hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent ",
    "active:text-sidebar-accent-foreground focus-visible:outline-2 ",
    "focus-visible:outline-offset-[-2px] focus-visible:outline-ring"
);

const PAGE: usize = 18;
const MONO: &str = "Cascadia Mono, Consolas, Microsoft YaHei UI, monospace";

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
        .text_color(move || {
            color(if !active {
                "ink-1"
            } else if contrast() {
                "selected-text"
            } else {
                "iris"
            })
        })
        .rounded(px(7.))
        .px(px(8.))
        .py(px(4.))
        .child(text(label).text_size(px(11.)).font_weight(if active {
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
    let compact = signal(false);
    let header = box_view()
        .flex_row()
        .items_center()
        .gap(px(7.))
        .flex_shrink_0()
        .child(crate::origami_icons::glyph("compare-docs", 18.))
        .child(
            text(tr("compare.title"))
                .min_w(px(0.))
                .number_of_lines(1)
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            text(
                target
                    .as_ref()
                    .map(|d| tab_actions::file_list_title(&s, d))
                    .unwrap_or_default(),
            )
            .flex_1()
            .min_w(px(0.))
            .text_size(px(12.))
            .text_color(secondary_foreground)
            .truncate(),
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
        .text_color(|| color("ink-1"))
        .on_layout(move |bounds: &Bounds<Points>| {
            let narrow = bounds.size.width.0 < 640. || bounds.size.height.0 < 480.;
            if narrow != compact.get_untracked() {
                compact.set(narrow);
            }
        })
        .border(border_width)
        .border_color(|| color("seam"))
        .rounded(px(14.))
        .overflow_hidden()
        .child(
            box_view()
                .flex_1()
                .min_h(px(0.))
                .min_w(px(0.))
                .px(move || px(if compact.get() { 10. } else { 18. }))
                .py(move || px(if compact.get() { 8. } else { 12. }))
                .gap(px(8.))
                .child(header)
                .child(dynamic(move || {
                    let narrow = compact.get();
                    if !body.compare.tabs.get()
                        && let Some(v) = body.compare.result.get()
                    {
                        return results(body.clone(), v, narrow);
                    }
                    choose(body.clone())
                })),
        )
}

fn choose(s: Rc<Shell>) -> View {
    let mut list = box_view()
        .w_full()
        .gap(px(8.))
        .child(
            text(tr("compare.hint"))
                .text_size(px(12.))
                .text_color(secondary_foreground),
        )
        .child(sources(s.clone()));
    let state = &s.compare;
    let mut choices = box_view()
        .gap(px(6.))
        .p(px(12.))
        .rounded(px(10.))
        .border(px(1.))
        .border_color(|| color("seam-strong"))
        .bg(|| color("paper-subtle"));
    if state.tabs.get() {
        choices = choices.child(text(tr("compare.tabs")).font_weight(FontWeight::SEMIBOLD));
        let mut count = 0;
        for doc in s.docs.get() {
            if state.document().is_some_and(|d| d.id == doc.id) || !doc.editable_body_ready() {
                continue;
            }
            let label = tab_actions::file_list_title(&s, &doc);
            let owner = s.clone();
            let peer = Rc::downgrade(&doc);
            let active = state.result.get().is_some_and(
                |r| matches!(&r.request, Request::Peer(current) if current.ptr_eq(&peer)),
            );
            choices = choices.child(
                button(label, active, move || {
                    start(&owner, Request::Peer(peer.clone()))
                })
                .items_start()
                .min_w(px(0.)),
            );
            count += 1;
        }
        if count == 0 {
            choices = choices.child(text(tr("compare.empty")));
        }
    } else {
        choices = choices.child(text(tr(state.status.get())));
    }
    list = list.child(choices);
    box_view()
        .flex_1()
        .min_h(px(0.))
        .child(scroll().flex_1().min_h(px(0.)).child(list))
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

fn results(s: Rc<Shell>, v: Rc<ResultView>, narrow: bool) -> View {
    let mut container = box_view().flex_1().min_h(px(0.)).gap(px(8.));
    let viewport = element_ref();
    let mut tools = box_view().w_full().gap(px(6.));
    if !narrow {
        tools = tools.child(
            text(tr("compare.hint"))
                .text_size(px(12.))
                .text_color(secondary_foreground),
        );
    }
    if s.compare.expired.get() {
        let refresh = s.clone();
        let request = v.request.clone();
        container = container.child(
            row()
                .border(px(1.))
                .border_color(|| color("warning-fg"))
                .rounded(px(8.))
                .bg(|| color("apricot-soft"))
                .justify_between()
                .flex_shrink_0()
                .px(px(12.))
                .py(px(7.))
                .child(
                    text(format!("⚠  {}", tr("compare.stale")))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(|| color("warning-fg")),
                )
                .child(
                    action("compare.refresh", move || start(&refresh, request.clone()))
                        .bg(|| color("iris"))
                        .text_color(|| color("on-primary")),
                ),
        );
    }
    let spaces = s.compare.spaces;
    let (index, start) = s.compare.position.get();
    let changes = &v.diff.changes;
    let count = changes.len();
    let visible = v.visible;

    let swap = s.clone();
    let sides = v.clone();
    let mut controls = sources(s.clone()).child(button(
        tr(if spaces.get() {
            "compare.hide"
        } else {
            "compare.spaces"
        })
        .to_owned(),
        spaces.get(),
        move || spaces.update(|v| *v = !*v),
    ));
    for (key, choice) in [("compare.raw", false), ("compare.visible", true)] {
        let toggle = s.clone();
        let mode = v.clone();
        let label = if !choice {
            format!("Markdown · {}", tr(key))
        } else {
            tr(key).to_owned()
        };
        controls = controls.child(
            button(label, visible == choice, move || {
                if visible != choice {
                    recompute(&toggle, &mode, Reuse::Toggle);
                }
            })
            .accessibility_label(tr(key)),
        );
    }
    tools = tools.child(controls.child(action("compare.swap", move || {
        recompute(&swap, &sides, Reuse::Swap)
    })));
    let note = text(tr("compare.note"))
        .text_size(px(11.5))
        .text_color(secondary_foreground);
    let mut controls = row();
    if narrow {
        tools = tools.child(note);
    } else {
        controls = controls.child(note.flex_1().min_w(px(0.)));
    }
    if count > 0 {
        let navigate = |key, which: usize| {
            let position = s.compare.position;
            let first = if v.diff.rows.len() <= PAGE {
                0
            } else {
                changes[which].start.saturating_sub(2)
            };
            let top = viewport.clone();
            let arrow = if key == "compare.prev" { "↑" } else { "↓" };
            button(format!("{arrow} {}", tr(key)), false, move || {
                top.scroll_to(point(px(0.), px(0.)), false);
                position.set((which, first))
            })
            .accessibility_label(tr(key))
        };
        controls = controls
            .child(
                box_view()
                    .rounded(px(12.))
                    .px(px(8.))
                    .py(px(4.))
                    .bg(|| color("iris-soft"))
                    .child(
                        text(format!(
                            "{} {} / {}",
                            tr("compare.changes"),
                            index + 1,
                            count
                        ))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(|| color(if contrast() { "selected-text" } else { "iris" })),
                    ),
            )
            .child(navigate("compare.prev", (index + count - 1) % count))
            .child(navigate("compare.next", (index + 1) % count));
    } else {
        controls = controls.child(badge(tr("compare.same"), true));
    }
    let total = v.diff.rows.len();
    let end = (start + PAGE).min(total);
    let position = s.compare.position;
    if start > 0 {
        let top = viewport.clone();
        controls = controls.child(action("compare.up", move || {
            top.scroll_to(point(px(0.), px(0.)), false);
            position.set((index, start.saturating_sub(PAGE)))
        }));
    }
    if end < total {
        let top = viewport.clone();
        controls = controls.child(action("compare.down", move || {
            top.scroll_to(point(px(0.), px(0.)), false);
            position.set((index, end))
        }));
    }
    container = if narrow {
        container.child(scroll().max_h(px(132.)).min_h(px(0.)).child(tools))
    } else {
        container.child(tools.flex_shrink_0())
    }
    .child(controls.flex_shrink_0());
    container.child(grid(&v, narrow, viewport, spaces.get(), index, start..end))
}

fn headings(v: &ResultView, narrow: bool) -> View {
    let mut labels = box_view()
        .test_id("texzi.compare.headings")
        .flex_shrink_0()
        .flex_row()
        .bg(|| color("paper-subtle"))
        .border_b(px(1.))
        .border_color(|| color("seam-strong"));
    for (i, key) in ["compare.left", "compare.right"].into_iter().enumerate() {
        if i == 1 {
            labels = labels.child(divider());
        }
        let mut title = box_view()
            .test_id(if i == 0 {
                "texzi.compare.base"
            } else {
                "texzi.compare.current"
            })
            .flex_1()
            .min_h(px(38.))
            .min_w(px(0.))
            .gap(px(5.))
            .px(px(10.))
            .py(px(6.))
            .when(!narrow, |v| v.flex_row().items_center())
            .when(narrow, |v| v.items_start());
        let label = if narrow {
            v.pair[i].label.clone()
        } else {
            format!("{} · {}", tr(key), v.pair[i].label)
        };
        let name = text(label.clone())
            .label(label)
            .accessible(true)
            .min_w(px(0.))
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Middle)
            .when(!narrow, |t| t.flex_1())
            .when(narrow, |t| t.w_full());
        title = title.child(name).child(
            badge(
                tr(if i == 0 {
                    "compare.reference"
                } else {
                    "compare.current"
                }),
                i == 1,
            )
            .accessible(true)
            .label(tr(key)),
        );
        labels = labels.child(title);
    }
    labels
}

fn grid(
    v: &ResultView,
    narrow: bool,
    viewport: ElementRef,
    spaces: bool,
    index: usize,
    visible: Range<usize>,
) -> View {
    let grid = box_view()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .border(px(1.))
        .border_color(|| color("seam-strong"))
        .rounded(px(10.))
        .overflow_hidden()
        .bg(|| color("paper"))
        .child(headings(v, narrow));
    let active = v.diff.changes.get(index);
    let rows = rows(v, spaces, active, visible);
    // Both columns share one scroll offset; keep the seam through the unused paper.
    let paper = box_view()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .child(
            box_view()
                .absolute()
                .inset(px(0.))
                .flex_row()
                .pointer_events(PointerEvents::None)
                .child(box_view().flex_1())
                .child(divider())
                .child(box_view().flex_1()),
        )
        .child(
            scroll()
                .element_ref(&viewport)
                .flex_1()
                .min_h(px(0.))
                .child(rows),
        );
    grid.child(paper)
}

fn rows(
    v: &ResultView,
    spaces: bool,
    active: Option<&Range<usize>>,
    visible: Range<usize>,
) -> View {
    let (start, end) = (visible.start, visible.end);
    let mut rows = box_view().w_full().min_w(px(0.));
    for n in start..end {
        let mut line = box_view().flex_row();
        let marked = active.is_some_and(|span| span.contains(&n));
        if active.is_some_and(|span| span.start == n) {
            let current = element_ref();
            line = line.element_ref(&current);
            spawn(async move {
                let _ = next_frame().await;
                if current.node().is_some() {
                    current.reveal(nsh_core::RevealOptions::default().animated(false));
                }
            });
        }
        let parts = v.diff.parts(n);
        let changed = parts.iter().flatten().any(|(_, changed)| *changed);
        for (i, side) in parts.into_iter().enumerate() {
            if i == 1 {
                line = line.child(divider());
            }
            let mut content = text("")
                .font_family(MONO)
                .text_size(px(12.))
                .line_height(px(22.));
            for (part, different) in side {
                let mut display = model::display(&part, spaces);
                if different && display.is_empty() {
                    display = "↵".into();
                }
                let mut run = text(display);
                if different {
                    run = run
                        .style_when(contrast, |style| style.underline())
                        .bg(move || diff_color(i, true))
                        .text_color(|| color(if contrast() { "selected-text" } else { "ink-1" }));
                }
                content = content.child(run);
            }
            let num = v.diff.rows[n][i]
                .map(|r| (r + 1).to_string())
                .unwrap_or_default();
            let actual_change = changed && !num.is_empty();
            let sign = if i == 0 { "−" } else { "+" };
            let label = format!("{sign}{num}");
            let mut cell = box_view()
                .test_id(if actual_change {
                    if i == 0 {
                        "texzi.compare.deleted"
                    } else {
                        "texzi.compare.inserted"
                    }
                } else {
                    "texzi.compare.neutral"
                })
                .flex_1()
                .min_w(px(0.))
                .flex_row()
                .min_h(px(22.))
                .bg(move || {
                    if actual_change {
                        diff_color(i, false)
                    } else {
                        color("paper")
                    }
                })
                .child(
                    box_view()
                        .test_id("texzi.compare.gutter")
                        .min_w(px(34.))
                        .flex_shrink_0()
                        .pr(px(8.))
                        .pl(px(2.))
                        .items_end()
                        .border_r(px(1.))
                        .border_color(|| color("divider-hairline"))
                        .child(
                            text(move || {
                                if actual_change && contrast() {
                                    label.clone()
                                } else {
                                    num.clone()
                                }
                            })
                            .font_family(MONO)
                            .text_size(px(12.))
                            .line_height(px(22.))
                            .text_color(secondary_foreground),
                        ),
                )
                .child(box_view().flex_1().min_w(px(0.)).px(px(8.)).child(content));
            if marked {
                // Keep the text measure unchanged when the active hunk moves.
                let first = n == start || active.is_some_and(|h| h.start == n);
                let last = n + 1 == end || active.is_some_and(|h| h.end == n + 1);
                cell = cell.child(
                    box_view()
                        .test_id("texzi.compare.active-hunk")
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
        rows = rows.child(line);
    }
    rows
}

fn badge(label: &'static str, positive: bool) -> View {
    box_view()
        .flex_shrink_0()
        .rounded(px(13.))
        .px(px(8.))
        .py(px(2.))
        .bg(move || {
            if positive && !contrast() {
                color("success-fg").opacity(0.10)
            } else {
                color("iris-soft")
            }
        })
        .child(
            text(label)
                .text_size(px(11.))
                .line_height(px(22.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    color(if contrast() {
                        "selected-text"
                    } else if positive {
                        "success-fg"
                    } else {
                        "iris"
                    })
                }),
        )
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
