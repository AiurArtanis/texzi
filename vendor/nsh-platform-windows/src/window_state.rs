//! What the app reads of its windows and the displays (`WindowRef.state()`,
//! `windowState()`, `displays()`) and the requests that move them
//! (`setMode`, `setBounds`, `setPlacement`, `center`), for any top-level
//! window: the main one, whose state goes into the environment (the
//! engine settles its moves), and the app's own ([`crate::app_window`]),
//! which report theirs as events.
//!
//! Screen points are laid out per monitor ([`screens`]): a window's
//! rectangle converts on the monitor it is on, at that monitor's scale.

mod screens;

use std::cell::RefCell;

use nsh_core::{
    desktop::{Display, DisplayId, WindowFrame, WindowMode, WindowPlacement, WindowState},
    geometry::{Bounds, Points, point},
};
pub(crate) use screens::{Screen, Screens};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::WindowsAndMessaging::*,
};

use crate::{surface::Surface, window};

thread_local! {
    /// The monitors, read once and again when they change ([`refresh`]).
    static SCREENS: RefCell<Option<Screens>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static TEST_SCREEN_READ: RefCell<Option<Screens>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct TestScreenRead {
    saved_cache: Option<Screens>,
    // The read override and production cache belong to this test's UI thread.
    _thread_only: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(test)]
impl TestScreenRead {
    pub(crate) fn install(first: Screens) -> Self {
        TEST_SCREEN_READ.with(|screens| {
            let mut screens = screens.borrow_mut();
            assert!(screens.is_none(), "a screen override is already installed");
            *screens = Some(first);
        });
        Self {
            saved_cache: SCREENS.with(|screens| screens.take()),
            _thread_only: std::marker::PhantomData,
        }
    }

    pub(crate) fn set_next(&self, next: Screens) {
        // Leave SCREENS intact until production refreshes after the broadcast.
        TEST_SCREEN_READ.with(|screens| screens.replace(Some(next)));
    }
}

#[cfg(test)]
impl Drop for TestScreenRead {
    fn drop(&mut self) {
        TEST_SCREEN_READ.with(|screens| screens.take());
        SCREENS.with(|screens| screens.replace(self.saved_cache.take()));
    }
}

/// Runs `f` with the monitors.
fn with_screens<R>(f: impl FnOnce(&Screens) -> R) -> R {
    SCREENS.with(|s| {
        let mut s = s.borrow_mut();
        f(s.get_or_insert_with(Screens::read))
    })
}

/// Reads the monitors again (`WM_DISPLAYCHANGE`, `WM_DPICHANGED`,
/// `WM_SETTINGCHANGE`): whether the displays changed.
pub(crate) fn refresh() -> bool {
    let next = Screens::read();
    SCREENS.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s
            .as_ref()
            .is_none_or(|old| old.displays() != next.displays());
        *s = Some(next);
        changed
    })
}

/// The displays.
pub(crate) fn displays() -> Vec<Display> {
    with_screens(Screens::displays)
}

/// The display that contains a known top-level native window. Resolves the
/// handle through the same stable display IDs as [`nsh_core::element::desktop::displays`].
pub fn display_for_window(handle: usize) -> Option<DisplayId> {
    if handle == 0 {
        return None;
    }
    state(HWND(handle as *mut std::ffi::c_void))?.display
}

/// A top-level window, not a child of the embedding app's.
pub(crate) fn top_level(hwnd: HWND) -> bool {
    // SAFETY: a plain query of a window of this thread.
    !hwnd.is_invalid() && unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & WS_CHILD.0 == 0
}

fn placement_of(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: a query with a local out value.
    unsafe { GetWindowPlacement(hwnd, &mut placement) }
        .is_ok()
        .then_some(placement)
}

pub(crate) fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: a query with a local out value.
    unsafe { GetWindowRect(hwnd, &mut rect) }
        .is_ok()
        .then_some(rect)
}

/// What a window's rectangle takes beyond what shows of it, in pixels:
/// left, top, right, bottom.
pub(crate) type Margins = (i32, i32, i32, i32);

