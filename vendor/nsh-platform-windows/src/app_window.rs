//! The app's own windows besides its main one (`<Window>`, `window()`,
//! `Window.open`): each shows a dialog root (a `modal` node, anywhere in
//! the tree) of the same engine in a top-level window of its own instead of
//! over the main window. The engine, the JS runtime and the core stay one,
//! so the windows share the app's state.
//!
//! - **Opening** ([`open`]): the root view leaves the main window's tree and
//!   is the root of a tree of its own, whose changes ask its window to draw
//!   ([`NshView::set_invalidate`]), and which [`crate::render::window_frame`]
//!   draws whole into the window's own swap chain (composed, see-through,
//!   for a transparent window or one with a system backdrop). The window's
//!   kind picks its native class of window ([`crate::shell::styles`]): an
//!   owned window for dialogs, a tool window for panels, popups and
//!   overlays; a modal dialog disables its owner while it shows. It opens
//!   hidden, at its size and place (or the placement the core kept), and
//!   shows once its first frame is drawn.
//! - Its size is reported to the core as the root's
//!   (`EngineControl::set_root_size`), which lays the root out at it.
//! - Its input is the surface's: while one of its messages is handled, the
//!   surface's input picks views in its root ([`enter`],
//!   [`Surface::input_root`]).
//! - **Native content**: web views and the windows of native components
//!   inside it belong to it: a web view is composed in the window's own
//!   composition ([`compose`], made with its first web view) and parented
//!   to it, a component's window is its child, each placed where its frame
//!   drew the view. Each window exposes its own accessibility tree.
//! - **Closing**: the user's close is reported (`ClosePress`) and, with
//!   `closeOnPress`, carried out at once: the window hides and reports
//!   `Closed`, and the app removes the root, which destroys it
//!   ([`removed`]). Escape, losing the focus and the parent closing hide it
//!   the same way when its policies say so. Windows it owns are let go of
//!   first, so they stay until the app removes them too.
//! - **State**: its mode, bounds, focus and display are reported as
//!   `WindowEvent::State` on its root; a move or a resize once it settles.
//!   The area of its hidden title bar goes before it
//!   (`WindowEvent::TitleBar`): reported as soon as the window is made, so
//!   the app's first frame reserves it, and again whenever it changes.

pub(crate) mod draft_entry;
#[cfg(test)]
mod native_topology_tests;
mod work_area;

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};

