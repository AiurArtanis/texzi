use super::*;
use nsh_core::element::{Easing, after_render, reduce_motion};

#[cfg(test)]
mod tests;

const RAIL_MS: f32 = 140.0;
const TAB_MS: f32 = 120.0;
const CONTENT_MS: f32 = 90.0;
const SETTLE: Easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);

pub(super) fn rail_duration() -> f32 {
    if reduce_motion() { 0.0 } else { RAIL_MS }
}

pub(super) fn tab_duration() -> f32 {
    if reduce_motion() { 0.0 } else { TAB_MS }
}

#[derive(Clone, Copy, PartialEq)]
enum Activity {
    Files,
    Search,
    Toolbox,
    Settings,
}

fn active_activity(shell: &Shell) -> Option<Activity> {
    if shell.panel.get() == "folder" {
        Some(Activity::Search)
    } else if shell.toolbox_visible() {
        Some(Activity::Toolbox)
    } else if shell.settings_active() {
        Some(Activity::Settings)
    } else if shell.drawer().get() {
        Some(Activity::Files)
    } else {
        None
    }
}

pub(super) fn rail_indicator(
    shell: Rc<Shell>,
    rail: Memo<ActivityRailLayout>,
    height: Signal<f32>,
) -> View {
    const INSET: f32 = 8.0;
    let slot = move || {
        if rail.get().compact {
            34.0
        } else {
            metric("rail")
        }
    };
    let target = computed(move || {
        let layout = rail.get();
        let activity = active_activity(&shell)?;
        let first = layout.top + INSET;
        let top = match activity {
            Activity::Files => first,
            Activity::Search => first + slot(),
            Activity::Toolbox => first + slot() * 2.0,
            Activity::Settings if height.get() > 0.0 => {
                height.get() - layout.bottom - slot() + INSET
            }
            Activity::Settings => return None,
        };
        Some((activity, top))
    });
    let position = animated_value(0.0);
    let previous = stored(None::<(Activity, f32)>);
    let motion = position.clone();
    effect(move || {
        let next = target.get();
        let duration = rail_duration();
        if let Some((activity, top)) = next {
            let old = previous.replace(next);
            if duration > 0.0 && old.is_some_and(|(last, _)| last != activity) {
                // Starting on the same native value replaces its current motion.
                motion.timing(top, duration, SETTLE);
            } else if next != old || duration == 0.0 {
                motion.set(top);
            }
        } else if previous.get().is_some() {
            // Closing one activity and opening its replacement can briefly
            // leave the rail empty in the same update. Keep the old origin
            // until the update has settled.
            let motion = motion.clone();
            after_render(move || {
                if target.try_get() == Some(None) && previous.replace(None).is_some() {
                    motion.stop();
                }
            });
        }
    });
    view()
        .test_id("texzi.activity.selection")
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .w(px(3.0))
        .h(move || px(slot() - INSET * 2.0))
        .rounded(px(2.0))
        .bg(indicator)
        .accessible(false)
        .pointer_events(PointerEvents::None)
        .opacity(move || -> f32 {
            if target.get().is_some() { 1.0 } else { 0.0 }
        })
        .bind_translate_y(&position)
}

pub(super) fn tab_accent(
    accent: View,
    selected: impl Fn() -> bool + Clone + 'static,
    vertical: bool,
) -> View {
    let position = selected.clone();
    crate::origami::ribbon(
        accent
            .test_id("texzi.tab.selection")
            .accessible(false)
            .opacity(move || -> f32 {
                if selected() { 1.0 } else { 0.0 }
            })
            .map(move |view| {
                let offset = move || DefiniteLength::from(px(if position() { 0.0 } else { -3.0 }));
                if vertical {
                    view.translate_y(offset)
                } else {
                    view.translate_x(offset)
                }
            })
            .transition()
            .duration(tab_duration)
            .ease_bezier(0.22, 1.0, 0.36, 1.0),
    )
}

pub(super) fn content_opacity(active: impl Fn() -> bool + 'static) -> AnimatedValue {
    let opacity = animated_value(1.0);
    let previous = stored(false);
    let motion = opacity.clone();
    effect(move || {
        let active = active();
        let old = previous.replace(active);
        if !active || reduce_motion() {
            motion.set(1.0);
        } else if !old {
            motion.set(0.96);
            motion.timing(1.0, CONTENT_MS, SETTLE);
        }
    });
    opacity
}

pub(super) fn content(content: impl IntoElement, active: impl Fn() -> bool + 'static) -> View {
    // Keep the paper and the editor's geometry in place. This paints the
    // current content immediately and never holds focus, edits or scrolling.
    view()
        .test_id("texzi.document.settle")
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bind_opacity(&content_opacity(active))
        .child(content)
}
