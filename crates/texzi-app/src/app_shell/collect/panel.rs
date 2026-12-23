use super::*;
use nsh_core::prelude::view as container;

fn action(label: impl Into<String>, run: impl Fn() + 'static) -> nsh_base::ButtonElement {
    let label = label.into();
    center_action(nsh_base::button())
        .accessibility_label(label.clone())
        .min_h(px(28.0))
        .max_w(relative(1.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .border(border_width)
        .border_color(|| color("seam"))
        .bg(recessed_surface)
        .text_color(|| color("ink-1"))
        .app_class(CONTROL_STATES)
        .child(text(label).min_w(px(0.)).text_size(px(12.0)))
        .on_press(move |_: &()| run())
}
fn row() -> View {
    container()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
}

fn option(shell: &Rc<Shell>, label: &'static str, mode: Option<Format>) -> nsh_base::ButtonElement {
    let state = shell.collect.clone();
    let selected = mode.map_or_else(|| state.hide.get(), |m| state.mode.get() == m);
    let label = if selected {
        format!("✓ {}", tr(label))
    } else {
        tr(label).to_owned()
    };
    action(label, move || {
        batch(|| {
            if let Some(mode) = mode {
                state.mode.set(mode);
            } else {
                state.hide.update(|v| *v = !*v);
            }
            state.page.set(0);
            state.feedback.set(String::new());
        })
    })
    .test_id(match mode {
        Some(Format::Links) => "texzi.collect.links",
        Some(Format::Quote) => "texzi.collect.quote",
        Some(Format::Full) => "texzi.collect.full",
        None => "texzi.collect.hide",
    })
    .selected(move || selected)
    .style_when(
        move || selected,
        |style| {
            style
                .bg(|| color("selected-bg"))
                .text_color(|| color("selected-text"))
                .border_color(|| color("iris-border"))
                .font_weight(FontWeight::SEMIBOLD)
        },
    )
}

fn edit(shell: &Rc<Shell>, data: &Rc<Preview>, index: usize, to: Option<usize>) {
    let state = &shell.collect;
    if !state
        .data
        .get_untracked()
        .is_some_and(|p| Rc::ptr_eq(&p, data))
    {
        return;
    }
    let mut next = data.as_ref().clone();
    if let Some(to) = to {
        next.items.swap(index, to);
    } else {
        next.items.remove(index);
    }
    batch(|| {
        state.page.set(0);
        state.feedback.set(String::new());
        state.data.set(Some(Rc::new(next)));
    });
}

fn item_row(shell: &Rc<Shell>, data: &Rc<Preview>, i: usize, item: &Item, hide: bool) -> View {
    let mut actions = row();
    for (label, to, visible) in [
        ("collect.up", i.checked_sub(1), i > 0),
        ("collect.down", Some(i + 1), i + 1 < data.items.len()),
        ("collect.remove", None, true),
    ] {
        if visible {
            let (shell, data) = (shell.clone(), data.clone());
            actions = actions.child(action(tr(label), move || edit(&shell, &data, i, to)));
        }
    }
    let dirty = item.dirty;
    let source = short_name(&item.label, hide);
    let (s, d) = (shell.clone(), data.clone());
    container()
        .gap(px(5.0))
        .rounded(px(8.0))
        .border(border_width)
        .border_color(|| color("seam"))
        .bg(|| color("paper-subtle"))
        .px(px(10.0))
        .py(px(7.0))
        .child(
            row()
                .child(
                    text(format!("{}. {source}", i + 1))
                        .min_w(px(0.))
                        .max_w(relative(1.))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    text(tr(if dirty {
                        "collect.buffer"
                    } else {
                        "collect.disk"
                    }))
                    .text_color(move || color(if dirty { "warning-fg" } else { "success-fg" })),
                )
                .child(text(format!("{} B", item.text.len())).text_color(|| color("ink-2"))),
        )
        .child(actions.child(action(tr("collect.back"), move || {
            if !s
                .collect
                .data
                .get_untracked()
                .is_some_and(|p| Rc::ptr_eq(&p, &d))
            {
                return;
            }
            remember(&s.collect);
            if jump(&s, &d.items[i]).is_ok() {
                cancel(&s);
            } else {
                s.collect.feedback.set(tr("collect.changed").into());
                s.panel.set(PANEL.into());
            }
        })))
}

#[derive(Copy, Clone)]
enum Output {
    Draft((u64, bool, u64), bool),
    Insert,
    Save,
    Copy,
}

fn output(
    shell: &Rc<Shell>,
    label: impl Into<String>,
    data: &Rc<Preview>,
    payload: &Rc<String>,
    kind: Output,
) -> nsh_base::ButtonElement {
    let shell = shell.clone();
    let state = shell.collect.clone();
    let snapshot = data.clone();
    let mode = state.mode.get();
    let hide = state.hide.get();
    let payload = payload.clone();
    action(label, move || {
        if shell.panel.get_untracked() != PANEL
            || shell.modal.get()
            || shell.handoff_pending.get_untracked()
            || state.mode.get_untracked() != mode
            || state.hide.get_untracked() != hide
            || !state
                .data
                .get_untracked()
                .is_some_and(|d| Rc::ptr_eq(&d, &snapshot))
        {
            return;
        }
        let result = match kind {
            Output::Draft(stamp, append) => shell.blitz.collect(&shell, stamp, &payload, append),
            Output::Insert => state
                .target
                .borrow()
                .as_ref()
                .ok_or_else(|| tr("collect.changed").to_owned())
                .and_then(|target| target.insert(&shell, &payload)),
            Output::Save => {
                if shell.saving_explicitly.get_untracked() {
                    return;
                }
                independent(&shell, &payload).map(|source| {
                    let doc = shell.add_with_mode(source, None, Some(false));
                    if shell.current().is_some_and(|d| Rc::ptr_eq(&d, &doc)) {
                        shell.save(false, true);
                    }
                })
            }
            Output::Copy => {
                remember(&state);
                let copy = nsh_core::element::set_clipboard(payload.as_ref().clone());
                let feedback = state.feedback;
                let source = snapshot.clone();
                let active = state.data;
                spawn(async move {
                    let key = match copy.await {
                        ClipboardWrite::Written => "blitz.draftCopied",
                        ClipboardWrite::Requested => "blitz.copyRequested",
                        ClipboardWrite::Failed => "blitz.clipboardUnavailableDraftRetained",
                    };
                    if active
                        .try_get()
                        .flatten()
                        .is_some_and(|d| Rc::ptr_eq(&d, &source))
                    {
                        let _ = feedback.try_set(tr(key).into());
                    }
                });
                return;
            }
        };
        match result {
            Ok(()) => {
                remember(&state);
                if matches!(kind, Output::Draft(..)) {
                    shell.panel.set(String::new());
                    shell.notice.set(tr("collect.success").into());
                } else {
                    cancel(&shell);
                }
                state.data.set(None);
                state.target.take();
            }
            Err(error) => state.feedback.set(error),
        }
    })
}

fn preview_pages(s: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let end = s.floor_char_boundary((start + 4096).min(s.len()));
        ranges.push(start..end);
        start = end;
    }
    ranges
}

fn preview(shell: &Rc<Shell>, data: Rc<Preview>) -> View {
    let state = &shell.collect;
    let hide = state.hide.get();
    let mut body = container().w_full().min_w(px(0.)).gap(px(8.0));
    let mut versions = Vec::new();
    let mut bytes = 0;
    for item in &data.items {
        if !versions.contains(&&item.version) {
            versions.push(&item.version);
        }
        bytes += item.text.len();
    }
    let count = format!(
        "{} {} · {} / 128 {} · {bytes} B / 1 MiB · {} {}",
        versions.len(),
        tr("collect.summary"),
        data.items.len(),
        tr("collect.items"),
        tr("collect.skip"),
        data.skipped.len() + data.omitted
    );
    body = body
        .child(
            row()
                .child(option(shell, "collect.links", Some(Format::Links)))
                .child(option(shell, "collect.quote", Some(Format::Quote)))
                .child(option(shell, "collect.full", Some(Format::Full)))
                .child(option(shell, "collect.hide", None)),
        )
        .child(text(count).text_color(|| color("ink-2")));
    for (i, item) in data.items.iter().enumerate() {
        body = body.child(item_row(shell, &data, i, item, hide));
    }
    for (name, reason) in &data.skipped {
        body = body.child(
            container()
                .rounded(px(6.0))
                .p(px(6.0))
                .border(border_width)
                .border_dashed()
                .border_color(|| color("warning-fg"))
                .bg(|| color("apricot-soft"))
                .child(
                    text(format!(
                        "– {} · {} — {}",
                        tr("collect.skip"),
                        short_name(name, hide),
                        tr(reason)
                    ))
                    .text_color(|| color("warning-fg")),
                ),
        );
    }
    if data.omitted > 0 {
        body = body.child(
            text(format!("{} · {}", tr("collect.more"), data.omitted))
                .text_color(|| color("warning-fg")),
        );
    }
    if data.items.is_empty() {
        return body.child(text(tr("collect.empty")));
    }
    let payload = Rc::new(compose(&data.items, state.mode.get(), hide));
    let ranges = preview_pages(&payload);
    let page = state.page.get().min(ranges.len() - 1);
    let mut heading = row().child(text(format!(
        "{} {}/{} · {} B",
        tr("collect.page"),
        page + 1,
        ranges.len(),
        payload.len()
    )));
    let current = state.page;
    if page > 0 {
        heading = heading.child(action(tr("collect.prev"), move || current.set(page - 1)));
    }
    if page + 1 < ranges.len() {
        heading = heading.child(action(tr("collect.next"), move || current.set(page + 1)));
    }
    body = body.child(heading).child(
        container()
            .test_id("texzi.collect.preview")
            .p(px(8.0))
            .rounded(px(8.0))
            .border(border_width)
            .border_color(|| color("seam"))
            .bg(|| color("paper-subtle"))
            .child(
                text(payload[ranges[page].clone()].to_owned())
                    .text_size(px(12.0))
                    .text_color(|| color("ink-1")),
            ),
    );
    if payload.len() > scan::BYTES {
        return body.child(text(tr("collect.limit")).text_color(|| color("warning-fg")));
    }
    let mut draft = container()
        .gap(px(6.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(8.))
        .border(border_width)
        .border_color(|| color("iris-border"))
        .bg(|| color("selected-bg"))
        .text_color(|| color("selected-text"));
    let mut choices = row();
    if let Some(stamp) = shell.blitz.collection_stamp() {
        if stamp.1 {
            draft = draft.child(text(tr("collect.existing")).text_size(px(12.)));
        }
        choices = choices.child(
            output(
                shell,
                tr("collect.new"),
                &data,
                &payload,
                Output::Draft(stamp, false),
            )
            .test_id("texzi.collect.new")
            .bg(|| color("iris"))
            .border_color(|| color("iris"))
            .text_color(|| color("on-primary"))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| {
                s.bg(|| color("iris-hover"))
                    .text_color(|| color("on-primary"))
            }),
        );
        if stamp.1 {
            choices = choices.child(
                output(
                    shell,
                    tr("collect.append"),
                    &data,
                    &payload,
                    Output::Draft(stamp, true),
                )
                .test_id("texzi.collect.append"),
            );
        }
    } else {
        body = body.child(text(tr("collect.blocked")));
    }
    let cancel_shell = shell.clone();
    choices = choices.child(
        action(tr("collect.cancel"), move || cancel(&cancel_shell))
            .test_id("texzi.collect.cancel")
            .bg(|| color("paper")),
    );
    let mut export = row()
        .child(output(
            shell,
            tr("collect.copy"),
            &data,
            &payload,
            Output::Copy,
        ))
        .child(output(
            shell,
            tr("collect.save"),
            &data,
            &payload,
            Output::Save,
        ));
    if let Some(target) = state.target.borrow().as_ref() {
        export = export.child(output(
            shell,
            format!("{} · {}", tr("collect.insert"), target.name),
            &data,
            &payload,
            Output::Insert,
        ));
    }
    body.child(draft.child(choices)).child(export)
}

pub(super) fn overlay(shell: Rc<Shell>) -> impl IntoElement {
    let panel = shell.panel;
    when(
        move || panel.get() == PANEL,
        move || {
            let s = shell.clone();
            let close = shell.clone();
            let feedback = shell.collect.feedback;
            container()
                .absolute()
                .inset(px(0.0))
                .pt(px(36.0))
                .pb(px(8.0))
                .px(px(8.0))
                .items_center()
                .window_drag(false)
                .z_index(4)
                .child(
                    container()
                        .test_id("texzi.collect.scrim")
                        .absolute()
                        .inset(px(0.))
                        .accessible(false)
                        .bg(|| {
                            let ink = color("ink-1");
                            let paper = color("paper");
                            AdaptiveColor::new(ink.light.alpha(0.16), paper.dark.alpha(0.56))
                        })
                        .on_press({
                            let outside = shell.clone();
                            move |_: &()| cancel(&outside)
                        }),
                )
                .child(
                    container()
                        .relative()
                        .w(px(560.0))
                        .max_w(relative(1.0))
                        .h_full()
                        .max_h(px(640.))
                        .min_h(px(0.0))
                        .test_id("texzi.collect.paper")
                        .role(AccessibilityRole::Dialog)
                        .label(tr("collect.title"))
                        .rounded(px(13.))
                        .overflow_hidden()
                        .border(border_width)
                        .border_color(|| color("seam-strong"))
                        // Never sample the document behind a text preview.
                        .bg(|| color("paper"))
                        .text_color(|| color("ink-1"))
                        .child(
                            row()
                                .p(px(10.0))
                                .flex_shrink_0()
                                .border_b(border_width)
                                .border_color(|| color("seam"))
                                .justify_between()
                                .child(
                                    row()
                                        .child(crate::origami_icons::glyph("blitz-collect", 18.0))
                                        .child(
                                            text(tr("collect.title"))
                                                .font_weight(FontWeight::SEMIBOLD),
                                        ),
                                )
                                .child(
                                    action(tr("collect.cancel"), move || cancel(&close))
                                        .test_id("texzi.collect.close")
                                        .element_ref(&shell.collect.focus),
                                ),
                        )
                        .child(
                            text(move || feedback.get())
                                .px(px(10.))
                                .text_color(|| color("warning-fg"))
                                .accessibility_live_region(|| nsh_core::LiveRegion::Polite),
                        )
                        .child(
                            scroll()
                                .test_id("texzi.collect.scroll")
                                .flex_1()
                                .min_h(px(0.0))
                                .child(container().w_full().min_w(px(0.)).p(px(10.0)).child(
                                    dynamic(move || match s.collect.data.get() {
                                        Some(data) => preview(&s, data),
                                        None => container().child(text(tr("collect.busy"))),
                                    }),
                                )),
                        ),
                )
        },
    )
}