/// What shows of `hwnd`: its window rectangle without the part of its
/// frame that does not show. Windows 10 and 11 keep a window's resize
/// borders outside its visible edge (left, right and bottom; a few pixels
/// that take the pointer but draw nothing), and a maximized window's frame
/// hangs over its monitor's edges. A window's bounds are what the user
/// sees of it, as on the other platforms.
fn visible_rect(hwnd: HWND) -> Option<RECT> {
    let rect = window_rect(hwnd)?;
    Some(inset(rect, margins(hwnd, rect)))
}

/// What `hwnd`'s rectangle `rect` takes beyond its visible edge now.
fn margins(hwnd: HWND, rect: RECT) -> Margins {
    if window::is_full_screen(hwnd) {
        return (0, 0, 0, 0);
    }
    if zoomed(hwnd) {
        // What hangs over the work area. The compositor's frame bounds
        // follow the window's a moment later: as the window maximizes,
        // when its state is read, they are still its normal frame's.
        return work_area_of(hwnd).map_or((0, 0, 0, 0), |work| {
            (
                (work.left - rect.left).max(0),
                (work.top - rect.top).max(0),
                (rect.right - work.right).max(0),
                (rect.bottom - work.bottom).max(0),
            )
        });
    }
    frame_margins(hwnd, rect)
        .or_else(|| window::normal_margins(hwnd, window::dpi(hwnd)))
        .unwrap_or_else(|| crate::chrome::invisible_frame(hwnd))
}

/// The work area of the monitor `hwnd` is on, in pixels.
fn work_area_of(hwnd: HWND) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain calls with a local out value.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    }
    .then_some(info.rcWork)
}

/// What `rect` takes beyond the frame the desktop compositor shows of
/// `hwnd`: `None` without its answer, or with one that is not of this
/// rectangle (a frame not inside it, or past a frame's width from it).
fn frame_margins(hwnd: HWND, rect: RECT) -> Option<Margins> {
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    let mut frame = RECT::default();
    // SAFETY: a RECT out value, as the attribute is.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    let m = (
        frame.left - rect.left,
        frame.top - rect.top,
        rect.right - frame.right,
        rect.bottom - frame.bottom,
    );
    // A frame's resize border is a few pixels at most (8 at 100%), the
    // same on the left and the right: anything else is a frame the
    // compositor has not caught up with yet (one that just moved).
    let limit = 8 * window::dpi(hwnd) as i32 / 96 + 1;
    let fits = |v: i32| (0..=limit).contains(&v);
    (ok && m.0 == m.2 && fits(m.0) && fits(m.1) && fits(m.3)).then_some(m)
}

/// What `hwnd`'s rectangle takes beyond its visible edge in the normal
/// mode: what its normal rectangle (`rcNormalPosition`, a whole window
/// rectangle) gives and takes. A maximized or full screen window's frame
/// is not its normal one; what it was the last time the window was in
/// the normal mode is ([`crate::window::normal_margins`]), else what the
/// system's frame leaves invisible.
fn normal_margins(hwnd: HWND) -> Margins {
    let dpi = window::dpi(hwnd);
    if !zoomed(hwnd)
        && !window::is_full_screen(hwnd)
        && let Some(m) = window_rect(hwnd).and_then(|rect| frame_margins(hwnd, rect))
    {
        window::set_normal_margins(hwnd, m, dpi);
        return m;
    }
    window::normal_margins(hwnd, dpi).unwrap_or_else(|| crate::chrome::invisible_frame(hwnd))
}

fn inset(rect: RECT, (l, t, r, b): Margins) -> RECT {
    RECT {
        left: rect.left + l,
        top: rect.top + t,
        right: rect.right - r,
        bottom: rect.bottom - b,
    }
}

fn outset(rect: RECT, (l, t, r, b): Margins) -> RECT {
    inset(rect, (-l, -t, -r, -b))
}

/// `WINDOWPLACEMENT`'s rectangles are in workspace coordinates (from the
/// work area's corner) for windows that are not tool windows: the offset
/// to screen pixels on `screen`.
fn workspace_offset(hwnd: HWND, screen: &Screen) -> (i32, i32) {
    // SAFETY: a plain query.
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if ex & WS_EX_TOOLWINDOW.0 != 0 {
        (0, 0)
    } else {
        (
            screen.work.left - screen.native.left,
            screen.work.top - screen.native.top,
        )
    }
}

