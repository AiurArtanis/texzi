//! Workbench-only hints. Core owns modality, dismissal and collision-aware placement.
use super::*;
use nsh_core::{
    element::reduce_motion,
    overlay::Placement,
    time::{Instant, now},
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Rail,
    Format,
    Mode,
    Title,
    Controls,
    Toolbox,
    Paging,
}
#[derive(Clone, Copy)]
struct Warm {
    last: Stored<Option<(Group, u64, Instant)>>,
    next: Stored<u64>,
}

pub(super) fn install() {
    provide_context(Warm {
        last: stored(None),
        next: stored(0),
    });
}

fn wait(
    group: Group,
    reason: HintReason,
    motion: u64,
    reduced: bool,
    last: Option<(Group, Duration)>,
) -> u64 {
    if reason == HintReason::Focus {
        220
    } else if reduced {
        260
    } else if last.is_some_and(|(g, age)| g == group && age <= Duration::from_millis(350)) {
        140
    } else {
        680.max(motion.saturating_add(40))
    }
}

#[derive(Clone)]
struct Keys(std::rc::Weak<settings::Settings>);

pub(super) fn install_keys(settings: &Rc<settings::Settings>) {
    provide_context(Keys(Rc::downgrade(settings)));
}

// Resolve inside the visible overlay. A cleared override has no keycap.
pub(super) fn binding(command: &'static str) -> impl Fn() -> Option<SharedString> {
    let keys = use_context::<Keys>();
    move || {
        if command.is_empty() {
            return None;
        }
        match &keys {
            Some(Keys(owner)) => owner.upgrade()?.shortcut_hint(command),
            None => crate::shortcuts::Shortcuts::default()
                .labels(command)
                .into_iter()
                .next(),
        }
        .map(SharedString::from)
    }
}

pub(super) fn bubble(
    group: Group,
    glyph: &str,
    label: &'static str,
    command: &'static str,
) -> impl IntoElement + use<> {
    with_label(group, glyph, move || label, command, || true)
}

pub(super) fn with_label<L: Fn() -> &'static str + 'static, F: Fn() -> bool + 'static>(
    group: Group,
    glyph: &str,
    label: L,
    command: &'static str,
    enabled: F,
) -> impl IntoElement + use<L, F> {
    content(
        group,
        glyph,
        enabled,
        move || SharedString::from(label()),
        binding(command),
        || None,
    )
}