use nsh_core::{
    Bounds, Color, EdgeInsets, EventKind, EventPayload, NodeId, Points, ROOT_ID, Size,
    desktop::{
        Backdrop, CloseReason, DesktopCommand, Display, OpenWindow, WindowCloseCause, WindowEvent,
        WindowKind, WindowPosition, WindowRequest, WindowState,
    },
    geometry::{Edges, point, size},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{BeginPaint, EndPaint, MONITOR_DEFAULTTONULL, MonitorFromWindow, PAINTSTRUCT},
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

use crate::{
    compose::Composition,
    input::KeyEvent,
    surface::Surface,
    view::{Hosted, NshView},
};

/// The timer that shows a window whose first frame did not come in time.
const SHOW_TIMER: usize = 1;
/// How long a window waits for its first frame at most.
const SHOW_WAIT_MS: u32 = 500;
/// The timer that reports a moved or resized window once it settles.
const STATE_TIMER: usize = 2;
/// How long a window must stay put before its new bounds are reported.
const STATE_WAIT_MS: u32 = 150;

/// The work-area message reserves zero for its existing topology recheck.
static NEXT_WORK_AREA_LAYOUT: AtomicUsize = AtomicUsize::new(1);

struct WorkAreaTracker {
    win10_blitz: bool,
    close_control: &'static str,
    location: RefCell<work_area::Tracker>,
    layout: RefCell<work_area::LayoutReadback>,
    moving: Cell<bool>,
    work_area_changed_during_move: Cell<bool>,
    drag_start: Cell<Option<DragStart>>,
}

#[derive(Clone, Copy)]
struct DragStart {
    location: work_area::Location,
    native_after_dpi_resize: Option<RECT>,
}

impl WorkAreaTracker {
    fn for_window(policy: Option<crate::app::WorkAreaWindow>, id: &str) -> Option<Self> {
        let policy = policy.filter(|policy| policy.window_id == id)?;
        Some(Self {
            win10_blitz: needs_blitz_region(id, crate::system::os_build()),
            close_control: policy.close_control,
            location: RefCell::default(),
            layout: RefCell::default(),
            moving: Cell::new(false),
            work_area_changed_during_move: Cell::new(false),
            drag_start: Cell::new(None),
        })
    }

    fn finish_move(&self, hwnd: HWND) {
        self.moving.set(false);
        if self.work_area_changed_during_move.replace(false) {
            // SetWindowPos can dispatch a topology change before returning.
            // Recheck the HWND after this native transaction has unwound.
            // SAFETY: this only posts to our retained window.
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    crate::window::WM_NSH_WORK_AREA,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}

/// A window of the app's own.
pub(crate) struct AppWindow {
    role: EditorWindow,
    /// The dialog root it shows.
    id: NodeId,
    hwnd: HWND,
    view: NshView,
    /// Its owner, which it stays above (and disables while it is modal).
    owner: Option<HWND>,
    modal: bool,
    /// What shows it, see-through where the app draws nothing (transparent
    /// windows, system backdrops, click-through windows).
    composition: Option<Rc<Composition>>,
    /// The composition of its web views and composed components while it
    /// has some (each holds it): the see-through one, else one over its
    /// swap chain.
    web: RefCell<Weak<Composition>>,
    /// The hosted items and the composed items (web views) its last frame
    /// drew.
    placed: RefCell<Vec<(Rc<dyn Hosted>, RECT)>>,
    composed: RefCell<Vec<Rc<dyn Hosted>>>,
    swap: RefCell<Option<crate::gfx::SwapChain>>,
    /// Successful presents in this window, including across swap-chain changes.
    presentation: Cell<u64>,
    /// The device generation and pressure decision used by the last presented card.
    local_glass_pressure: Cell<Option<(u64, bool)>>,
    /// The scale of the swap chain's target.
    target_scale: Cell<f32>,
    /// Its client area in pixels, and its scale.
    pixels: Cell<(u32, u32)>,
    scale: Cell<f32>,
    /// A `WM_PAINT` is asked for.
    invalid: Cell<bool>,
    /// Placing native children can synchronously send another paint or resize.
    painting: Cell<bool>,
    repaint: Cell<bool>,
    /// It was sized and placed as the app opened it ([`place`]): until
    /// then its size is the system's default, which is reported to nobody.
    positioned: Cell<bool>,
    /// The size last reported to the core.
    reported: Cell<Option<Size<Points>>>,
    /// It was shown once (its first frame drawn).
    opened: Cell<bool>,
    draft_focus_pending: Cell<Option<std::time::Instant>>,
    draft_focus_requested: Cell<bool>,
    draft_show_stage: Cell<u8>,
    draft_showing: Cell<bool>,
    draft_foreground_result: Cell<Option<bool>>,
    draft_first_focus: Cell<Option<[bool; 3]>>,
    draft_was_foreground: Cell<bool>,
    click: RefCell<Option<Rc<draft_entry::Entry>>>,
    /// The app hid it before its first show (`WindowRef.hide()` while its
    /// root rendered): the first show does not show it.
    hidden: Cell<bool>,
    /// A policy hid it, reported as `Closed`: it waits for the app to
    /// remove its root.
    closed: Cell<bool>,
    /// The state last reported.
    state: Cell<Option<WindowState>>,
    work_area: Option<WorkAreaTracker>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorWindow {
    Workbench,
    Draft,
    Other,
}

impl EditorWindow {
    fn declared(id: &str) -> Self {
        match id {
            "main" => Self::Workbench,
            "texzi-blitz" => Self::Draft,
            _ => Self::Other,
        }
    }
}

// The registration HWND hosts the Surface, not Texzi's declared main window.
// Never fall back to that hidden host for a detached or ambiguous editor.
pub(crate) fn workbench(surface: &Surface) -> Option<(NodeId, HWND)> {
    unique_workbench(surface.windows.borrow().iter().map(|w| {
        (
            w.role,
            w.opened.get() && !w.closed.get() && !w.hidden.get(),
            (w.id, w.hwnd),
        )
    }))
}

fn unique_workbench<T>(windows: impl IntoIterator<Item = (EditorWindow, bool, T)>) -> Option<T> {
    let mut active = windows.into_iter().filter_map(|(role, live, identity)| {
        (role == EditorWindow::Workbench && live).then_some(identity)
    });
    let main = active.next()?;
    active.next().is_none().then_some(main)
}

fn draft_can_receive(
    role: EditorWindow,
    foreground: bool,
    busy: bool,
    previous: Option<EditorWindow>,
) -> bool {
    role == EditorWindow::Draft
        && foreground
        && !busy
        && matches!(previous, None | Some(EditorWindow::Workbench))
}

pub(crate) fn draft_focus_snapshot(
    surface: &Surface,
) -> Option<(bool, bool, bool, Option<bool>, Option<[bool; 3]>)> {
    let windows = surface.windows.try_borrow().ok()?;
    let mut drafts = windows.iter().filter(|w| {
        w.role == EditorWindow::Draft && w.opened.get() && !w.closed.get() && !w.hidden.get()
    });
    let window = drafts.next()?;
    if drafts.next().is_some() {
        return None;
    }
    let foreground = crate::window::foreground() == window.hwnd;
    if foreground {
        window.draft_was_foreground.set(true);
    }
    // SAFETY: read only this UI thread's actual OS keyboard target.
    let field = foreground
        && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() } == window.hwnd
        && control_with_id(&window.view, "texzi.blitz.keyboard-input").is_some_and(|v| {
            v.kind() == nsh_core::ViewKind::Input
                && crate::text_input::diagnostic_target(surface, &v)
        });
    Some((
        window.draft_focus_requested.get(),
        foreground,
        field,
        window.draft_foreground_result.get(),
        window.draft_first_focus.get(),
    ))
}

// A cross-thread foreground request may finish after ShowWindow and
// SetForegroundWindow return. Complete only the pending handoff, never an
// ordinary later activation, and never switch the foreground from here.
pub(crate) fn draft_got_focus(surface: &Rc<Surface>, id: NodeId) {
    // WM_SETFOCUS may be synchronous during window creation/destruction.
    // Release the registry borrow before the input can dispatch any events.
    let draft = surface.windows.try_borrow().ok().and_then(|windows| {
        windows
            .iter()
            .find(|w| {
                w.id == id && w.role == EditorWindow::Draft && w.draft_focus_pending.get().is_some()
            })
            .cloned()
    });
    if let Some(window) = draft {
        focus_draft_input(surface, &window);
    }
}

fn focus_draft_input(surface: &Rc<Surface>, window: &AppWindow) {
    if window.role != EditorWindow::Draft
        || window.hidden.get()
        || window.closed.get()
        || crate::window::foreground() != window.hwnd
        || !window
            .draft_focus_pending
            .take()
            .is_some_and(|since| since.elapsed() < std::time::Duration::from_millis(200))
    {
        return;
    }
    let previous = crate::text_input::focused(surface)
        .map(|v| get(surface, window_of(surface, &v)).map_or(EditorWindow::Other, |w| w.role));
    if !draft_can_receive(
        window.role,
        crate::window::foreground() == window.hwnd,
        crate::system::dialog_shown(surface)
            || crate::keyboard::focused_in(surface, window.id).is_some(),
        previous,
    ) {
        return;
    }
    let Some(field) = control_with_id(&window.view, "texzi.blitz.keyboard-input") else {
        return;
    };
    if field.kind() == nsh_core::ViewKind::Input
        && field.attached()
        && window_of(surface, &field) == window.id
        && crate::window::foreground() == window.hwnd
    {
        let _root = enter(surface, window.id);
        crate::text_input::restore_menu_focus(surface, &field);
    }
}

/// The window showing dialog root `id`.
fn get(surface: &Surface, id: NodeId) -> Option<Rc<AppWindow>> {
    surface
        .windows
        .borrow()
        .iter()
        .find(|w| w.id == id)
        .cloned()
}

/// Observes this window's own swap chain and optionally requests a frame.
pub(crate) fn presentation(surface: &Surface, id: NodeId, request: bool) -> Option<u64> {
    let window = get(surface, id)?;
    // SAFETY: the window is retained on its UI thread.
    if window.closed.get()
        || !unsafe { IsWindowVisible(window.hwnd) }.as_bool()
        || unsafe { IsIconic(window.hwnd) }.as_bool()
    {
        return None;
    }
    let frame = window.presentation.get();
    if request {
        invalidate(&window);
    }
    Some(frame)
}

/// Samples pressure while a recently presented eligible card is still visible.
pub(crate) fn refresh_local_glass_pressure(surface: &Surface) {
    let Ok(windows) = surface.windows.try_borrow() else {
        return;
    };
    let generation = crate::gfx::generation();
    let mut interested = windows
        .iter()
        .filter_map(|window| {
            let allowed = visible_local_glass(window.local_glass_pressure.get(), generation, || {
                !window.closed.get() && crate::gfx::composed(window.hwnd)
                    // SAFETY: the live HWND is retained by this UI thread.
                    && !unsafe { MonitorFromWindow(window.hwnd, MONITOR_DEFAULTTONULL) }.is_invalid()
            })?;
            Some((window, allowed))
        })
        .peekable();
    if let Some(allowed) = crate::gfx::refresh_local_glass_pressure(interested.peek().is_some()) {
        for (window, presented) in interested {
            if allowed != presented {
                invalidate(window);
            }
        }
    }
}

fn visible_local_glass(
    presented: Option<(u64, bool)>,
    generation: u64,
    visible: impl FnOnce() -> bool,
) -> Option<bool> {
    let (device, allowed) = presented?;
    (device == generation && visible()).then_some(allowed)
}

/// Whether dialog root `id` is shown in a window of its own.
pub(crate) fn is_window(surface: &Surface, id: NodeId) -> bool {
    surface.windows.borrow().iter().any(|w| w.id == id)
}

/// The dialog roots shown in windows of their own.
pub(crate) fn ids(surface: &Surface) -> Vec<NodeId> {
    surface.windows.borrow().iter().map(|w| w.id).collect()
}

/// The native window showing dialog root `id`.
pub(crate) fn hwnd_of(surface: &Surface, id: NodeId) -> Option<HWND> {
    get(surface, id).map(|w| w.hwnd)
}

pub(crate) fn drop_hwnd(surface: &Surface, id: NodeId) -> Option<HWND> {
    get(surface, id)
        .filter(|window| !window.closed.get() && !window.hidden.get())
        .map(|window| window.hwnd)
}

pub(crate) fn has_transparent_composition(surface: &Surface, hwnd: HWND) -> bool {
    surface.windows.try_borrow().is_ok_and(|windows| {
        windows.iter().any(|window| {
            window.hwnd == hwnd && !window.closed.get() && window.composition.is_some()
        })
    })
}

/// Whether the application window owning this mounted node has a composed
/// swap chain and DWM's tabbed-window backdrop. Call on the UI thread.
pub fn node_has_mica_alt(id: NodeId) -> bool {
    use windows::Win32::Graphics::Dwm::{
        DWMSBT_TABBEDWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DwmGetWindowAttribute,
    };

    let Some(surface) = crate::surface::task_surface() else {
        return false;
    };
    let Some(view) = surface.view(id) else {
        return false;
    };
    let Some(window) = get(&surface, window_of(&surface, &view)) else {
        return false;
    };
    if window.closed.get() || window.composition.is_none() {
        return false;
    }
    let mut kind = 0i32;
    // SAFETY: this live window belongs to the UI thread and kind is a writable DWORD.
    let result = unsafe {
        DwmGetWindowAttribute(
            window.hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&mut kind as *mut i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    result.is_ok() && kind == DWMSBT_TABBEDWINDOW.0
}

/// Every native window the app currently has open on `surface`.
pub(crate) fn hwnds(surface: &Surface) -> Vec<HWND> {
    surface.windows.borrow().iter().map(|w| w.hwnd).collect()
}

/// The app window with the keyboard focus, for test steps that act on the
/// focused window (the host is not one).
pub(crate) fn focused_hwnd(surface: &Surface) -> Option<HWND> {
    surface
        .windows
        .borrow()
        .iter()
        .find(|w| w.state.get().is_some_and(|state| state.focused))
        .map(|w| w.hwnd)
}

/// The window a dialog the app raised without naming a window
/// (`AlertDialog.show`) shows over: the app window with the keyboard
/// focus, else the oldest one; `ROOT_ID` when the app has none (a dialog
/// of the host itself).
pub(crate) fn dialog_window(surface: &Surface) -> NodeId {
    let windows = surface.windows.borrow();
    windows
        .iter()
        .find(|w| w.state.get().is_some_and(|state| state.focused))
        .or_else(|| windows.first())
        .map_or(ROOT_ID, |w| w.id)
}

/// The root view of the window showing dialog root `id`: what its
/// overlays and the dialogs presented in it are inserted into.
pub(crate) fn root_view(surface: &Surface, id: NodeId) -> Option<NshView> {
    get(surface, id).map(|w| w.view.clone())
}

/// The window `view` shows in: the dialog root of the window of the app's
/// own its tree is in, else `ROOT_ID` (the main window's tree, or none).
pub(crate) fn window_of(surface: &Surface, view: &NshView) -> NodeId {
    let mut top = view.clone();
    while let Some(p) = top.parent_view() {
        top = p;
    }
    if top != surface.root && is_window(surface, top.id()) {
        top.id()
    } else {
        ROOT_ID
    }
}

/// The native window `view` shows in (the main window's when it is in
/// none of the app's own).
pub(crate) fn hwnd_showing(surface: &Surface, view: &NshView) -> HWND {
    match window_of(surface, view) {
        ROOT_ID => surface.hwnd(),
        id => hwnd_of(surface, id).unwrap_or_else(|| surface.hwnd()),
    }
}

/// The composition the web views and composed components of the window
/// showing dialog root `id` are in, and its native window: made with the
/// first of them.
#[cfg_attr(not(feature = "webview"), allow(dead_code))]
pub(crate) fn compose(
    surface: &Surface,
    id: NodeId,
) -> windows::core::Result<(HWND, Rc<Composition>)> {
    let Some(window) = get(surface, id) else {
        return Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_HANDLE,
        ));
    };
    if let Some(c) = window.composition.clone() {
        *window.web.borrow_mut() = Rc::downgrade(&c);
        return Ok((window.hwnd, c));
    }
    if let Some(c) = window.web.borrow().upgrade() {
        return Ok((window.hwnd, c));
    }
    let c = Composition::new(window.hwnd)?;
    *window.web.borrow_mut() = Rc::downgrade(&c);
    invalidate(&window);
    Ok((window.hwnd, c))
}

/// The native window of window `id` (`ROOT_ID`: the main one).
fn window_hwnd(surface: &Surface, id: NodeId) -> Option<HWND> {
    if id == ROOT_ID {
        let hwnd = surface.hwnd();
        return crate::window_state::top_level(hwnd).then_some(hwnd);
    }
    hwnd_of(surface, id)
}

fn report(surface: &Surface, id: NodeId, event: WindowEvent) {
    surface.event(id, EventKind::Window, EventPayload::Window(Box::new(event)));
}

/// A desktop command addressed to dialog root `id`.
pub(crate) fn command(
    surface: &Rc<Surface>,
    id: NodeId,
    view: Option<&NshView>,
    command: &DesktopCommand,
) {
    if let DesktopCommand::OpenWindow(open_window) = command {
        let Some(view) = view else {
            return log::warn!("window: no view {id}");
        };
        return open(surface, view, open_window);
    }
    let Some(window) = get(surface, id) else {
        return log::debug!("window: no window for {id}");
    };
    let hwnd = window.hwnd;
    match command {
        DesktopCommand::SetAttributes(diff) => crate::shell::apply(surface, hwnd, diff),
        DesktopCommand::Request(request) => match request {
            // The app closes its windows by removing their roots; a close
            // asked for anyway is carried out as the user's.
            WindowRequest::Close => closed(surface, id, WindowCloseCause::ClosePress),
            WindowRequest::Hide => {
                // Asked before its first show: it opens hidden.
                window.hidden.set(true);
                draft_entry::withdraw(surface, &window, 37);
                if let Some(tracking) = &window.work_area {
                    tracking.layout.borrow_mut().cancel_dpi_drag();
                }
                crate::file_drop::window_closing(surface, id);
                release_owner(&window);
                // SAFETY: a plain call on the window, alive while listed.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
            WindowRequest::Show | WindowRequest::Focus => {
                window.closed.set(false);
                window.hidden.set(false);
                hold_owner(&window);
                if matches!(request, WindowRequest::Focus) && window.role == EditorWindow::Draft {
                    window.draft_focus_requested.set(true);
                    window
                        .draft_focus_pending
                        .set(Some(std::time::Instant::now()));
                }
                // Capture the OS result for the already-visible draft only.
                // This replaces, never supplements, shell::request(Focus).
                // No registry borrow crosses the synchronous activation.
                if window.role == EditorWindow::Draft
                    && matches!(request, WindowRequest::Focus)
                    && !crate::window::in_background()
                    && crate::window_state::top_level(hwnd)
                    && crate::window::shell(hwnd).is_none_or(|s| s.attrs().focusable)
                    // SAFETY: a retained top-level draft owned by this thread.
                    && unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
                {
                    let result = unsafe {
                        windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd)
                    };
                    window.draft_foreground_result.set(Some(result.as_bool()));
                    if !result.as_bool() {
                        // A later switch is not a delayed native handoff.
                        window.draft_focus_pending.take();
                    }
                } else {
                    crate::shell::request(hwnd, request);
                }
                if matches!(request, WindowRequest::Focus) {
                    focus_draft_input(surface, &window);
                }
                crate::file_drop::sync(surface);
            }
            request @ (WindowRequest::SetBounds(_)
            | WindowRequest::SetContentSize { .. }
            | WindowRequest::SetPlacement(_)
            | WindowRequest::Center { .. })
                if window.opened.get() && window.work_area.is_some() =>
            {
                let tracking = window.work_area.as_ref().unwrap();
                tracking.layout.borrow_mut().cancel_dpi_drag();
                if let Some(before) = native_location(hwnd) {
                    tracking.moving.set(true);
                    crate::shell::request(hwnd, request);
                    tracking.finish_move(window.hwnd);
                    crate::window_state::refresh_displays(surface);
                    report_position(surface, &window, Some(before));
                } else {
                    crate::shell::request(hwnd, request);
                }
            }
            request => {
                crate::shell::request(hwnd, request);
            }
        },
        // A context menu belongs to this window: it is owned by its HWND,
        // and points are converted with its client origin.
        DesktopCommand::PopupMenu { items, at } => crate::chrome::popup(
            surface,
            hwnd,
            surface
                .chrome
                .app_popup(items.clone(), at.map(|p| (p.x.0, p.y.0))),
        ),
        // The application menu, the tray and shortcuts are the host's.
        _ => {}
    }
}

fn opening_style(
    kind: WindowKind,
    attributes: &mut nsh_core::desktop::WindowAttributes,
    clipped_blitz: bool,
) -> crate::shell::Attrs {
    if clipped_blitz {
        // The region clips the client, not the compositor-owned rectangular
        // shadow or backdrop. Let the existing rounded sheet supply the edge.
        // Keep WS_THICKFRAME for sizing and the custom header for dragging.
        attributes.transparent = Some(true);
        attributes.shadow = Some(false);
        attributes.backdrop = Some(Backdrop::None);
    }
    let mut attrs = crate::shell::Attrs::of_kind(kind);
    attrs.merge(attributes);
    attrs
}

/// Shows dialog root `view` in a new window.
fn open(surface: &Rc<Surface>, view: &NshView, open: &OpenWindow) {
    let id = view.id();
    if is_window(surface, id) {
        return;
    }
    let options = &open.options;
    // Presented over the main window by its insertion, earlier in the
    // batch: it leaves the main window's modals and tree.
    crate::navigation::release(surface, view);
    let mut attributes = options.attributes.clone();
    if attributes.title.is_none() {
        attributes.title = Some(main_title(surface));
    }
    let work_area = WorkAreaTracker::for_window(surface.work_area_window.get(), &options.id);
    let resolved = opening_style(
        options.kind,
        &mut attributes,
        work_area.as_ref().is_some_and(|w| w.win10_blitz),
    );
    let owner = open.parent.and_then(|parent| window_hwnd(surface, parent));
    let composed =
        resolved.transparent || resolved.backdrop != Backdrop::None || resolved.click_through;
    let hwnd = match crate::window::create_app_window(
        surface,
        id,
        options.kind,
        &attributes,
        owner,
        composed,
    ) {
        Ok(hwnd) => hwnd,
        Err(err) => return log::error!("window: cannot create a window: {err}"),
    };
    let composition = if composed {
        match crate::compose::Composition::new(hwnd) {
            Ok(c) => Some(c),
            Err(err) => {
                log::warn!("window: no composition, the window is opaque: {err}");
                None
            }
        }
    } else {
        None
    };
    let window = Rc::new(AppWindow {
        role: EditorWindow::declared(&options.id),
        id,
        hwnd,
        view: view.clone(),
        owner,
        modal: options.modal && owner.is_some(),
        composition,
        web: RefCell::default(),
        placed: RefCell::default(),
        composed: RefCell::default(),
        swap: RefCell::new(None),
        presentation: Cell::new(0),
        local_glass_pressure: Cell::new(None),
        target_scale: Cell::new(0.0),
        pixels: Cell::new((0, 0)),
        scale: Cell::new(1.0),
        invalid: Cell::new(false),
        painting: Cell::new(false),
        repaint: Cell::new(false),
        positioned: Cell::new(false),
        reported: Cell::new(None),
        opened: Cell::new(false),
        draft_focus_pending: Cell::new(None),
        draft_focus_requested: Cell::new(false),
        draft_show_stage: Cell::new(0),
        draft_showing: Cell::new(false),
        draft_foreground_result: Cell::new(None),
        draft_first_focus: Cell::new(None),
        draft_was_foreground: Cell::new(false),
        click: RefCell::default(),
        closed: Cell::new(false),
        hidden: Cell::new(false),
        state: Cell::new(None),
        work_area,
    });
    let weak = Rc::downgrade(&window);
    view.set_invalidate(Rc::new(move |_, _| {
        if let Some(window) = weak.upgrade() {
            invalidate(&window);
        }
    }));
    surface.windows.borrow_mut().push(window.clone());
    if let Some(trace) = &surface.performance {
        trace.opened(&options.id, view);
    }
    crate::shell::sync(surface, hwnd, None, resolved);
    place(&window, open);
    window.positioned.set(true);
    hold_owner(&window);
    resized(surface, &window);
    // Shown once the engine has laid out and drawn what it shows: after
    // the batches of the size just reported ([`first_show`]), or after a
    // while if they do not come.
    let target = hwnd.0 as isize;
    surface.control(|c| {
        c.flush(move |_| {
            // SAFETY: posting by handle; a window gone meanwhile ignores it.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(target as *mut _)),
                    crate::window::WM_NSH_SHOW,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        })
    });
    // SAFETY: a timer on the window just made.
    unsafe { SetTimer(Some(hwnd), SHOW_TIMER, SHOW_WAIT_MS, None) };
}

/// Sizes and places a window opening: the placement the core kept, else
/// its default size (its content's), position and display; the mode it
/// opens in waits until it shows.
fn place(window: &AppWindow, open: &OpenWindow) {
    let hwnd = window.hwnd;
    let options = &open.options;
    if let Some(placement) = open.placement {
        crate::window_state::set_placement(hwnd, placement);
        return;
    }
    if let Some(mode) = options.default_mode {
        crate::window_state::set_mode(hwnd, mode);
    }
    let content = options
        .default_size
        .filter(|s| s.width.0 >= 1.0 && s.height.0 >= 1.0)
        .unwrap_or(Size::new(Points(480.0), Points(360.0)));
    let position = options.default_position.or_else(|| {
        // Dialogs open over their parent, as the system's do.
        (options.kind == WindowKind::Dialog && window.owner.is_some())
            .then_some(WindowPosition::ParentCenter)
    });
    let (origin, center_on) = match position {
        Some(WindowPosition::At(at)) => (Some(at), None),
        Some(WindowPosition::ParentCenter) => {
            (None, window.owner.and_then(crate::window_state::bounds_of))
        }
        Some(WindowPosition::Center) => (None, None),
        None if options.display.is_some() => (None, None),
        // Where the system places it.
        None => return crate::window_state::size_content(hwnd, content),
    };
    crate::window_state::open_at(hwnd, content, origin, center_on, options.display);
}

/// A modal window takes the input from its owner while it shows.
fn hold_owner(window: &AppWindow) {
    let (Some(owner), true) = (window.owner, window.modal) else {
        return;
    };
    if let Some(shell) = crate::window::shell(window.hwnd)
        && shell.disabled_owner.replace(Some(owner)).is_none()
    {
        // SAFETY: a plain call on a live window.
        let _ = unsafe { EnableWindow(owner, false) };
    }
}

/// A modal window gives its owner the input back (before it hides, so
/// that the system activates the owner).
fn release_owner(window: &AppWindow) {
    if let Some(shell) = crate::window::shell(window.hwnd)
        && let Some(owner) = shell.disabled_owner.take()
    {
        // SAFETY: a plain call; a window gone meanwhile ignores it.
        let _ = unsafe { EnableWindow(owner, true) };
    }
}

// No HOT_KEYS or window registry borrow may cross synchronous WM_SETFOCUS.
// Fixed first-show categories. Never read text or expose a HWND.
pub(crate) fn draft_show_stage(surface: &Surface) -> Option<u8> {
    let windows = surface.windows.try_borrow().ok()?;
    let mut drafts = windows.iter().filter(|w| w.role == EditorWindow::Draft && !w.closed.get());
    let first = drafts.next()?;
    drafts.next().is_none().then(|| first.draft_show_stage.get())
}

fn ready_receiver(surface: &Rc<Surface>, window: &AppWindow) -> Result<(), u8> {
    if window.role != EditorWindow::Draft || !window.opened.get() || window.closed.get()
        || window.hidden.get() || crate::window::in_background() || crate::system::dialog_shown(surface)
    {
        return Err(3);
    }
    if !crate::window_state::top_level(window.hwnd)
        || !crate::window::shell(window.hwnd).is_some_and(|s| s.attrs().focusable)
    {
        return Err(4);
    }
    if crate::keyboard::focused_in(surface, window.id).is_some() {
        return Err(5);
    }
    // SAFETY: inspect the live UI thread's retained window only.
    if unsafe { !IsWindowVisible(window.hwnd).as_bool() || IsIconic(window.hwnd).as_bool()
        || !windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(window.hwnd).as_bool() }
    {
        return Err(6);
    }
    let field = control_with_id(&window.view, "texzi.blitz.keyboard-input").ok_or(7u8)?;
    if field.kind() != nsh_core::ViewKind::Input || !field.attached() || window_of(surface, &field) != window.id {
        return Err(8);
    }
    Ok(())
}

pub(crate) fn recall_draft(surface: &Rc<Surface>, current: impl Fn() -> bool) -> bool {
    let before = crate::window::foreground();
    let window = {
        let Ok(windows) = surface.windows.try_borrow() else {
            return false;
        };
        let mut drafts = windows
            .iter()
            .filter(|w| w.role == EditorWindow::Draft && !w.closed.get());
        let Some(w) = drafts.next().cloned() else {
            return false;
        };
        if drafts.next().is_some() {
            return false;
        }
        w
    };
    if before.0.is_null()
        || before == window.hwnd
        || ready_receiver(surface, &window).is_err()
        || before != crate::window::foreground()
        || !current()
    {
        return false;
    }
    command(
        surface,
        window.id,
        None,
        &DesktopCommand::Request(WindowRequest::Focus),
    );
    true
}

/// The first frame was drawn (or did not come in time): the window shows,
/// in the mode it opens in.
fn first_show(surface: &Rc<Surface>, window: &AppWindow) {
    // SAFETY: the timer of this window, if it runs.
    let _ = unsafe { KillTimer(Some(window.hwnd), SHOW_TIMER) };
    if window.opened.replace(true) || window.closed.get() {
        return;
    }
    if window.hidden.get() {
        // It opened hidden: the app reads that it is not visible.
        report_now(surface, window);
        return;
    }
    // What the engine sent so far, then a frame of it.
    surface.drain();
    paint(surface, window);
    if window.role == EditorWindow::Draft {
        window
            .draft_focus_pending
            .set(Some(std::time::Instant::now()));
    }
    let guard = (window.role == EditorWindow::Draft)
        .then(|| crate::global_shortcut::first_draft_guard(surface))
        .flatten();
    // ShowWindow can synchronously call state_changed(WM_WINDOWPOSCHANGED).
    // Do not publish visible until this opening's one request is decided.
    // Do not retain the engine's permit across reentrant window messages.
    let guard = guard.map(|check| std::sync::Arc::downgrade(&check));
    window.draft_showing.set(guard.is_some());
    crate::window::show(window.hwnd);
    let mut request = false;
    if window.role == EditorWindow::Draft {
        let stage = match guard {
            None => 1,
            Some(_) if crate::window::foreground() == window.hwnd => 2,
            Some(valid) => match ready_receiver(surface, window) {
                Err(reason) => reason,
                Ok(()) if !valid.upgrade().is_some_and(|check| check()) => 9,
                Ok(()) => {
                    request = true;
                    10
                }
            },
        };
        window.draft_show_stage.set(stage);
    }
    window.draft_showing.set(false);
    if request {
        command(
            surface,
            window.id,
            None,
            &DesktopCommand::Request(WindowRequest::Focus),
        );
    }
    focus_draft_input(surface, window);
    if let Some(trace) = &surface.performance {
        trace.display_begin(&window.view, window.hwnd);
    }
    report_now(surface, window);
}

/// The main window's title (the app's name).
fn main_title(surface: &Surface) -> String {
    let mut text = [0u16; 256];
    // SAFETY: a plain call into a local buffer; 0 for no title.
    let n = unsafe { GetWindowTextW(surface.hwnd(), &mut text) };
    String::from_utf16_lossy(&text[..n.max(0) as usize])
}

/// Asks for `window` to be drawn again (once, however often asked before it
/// is).
fn invalidate(window: &AppWindow) {
    if window.painting.get() {
        window.repaint.set(true);
        return;
    }
    if !window.invalid.replace(true) {
        crate::window::invalidate(window.hwnd);
    }
}

/// Asks for every window of the app's own to be drawn again (the theme
/// changed, the device was lost, ...).
pub(crate) fn invalidate_all(surface: &Surface) {
    let Ok(windows) = surface.windows.try_borrow() else {
        return;
    };
    for window in windows.iter() {
        invalidate(window);
    }
}

/// The app's appearance changed: the windows' frames follow it.
pub(crate) fn appearance_changed(surface: &Surface) {
    let Ok(windows) = surface.windows.try_borrow() else {
        return;
    };
    for window in windows.iter() {
        crate::shell::set_color_scheme(
            surface,
            window.hwnd,
            nsh_core::platform::Appearance::System,
        );
        invalidate(window);
    }
}

/// The color behind the views of the window showing root `id`: none where
/// the window is see-through (the desktop or its backdrop shows), else the
/// default theme's background in the window's scheme.
pub(crate) fn background(surface: &Surface, id: NodeId) -> Color {
    let Some(window) = get(surface, id) else {
        return crate::system::window_background(surface);
    };
    let attrs = crate::window::shell(window.hwnd).map(|s| s.attrs());
    let clear = window.composition.is_some()
        && attrs.is_some_and(|a| a.transparent || a.backdrop != Backdrop::None);
    if clear {
        Color::TRANSPARENT
    } else if crate::shell::dark(surface, window.hwnd) {
        Color(0x0a0a_0aff)
    } else {
        Color(0xffff_ffff)
    }
}

/// Fills the redirection surface of window `hwnd` (root `id`) with its
/// background, unless it is see-through.
fn fill_background(surface: &Surface, id: NodeId, hwnd: HWND) {
    let color = background(surface, id);
    if color.0 & 0xff != 0 {
        crate::window::fill(hwnd, color);
    }
}

fn client_pixels(hwnd: HWND) -> Option<(u32, u32)> {
    let mut rect = RECT::default();
    // SAFETY: query this window into a writable local RECT.
    unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
    Some((
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    ))
}

fn needs_blitz_region(id: &str, build: u32) -> bool {
    id == "texzi-blitz" && (10240..22000).contains(&build)
}

fn clipped_blitz(window: &AppWindow) -> bool {
    window.work_area.as_ref().is_some_and(|w| w.win10_blitz)
}

pub(crate) fn uses_blitz_region(surface: &Surface, hwnd: HWND) -> bool {
    surface
        .windows
        .try_borrow()
        .is_ok_and(|windows| windows.iter().any(|w| w.hwnd == hwnd && clipped_blitz(w)))
}

// Account for any non-client insets reported during transitions. Window
// regions use window coordinates, while the paper fills the client rect.
fn blitz_region(
    origin: (i32, i32),
    pixels: (u32, u32),
    scale: f32,
) -> windows::Win32::Graphics::Gdi::HRGN {
    let (x, y) = origin;
    let diameter = (24.0 * scale).round() as i32;
    // SAFETY: integer pixel bounds. GDI excludes the final scan line and
    // column for round rectangles. Match the native child clipping path.
    unsafe {
        use windows::Win32::Graphics::Gdi::{
            CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_AND,
        };
        let rounded = CreateRoundRectRgn(
            x,
            y,
            x + pixels.0 as i32 + 1,
            y + pixels.1 as i32 + 1,
            diameter,
            diameter,
        );
        if rounded.0.is_null() {
            return rounded;
        }
        let bounds = CreateRectRgn(x, y, x + pixels.0 as i32, y + pixels.1 as i32);
        if bounds.0.is_null() {
            let _ = DeleteObject(rounded.into());
            return bounds;
        }
        let clipped = CombineRgn(Some(rounded), Some(rounded), Some(bounds), RGN_AND);
        let _ = DeleteObject(bounds.into());
        if clipped.0 == 0 {
            let _ = DeleteObject(rounded.into());
            return Default::default();
        }
        rounded
    }
}

fn clip_blitz(hwnd: HWND, pixels: (u32, u32), scale: f32) {
    use windows::Win32::Graphics::Gdi::{DeleteObject, SetWindowRgn};
    let (left, top, _, _) = crate::window::frame_extents(hwnd);
    let region = blitz_region((left, top), pixels, scale);
    // SAFETY: only a successful SetWindowRgn transfers region ownership.
    // If a resize fails, discard the stale (possibly smaller) clipping area.
    unsafe {
        if !region.0.is_null() {
            if SetWindowRgn(hwnd, Some(region), true) != 0 {
                return;
            }
            let _ = DeleteObject(region.into());
        }
        SetWindowRgn(hwnd, None, true);
    }
}

/// The window's client area was resized or moved to another scale: the
/// root view takes its size, which the core lays the root out at.
fn resized(surface: &Surface, window: &AppWindow) {
    // Made at the system's default size (`CW_USEDEFAULT`, most of the
    // screen), which its styles report before it is placed: the app would
    // lay itself out for a window nobody sees.
    if !window.positioned.get() {
        return;
    }
    let pixels = client_pixels(window.hwnd).unwrap_or_default();
    let scale = crate::window::dpi(window.hwnd) as f32 / 96.0;
    let pixels_changed = window.pixels.replace(pixels) != pixels;
    let scale_changed = window.scale.replace(scale) != scale;
    // Minimized: the root keeps its size.
    if pixels.0 == 0 || pixels.1 == 0 {
        return;
    }
    // Update the cached dimensions first: applying the region can send
    // WM_WINDOWPOSCHANGED synchronously.
    if (pixels_changed || scale_changed) && clipped_blitz(window) {
        clip_blitz(window.hwnd, pixels, scale);
    }
    let size = Size::new(
        Points(pixels.0 as f32 / scale),
        Points(pixels.1 as f32 / scale),
    );
    let frame = Bounds::new(Default::default(), size);
    if std::mem::replace(&mut window.view.state_mut().frame, frame) != frame {
        window.view.moved();
    }
    let size_changed = window.reported.replace(Some(size)) != Some(size);
    if size_changed || (window.work_area.is_some() && (pixels_changed || scale_changed)) {
        surface.control(|c| {
            let ticket = window.work_area.as_ref().map(|tracking| {
                let ticket = NEXT_WORK_AREA_LAYOUT
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        Some(n.wrapping_add(1).max(1))
                    })
                    .unwrap();
                tracking.layout.borrow_mut().begin(ticket);
                ticket
            });
            c.set_root_size(window.id, size, EdgeInsets::default());
            if let Some(ticket) = ticket {
                let hwnd = window.hwnd.0 as isize;
                c.flush(move |_| {
                    // SAFETY: post after the root-size layout batches have
                    // been submitted. The receiver validates this layout ticket.
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(hwnd as *mut _)),
                            crate::window::WM_NSH_WORK_AREA,
                            WPARAM(ticket),
                            LPARAM(0),
                        )
                    };
                });
            }
        });
    }
    if size_changed {
        // The dialogs presented in it follow its size.
        crate::navigation::surface_resized(surface, size.width.0, size.height.0);
        crate::system::window_resized(surface, window.id, size.width.0, size.height.0);
    }
    // The primary window's size and scale are the app's `windowSize()`.
    surface.window_environment();
    invalidate(window);
}