fn offset(rect: RECT, (dx, dy): (i32, i32)) -> RECT {
    RECT {
        left: rect.left + dx,
        top: rect.top + dy,
        right: rect.right + dx,
        bottom: rect.bottom + dy,
    }
}

/// The monitor `hwnd` is on.
fn screen_of(screens: &Screens, hwnd: HWND, rect: RECT) -> Option<Screen> {
    // SAFETY: a plain query.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    screens
        .of(monitor)
        .or_else(|| screens.native_screen(rect))
        .cloned()
}

/// What `hwnd` is now: its mode, bounds, normal bounds and display.
pub(crate) fn state(hwnd: HWND) -> Option<WindowState> {
    if !top_level(hwnd) {
        return None;
    }
    let rect = visible_rect(hwnd)?;
    let placement = placement_of(hwnd)?;
    let normal_margins = normal_margins(hwnd);
    with_screens(|screens| {
        let screen = screen_of(screens, hwnd, rect)?;
        // SAFETY: plain queries on a live window.
        let (minimized, shown) =
            unsafe { (IsIconic(hwnd).as_bool(), IsWindowVisible(hwnd).as_bool()) };
        // In a background app: the window that would have the keyboard.
        let foreground = window::foreground() == hwnd;
        let full = window::is_full_screen(hwnd);
        let maximized = !full
            && (zoomed(hwnd) || (minimized && placement.flags.contains(WPF_RESTORETOMAXIMIZED)));
        let mode = if full {
            WindowMode::FullScreen
        } else if maximized {
            WindowMode::Maximized
        } else {
            WindowMode::Normal
        };
        // A hidden window is in the mode it shows in.
        let mode = window::held_mode(hwnd).filter(|_| !shown).unwrap_or(mode);
        // Where it is, or returns to, in the normal mode.
        let normal = match window::windowed(hwnd) {
            Some(windowed) if full => {
                let on = screens
                    .native_screen(windowed.rcNormalPosition)
                    .cloned()
                    .unwrap_or_else(|| screen.clone());
                let rect = offset(windowed.rcNormalPosition, workspace_offset(hwnd, &on));
                inset(rect, normal_margins)
            }
            _ if !minimized && !maximized && !full => rect,
            _ => inset(
                offset(placement.rcNormalPosition, workspace_offset(hwnd, &screen)),
                normal_margins,
            ),
        };
        let normal_bounds = screens
            .native_screen(normal)
            .unwrap_or(&screen)
            .bounds(normal);
        let mut state = WindowState::new(
            screen.bounds(rect),
            WindowPlacement::new(mode, normal_bounds),
        );
        state.mode = mode;
        state.minimized = minimized;
        state.visible = shown && !minimized;
        // A window hidden while it had the keyboard can stay the foreground
        // one: the user sees nothing take keys there.
        state.focused = foreground && shown;
        state.content_bounds = content_bounds(hwnd, &screen).unwrap_or(state.bounds);
        state.display = Some(screen.display.id);
        state.scale_factor = window::dpi(hwnd) as f32 / 96.0;
        Some(state)
    })
}

/// The client area of `hwnd` in screen points.
fn content_bounds(hwnd: HWND, screen: &Screen) -> Option<Bounds<Points>> {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: queries with local out values.
    unsafe {
        GetClientRect(hwnd, &mut client).ok()?;
        ClientToScreen(hwnd, &mut origin).ok().ok()?;
    }
    Some(screen.bounds(offset(client, (origin.x, origin.y))))
}

fn zoomed(hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    unsafe { IsZoomed(hwnd) }.as_bool()
}

/// The main window's state, into the environment (the engine holds back
/// moves until they settle).
pub(crate) fn report_main(surface: &Surface) {
    let hwnd = surface.hwnd();
    if !top_level(hwnd) {
        return;
    }
    let state = state(hwnd);
    let mut env = surface.environment.get();
    if env.window_state != state {
        env.window_state = state;
        surface.set_environment(env);
    }
}

/// The displays changed (or may have): tells the engine, and reports the
/// main window again.
pub(crate) fn displays_changed(surface: &Surface) {
    let changed = refresh_displays(surface);
    report_main(surface);
    crate::app_window::work_areas_changed(surface, changed);
}