pub(super) fn content<F, L, K, R>(
    group: Group,
    glyph: &str,
    enabled: F,
    label: L,
    shortcut: K,
    reason: R,
) -> impl IntoElement + use<F, L, K, R>
where
    F: Fn() -> bool + 'static,
    L: Fn() -> SharedString + 'static,
    K: Fn() -> Option<SharedString> + 'static,
    R: Fn() -> Option<SharedString> + 'static,
{
    let motion = crate::origami_icons::hover_duration(glyph);
    let warm = use_context::<Warm>();
    let item = warm.map_or(0, |w| {
        let id = w.next.get().wrapping_add(1);
        w.next.replace(id);
        id
    });
    let enabled = computed(enabled);
    let epoch = stored(0_u64);
    let mounted = signal(false);
    let visible = signal(false);
    let side = signal(Placement::Top);
    let ticket = move || {
        let id = epoch.get().wrapping_add(1);
        epoch.replace(id);
        id
    };
    let duration = move || {
        if reduce_motion() {
            0.0_f32
        } else if visible.get() {
            150.0
        } else {
            90.0
        }
    };
    overlay()
        .hint(Duration::ZERO)
        .hint_open(move || Some(mounted.get() && enabled.get()))
        .placement(Placement::Top)
        .margin(px(8.0))
        .offset(px(9.0))
        .pointer_events(PointerEvents::None)
        .on_position(move |p: &OverlayPosition| {
            if side.get_untracked() != p.placement {
                side.set(p.placement);
            }
        })
        .on_hint_show(move |reason: &HintReason| {
            let id = ticket();
            if !enabled.get_untracked() {
                return;
            }
            let last = warm
                .and_then(|w| w.last.get())
                .filter(|(_, previous, _)| *previous != item)
                .map(|(g, _, at)| (g, now().saturating_duration_since(at)));
            let ms = wait(group, *reason, motion, reduce_motion(), last);
            spawn(async move {
                timer(Duration::from_millis(ms)).await;
                if epoch.try_with(|n| *n) != Some(id) {
                    return;
                }
                if !enabled.get_untracked() {
                    return;
                }
                mounted.set(true);
                if !reduce_motion() {
                    let _ = next_frame().await;
                }
                if epoch.try_with(|n| *n) == Some(id) {
                    visible.set(true);
                }
            });
        })
        .on_hint_hide(move |reason: &HintReason| {
            let id = ticket();
            let shown = visible.get_untracked();
            if shown && let Some(w) = warm {
                w.last
                    .replace((*reason == HintReason::Pointer).then(|| (group, item, now())));
            }
            visible.set(false);
            if !shown || reduce_motion() || *reason == HintReason::Escape {
                mounted.set(false);
                return;
            }
            spawn(async move {
                timer(Duration::from_millis(90)).await;
                if epoch.try_with(|n| *n) == Some(id) {
                    mounted.set(false);
                }
            });
        })
        .child(
            view()
                .test_id("texzi.workbench.hint")
                .opacity(move || if visible.get() { 1.0_f32 } else { 0.0 })
                .scale(move || {
                    if visible.get() || reduce_motion() {
                        1.0_f32
                    } else {
                        0.94
                    }
                })
                .transition()
                .duration(duration)
                .ease_bezier(0.34, 1.38, 0.64, 1.0)
                .relative()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .rounded(px(7.0))
                .px(px(9.0))
                .py(px(4.0))
                .bg(|| color("ink-1"))
                .text_color(|| color("paper"))
                .child(
                    view()
                        .absolute()
                        .w(px(6.0))
                        .h(px(6.0))
                        .bg(|| color("ink-1"))
                        .rotate(nsh_core::geometry::radians(std::f32::consts::FRAC_PI_4))
                        .style_when(move || side.get() == Placement::Top, |v| v.bottom(px(-3.0)))
                        .style_when(move || side.get() == Placement::Bottom, |v| v.top(px(-3.0)))
                        .style_when(move || side.get() == Placement::Left, |v| v.right(px(-3.0)))
                        .style_when(move || side.get() == Placement::Right, |v| v.left(px(-3.0))),
                )
                .max_w(px(260.0))
                .flex_wrap()
                .child(text(label).text_size(px(11.5)))
                .child(dynamic(move || {
                    if !mounted.get() {
                        return None;
                    }
                    shortcut().map(|keys| {
                        text(keys)
                            .font_family("Cascadia Mono, Consolas, monospace")
                            .text_size(px(11.0))
                            .px(px(4.0))
                            .rounded(px(3.0))
                            .border(px(1.0))
                            .border_color(|| color("paper"))
                    })
                }))
                .child(dynamic(move || {
                    if !mounted.get() {
                        return None;
                    }
                    reason().map(|message| text(message).text_size(px(11.5)).max_w(px(240.0)))
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delays_respect_actual_track_group_focus_and_motion_preference() {
        let delay =
            |reason, motion, reduced, last| wait(Group::Rail, reason, motion, reduced, last);
        assert_eq!(delay(HintReason::Pointer, 760, false, None), 800);
        assert_eq!(delay(HintReason::Pointer, 0, false, None), 680);
        for (group, age, want) in [
            (Group::Rail, 349, 140),
            (Group::Rail, 350, 140),
            (Group::Rail, 351, 680),
            (Group::Mode, 120, 680),
        ] {
            assert_eq!(
                delay(
                    HintReason::Pointer,
                    0,
                    false,
                    Some((group, Duration::from_millis(age)))
                ),
                want
            );
        }
        assert_eq!(delay(HintReason::Focus, 760, false, None), 220);
        assert_eq!(delay(HintReason::Pointer, 760, true, None), 260);
    }
}