/// Draws `window` (`WM_PAINT`, and at once when resized).
fn paint(surface: &Rc<Surface>, window: &AppWindow) {
    if window.painting.replace(true) {
        window.repaint.set(true);
        return;
    }
    window.invalid.set(false);
    let web = window.web.borrow().upgrade();
    // Deferred: the swap chain posts `WM_NSH_PAINT` when it has room, so
    // `invalid` stays set (no second `WM_PAINT` meanwhile).
    let deferred = crate::render::window_frame(
        surface,
        crate::render::WindowFrame {
            root: &window.view,
            hwnd: window.hwnd,
            base: window.composition.as_deref(),
            composition: web.as_deref(),
            swap: &mut window.swap.borrow_mut(),
            presentation: &window.presentation,
            local_glass_pressure: &window.local_glass_pressure,
            target_scale: &window.target_scale,
            size: window.pixels.get(),
            scale: window.scale.get(),
            placed: &window.placed,
            composed: &window.composed,
        },
    );
    window.painting.set(false);
    if deferred {
        window.invalid.set(true);
    } else if window.repaint.replace(false) {
        // A nested WM_PAINT may already have validated the update region.
        // Wake the window after the active frame releases its swap chain.
        window.invalid.set(true);
        // SAFETY: post to this window's UI thread without entering its procedure.
        let _ = unsafe {
            PostMessageW(
                Some(window.hwnd),
                crate::window::WM_NSH_PAINT,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

// --- Policies ---------------------------------------------------------------------------

/// The user asked to close window `id` (`WM_CLOSE`), as `reason` says: the
/// app hears it, and with `closeOnPress` the window closes at once.
pub(crate) fn close_press(surface: &Surface, id: NodeId, reason: CloseReason) {
    let Some(window) = get(surface, id) else {
        return;
    };
    let closes = crate::window::shell(window.hwnd).is_none_or(|s| s.attrs().close_on_press);
    report(surface, id, WindowEvent::ClosePress { reason });
    if closes {
        closed(surface, id, WindowCloseCause::ClosePress);
    }
}

/// Closes window `id` by itself, for `cause`: it hides (the windows it
/// owns with it) and tells the app, which removes its root.
pub(crate) fn closed(surface: &Surface, id: NodeId, cause: WindowCloseCause) {
    let Some(window) = get(surface, id) else {
        return;
    };
    if window.closed.replace(true) {
        return;
    }
    draft_entry::withdraw(surface, &window, 37);
    if let Some(trace) = &surface.performance {
        trace.display_end(&window.view, window.hwnd);
    }
    if let Some(tracking) = &window.work_area {
        tracking.layout.borrow_mut().cancel_dpi_drag();
    }
    crate::file_drop::window_closing(surface, id);
    release_children(surface, window.hwnd, true);
    release_owner(&window);
    // SAFETY: a plain call on the window, alive while listed.
    let _ = unsafe { ShowWindow(window.hwnd, SW_HIDE) };
    report(surface, id, WindowEvent::Closed { cause });
}

/// The windows of the app's own that `owner` owns: they close with it
/// (`report`: told as `ParentClose`), and are let go of, so that the system
/// does not destroy them with it before the app removes their roots.
fn release_children(surface: &Surface, owner: HWND, report: bool) {
    let children: Vec<Rc<AppWindow>> = surface
        .windows
        .borrow()
        .iter()
        .filter(|w| w.owner == Some(owner))
        .cloned()
        .collect();
    for child in children {
        if report {
            closed(surface, child.id, WindowCloseCause::ParentClose);
        } else {
            release_children(surface, child.hwnd, false);
        }
        // SAFETY: a plain call on a live window of this thread.
        unsafe {
            SetWindowLongPtrW(child.hwnd, GWLP_HWNDPARENT, 0);
        }
    }
}

/// Escape in a window with `closeOnEscape` closes it (the keys the app
/// binds come first). True when it did.
pub(crate) fn escape(surface: &Surface, event: &KeyEvent) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    let m = event.modifiers;
    if event.vk != VK_ESCAPE.0 || event.repeat || m.ctrl || m.alt || m.shift || m.meta {
        return false;
    }
    let id = surface.input_root().id();
    let Some(window) = get(surface, id) else {
        return false;
    };
    if !crate::window::shell(window.hwnd).is_some_and(|s| s.attrs().close_on_escape) {
        return false;
    }
    closed(surface, id, WindowCloseCause::Escape);
    true
}

/// Window `hwnd` lost the focus, once the activation settled: with
/// `closeOnBlur` it closes, unless the focus went to a window it owns (a
/// popup of its own) or nowhere of the system's (a menu of its own).
fn blur(surface: &Surface, window: &AppWindow) {
    let hwnd = window.hwnd;
    // SAFETY: a plain query.
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    // In a background app: the window that would have the keyboard.
    let mut active = crate::window::foreground();
    if !visible || window.closed.get() {
        return;
    }
    if !crate::window::shell(hwnd).is_some_and(|s| s.attrs().close_on_blur) {
        return;
    }
    while !active.is_invalid() {
        if active == hwnd {
            return;
        }
        // SAFETY: a plain query.
        active = unsafe { GetWindow(active, GW_OWNER) }.unwrap_or_default();
    }
    closed(surface, window.id, WindowCloseCause::Blur);
}

// --- State ------------------------------------------------------------------------------

/// Window `id` moved, was resized, shown, hidden, focused or put in another
/// mode: reported at once, except a move or a resize, reported once it
/// settles (the end of the user's drag, or a moment without another).
pub(crate) fn state_changed(surface: &Surface, id: NodeId) {
    let Some(window) = get(surface, id) else {
        return;
    };
    if !window.opened.get() {
        return;
    }
    let hwnd = window.hwnd;
    if crate::window::shell(hwnd).is_some_and(|s| s.sizing.get()) {
        return;
    }
    let Some(next) = crate::window_state::state(hwnd) else {
        return;
    };
    let settled = window.state.get().is_some_and(|last| {
        last.mode == next.mode
            && last.minimized == next.minimized
            && last.visible == next.visible
            && last.focused == next.focused
            && last.display == next.display
            && last.scale_factor == next.scale_factor
    });
    if settled {
        // SAFETY: a timer on a live window, restarted by each change.
        unsafe { SetTimer(Some(hwnd), STATE_TIMER, STATE_WAIT_MS, None) };
    } else {
        report_now(surface, &window);
    }
}

fn native_location(hwnd: HWND) -> Option<work_area::Location> {
    work_area::Location::read(crate::window_state::state(hwnd)?)
}

/// A user entered the native moving or sizing loop for this window.
pub(crate) fn move_started(surface: &Surface, id: NodeId) {
    if let Some(window) = get(surface, id)
        && let Some(tracking) = &window.work_area
    {
        let mut layout = tracking.layout.borrow_mut();
        let start = native_location(window.hwnd).map(|location| DragStart {
            location,
            native_after_dpi_resize: layout
                .begin_native_drag(location, || crate::window_state::window_rect(window.hwnd)),
        });
        if start.is_none() {
            layout.cancel_dpi_drag();
        }
        tracking.drag_start.set(start);
    }
}

/// Only the end of an actual native move loop can confirm a user relocation.
pub(crate) fn move_ended(surface: &Surface, id: NodeId) {
    let Some(window) = get(surface, id) else {
        return;
    };
    let Some(tracking) = &window.work_area else {
        state_changed(surface, id);
        return;
    };
    let start = tracking.drag_start.take();
    let mut before = start.map(|start| start.location);
    crate::window_state::refresh_displays(surface);
    if let Some(start) = start {
        let landing = native_location(window.hwnd).and_then(|location| {
            (start.native_after_dpi_resize.is_some() || start.location.display != location.display)
                .then(|| crate::window_state::window_rect(window.hwnd))
                .flatten()
                .map(|native| (location, native))
        });
        let mut layout = tracking.layout.borrow_mut();
        if let Some(native_before) = start.native_after_dpi_resize {
            layout.end_native_drag(start.location, native_before, landing);
            before = None;
        }
        if let Some((location, native)) = landing
            && let Some(target) = crate::window_state::displays()
                .into_iter()
                .find(|display| display.id == location.display)
            && layout.note_dpi_drag(start.location, location, native, &target)
        {
            before = None;
        }
    }
    report_position(surface, &window, before);
}

pub(crate) fn work_areas_changed(surface: &Surface, changed: bool) {
    let windows: Vec<_> = surface
        .windows
        .borrow()
        .iter()
        .filter(|window| window.work_area.is_some() && window.opened.get() && !window.closed.get())
        .cloned()
        .collect();
    for window in windows {
        if let Some(tracking) = &window.work_area
            && tracking.moving.get()
        {
            if changed {
                tracking.work_area_changed_during_move.set(true);
            }
            continue;
        }
        // The open sequence can have marked the window opened before its
        // first show. Leave its placement and initial report to that sequence.
        if native_location(window.hwnd).is_some() {
            report_now(surface, &window);
        }
    }
}

fn report_now(surface: &Surface, window: &AppWindow) {
    report_position(surface, window, None);
}

fn wait_for_layout(
    window: &AppWindow,
    tracking: &WorkAreaTracker,
    state: WindowState,
    current: work_area::Location,
    before_move: Option<work_area::Location>,
) -> bool {
    // The first visible state can arrive before the startup layout (the
    // first-show timer). There is no previously tracked placement to protect.
    if window.state.get().is_none() {
        return false;
    }
    let mut layout = tracking.layout.borrow_mut();
    if !layout.pending()
        && state.scale_factor == window.scale.get()
        && client_pixels(window.hwnd) == Some(window.pixels.get())
    {
        return false;
    }
    layout.defer(current, before_move);
    true
}

fn report_position(
    surface: &Surface,
    window: &AppWindow,
    before_deliberate_move: Option<work_area::Location>,
) {
    // SAFETY: the timer of this window, if it runs.
    let _ = unsafe { KillTimer(Some(window.hwnd), STATE_TIMER) };
    if let Some(tracking) = &window.work_area
        && (tracking.moving.get()
            || window.closed.get()
            || crate::window::shell(window.hwnd).is_some_and(|s| s.sizing.get()))
    {
        return;
    }
    // Its title bar's area, before its first state.
    title_bar_changed(
        surface,
        window.id,
        crate::chrome::title_bar_area(window.hwnd),
    );
    let Some(mut state) = crate::window_state::state(window.hwnd) else {
        return;
    };
    if let Some(tracking) = &window.work_area {
        let Some(current) = work_area::Location::read(state) else {
            tracking.layout.borrow_mut().cancel_dpi_drag();
            if tracking
                .location
                .borrow()
                .can_publish_without_location(state.display)
            {
                report_state(surface, window, state);
            } else {
                report_unconfirmed_state(surface, window, state);
            }
            return;
        };
        tracking
            .layout
            .borrow_mut()
            .read_dpi_position(current, || crate::window_state::window_rect(window.hwnd));
        let before_move = before_deliberate_move.filter(|before| !before.same_position(current));
        if wait_for_layout(window, tracking, state, current, before_move) {
            report_unconfirmed_state(surface, window, state);
            return;
        }
        // A layout ACK can be dispatched inside another native drag;
        // keep the intent until this report reaches a safe boundary.
        let displays = crate::window_state::displays();
        let current_display = displays
            .iter()
            .find(|display| display.id == current.display);
        let at_display_scale =
            current_display.is_none_or(|display| current.at_display_scale(display));
        let Some(deliberate) =
            tracking
                .layout
                .borrow_mut()
                .position_intent(current, before_move, at_display_scale)
        else {
            report_unconfirmed_state(surface, window, state);
            return;
        };
        let decision =
            tracking
                .location
                .borrow_mut()
                .observe(current, &displays, deliberate, |target| {
                    let display = current_display.unwrap_or(target);
                    controls_reachable(surface, window, tracking.close_control, state, display)
                });
        match decision {
            work_area::Decision::Hold => {
                if !at_display_scale {
                    tracking.layout.borrow_mut().defer(current, None);
                }
                report_unconfirmed_state(surface, window, state);
                return;
            }
            work_area::Decision::Publish => {}
            work_area::Decision::Fit(destination) => {
                // SetWindowPos can dispatch position and DPI messages on this
                // thread before it returns. None of them publish an interim fit.
                tracking.moving.set(true);
                let fitted = crate::window_state::fit_live_window(
                    window.hwnd,
                    destination.display,
                    destination.bounds,
                );
                tracking.finish_move(window.hwnd);
                let observed = crate::window_state::state(window.hwnd);
                let actual = observed.and_then(work_area::Location::read);
                if fitted == crate::window_state::LiveWindowFit::Rejected {
                    tracking
                        .location
                        .borrow_mut()
                        .fit_rejected(destination, actual.unwrap_or(current));
                }
                let (Some(result), Some(actual)) = (observed, actual) else {
                    report_unconfirmed_state(surface, window, observed.unwrap_or(state));
                    return;
                };
                if wait_for_layout(window, tracking, result, actual, None) {
                    report_unconfirmed_state(surface, window, result);
                    return;
                }
                let displays = crate::window_state::displays();
                let Some(display) = displays.iter().find(|display| display.id == actual.display)
                else {
                    report_unconfirmed_state(surface, window, result);
                    return;
                };
                if !actual.at_display_scale(display) {
                    tracking.layout.borrow_mut().defer(actual, None);
                }
                if fitted != crate::window_state::LiveWindowFit::Confirmed
                    || !tracking
                        .location
                        .borrow_mut()
                        .confirm_fit(actual, display, || {
                            controls_reachable(
                                surface,
                                window,
                                tracking.close_control,
                                result,
                                display,
                            )
                        })
                {
                    report_unconfirmed_state(surface, window, result);
                    return;
                }
                state = result;
            }
        }
    }
    report_state(surface, window, state);
}

/// Apply the system's suggested outer rectangle once. Only a recognized drag
/// can carry its position intent across this native resize and its layout.
fn apply_dpi_rect(
    surface: &Surface,
    window: Option<&AppWindow>,
    hwnd: HWND,
    rect: RECT,
    scale: f32,
) {
    let resize = window.and_then(|window| {
        let tracking = window.work_area.as_ref()?;
        if window.hwnd != hwnd
            || !window.opened.get()
            || window.closed.get()
            || window.state.get().is_none()
            || tracking.moving.get()
        {
            return None;
        }
        let current = native_location(hwnd)?;
        if !crate::window_state::displays()
            .iter()
            .any(|display| display.id == current.display && display.scale_factor == scale)
        {
            return None;
        }
        let native = crate::window_state::window_rect(hwnd)?;
        let resize = tracking
            .layout
            .borrow()
            .start_dpi_resize(current, native, scale)?;
        Some((window, tracking, resize))
    });
    if let Some((_, tracking, _)) = resize {
        // Suppress reentrant position reports, while WM_SIZE still lays out.
        tracking.moving.set(true);
    }
    // SAFETY: a plain call on this window with the system's suggested rectangle.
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
    if let Some(window) = window {
        resized(surface, window);
    }
    if let Some((window, tracking, resize)) = resize {
        let still_live = !window.closed.get()
            && get(surface, window.id).is_some_and(|live| std::ptr::eq(live.as_ref(), window));
        let state = still_live
            .then(|| crate::window_state::state(hwnd))
            .flatten();
        let actual = state
            .filter(|_| placed.is_ok() && crate::window_state::window_rect(hwnd) == Some(rect))
            .and_then(work_area::Location::read);
        tracking
            .layout
            .borrow_mut()
            .finish_dpi_resize(resize, actual, rect);
        tracking.finish_move(hwnd);
        if let Some(state) = state {
            report_unconfirmed_state(surface, window, state);
        }
    }
}

fn report_unconfirmed_state(surface: &Surface, window: &AppWindow, observed: WindowState) {
    if let Some(last) = window.state.get()
        && let Some(state) = work_area::state_during_hold(last, observed)
    {
        report_state(surface, window, state);
    }
}

fn record_reported_state(
    showing: bool,
    last: &Cell<Option<WindowState>>,
    state: WindowState,
) -> bool {
    // first_show reads the live state again after the decision. Do not
    // populate the deduplication cache with a state we have not sent.
    !showing && last.replace(Some(state)) != Some(state)
}

fn report_state(surface: &Surface, window: &AppWindow, state: WindowState) {
    if record_reported_state(window.draft_showing.get(), &window.state, state) {
        report(surface, window.id, WindowEvent::State(Box::new(state)));
    }
}

fn control_with_id(view: &NshView, id: &str) -> Option<NshView> {
    if view.state().props.test_id.as_deref() == Some(id) {
        return Some(view.clone());
    }
    view.with_children(|children| children.iter().find_map(|child| control_with_id(child, id)))
}

fn view_bounds(view: &NshView, state: WindowState, display: &Display) -> Option<Bounds<Points>> {
    let extent = view.state().frame.size;
    let (x, y, width, height) =
        view.to_root()?
            .bounds(0.0, 0.0, extent.width.0, extent.height.0)?;
    let scale = state.scale_factor / display.scale_factor;
    if width <= 0.0 || height <= 0.0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let origin = state.content_bounds.origin;
    Some(Bounds::new(
        point(origin.x + Points(x * scale), origin.y + Points(y * scale)),
        size(Points(width * scale), Points(height * scale)),
    ))
}

/// Only a known inaccessible control warrants moving a window on a
/// display that is still connected. An incomplete layout is inconclusive.
fn controls_reachable(
    surface: &Surface,
    window: &AppWindow,
    close_id: &str,
    state: WindowState,
    display: &Display,
) -> Option<bool> {
    let close = control_with_id(&window.view, close_id)?;
    let drag = std::iter::successors(close.parent_view(), NshView::parent_view)
        .find(|view| view.state().props.window_drag == Some(true))?;
    let work = display.visible_bounds;
    let button = view_bounds(&close, state, display)?;
    let band = view_bounds(&drag, state, display)?;
    let Some(visible) = work_area::accessible_drag_band(work, state.content_bounds, button, band)
    else {
        return Some(false);
    };
    let scale = display.scale_factor / state.scale_factor;
    let origin = state.content_bounds.origin;
    let _root = enter(surface, window.id)?;
    let local_y = (visible.origin.y.0 + visible.size.height.0 / 2.0 - origin.y.0) * scale;
    for fraction in [0.1, 0.3, 0.5, 0.7, 0.9] {
        let x = (visible.origin.x.0 + visible.size.width.0 * fraction - origin.x.0) * scale;
        if crate::input::drag_view(surface, x, local_y).is_some() {
            return Some(true);
        }
    }
    None
}

/// The area of window `id`'s hidden title bar is now `area`.
pub(crate) fn title_bar_changed(surface: &Surface, id: NodeId, area: Edges<Points>) {
    let Some(window) = get(surface, id) else {
        return;
    };
    let Some(shell) = crate::window::shell(window.hwnd) else {
        return;
    };
    // Reported as soon as the window exists (its creation sets the
    // attributes), not once it shows: the app's first frame reserves the
    // area, as it can on macOS and Linux. Its state still follows once it
    // shows.
    if shell.title_bar.replace(Some(area)) != Some(area) {
        report(surface, id, WindowEvent::TitleBar(area));
    }
}

/// What window `id` is now, as the app reads it (the test agent).
#[cfg(feature = "dev")]
pub(crate) fn state(surface: &Surface, id: NodeId) -> Option<WindowState> {
    crate::window_state::state(get(surface, id)?.hwnd)
}

// --- Messages ---------------------------------------------------------------------------

/// The messages of the window showing dialog root `id` that are not the
/// surface's input: `Some(result)` when handled here (`Some(None)`: the
/// system's default handling), `None` for the surface's input handling.
pub(crate) fn handle(
    surface: &Rc<Surface>,
    id: NodeId,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<Option<LRESULT>> {
    let window = get(surface, id);
    if matches!(msg, WM_WINDOWPOSCHANGED | WM_DISPLAYCHANGE | WM_DPICHANGED)
        && let Some(trace) = &surface.performance
        && let Some(window) = &window
    {
        trace.display_change(&window.view, hwnd, msg != WM_WINDOWPOSCHANGED);
    }
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: paired Begin / EndPaint on this window.
            unsafe { BeginPaint(hwnd, &mut ps) };
            if let Some(window) = &window {
                paint(surface, window);
            }
            // SAFETY: as above.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            Some(Some(LRESULT(0)))
        }
        crate::window::WM_NSH_PAINT => {
            // Drawn now: a pending `WM_PAINT` would only draw the same frame
            // again.
            // SAFETY: a plain call on this window.
            let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
            if let Some(window) = &window {
                paint(surface, window);
            }
            Some(Some(LRESULT(0)))
        }
        WM_ERASEBKGND => Some(Some(LRESULT(1))),
        WM_SIZE => {
            crate::scroll::rich_thumb::cancel_window(surface, hwnd);
            // The frame's material follows the zoom state.
            crate::shell::zoom_changed(hwnd);
            if let Some(window) = &window {
                // What DWM shows past the last frame meanwhile, as the main
                // window's.
                fill_background(surface, id, hwnd);
                resized(surface, window);
                // Drawn now, so that it never shows stretched or stale
                // pixels while it is resized.
                paint(surface, window);
            }
            Some(Some(LRESULT(0)))
        }
        WM_DPICHANGED => {
            crate::system::release_recovered_draft_window_images(surface, id);
            crate::scroll::rich_thumb::cancel_window(surface, hwnd);
            // In full screen it keeps covering its monitor.
            if !crate::window::is_full_screen(hwnd) {
                // SAFETY: `lparam` is the suggested window rectangle.
                let r = unsafe { &*(lparam.0 as *const RECT) };
                let scale = (wparam.0 & 0xffff) as f32 / 96.0;
                apply_dpi_rect(surface, window.as_deref(), hwnd, *r, scale);
            } else if let Some(window) = &window {
                resized(surface, window);
            }
            Some(Some(LRESULT(0)))
        }
        crate::window::WM_NSH_SHOW => {
            if let Some(window) = &window {
                first_show(surface, window);
            }
            Some(Some(LRESULT(0)))
        }
        crate::window::WM_NSH_BLUR => {
            if let Some(window) = &window {
                blur(surface, window);
            }
            Some(Some(LRESULT(0)))
        }
        // The window's own handling: its mouse leave tracking.
        WM_TIMER if wparam.0 == crate::chrome::RECHECK_TIMER => None,
        WM_TIMER => {
            if let Some(window) = &window {
                match wparam.0 {
                    draft_entry::LIFT_TIMER
                        if window.hwnd == hwnd && window.role == EditorWindow::Draft =>
                    {
                        draft_entry::check_lift(surface, window)
                    }
                    SHOW_TIMER => first_show(surface, window),
                    STATE_TIMER => report_now(surface, window),
                    _ => return Some(None),
                }
            }
            Some(Some(LRESULT(0)))
        }
        // Its own tree: the views of its dialog root.
        WM_GETOBJECT => Some(crate::access::get_object(surface, id, hwnd, wparam, lparam)),
        crate::window::WM_NSH_WORK_AREA => {
            if let Some(window) = &window
                && let Some(tracking) = &window.work_area
            {
                let layout_ready = tracking.layout.borrow().awaits(wparam.0);
                if wparam.0 == 0 {
                    report_now(surface, window);
                } else if layout_ready {
                    // Apply the committed frames first, even if the wake-up
                    // for the engine's queue is still pending on the host.
                    surface.drain();
                    let recheck = tracking.layout.borrow_mut().committed(wparam.0);
                    if recheck {
                        report_now(surface, window);
                    }
                }
            }
            Some(Some(LRESULT(0)))
        }
        // A context menu this window asked for (`Menu.popup` in it).
        crate::window::WM_NSH_MENU => {
            crate::chrome::show_popup(surface, hwnd);
            Some(Some(LRESULT(0)))
        }
        // The main window's: its menu bar, lifecycle and engine.
        WM_NCPAINT | 0x0091 | 0x0092 | WM_COMMAND | WM_DESTROY => Some(None),
        m if m >= WM_APP => Some(None),
        _ => None,
    }
}

/// While the window showing dialog root `id` handles input, the surface's
/// input picks views in its root.
pub(crate) fn enter(surface: &Surface, id: NodeId) -> Option<InputRoot<'_>> {
    let view = get(surface, id)?.view.clone();
    let outer = surface.input_root.replace(Some(view));
    Some(InputRoot { surface, outer })
}

/// Restores the surface's input root when dropped ([`enter`]).
pub(crate) struct InputRoot<'a> {
    surface: &'a Surface,
    outer: Option<NshView>,
}