pub(crate) fn refresh_displays(surface: &Surface) -> bool {
    let changed = refresh();
    if changed {
        let displays = displays();
        surface.control(|c| c.set_displays(displays));
    }
    changed
}

/// The mode `hwnd` itself is in: a hidden window may be held for another
/// ([`window::held_mode`]).
fn own_mode(hwnd: HWND) -> WindowMode {
    if window::is_full_screen(hwnd) {
        WindowMode::FullScreen
    } else if zoomed(hwnd) {
        WindowMode::Maximized
    } else {
        WindowMode::Normal
    }
}

fn hidden(hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    !unsafe { IsWindowVisible(hwnd) }.as_bool()
}

/// Hidden window `hwnd` takes `mode` when it shows: Windows maximizes and
/// restores a window by showing it (`ShowWindow`, `SetWindowPlacement`), so
/// the mode waits, and the window's state reads it meanwhile.
fn hold_mode(hwnd: HWND, mode: WindowMode) {
    let held = Some(mode).filter(|mode| *mode != own_mode(hwnd));
    if window::held_mode(hwnd) != held {
        window::hold_mode(hwnd, held);
        window::report_state(hwnd);
    }
}

/// `hwnd` was shown: it takes the mode it was asked for while hidden.
pub(crate) fn enter_held_mode(hwnd: HWND) {
    if let Some(mode) = window::held_mode(hwnd) {
        set_mode(hwnd, mode);
    }
}

/// Puts `hwnd` in `mode` (doing it again changes nothing). A minimized
/// window stays minimized and comes back in that mode; a hidden one stays
/// hidden and shows in it.
pub(crate) fn set_mode(hwnd: HWND, mode: WindowMode) {
    if !top_level(hwnd) {
        return;
    }
    if hidden(hwnd) {
        hold_mode(hwnd, mode);
        return;
    }
    window::hold_mode(hwnd, None);
    // SAFETY: plain calls on a live window.
    unsafe {
        if IsIconic(hwnd).as_bool() && mode != WindowMode::FullScreen {
            if let Some(mut placement) = placement_of(hwnd) {
                if mode == WindowMode::Maximized {
                    placement.flags |= WPF_RESTORETOMAXIMIZED;
                } else {
                    placement.flags &= !WPF_RESTORETOMAXIMIZED;
                }
                placement.showCmd = SW_SHOWMINIMIZED.0 as u32;
                let _ = SetWindowPlacement(hwnd, &placement);
            }
            return;
        }
        match mode {
            WindowMode::FullScreen => {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                window::set_full_screen(hwnd, true);
            }
            WindowMode::Maximized => {
                window::set_full_screen(hwnd, false);
                if !zoomed(hwnd) {
                    let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                }
            }
            WindowMode::Normal => {
                window::set_full_screen(hwnd, false);
                if zoomed(hwnd) {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
            }
        }
    }
}

/// Moves and sizes `hwnd` (screen points; a field left out keeps its
/// value), out of full screen and maximized first. A hidden window stays
/// hidden: one in another mode shows in the normal mode with these bounds.
pub(crate) fn set_bounds(hwnd: HWND, frame: &WindowFrame) {
    if !top_level(hwnd) {
        return;
    }
    if frame.x.is_none() && frame.y.is_none() && frame.width.is_none() && frame.height.is_none() {
        return;
    }
    if hidden(hwnd) {
        let Some(state) = state(hwnd) else {
            return;
        };
        // Leaving a mode would show it: the bounds it returns to change,
        // and the normal mode waits for it to show.
        // SAFETY: a plain query.
        let minimized = unsafe { IsIconic(hwnd) }.as_bool();
        if state.mode != WindowMode::Normal || own_mode(hwnd) != WindowMode::Normal || minimized {
            let bounds = moved(state.placement.bounds, frame);
            set_placement(hwnd, WindowPlacement::new(WindowMode::Normal, bounds));
            return;
        }
    }
    window::set_full_screen(hwnd, false);
    // SAFETY: plain calls on a live window.
    unsafe {
        if zoomed(hwnd) || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let Some(rect) = window_rect(hwnd) else {
        return;
    };
    let margins = margins(hwnd, rect);
    let visible = inset(rect, margins);
    let target = with_screens(|screens| {
        let current = screen_of(screens, hwnd, visible)?;
        let bounds = moved(current.bounds(visible), frame);
        let target = screens.logical_screen(bounds).unwrap_or(&current);
        Some(outset(target.native_bounds(bounds), margins))
    });
    let Some(target) = target else {
        return;
    };
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    if frame.x.is_none() && frame.y.is_none() {
        flags |= SWP_NOMOVE;
    }
    // SAFETY: a plain call on a live window; SWP_NOZORDER keeps its level.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            target.left,
            target.top,
            target.right - target.left,
            target.bottom - target.top,
            flags,
        )
    };
}

