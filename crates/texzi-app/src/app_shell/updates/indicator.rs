use super::*;

pub(super) fn preparation(stage: &'static str) -> impl IntoElement {
    let step = signal(0u8);
    effect(move || {
        if !reduce_motion() {
            let task = set_interval(Duration::from_millis(80), move || {
                step.update(|s| *s = (*s + 1) % 24)
            });
            cleanup(move || task.cancel());
        }
    });
    view()
        .gap(px(7.0))
        .child(text(crate::i18n::text(stage)))
        .child(
            nsh_base::progress()
                .w_full()
                .accessibility_label(move || Some(SharedString::from(crate::i18n::text(stage))))
                .indeterminate(true)
                .track_style(|s| {
                    s.h(px(4.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(|| color("seam-strong"))
                })
                .indicator_style(move |s| {
                    let n = step.get();
                    let x = if reduce_motion() {
                        0.5
                    } else {
                        f32::from(n.min(24 - n)) / 12.
                    };
                    ribbon(s.h_full().rounded_full())
                        .w(relative(0.3))
                        .ml(relative(0.7 * x))
                }),
        )
}

pub(in crate::app_shell) fn badge(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        let state = shell.updates.state.get();
        let (key, icon, tone) = match &state {
            State::Idle | State::Current => return None,
            State::Checking => ("updates.checking", "update-download", "ink-2"),
            State::Available(_) => ("updates.discovered", "update-download", "ink-2"),
            State::Downloading { .. } => ("updates.fetching", "update-download", "ink-2"),
            State::Ready(_) => ("updates.updateReady", "update-restart", "success-fg"),
            State::Applying => ("updates.preparing", "update-restart", "ink-2"),
            State::Preparing(stage) => (stage.key(), "update-restart", "ink-2"),
            State::Peer(stage) => (*stage, "update-download", "ink-2"),
            State::Failed(_) | State::ChecksumFailed { .. } | State::CheckFailed(_) => {
                ("updates.retryStatus", "update-download", "error-fg")
            }
        };
        let label = crate::i18n::text(key);
        let compact = shell.compact_menu();
        let target = shell.clone();
        let progress = if let State::Downloading { offer, received } = state {
            let total = offer.bytes;
            let amount = signal(received.bytes.load(Ordering::Acquire));
            let timer = set_interval(Duration::from_millis(500), move || {
                amount.set(received.bytes.load(Ordering::Acquire))
            });
            cleanup(move || timer.cancel());
            Some((amount, total))
        } else {
            None
        };
        Some(
            nsh_base::button()
                .test_id("texzi.update.status")
                .accessibility_label(format!(
                    "{} · {label}",
                    crate::i18n::text("updates.aboutUpdates")
                ))
                .h(px(20.))
                .min_w(px(22.))
                .max_w(px(150.))
                .px(px(4.))
                .rounded(px(4.))
                .app_class(CONTROL_STATES)
                .flex_row()
                .gap(px(4.))
                .items_center()
                .text_color(move || color(tone))
                .child(crate::origami_icons::glyph(icon, 14.))
                .child((!compact).then(|| {
                    text(move || {
                        if let Some((amount, total)) = progress
                            && total > 0
                        {
                            let bytes = amount.get();
                            if bytes >= total {
                                return crate::i18n::text("updates.verifying").to_owned();
                            }
                            return format!("{label} {}%", bytes.saturating_mul(100) / total);
                        }
                        label.to_owned()
                    })
                    .min_w(px(0.))
                    .number_of_lines(1)
                    .text_overflow(nsh_core::EllipsizeMode::Tail)
                }))
                .on_press(move |_: &()| target.run("texzi.updates.open")),
        )
    })
}
