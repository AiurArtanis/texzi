//! Geometry only. An anchor carries neither a native handle nor a write permit.
use nsh_core::{
    desktop::{Display, DisplayId, WindowPlacement, WindowPosition},
    geometry::{Bounds, Points, Size, point, px},
    storage::Storage,
};

#[derive(Clone, Copy)]
pub(super) struct Anchor {
    display: DisplayId,
    // Physical pixels relative to the monitor, never global pixels / DPI.
    local: (f32, f32),
    extent: (f32, f32),
    half_height: f32,
}

pub(super) struct Plan {
    pub(super) display: Option<DisplayId>,
    pub(super) position: WindowPosition,
    pub(super) anchor: Option<(f32, f32)>,
    pub(super) center: (f32, f32),
}

pub(super) fn plan(
    anchor: Option<Anchor>,
    connected: &[Display],
    display: Option<DisplayId>,
    saved_display: Option<DisplayId>,
    size: Size<Points>,
) -> Plan {
    // Match Core's restore_bounds lookup before the content is mounted.
    // Never replace the actual placement or persist a projected one here.
    let restored = Storage::get_item(&format!("nsh.window:{}", super::WINDOW_ID))
        .and_then(|raw| serde_json::from_str::<WindowPlacement>(&raw).ok());
    resolve(
        anchor,
        connected,
        display,
        saved_display,
        size,
        restored.map(|p| p.bounds),
    )
}

fn resolve(
    sample: Option<Anchor>,
    connected: &[Display],
    display: Option<DisplayId>,
    saved: Option<DisplayId>,
    size: Size<Points>,
    restored: Option<Bounds<Points>>,
) -> Plan {
    let by_id = |id| connected.iter().find(|d| d.id == id);
    let primary = connected.iter().find(|d| d.primary).or(connected.first());
    let Some(primary) = primary else {
        return Plan {
            display,
            position: WindowPosition::Center,
            anchor: None,
            center: (0., 0.),
        };
    };
    let source = sample.and_then(|s| {
        let d = by_id(s.display)?;
        let scale = d.scale_factor;
        let bounds = d.bounds;
        // A topology change after sampling invalidates the local pixel offsets.
        if !(scale.is_finite()
            && scale > 0.
            && (bounds.size.width.0 * scale - s.extent.0).abs() < 1.
            && (bounds.size.height.0 * scale - s.extent.1).abs() < 1.)
        {
            return None;
        }
        let xy = (
            bounds.origin.x.0 + s.local.0 / scale,
            bounds.origin.y.0 + s.local.1 / scale,
        );
        Some((d, xy, s.half_height / scale))
    });
    let offline = saved.is_some_and(|id| by_id(id).is_none());
    let screen = if offline {
        primary
    } else {
        saved
            .and_then(by_id)
            .or_else(|| source.map(|s| s.0))
            .or_else(|| display.and_then(by_id))
            .unwrap_or(primary)
    };
    let work = screen.visible_bounds;
    let center = |r: Bounds<Points>| (r.center().x.0, r.center().y.0);
    let mut plan = Plan {
        display: Some(screen.id),
        position: WindowPosition::Center,
        anchor: Some(source.map_or_else(|| center(work), |s| s.1)),
        center: center(work),
    };
    // The caller also issues Center after Open when the saved display is gone.
    if offline {
        return plan;
    }
    if let Some(previous) = restored {
        // Same top-strip rule as NSH WindowPlacement::fit_on_displays.
        let mut strip = previous;
        strip.size.height = strip.size.height.min(px(40.));
        let visible = previous.size.width.0 > 0.
            && previous.size.height.0 > 0.
            && connected.iter().any(|d| {
                let work = d.visible_bounds;
                if !strip.intersects(&work) {
                    return false;
                }
                let hit = strip.intersect(&work);
                hit.size.width >= strip.size.width.min(px(100.))
                    && hit.size.height >= strip.size.height.min(px(20.))
            });
        plan.center = if visible {
            center(previous)
        } else {
            center(primary.visible_bounds)
        };
        return plan;
    }
    if let Some((d, (x, y), half)) = source
        && d.id == screen.id
        && let Some(left) = offset(x, work.origin.x.0, work.size.width.0, size.width.0, 12.)
        && let Some(top) = offset(
            y,
            work.origin.y.0,
            work.size.height.0,
            size.height.0,
            12. + half,
        )
    {
        plan.position = WindowPosition::At(point(px(left), px(top)));
        plan.center = (left + size.width.0 / 2., top + size.height.0 / 2.);
    }
    plan
}

// Prefer below/right, flip on each constrained axis independently, then
// choose the roomier edge if neither side can avoid the anchor entirely.
fn offset(at: f32, start: f32, span: f32, length: f32, gap: f32) -> Option<f32> {
    let min = start + 8.;
    let max = start + span - length - 8.;
    if !(min <= max && length > 0. && at.is_finite()) {
        return None;
    }
    let forward = at + gap;
    let back = at - gap - length;
    let value = if forward <= max {
        forward
    } else if back >= min {
        back
    } else if at < start + span / 2. {
        max
    } else {
        min
    };
    Some(value.clamp(min, max))
}

#[cfg(windows)]
pub(super) fn sample(source: &super::windows::ShortcutSource) -> Option<Anchor> {
    if !source.is_current() {
        return None;
    }
    let anchor = native::read(source)?;
    source.is_current().then_some(anchor)
}