impl Drop for InputRoot<'_> {
    fn drop(&mut self) {
        *self.surface.input_root.borrow_mut() = self.outer.take();
    }
}

/// Dialog root `view` was removed: its window goes. Whether it had one.
pub(crate) fn removed(surface: &Surface, view: &NshView) -> bool {
    let window = {
        let mut windows = surface.windows.borrow_mut();
        let Some(i) = windows.iter().position(|w| w.id == view.id()) else {
            return false;
        };
        windows.remove(i)
    };
    // The windows it owns close with it, and stay until their roots go.
    release_children(surface, window.hwnd, !window.closed.get());
    destroy(surface, &window);
    // Another window may be the primary one now.
    surface.window_environment();
    true
}

/// The size and scale of the app's primary window: the first of its own
/// windows still open that has a size (not minimized when it opened).
/// `None` while it shows none.
pub(crate) fn primary(surface: &Surface) -> Option<(Size<Points>, f32)> {
    surface
        .windows
        .borrow()
        .iter()
        .find_map(|w| w.reported.get().map(|size| (size, w.scale.get())))
}

/// Closes every window of the app's own (the app stopped).
pub(crate) fn close_all(surface: &Surface) {
    let windows = std::mem::take(&mut *surface.windows.borrow_mut());
    for window in &windows {
        destroy(surface, window);
    }
    surface.window_environment();
}

