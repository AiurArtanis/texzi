pub(crate) const MIN_CLIENT_WIDTH: f32 = 335.0;
pub(crate) const MIN_CLIENT_HEIGHT: f32 = 240.0;
pub(super) const DEFAULT_SIDEBAR_WIDTH: f32 = 232.0;

// NSH already reports the per-monitor client in DIPs. Apply only the
// user's factor, keeping the smallest supported workbench reachable.
pub(super) fn ui_scale(prefs: &crate::settings::Settings) -> f32 {
    let requested = prefs
        .effective(crate::settings::UI_ZOOM, None)
        .0
        .as_u64()
        .unwrap() as f32
        / 100.0;
    if requested == 1.0 {
        return 1.0;
    }
    fit_scale(
        requested,
        responsive_client_width().unwrap_or(f32::INFINITY),
        responsive_client_height().unwrap_or(f32::INFINITY),
    )
}

fn fit_scale(requested: f32, width: f32, height: f32) -> f32 {
    requested
        .min(width / MIN_CLIENT_WIDTH)
        .min(height / MIN_CLIENT_HEIGHT)
        .max(1.0)
}

#[test]
fn zoom_uses_dips_and_recovers_after_resizing() {
    for dpi in [1.0, 1.25, 1.5] {
        assert_eq!(
            fit_scale(2.05, (960.0 * dpi) / dpi, (640.0 * dpi) / dpi),
            2.05
        );
    }
    assert_eq!(fit_scale(2.05, 335.0, 640.0), 1.0);
    assert_eq!(fit_scale(2.05, 960.0, 360.0), 1.5);
}

const DRAWER_BELOW: f32 = 600.0;
const FULL_SIDEBAR_AT: f32 = 760.0;
const SIDEBAR_AT_BREAKPOINT: f32 = 196.0;
pub(super) const DEFAULT_TOOLBOX_WIDTH: f32 = 252.0;
const TOOLBOX_IN_COMPACT_WINDOW: f32 = 212.0;
pub(super) const MAX_TOOLBOX_WIDTH: f32 = 360.0;
const DRAWER_TRAILING_GAP: f32 = 28.0;
pub(super) const MAX_SIDEBAR_WIDTH: f32 = 560.0;
pub(super) const MIN_TOOLBOX_WIDTH: f32 = 120.0;

/// The current client width in DIPs, including during a native live resize.
/// The desktop window-state notification is deferred until the drag settles.
pub(super) fn responsive_client_width() -> Option<f32> {
    nsh_core::element::try_os()?;
    let width = nsh_core::element::window().width.0;
    (width.is_finite() && width > 0.0).then_some(width)
}

pub(super) fn responsive_client_height() -> Option<f32> {
    nsh_core::element::try_os()?;
    let height = nsh_core::element::window().height.0;
    (height.is_finite() && height > 0.0).then_some(height)
}

pub(super) fn sidebar_is_drawer(client_width: f32) -> bool {
    client_width < DRAWER_BELOW
}

/// The width that fits beside the text: `narrow` where the drawer ends,
/// growing to `wide` at the full layout and by the free space from there.
fn inline_limit(client_width: f32, narrow: f32, wide: f32) -> f32 {
    if client_width <= FULL_SIDEBAR_AT {
        let t = ((client_width - DRAWER_BELOW) / (FULL_SIDEBAR_AT - DRAWER_BELOW)).clamp(0.0, 1.0);
        narrow + t * (wide - narrow)
    } else {
        wide + client_width - FULL_SIDEBAR_AT
    }
}

pub(super) fn sidebar_width(client_width: f32, preferred_width: f32, drawer: bool) -> f32 {
    let limit = if drawer {
        client_width - DRAWER_TRAILING_GAP
    } else {
        inline_limit(client_width, SIDEBAR_AT_BREAKPOINT, DEFAULT_SIDEBAR_WIDTH)
    };
    preferred_width.min(limit.clamp(0.0, MAX_SIDEBAR_WIDTH))
}