#[cfg(windows)]
mod native {
    use super::super::windows::ShortcutSource;
    use super::{Anchor, DisplayId};
    use windows::{
        Win32::{
            Foundation::{HWND, POINT, RECT},
            Graphics::Gdi::{
                ClientToScreen, DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW,
                MONITOR_DEFAULTTONULL, MONITORINFOEXW, MonitorFromPoint,
            },
            UI::{
                HiDpi::{
                    DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext,
                    GetThreadDpiAwarenessContext, LogicalToPhysicalPointForPerMonitorDPI,
                    PhysicalToLogicalPointForPerMonitorDPI,
                },
                WindowsAndMessaging::{
                    EDD_GET_DEVICE_INTERFACE_NAME, GA_ROOT, GUITHREADINFO, GWL_EXSTYLE,
                    GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW,
                    GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, WS_EX_LAYOUTRTL,
                },
            },
        },
        core::PCWSTR,
    };

    fn caret(hwnd: HWND, r: RECT) -> Option<RECT> {
        if r.right < r.left || r.bottom <= r.top {
            return None;
        }
        let mut origin = POINT::default();
        // SAFETY: borrowed HWND and writable stack POINT. rcCaret is logical
        // in the target's DPI context, even when we are per-monitor aware.
        unsafe {
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL.0 != 0
                || !ClientToScreen(hwnd, &mut origin).as_bool()
                || !PhysicalToLogicalPointForPerMonitorDPI(Some(hwnd), &mut origin).as_bool()
            {
                return None;
            }
        }
        let convert = |x, y| {
            let mut p = POINT {
                x: origin.x.checked_add(x)?,
                y: origin.y.checked_add(y)?,
            };
            // SAFETY: the input is a target-logical screen point, updated in place.
            unsafe { LogicalToPhysicalPointForPerMonitorDPI(Some(hwnd), &mut p) }
                .as_bool()
                .then_some(p)
        };
        let a = convert(r.left, r.top)?;
        let b = convert(r.right, r.bottom)?;
        Some(RECT {
            left: a.x,
            top: a.y,
            right: b.x,
            bottom: b.y,
        })
    }

    pub(super) fn read(source: &ShortcutSource) -> Option<Anchor> {
        let mut pid = 0;
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut control = RECT::default();
        // SAFETY: no borrowed handles are retained. All out parameters are local;
        // qualify both ends against the caller's pinned focus generation.
        unsafe {
            if GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
                != DPI_AWARENESS_PER_MONITOR_AWARE
            {
                return None;
            }
            let root = GetForegroundWindow();
            let thread = GetWindowThreadProcessId(root, Some(&mut pid));
            if thread == 0 || !source.owns(root.0 as usize, pid) {
                return None;
            }
            GetGUIThreadInfo(thread, &mut gui).ok()?;
            let focus = gui.hwndFocus;
            if gui.hwndActive != root
                || GetWindowThreadProcessId(focus, Some(&mut pid)) == 0
                || !source.exact_leaf(focus.0 as usize, pid)
                || GetAncestor(focus, GA_ROOT) != root
                || !IsWindowVisible(focus).as_bool()
            {
                return None;
            }
            GetWindowRect(focus, &mut control).ok()?;
        }
        if control.right <= control.left || control.bottom <= control.top {
            return None;
        }
        if gui.hwndCaret == gui.hwndFocus
            && let Some(r) = caret(gui.hwndCaret, gui.rcCaret)
            && r.left >= control.left
            && r.right <= control.right
            && r.right >= r.left
            && r.top >= control.top
            && r.bottom <= control.bottom
            && r.bottom > r.top
            && let Some(anchor) = on_screen(r, true)
        {
            return Some(anchor);
        }
        if gui.hwndFocus == gui.hwndActive {
            return None;
        }
        on_screen(control, false)
    }

    fn on_screen(rect: RECT, is_caret: bool) -> Option<Anchor> {
        let p = POINT {
            x: rect.left.midpoint(rect.right),
            y: rect.top.midpoint(rect.bottom),
        };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: the monitor is only queried, both structures carry the
        // correct sizes and szDevice is the system's terminated device name.
        let name: &[u16] = unsafe {
            let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONULL);
            if monitor.is_invalid()
                || !GetMonitorInfoW(monitor, std::ptr::from_mut(&mut info).cast()).as_bool()
            {
                return None;
            }
            // Mirror NSH window_state/screens.rs stable display identity.
            if EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                0,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
            .as_bool()
                && device.DeviceID[0] != 0
            {
                &device.DeviceID
            } else {
                &info.szDevice
            }
        };
        let end = name.iter().position(|&c| c == 0)?;
        let id = DisplayId::from_name(String::from_utf16_lossy(&name[..end]).as_bytes());
        let screen = info.monitorInfo.rcMonitor;
        Some(Anchor {
            display: id,
            local: (
                (rect.left as f32 + rect.right as f32) * 0.5 - screen.left as f32,
                (rect.top as f32 + rect.bottom as f32) * 0.5 - screen.top as f32,
            ),
            extent: (
                (screen.right - screen.left) as f32,
                (screen.bottom - screen.top) as f32,
            ),
            half_height: if is_caret {
                (rect.bottom as f32 - rect.top as f32) * 0.5
            } else {
                0.
            },
        })
    }
}

#[cfg(test)]
mod tests;