/// `bounds` with what `frame` gives.
pub(crate) fn moved(mut bounds: Bounds<Points>, frame: &WindowFrame) -> Bounds<Points> {
    let finite = |v: Option<Points>| v.filter(|v| v.0.is_finite());
    let positive = |v: Option<Points>| finite(v).filter(|v| v.0 >= 1.0);
    if let Some(x) = finite(frame.x) {
        bounds.origin.x = x;
    }
    if let Some(y) = finite(frame.y) {
        bounds.origin.y = y;
    }
    if let Some(w) = positive(frame.width) {
        bounds.size.width = w;
    }
    if let Some(h) = positive(frame.height) {
        bounds.size.height = h;
    }
    bounds
}

/// Puts `hwnd` in `placement`'s mode with its normal bounds (already
/// fitted on the displays by the core). A hidden window stays hidden and
/// shows in that placement.
pub(crate) fn set_placement(hwnd: HWND, placement: WindowPlacement) {
    if !top_level(hwnd) {
        return;
    }
    let Some(mut native) = placement_of(hwnd) else {
        return;
    };
    let Some(normal) = with_screens(|screens| {
        let screen = screens.logical_screen(placement.bounds)?.clone();
        let rect = outset(screen.native_bounds(placement.bounds), normal_margins(hwnd));
        let workspace = workspace_offset(hwnd, &screen);
        Some(offset(rect, (-workspace.0, -workspace.1)))
    }) else {
        return;
    };
    // SAFETY: plain calls on a live window.
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        let full = window::is_full_screen(hwnd);
        native.flags = WINDOWPLACEMENT_FLAGS(0);
        native.rcNormalPosition = normal;
        if !visible {
            // The bounds now, the mode when it shows.
            if full {
                native.showCmd = SW_SHOWNORMAL.0 as u32;
                window::set_windowed(hwnd, native);
            } else {
                native.showCmd = SW_HIDE.0 as u32;
                let _ = SetWindowPlacement(hwnd, &native);
            }
            hold_mode(hwnd, placement.mode);
            return;
        }
        window::hold_mode(hwnd, None);
        native.showCmd = match placement.mode {
            WindowMode::Maximized => SW_SHOWMAXIMIZED,
            _ => SW_SHOWNORMAL,
        }
        .0 as u32;
        match placement.mode {
            WindowMode::FullScreen if full => {
                // Back to these bounds when it leaves full screen.
                native.showCmd = SW_SHOWNORMAL.0 as u32;
                window::set_windowed(hwnd, native);
            }
            WindowMode::FullScreen => {
                native.showCmd = SW_SHOWNORMAL.0 as u32;
                let _ = SetWindowPlacement(hwnd, &native);
                window::set_full_screen(hwnd, true);
            }
            _ => {
                if full {
                    window::set_windowed(hwnd, native);
                    window::set_full_screen(hwnd, false);
                }
                let _ = SetWindowPlacement(hwnd, &native);
            }
        }
    }
}