/// The text toolbox has its own width and never follows Explorer. Without a
/// choice by the user it takes the default of the window.
pub(super) fn toolbox_width(client_width: f32, preferred: Option<f32>, drawer: bool) -> f32 {
    let (limit, default) = if drawer {
        (
            client_width - DRAWER_TRAILING_GAP,
            TOOLBOX_IN_COMPACT_WINDOW,
        )
    } else {
        (
            inline_limit(
                client_width,
                TOOLBOX_IN_COMPACT_WINDOW,
                DEFAULT_TOOLBOX_WIDTH,
            ),
            DEFAULT_TOOLBOX_WIDTH,
        )
    };
    preferred
        .unwrap_or(default)
        .min(limit.clamp(0.0, MAX_TOOLBOX_WIDTH))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core,
        element::{Environment, Root},
        platform::Os,
        prelude::*,
    };
    use std::cell::Cell;

    thread_local! {
        static RESIZE: Cell<(f32, bool, f32)> = const { Cell::new((0.0, false, 0.0)) };
    }

    #[component]
    fn LiveResize() -> impl IntoElement {
        effect(|| {
            let width = responsive_client_width().unwrap();
            let drawer = sidebar_is_drawer(width);
            RESIZE.set((
                width,
                drawer,
                sidebar_width(width, DEFAULT_SIDEBAR_WIDTH, drawer),
            ));
        });
        view()
    }

    #[test]
    fn sidebar_is_inline_at_the_exact_design_breakpoint() {
        for (client, drawer, expected) in [
            (335.0, true, 232.0),
            (599.9, true, 232.0),
            (600.0, false, 196.0),
            (680.0, false, 214.0),
            (760.0, false, 232.0),
            (960.0, false, 232.0),
        ] {
            assert_eq!(sidebar_is_drawer(client), drawer);
            assert_eq!(
                sidebar_width(client, DEFAULT_SIDEBAR_WIDTH, drawer),
                expected
            );
        }
    }

    #[test]
    fn inline_width_recovers_the_users_preferred_width_after_growing() {
        assert_eq!(sidebar_width(1200.0, 360.0, false), 360.0);
        assert_eq!(sidebar_width(600.0, 360.0, false), 196.0);
        assert_eq!(sidebar_width(1200.0, 360.0, false), 360.0);
        assert_eq!(sidebar_width(600.0, 176.0, false), 176.0);
        assert_eq!(sidebar_width(MIN_CLIENT_WIDTH, 560.0, true), 307.0);
    }

    #[test]
    fn toolbox_width_has_its_own_defaults_and_range() {
        for (client, drawer, expected) in [
            (335.0, true, 212.0),
            (599.9, true, 212.0),
            (600.0, false, 212.0),
            (680.0, false, 232.0),
            (760.0, false, 252.0),
            (1200.0, false, 252.0),
        ] {
            assert_eq!(toolbox_width(client, None, drawer), expected, "{client}");
        }
        assert_eq!(toolbox_width(1200.0, Some(360.0), false), 360.0);
        assert_eq!(toolbox_width(1200.0, Some(f32::INFINITY), false), 360.0);
        assert_eq!(toolbox_width(600.0, Some(360.0), false), 212.0);
        assert_eq!(toolbox_width(600.0, Some(120.0), false), 120.0);
        assert_eq!(toolbox_width(335.0, Some(360.0), true), 307.0);
    }

    #[test]
    fn core_live_client_width_crosses_the_drawer_breakpoint_before_release() {
        let viewport = Size::new(px(800.0), px(480.0));
        let mut core = Core::new(ApproxTextEngine, viewport);
        core.set_environment(Environment {
            os: Os::Windows,
            window: viewport,
            pixel_ratio: 1.25,
            ..Default::default()
        });
        core.mount_root(&Root::new::<LiveResize>(|| ()));
        for (width, expected_drawer, expected_sidebar) in [
            (760.0, false, 232.0),
            (680.0, false, 214.0),
            (601.0, false, 196.225),
            (599.0, true, 232.0),
            (601.0, false, 196.225),
            (760.0, false, 232.0),
        ] {
            // WM_SIZE updates this environment during the drag. Do not feed
            // a window-state or mouse-release event to the mounted component.
            core.set_viewport(Size::new(px(width), viewport.height));
            for _ in 0..3 {
                core.run_component_tasks();
                let _ = core.commit();
            }
            let (measured_width, drawer, sidebar) = RESIZE.get();
            assert_eq!((measured_width, drawer), (width, expected_drawer));
            assert!((sidebar - expected_sidebar).abs() < 0.01);
        }
    }
}