fn destroy(surface: &Surface, window: &AppWindow) {
    if let Some(trace) = &surface.performance {
        trace.display_end(&window.view, window.hwnd);
    }
    crate::file_drop::window_closing(surface, window.id);
    // The dialogs it showed go with it, answered as dismissed.
    crate::system::window_closing(surface, window.id);
    // Its views keep their trees, but the window that showed them is gone:
    // no view of it holds the keyboard focus any more.
    crate::keyboard::forget_window(surface, window.id);
    window.view.clear_invalidate();
    // What it hosts does not go with its native window: web views close,
    // components' windows go back to the main window, hidden.
    crate::native::window_closing(surface, window.hwnd);
    window.placed.borrow_mut().clear();
    window.composed.borrow_mut().clear();
    window.swap.borrow_mut().take();
    // SAFETY: plain calls on a window of this thread, if it is still there
    // (the system destroys owned windows with their owner).
    unsafe {
        if IsWindow(Some(window.hwnd)).as_bool() {
            let _ = DestroyWindow(window.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        ViewKind,
        desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes},
    };

    use super::*;

    #[test]
    fn guarded_first_show_never_publishes_or_caches_the_reentrant_visible_state() {
        let mut state = WindowState::default();
        state.visible = false;
        let last = Cell::new(Some(state));
        state.visible = true;
        // WM_WINDOWPOSCHANGED inside ShowWindow, before the one-shot claim.
        assert!(!record_reported_state(true, &last, state));
        assert!(!last.get().unwrap().visible);
        // A denied OS request leaves exactly the same geometry and focus.
        assert!(record_reported_state(false, &last, state));
        assert!(!record_reported_state(false, &last, state));
        state.focused = !state.focused;
        assert!(record_reported_state(false, &last, state));
    }

    #[test]
    fn blitz_capture_resolves_only_the_unique_live_declared_main() {
        let main = (EditorWindow::declared("main"), true, (7, 71));
        let hidden = (EditorWindow::declared("main"), false, (9, 91));
        let host = (EditorWindow::declared(""), true, (0, 21));
        let draft = (EditorWindow::declared("texzi-blitz"), true, (8, 81));
        assert_eq!(unique_workbench([host, hidden, draft]), None);
        assert_eq!(unique_workbench([host, hidden, draft, main]), Some((7, 71)));
        assert_eq!(unique_workbench([main, (main.0, true, (10, 101))]), None);
    }

    #[test]
    fn blitz_focus_only_hands_the_main_receiver_to_a_foreground_draft() {
        let main = EditorWindow::declared("main");
        let draft = EditorWindow::declared("texzi-blitz");
        let other = EditorWindow::declared("other");
        assert!(draft_can_receive(draft, true, false, Some(main)));
        assert!(draft_can_receive(draft, true, false, None));
        for prior in [draft, other] {
            assert!(!draft_can_receive(draft, true, false, Some(prior)));
        }
        assert!(!draft_can_receive(draft, false, false, Some(main)));
        assert!(!draft_can_receive(draft, true, true, None));
        assert!(!draft_can_receive(main, true, false, None));
        assert!(!draft_can_receive(other, true, false, None));
    }

    #[test]
    fn win10_blitz_region_has_no_rectangular_caption_backdrop_or_shadow() {
        for (id, build, clipped) in [
            ("texzi-blitz", 19045, true),
            ("texzi-blitz", 22000, false),
            ("main", 19045, false),
            ("texzi-blitz", 0, false),
        ] {
            let mut attrs = WindowAttributes::default();
            let mut title = TitleBarOptions::default();
            title.style = TitleBarStyle::Hidden;
            title.height = Some(Points(36.));
            attrs.title_bar = Some(title);
            attrs.backdrop = Some(Backdrop::Sidebar);
            attrs.maximizable = Some(false);
            attrs.minimizable = Some(false);
            attrs.min_size = Some(Some(size(Points(360.), Points(214.))));
            let mut original = crate::shell::Attrs::of_kind(WindowKind::Normal);
            original.merge(&attrs);
            let resolved = opening_style(
                WindowKind::Normal,
                &mut attrs,
                needs_blitz_region(id, build),
            );
            let mut native = crate::shell::Attrs::of_kind(WindowKind::Normal);
            native.merge(&attrs);
            assert_eq!(native, resolved);
            if !clipped {
                assert_eq!(native, original);
                continue;
            }
            let (style, ex) = crate::shell::styles(WindowKind::Normal, &native, false);
            assert_eq!(
                style & WS_CAPTION.0,
                0,
                "the system frame would surround the rounded sheet"
            );
            assert_ne!(style & WS_THICKFRAME.0, 0);
            assert_eq!(ex & (WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0), 0);
            assert!(native.frameless() && native.transparent && !native.shadow);
            assert_eq!(native.backdrop, Backdrop::None);
            assert_eq!(
                native,
                crate::shell::Attrs {
                    transparent: true,
                    shadow: false,
                    backdrop: Backdrop::None,
                    ..original
                }
            );
        }
    }

    #[test]
    fn win10_blitz_region_tracks_client_corners_and_dpi() {
        use windows::Win32::Graphics::Gdi::{DeleteObject, PtInRegion};
        assert!(needs_blitz_region("texzi-blitz", 19045));
        assert!(!needs_blitz_region("main", 19045));
        assert!(!needs_blitz_region("texzi-blitz", 22000));
        assert!(!needs_blitz_region("texzi-blitz", 0));
        for (left, top, width, height, scale) in [
            (8, 0, 440, 214, 1.0),
            (10, 1, 550, 268, 1.25),
            (12, 1, 900, 450, 1.5),
        ] {
            let region = blitz_region((left, top), (width, height), scale);
            assert!(!region.0.is_null());
            let right = left + width as i32 - 1;
            let bottom = top + height as i32 - 1;
            // SAFETY: the test owns this GDI region; no HWND or input.
            unsafe {
                for x in [left, right] {
                    for y in [top, bottom] {
                        assert!(!PtInRegion(region, x, y).as_bool());
                        assert!(PtInRegion(region, x, bottom / 2).as_bool());
                        assert!(PtInRegion(region, right / 2, y).as_bool());
                    }
                }
                assert!(!PtInRegion(region, left - 1, bottom / 2).as_bool());
                assert!(!PtInRegion(region, right + 1, bottom / 2).as_bool());
                let _ = DeleteObject(region.into());
            }
        }
    }

    #[test]
    fn live_work_area_tracking_requires_the_exact_opted_in_window() {
        let policy = crate::app::WorkAreaWindow {
            window_id: "texzi-blitz",
            close_control: "texzi.blitz.close",
        };
        let tracking = WorkAreaTracker::for_window(Some(policy), "texzi-blitz").unwrap();
        assert_eq!(tracking.close_control, "texzi.blitz.close");
        assert!(WorkAreaTracker::for_window(Some(policy), "main").is_none());
        assert!(WorkAreaTracker::for_window(Some(policy), "portal").is_none());
        assert!(WorkAreaTracker::for_window(None, "texzi-blitz").is_none());
    }

    #[test]
    fn only_current_visible_local_glass_presentations_request_pressure() {
        let generation = 7;
        assert_eq!(visible_local_glass(None, generation, || panic!()), None);
        assert_eq!(
            visible_local_glass(Some((6, false)), generation, || panic!()),
            None
        );
        assert_eq!(
            visible_local_glass(Some((generation, false)), generation, || false),
            None
        );
        assert_eq!(
            visible_local_glass(Some((generation, false)), generation, || true),
            Some(false)
        );
        assert_eq!(
            visible_local_glass(Some((generation, true)), generation, || true),
            Some(true)
        );
    }

    #[test]
    fn a_nested_workbench_paint_wakes_the_window_after_the_active_frame() {
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let view = NshView::new(7, ViewKind::Modal);
        open(surface, &view, &OpenWindow::default());
        let window = get(surface, view.id()).unwrap();
        // A zero-sized client keeps this scheduling test independent of the GPU.
        window.pixels.set((0, 0));
        // SAFETY: inspect only the wake message of this test's window on its UI thread.
        let take_wake = || unsafe {
            PeekMessageW(
                &mut MSG::default(),
                Some(window.hwnd),
                crate::window::WM_NSH_PAINT,
                crate::window::WM_NSH_PAINT,
                PM_REMOVE,
            )
            .as_bool()
        };
        while take_wake() {}
        window.painting.set(true);
        let active_swap = window.swap.borrow_mut();
        paint(surface, &window);
        invalidate(&window);
        paint(surface, &window);
        assert!(window.repaint.get());
        assert!(!take_wake());
        drop(active_swap);
        window.painting.set(false);

        paint(surface, &window);
        assert!(!window.repaint.get());
        assert!(
            take_wake(),
            "the validated nested request still gets a frame"
        );
        assert!(!take_wake(), "repeated requests coalesce into one wake");
        assert!(removed(surface, &view));
        drop(window);
        drop(view);
        // SAFETY: destroy the hidden host on its owning test thread.
        unsafe { DestroyWindow(app.hwnd()).unwrap() };
        // Release the test thread's Direct3D device before Windows tears it down.
        drop(app);
        crate::gfx::lost();
    }

    /// A window's hidden title bar is known when the window is made, not
    /// only once it shows: the platform reports it then, so the app's first
    /// frame reserves the controls. Its first state still comes once it
    /// shows.
    #[test]
    fn a_hidden_title_bar_is_known_before_the_window_shows() {
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let id: NodeId = 7;
        let view = NshView::new(id, ViewKind::Modal);
        let mut title_bar = TitleBarOptions::default();
        title_bar.style = TitleBarStyle::Hidden;
        title_bar.height = Some(Points(40.0));
        let mut attributes = WindowAttributes::default();
        attributes.title_bar = Some(title_bar);
        let hwnd = crate::window::create_app_window(
            surface,
            id,
            WindowKind::Normal,
            &attributes,
            None,
            false,
        )
        .unwrap();
        surface.windows.borrow_mut().push(Rc::new(AppWindow {
            role: EditorWindow::Other,
            id,
            hwnd,
            view,
            owner: None,
            modal: false,
            composition: None,
            web: RefCell::default(),
            placed: RefCell::default(),
            composed: RefCell::default(),
            swap: RefCell::new(None),
            presentation: Cell::new(0),
            local_glass_pressure: Cell::new(None),
            target_scale: Cell::new(0.0),
            pixels: Cell::new((0, 0)),
            scale: Cell::new(1.0),
            invalid: Cell::new(false),
            painting: Cell::new(false),
            repaint: Cell::new(false),
            positioned: Cell::new(true),
            reported: Cell::new(None),
            opened: Cell::new(false),
            draft_focus_pending: Cell::new(None),
            draft_focus_requested: Cell::new(false),
            draft_show_stage: Cell::new(0),
            draft_showing: Cell::new(false),
            draft_foreground_result: Cell::new(None),
            draft_first_focus: Cell::new(None),
            draft_was_foreground: Cell::new(false),
            click: RefCell::default(),
            closed: Cell::new(false),
            hidden: Cell::new(false),
            state: Cell::new(None),
            work_area: None,
        }));
        // Its attributes, as `open` sets them.
        let mut resolved = crate::shell::Attrs::of_kind(WindowKind::Normal);
        resolved.merge(&attributes);
        crate::shell::sync(surface, hwnd, None, resolved);
        let area = crate::chrome::title_bar_area(hwnd);
        assert!(area.top.0 > 0.0 && area.right.0 > 0.0, "{area:?}");
        assert_eq!(
            crate::window::shell(hwnd).unwrap().title_bar.get(),
            Some(area),
            "the area is reported before the first show"
        );
        assert!(!get(surface, id).unwrap().opened.get(), "not shown yet");
        // SAFETY: the test's own window.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        surface.windows.borrow_mut().clear();
    }

    fn hidden_test_window(surface: &Rc<Surface>, id: NodeId) -> (HWND, NshView) {
        let view = NshView::new(id, ViewKind::Modal);
        view.set_invalidate(Rc::new(|_, _| {}));
        let attributes = WindowAttributes::default();
        let hwnd = crate::window::create_app_window(
            surface,
            id,
            WindowKind::Normal,
            &attributes,
            None,
            false,
        )
        .unwrap();
        surface.windows.borrow_mut().push(Rc::new(AppWindow {
            role: EditorWindow::Other,
            id,
            hwnd,
            view: view.clone(),
            owner: None,
            modal: false,
            composition: None,
            web: RefCell::default(),
            placed: RefCell::default(),
            composed: RefCell::default(),
            swap: RefCell::new(None),
            presentation: Cell::new(0),
            local_glass_pressure: Cell::new(None),
            target_scale: Cell::new(0.0),
            pixels: Cell::new((0, 0)),
            scale: Cell::new(1.0),
            invalid: Cell::new(false),
            painting: Cell::new(false),
            repaint: Cell::new(false),
            positioned: Cell::new(true),
            reported: Cell::new(None),
            opened: Cell::new(false),
            draft_focus_pending: Cell::new(None),
            draft_focus_requested: Cell::new(false),
            draft_show_stage: Cell::new(0),
            draft_showing: Cell::new(false),
            draft_foreground_result: Cell::new(None),
            draft_first_focus: Cell::new(None),
            draft_was_foreground: Cell::new(false),
            click: RefCell::default(),
            closed: Cell::new(false),
            hidden: Cell::new(false),
            state: Cell::new(None),
            work_area: None,
        }));
        (hwnd, view)
    }

    fn has_ime(hwnd: HWND) -> bool {
        use windows::Win32::UI::Input::Ime::{ImmGetContext, ImmReleaseContext};
        // SAFETY: checks whether `hwnd` currently holds an associated IMC.
        unsafe {
            let himc = ImmGetContext(hwnd);
            if himc.is_invalid() {
                return false;
            }
            let _ = ImmReleaseContext(hwnd, himc);
            true
        }
    }

    #[test]
    fn only_the_window_of_the_focused_field_takes_the_ime() {
        use nsh_core::InputConfig;
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_IMMENABLED};

        // SAFETY: plain system metric query.
        assert_ne!(
            unsafe { GetSystemMetrics(SM_IMMENABLED) },
            0,
            "IMM is not enabled on this machine"
        );

        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let host = surface.hwnd();
        let (hwnd_a, root_a) = hidden_test_window(surface, 7);
        let (hwnd_b, root_b) = hidden_test_window(surface, 8);

        let input_a = NshView::new(10, ViewKind::Input);
        input_a.insert_before(&root_a, None);
        crate::text_input::create(surface, &input_a);

        let input_b = NshView::new(11, ViewKind::Input);
        input_b.insert_before(&root_b, None);
        crate::text_input::create(surface, &input_b);

        // Focusing an editable field in window A enables IME on A and the host
        // (whose IMC RichEdit reads) and detaches B.
        crate::text_input::focus(&input_a);
        assert!(has_ime(hwnd_a), "focused field's window must have IME");
        assert!(has_ime(host), "host window must keep IME for RichEdit");
        assert!(!has_ime(hwnd_b), "unfocused window B must not have IME");

        // Focusing a secure field in window B detaches IME everywhere.
        crate::text_input::config(
            surface,
            &input_b,
            &InputConfig {
                secure: true,
                ..Default::default()
            },
        );
        crate::text_input::focus(&input_b);
        assert!(!has_ime(hwnd_a), "window A must detach on secure focus");
        assert!(
            !has_ime(hwnd_b),
            "secure field's window B must not have IME"
        );
        assert!(!has_ime(host), "host must detach on secure focus");

        // Blurring detaches IME from every window.
        crate::text_input::focus(&input_a);
        assert!(has_ime(hwnd_a) && has_ime(host));
        crate::text_input::blur(&input_a);
        assert!(!has_ime(hwnd_a));
        assert!(!has_ime(hwnd_b));
        assert!(!has_ime(host));

        // A newly created window detaches IME on its first WM_SETFOCUS when no
        // field is focused.
        let (hwnd_c, _root_c) = hidden_test_window(surface, 9);
        crate::text_input::window_focus(surface, true);
        assert!(!has_ime(hwnd_c), "new unfocused window C must detach IME");

        crate::text_input::stopped(surface);
        // SAFETY: the test's own windows.
        unsafe {
            let _ = DestroyWindow(hwnd_a);
            let _ = DestroyWindow(hwnd_b);
            let _ = DestroyWindow(hwnd_c);
        }
        surface.windows.borrow_mut().clear();
    }
    #[test]
    fn recovery_modal_owns_queued_native_text_for_its_window() {
        use crate::{
            system::{
                RecoveredDraftChoice, RecoveredDraftDetails, recovery_accessibility,
                show_recovery_for_access_test,
            },
            text_input,
        };
        use windows::Win32::UI::{
            Input::Ime::{GCS_COMPSTR, GCS_RESULTSTR},
            WindowsAndMessaging::{
                DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, PostMessageW, SendMessageW,
                WM_CHAR, WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
                WM_IME_STARTCOMPOSITION,
            },
        };

        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let (hwnd_a, root_a) = hidden_test_window(surface, 7);
        let (hwnd_b, root_b) = hidden_test_window(surface, 8);
        let input = |id, parent: &NshView, text| {
            let field = NshView::new(id, ViewKind::Input);
            field.insert_before(parent, None);
            text_input::create(surface, &field);
            text_input::value(&field, text, 0);
            field
        };
        let old = input(10, &root_a, "OLD");
        let other = input(11, &root_b, "OTHER");
        let contents = |field: &NshView| text_input::accessible_value(field).unwrap().text;
        let send = |hwnd, message, param, flags| {
            // SAFETY: two HWNDs from this test thread, using scalar parameters.
            unsafe { SendMessageW(hwnd, message, Some(WPARAM(param)), Some(LPARAM(flags))) };
        };

        let host = surface.hwnd();
        text_input::focus(&old);
        assert!(text_input::focused(surface).as_ref() == Some(&old));
        assert!(has_ime(hwnd_a) && has_ime(host) && !has_ime(hwnd_b));
        text_input::seed_recovery_preedit_for_test(surface, &old);
        // Queue a printable before presenting, dispatch it only with the
        // recovery card up, like a translated character delayed in the queue.
        // SAFETY: this test's hidden HWND on its owning thread.
        unsafe { PostMessageW(Some(hwnd_a), WM_CHAR, WPARAM('x' as usize), LPARAM(0)).unwrap() };
        let (_, mut reply) =
            show_recovery_for_access_test(surface, 7, false, RecoveredDraftDetails::default());
        assert!(!has_ime(hwnd_a) && !has_ime(host));
        text_input::window_focus(surface, true);
        assert!(
            !has_ime(hwnd_a) && !has_ime(host),
            "activation keeps the card detached"
        );
        let mut queued = MSG::default();
        // SAFETY: a local out value and this test's own hidden window.
        unsafe {
            assert!(PeekMessageW(&mut queued, Some(hwnd_a), WM_CHAR, WM_CHAR, PM_REMOVE).as_bool());
            DispatchMessageW(&queued);
        }
        send(hwnd_a, WM_IME_CHAR, '你' as usize, 0);
        send(hwnd_a, WM_IME_STARTCOMPOSITION, 0, 0);
        send(hwnd_a, WM_IME_COMPOSITION, 0, GCS_COMPSTR.0 as isize);
        send(hwnd_a, WM_IME_COMPOSITION, 0, GCS_RESULTSTR.0 as isize);
        send(hwnd_a, WM_IME_COMPOSITION, 0, 0);
        send(hwnd_a, WM_IME_ENDCOMPOSITION, 0, 0);
        assert_eq!(contents(&old), "OLD");
        assert!(text_input::focused(surface).as_ref() == Some(&old));
        assert_eq!(
            text_input::trace_composition(surface, hwnd_a),
            (false, false)
        );

        text_input::focus(&other);
        assert!(!has_ime(hwnd_a) && has_ime(hwnd_b) && has_ime(host));
        send(hwnd_b, WM_CHAR, 'B' as usize, 0);
        assert_eq!(contents(&other), "OTHERB");
        // Even when another window has focus, this HWND's queued message
        // belongs to the recovery card and must not leak to the new field.
        send(hwnd_a, WM_CHAR, 'x' as usize, 0);
        assert_eq!(contents(&other), "OTHERB");

        text_input::focus(&old);
        assert!(!has_ime(hwnd_a) && !has_ime(hwnd_b) && !has_ime(host));
        assert!(recovery_accessibility(surface, 7).unwrap().invoke(0));
        surface.ui_thread().dispatch_pending_calls();
        assert_eq!(reply.try_recv().unwrap(), RecoveredDraftChoice::Continue);
        assert!(text_input::focused(surface).as_ref() == Some(&old));
        assert!(has_ime(hwnd_a) && has_ime(host) && !has_ime(hwnd_b));
        send(hwnd_a, WM_CHAR, 'Z' as usize, 0);
        assert_eq!(contents(&old), "OLDZ");
        assert_eq!(contents(&other), "OTHERB");

        // The picker can rebuild the card while a different workbench has
        // a preedit in the same thread. Opening and closing A must not cancel it.
        text_input::focus(&other);
        text_input::seed_recovery_preedit_for_test(surface, &other);
        let (_, mut second) =
            show_recovery_for_access_test(surface, 7, true, RecoveredDraftDetails::default());
        assert!(!has_ime(hwnd_a) && has_ime(hwnd_b) && has_ime(host));
        assert_eq!(text_input::trace_composition(surface, hwnd_b), (true, true));
        assert!(removed(surface, &root_a));
        assert!(matches!(
            second.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(has_ime(hwnd_b) && has_ime(host));
        assert_eq!(text_input::trace_composition(surface, hwnd_b), (true, true));

        text_input::stopped(surface);
        assert!(removed(surface, &root_b));
        drop(root_a);
        drop(root_b);
        drop(old);
        drop(other);
        // SAFETY: the test's hidden host on its owning thread.
        unsafe { DestroyWindow(app.hwnd()).unwrap() };
        drop(app);
        crate::gfx::lost();
    }
}