/// Centers `hwnd` on display `display`'s work area (the one it is on
/// without it). An explicit target also caps the visible size to its work area.
pub(crate) fn center(hwnd: HWND, display: Option<DisplayId>) {
    if !top_level(hwnd) {
        return;
    }
    let Some(rect) = window_rect(hwnd) else {
        return;
    };
    let margins = margins(hwnd, rect);
    let rect = inset(rect, margins);
    let target = with_screens(|screens| {
        let current = screen_of(screens, hwnd, rect)?;
        Some(centered_rect(screens, &current, rect, margins, display))
    });
    if let Some(r) = target {
        // SAFETY: a plain call on a live window.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum LiveWindowFit {
    Rejected,
    Unconfirmed,
    Confirmed,
}

/// Places an opted-in visible normal window on a known display. On a
/// scale change reapply once at the new DPI, as for the initial placement.
pub(crate) fn fit_live_window(
    hwnd: HWND,
    display: DisplayId,
    bounds: Bounds<Points>,
) -> LiveWindowFit {
    for _ in 0..2 {
        let dpi = window::dpi(hwnd);
        let measured = window_rect(hwnd).map(|rect| margins(hwnd, rect));
        let Some(rect) = with_screens(|screens| {
            let screen = screens.by_id(display)?;
            let extent = if screen.scale == dpi as f32 / 96.0 {
                measured.unwrap_or((0, 0, 0, 0))
            } else {
                (0, 0, 0, 0)
            };
            Some(outset(screen.native_bounds(bounds), extent))
        }) else {
            return LiveWindowFit::Unconfirmed;
        };
        // SAFETY: a move of the retained window on its own UI thread.
        let placed = unsafe {
            SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if placed.is_err() {
            return LiveWindowFit::Rejected;
        }
        if window::dpi(hwnd) == dpi {
            // A successful call can still leave the HWND at a different
            // rectangle. Use the native request as the readback identity.
            return if window_rect(hwnd) == Some(rect) {
                LiveWindowFit::Confirmed
            } else {
                LiveWindowFit::Unconfirmed
            };
        }
    }
    LiveWindowFit::Unconfirmed
}

fn centered_rect(
    screens: &Screens,
    current: &Screen,
    rect: RECT,
    margins: Margins,
    display: Option<DisplayId>,
) -> RECT {
    let explicit = display.and_then(|id| screens.by_id(id));
    let target = explicit.unwrap_or(current);
    let area = target.display.visible_bounds;
    let mut size = current.bounds(rect).size;
    // When moving to a specified display, keep the visible frame inside its
    // work area. Centering on the current display still keeps the window size.
    if explicit.is_some() {
        size.width = size.width.min(area.size.width);
        size.height = size.height.min(area.size.height);
    }
    let bounds = Bounds::new(
        point(
            area.origin.x + (area.size.width - size.width) / 2.0,
            area.origin.y + (area.size.height - size.height) / 2.0,
        ),
        size,
    );
    outset(target.native_bounds(bounds), margins)
}

/// The outer rectangle (pixels) that a window with content `content`
/// (points) gets with its visible top left corner at `origin` (screen
/// points; what shows of it centered on `center_on`'s work area, a
/// rectangle in points, without it) on the display there, its frame
/// `frame` pixels (left, top, right, bottom) at that display's scale, of
/// which `hidden` do not show ([`visible_rect`]): what opening a window
/// asks for.
pub(crate) fn opening_rect(
    content: nsh_core::geometry::Size<Points>,
    origin: Option<nsh_core::geometry::Point<Points>>,
    center_on: Option<Bounds<Points>>,
    display: Option<DisplayId>,
    frame: impl Fn(f32) -> (Margins, Margins),
) -> Option<RECT> {
    with_screens(|screens| {
        let screen = match (origin, center_on, display) {
            (Some(at), ..) => screens.logical_screen(Bounds::new(at, content)),
            (None, Some(area), _) => screens.logical_screen(area),
            (None, None, Some(id)) => screens.by_id(id),
            (None, None, None) => None,
        }
        .or(display.and_then(|id| screens.by_id(id)))
        .or(screens.primary())?;
        let (extents, hidden) = frame(screen.scale);
        // The frame that shows, in points.
        let shown = |a: i32, b: i32| Points((a - b).max(0) as f32 / screen.scale);
        let (l, t) = (shown(extents.0, hidden.0), shown(extents.1, hidden.1));
        let (r, b) = (shown(extents.2, hidden.2), shown(extents.3, hidden.3));
        let area = center_on.unwrap_or(screen.display.visible_bounds);
        let at = origin.unwrap_or(point(
            area.origin.x + (area.size.width - (l + content.width + r)) / 2.0,
            area.origin.y + (area.size.height - (t + content.height + b)) / 2.0,
        ));
        let inner = screen.native_bounds(Bounds::new(point(at.x + l, at.y + t), content));
        Some(outset(inner, extents))
    })
}

/// Sizes `hwnd` to a content of `content` points and places it at `origin`
/// (screen points), centered on `center_on` (screen points) or on the
/// work area of `display` (else the primary one's): what opening a window
/// asks for.
pub(crate) fn open_at(
    hwnd: HWND,
    content: nsh_core::geometry::Size<Points>,
    origin: Option<nsh_core::geometry::Point<Points>>,
    center_on: Option<Bounds<Points>>,
    display: Option<DisplayId>,
) {
    // Twice: moved to a monitor of another scale, the window is scaled
    // with it (`WM_DPICHANGED`); the second time it is at the scale its
    // size is reckoned in.
    for _ in 0..2 {
        let scale = window::dpi(hwnd) as f32 / 96.0;
        let extents = window::frame_extents(hwnd);
        let hidden = normal_margins(hwnd);
        let frame = |at: f32| {
            let k = at / scale;
            let e = |(l, t, r, b): Margins| {
                let e = |v: i32| (v as f32 * k).round() as i32;
                (e(l), e(t), e(r), e(b))
            };
            (e(extents), e(hidden))
        };
        let Some(rect) = opening_rect(content, origin, center_on, display, frame) else {
            return;
        };
        // SAFETY: a plain call on a live window.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
}

/// Sizes `hwnd` to a content of `content` points where it is.
pub(crate) fn size_content(hwnd: HWND, content: nsh_core::geometry::Size<Points>) {
    let scale = window::dpi(hwnd) as f32 / 96.0;
    window::fit_content(
        hwnd,
        (
            (content.width.0 * scale).round() as i32,
            (content.height.0 * scale).round() as i32,
        ),
    );
}

/// The bounds of `hwnd` in screen points, if it is on a display.
pub(crate) fn bounds_of(hwnd: HWND) -> Option<Bounds<Points>> {
    let rect = visible_rect(hwnd)?;
    with_screens(|screens| Some(screen_of(screens, hwnd, rect)?.bounds(rect)))
}

/// `rect` (screen pixels) in screen points, converted on the monitor with
/// most of it: a tray icon's, whose taskbar may be on another monitor than
/// the app's window.
pub(crate) fn screen_bounds(rect: RECT) -> Option<Bounds<Points>> {
    with_screens(|screens| Some(screens.native_screen(rect)?.bounds(rect)))
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::{point, px, size};

    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn screen(id: u64, native: RECT, work: RECT, scale: f32, primary: bool) -> Screen {
        Screen {
            monitor: Default::default(),
            native,
            work,
            scale,
            display: Display::new(DisplayId(id), Bounds::default(), Bounds::default(), primary),
        }
    }

    #[test]
    fn explicit_center_fits_each_axis_without_growing_the_window() {
        let primary = DisplayId(1);
        let other = DisplayId(2);
        let work = rect(0, 0, 800, 600);
        let other_work = rect(800, 0, 2400, 1100);
        let screens = Screens::layout(vec![
            screen(1, work, work, 1.0, true),
            screen(2, other_work, other_work, 1.0, false),
        ]);
        let current = screens.by_id(other).unwrap();

        for (width, height, expected) in [
            (1200, 900, rect(0, 0, 800, 600)),
            (1200, 420, rect(0, 90, 800, 510)),
            (560, 900, rect(120, 0, 680, 600)),
            (560, 420, rect(120, 90, 680, 510)),
        ] {
            // The legacy placement can straddle the surviving monitor.
            let visible = rect(2240, 80, 2240 + width, 80 + height);
            assert_eq!(
                centered_rect(&screens, current, visible, (0, 0, 0, 0), Some(primary)),
                expected,
                "{width} × {height}"
            );
        }

        let visible = rect(1000, 80, 2800, 1280);
        for display in [None, Some(DisplayId(3))] {
            assert_eq!(
                centered_rect(&screens, current, visible, (0, 0, 0, 0), display),
                rect(700, -50, 2500, 1150),
                "an unspecified or disconnected target keeps the current display and size"
            );
        }
    }

    #[test]
    fn explicit_center_uses_negative_work_area_coordinates() {
        let primary = rect(0, 0, 800, 600);
        let other = rect(-800, -160, 0, 600);
        let other_work = rect(-800, -120, 0, 480);
        let screens = Screens::layout(vec![
            screen(1, primary, primary, 1.0, true),
            screen(2, other, other_work, 1.0, false),
        ]);
        let current = screens.by_id(DisplayId(1)).unwrap();

        assert_eq!(
            centered_rect(
                &screens,
                current,
                rect(100, 0, 1300, 900),
                (0, 0, 0, 0),
                Some(DisplayId(2)),
            ),
            other_work
        );
    }

    #[test]
    fn explicit_center_at_120_dpi_fits_the_visible_frame_not_the_resize_border() {
        let native = rect(0, 0, 2560, 1440);
        let work = rect(0, 0, 2560, 1380);
        let screens = Screens::layout(vec![screen(1, native, work, 1.25, true)]);
        let current = screens.by_id(DisplayId(1)).unwrap();
        let margins = (8, 0, 8, 8);
        let fitted = centered_rect(
            &screens,
            current,
            rect(-3, -37, 2563, 1417),
            margins,
            Some(DisplayId(1)),
        );

        assert_eq!(inset(fitted, margins), work);
        assert_eq!(fitted, rect(-8, 0, 2568, 1388));
    }

    #[test]
    fn bounds_change_by_the_fields_given() {
        let start = Bounds::new(point(px(10.0), px(20.0)), size(px(300.0), px(200.0)));
        let frame = WindowFrame {
            width: Some(px(500.0)),
            ..Default::default()
        };
        let next = moved(start, &frame);
        assert_eq!(next.origin, start.origin);
        assert_eq!(next.size, size(px(500.0), px(200.0)));
        let frame = WindowFrame {
            x: Some(px(-40.0)),
            height: Some(px(f32::NAN)),
            ..Default::default()
        };
        let next = moved(start, &frame);
        assert_eq!(next.origin.x, px(-40.0));
        assert_eq!(next.size.height, px(200.0), "not a number keeps the height");
        let frame = WindowFrame {
            width: Some(px(0.0)),
            ..Default::default()
        };
        assert_eq!(moved(start, &frame).size.width, px(300.0));
    }

    /// Windows changes a window's mode by showing it: a hidden window keeps
    /// hidden, reads the mode asked for and takes it when it shows.
    #[test]
    fn a_hidden_window_stays_hidden_in_the_mode_asked_for() {
        if crate::gfx::get().is_err() {
            return;
        }
        let surface = Surface::new(Default::default());
        let hwnd =
            window::create(&surface, "NSH hidden mode test", (300, 200), None, false).unwrap();
        let read = || {
            assert!(hidden(hwnd), "the window was shown");
            state(hwnd).unwrap()
        };
        assert_eq!(read().mode, WindowMode::Normal);
        set_mode(hwnd, WindowMode::Maximized);
        assert_eq!(read().mode, WindowMode::Maximized);
        assert_eq!(read().placement.mode, WindowMode::Maximized);
        assert_eq!(own_mode(hwnd), WindowMode::Normal, "it waits for the show");
        // Bounds are the normal mode's.
        let frame = WindowFrame {
            width: Some(px(420.0)),
            ..Default::default()
        };
        set_bounds(hwnd, &frame);
        assert_eq!(read().mode, WindowMode::Normal);
        assert!((read().placement.bounds.size.width.0 - 420.0).abs() < 1.0);
        set_mode(hwnd, WindowMode::FullScreen);
        assert_eq!(read().mode, WindowMode::FullScreen);
        let bounds = Bounds::new(point(px(120.0), px(90.0)), size(px(360.0), px(240.0)));
        set_placement(hwnd, WindowPlacement::new(WindowMode::Maximized, bounds));
        assert_eq!(read().mode, WindowMode::Maximized);
        set_mode(hwnd, WindowMode::Normal);
        let state = read();
        assert_eq!(state.mode, WindowMode::Normal);
        assert_eq!(window::held_mode(hwnd), None);
        assert!((state.placement.bounds.size.width.0 - 360.0).abs() < 1.0);
        assert!((state.placement.bounds.origin.x.0 - 120.0).abs() < 1.0);
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}
