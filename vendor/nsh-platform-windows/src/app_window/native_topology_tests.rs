use std::{
    mem::{size_of, size_of_val},
    time::{Duration, Instant},
};

use nsh_core::{
    ViewKind,
    desktop::{DisplayId, TitleBarOptions, TitleBarStyle, WindowMode, WindowPlacement},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, POINT},
        Graphics::{
            Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
            Gdi::{ClientToScreen, HMONITOR, MONITOR_DEFAULTTONEAREST},
        },
        System::Threading::{GetCurrentProcess, GetCurrentThreadId},
        UI::{
            HiDpi::{
                AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiAwarenessContextForProcess,
                GetDpiForWindow, GetThreadDpiAwarenessContext, GetWindowDpiAwarenessContext,
                SetProcessDpiAwarenessContext, SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{GetActiveWindow, GetFocus},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        },
    },
    core::{BOOL, HRESULT},
};

mod visible;

use self::visible::VisibleRun;
use super::*;
use crate::{
    app::{AppOptions, AppView, WorkAreaWindow},
    window_state::{self, Screen, Screens, TestScreenRead},
};

const BLITZ: &str = "texzi-blitz";
const CLOSE: &str = "texzi.blitz.close";
const PRIMARY: DisplayId = DisplayId(701);
const SOURCE: DisplayId = DisplayId(702);
const SURVIVOR: DisplayId = DisplayId(703);

// The package does not enable the StationsAndDesktops feature. These test-only
// declarations query desktop identity without changing a thread's desktop.
#[link(name = "user32")]
unsafe extern "system" {
    fn GetThreadDesktop(thread_id: u32) -> HANDLE;
    fn GetProcessWindowStation() -> HANDLE;
    fn OpenInputDesktop(flags: u32, inherit: BOOL, access: u32) -> HANDLE;
    fn GetUserObjectInformationW(
        object: HANDLE,
        index: i32,
        output: *mut std::ffi::c_void,
        bytes: u32,
        needed: *mut u32,
    ) -> BOOL;
    fn CloseDesktop(desktop: HANDLE) -> BOOL;
}

fn object_name(object: HANDLE) -> Option<String> {
    const UOI_NAME: i32 = 2;
    let mut name = [0u16; 260];
    let mut needed = 0u32;
    // SAFETY: the handle is borrowed and the buffer is writable for its full size.
    let read = unsafe {
        GetUserObjectInformationW(
            object,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            &mut needed,
        )
    };
    if !read.as_bool() {
        return None;
    }
    String::from_utf16(&name[..name.iter().position(|&unit| unit == 0)?]).ok()
}

fn checked_desktops() -> (String, String) {
    // SAFETY: the station and thread desktop are borrowed. OpenInputDesktop
    // requests DESKTOP_READOBJECTS only and its returned handle is closed.
    let (station, current, input) = unsafe {
        (
            GetProcessWindowStation(),
            GetThreadDesktop(GetCurrentThreadId()),
            OpenInputDesktop(0, false.into(), 1),
        )
    };
    assert!(!input.is_invalid(), "cannot verify the input desktop");
    let input_name = object_name(input);
    // SAFETY: input is the owned handle returned by OpenInputDesktop.
    assert!(unsafe { CloseDesktop(input) }.as_bool());
    assert_eq!(object_name(station).as_deref(), Some("WinSta0"));
    (
        object_name(current).expect("cannot identify the thread desktop"),
        input_name.expect("cannot identify the input desktop"),
    )
}

fn require_private_desktop() {
    let name = std::env::var("TEXZI_QA_PROVISIONED_DESKTOP")
        .expect("run only through the Texzi QA private-desktop runner");
    assert!(
        name.strip_prefix("TexziQA_").is_some_and(
            |suffix| suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        ),
        "expected the runner's unique private-desktop name"
    );
    let (current, input) = checked_desktops();
    assert_eq!(current, name);
    assert!(
        !input.eq_ignore_ascii_case(&name),
        "fixture desktop is the input desktop"
    );
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn contained(r: RECT, area: RECT) -> bool {
    r.left >= area.left && r.top >= area.top && r.right <= area.right && r.bottom <= area.bottom
}

struct Topology {
    physical: Screen,
    before: Screens,
    after: Screens,
    work: RECT,
    source_origin: (i32, i32),
    survivor_origin: (i32, i32),
}

impl Topology {
    fn read() -> Self {
        let live = Screens::read();
        let [physical] = live.0.as_slice() else {
            panic!("native fixture requires exactly one physical display");
        };
        let work = physical.work;
        let width = work.right - work.left;
        let height = work.bottom - work.top;
        assert!(
            width >= 1800 && height >= 800,
            "physical work area cannot fit the three test regions"
        );
        let first = work.left + width / 3;
        let second = work.left + 2 * width / 3;
        let primary_work = rect(first, work.top + 160, second, work.bottom - 32);
        let tile = |id: DisplayId, left, right, tile_work| {
            let mut display = Display::new(id, Bounds::default(), Bounds::default(), id == PRIMARY);
            display.scale_factor = physical.scale;
            Screen {
                // MonitorFromWindow still returns the real physical monitor. Leave
                // these entries unmapped so production uses native rectangle overlap.
                monitor: HMONITOR::default(),
                native: rect(left, work.top, right, work.bottom),
                work: tile_work,
                scale: physical.scale,
                display,
            }
        };
        let primary = tile(PRIMARY, first, second, primary_work);
        let survivor = tile(
            SURVIVOR,
            work.left,
            first,
            rect(work.left, work.top, first, work.bottom),
        );
        let source = tile(
            SOURCE,
            second,
            work.right,
            rect(second, work.top, work.right, work.bottom),
        );
        Self {
            physical: physical.clone(),
            before: Screens::layout(vec![primary.clone(), source, survivor.clone()]),
            after: Screens::layout(vec![primary, survivor]),
            work: primary_work,
            source_origin: (second + 40, work.top + 80),
            survivor_origin: (work.left + 40, work.top + 80),
        }
    }

    fn seed(&self, area: DisplayId, origin: (i32, i32)) -> WindowPlacement {
        let assigned = self.before.by_id(area).unwrap();
        let (x, y) = origin;
        WindowPlacement::new(
            WindowMode::Normal,
            assigned.bounds(rect(x, y, x + 500, y + 360)),
        )
    }

    fn broadcast(&self, hwnd: HWND) {
        let screen = self.physical.native;
        let pixels =
            ((screen.bottom - screen.top) as u32) << 16 | (screen.right - screen.left) as u32;
        send(hwnd, WM_DISPLAYCHANGE, WPARAM(32), LPARAM(pixels as isize));
    }

    fn expected_center(&self, initial: RECT) -> RECT {
        let width = initial.right - initial.left;
        let height = initial.bottom - initial.top;
        let x = self.work.left + (self.work.right - self.work.left - width) / 2;
        let y = self.work.top + (self.work.bottom - self.work.top - height) / 2;
        rect(x, y, x + width, y + height)
    }
}

struct Fixture {
    app: Rc<AppView>,
}

impl Fixture {
    fn new() -> Self {
        let app = AppView::new(
            None,
            AppOptions {
                work_area_window: Some(WorkAreaWindow {
                    window_id: BLITZ,
                    close_control: CLOSE,
                }),
                ..Default::default()
            },
        )
        .expect("create hidden fixture host");
        app.surface().record_events();
        Self { app }
    }

    fn open(
        &self,
        id: NodeId,
        name: &str,
        placement: WindowPlacement,
        title: Option<String>,
    ) -> Rc<AppWindow> {
        let surface = self.app.surface();
        let root = NshView::new(id, ViewKind::Modal);
        let mut options = OpenWindow::default();
        options.options.id = name.into();
        options.options.kind = WindowKind::Normal;
        options.options.attributes.activate = Some(false);
        options.options.attributes.title =
            Some(title.unwrap_or_else(|| format!("Texzi #69 private fixture {name}")));
        let mut title_bar = TitleBarOptions::default();
        title_bar.style = TitleBarStyle::Hidden;
        title_bar.height = Some(Points(38.0));
        options.options.attributes.title_bar = Some(title_bar);
        options.options.attributes.close_on_press = Some(true);
        if name == BLITZ {
            options.options.attributes.min_size = Some(Some(size(Points(360.0), Points(260.0))));
            options.options.attributes.maximizable = Some(false);
            options.options.attributes.minimizable = Some(false);
        }
        options.placement = Some(placement);
        open(surface, &root, &options);
        let window = get(surface, id).expect("production OpenWindow must create an HWND");
        if name == BLITZ {
            let extent = root.state().frame.size;
            let caption = NshView::new(id + 1, ViewKind::View);
            caption.state_mut().frame = crate::geom::rect(0.0, 0.0, extent.width.0, 38.0);
            caption.state_mut().props.window_drag = Some(true);
            caption.insert_before(&root, None);
            let button = NshView::new(id + 2, ViewKind::View);
            button.state_mut().frame = crate::geom::rect(extent.width.0 - 37.0, 6.0, 27.0, 27.0);
            button.state_mut().props.test_id = Some(CLOSE.into());
            button.state_mut().events.set(EventKind::Press, true);
            button.insert_before(&caption, None);
        }
        send(
            window.hwnd,
            crate::window::WM_NSH_SHOW,
            WPARAM(0),
            LPARAM(0),
        );
        let state = window.state.get().expect("initial visible native report");
        assert!(
            state.visible && !state.focused && !state.minimized && state.mode == WindowMode::Normal
        );
        // SAFETY: read this test thread's active window and keyboard focus.
        assert!(unsafe { GetActiveWindow() != window.hwnd && GetFocus() != window.hwnd });
        assert_eq!(window.work_area.is_some(), name == BLITZ);
        window
    }

    fn reports(&self, id: NodeId) -> Vec<WindowState> {
        self.app
            .surface()
            .take_events()
            .into_iter()
            .filter_map(|(node, _, payload)| {
                if node != id {
                    return None;
                }
                match payload {
                    EventPayload::Window(event) => match *event {
                        WindowEvent::State(state) => Some(*state),
                        _ => None,
                    },
                    _ => None,
                }
            })
            .collect()
    }

    fn close(&self, window: &AppWindow) {
        self.app.surface().take_events();
        send(window.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        assert!(
            self.app
                .surface()
                .take_events()
                .into_iter()
                .any(|(id, _, event)| id == window.id
                    && matches!(event, EventPayload::Window(event)
                if matches!(*event, WindowEvent::Closed { .. })))
        );
        assert!(removed(self.app.surface(), &window.view));
        // SAFETY: query the exact handle just retired from the fixture surface.
        assert!(!unsafe { IsWindow(Some(window.hwnd)) }.as_bool());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        close_all(self.app.surface());
        // SAFETY: this fixture owns its hidden host on the current thread.
        unsafe {
            let _ = DestroyWindow(self.app.hwnd());
        }
        crate::gfx::lost();
    }
}

fn send(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: callers use only a window created by this fixture on this thread.
    unsafe { SendMessageW(hwnd, message, Some(wparam), Some(lparam)) }
}

fn move_native(hwnd: HWND, x: i32, y: i32) {
    // SAFETY: an actual passive move of the fixture HWND. No AppWindow
    // command runs here and no focus or input is sent.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .expect("move the fixture HWND");
    }
}

fn notify_same_position(hwnd: HWND) {
    let raw = window_state::window_rect(hwnd).unwrap();
    let pos = WINDOWPOS {
        hwnd,
        x: raw.left,
        y: raw.top,
        cx: raw.right - raw.left,
        cy: raw.bottom - raw.top,
        flags: SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        ..Default::default()
    };
    // SendMessage consumes the pointed-to WINDOWPOS synchronously.
    send(
        hwnd,
        WM_WINDOWPOSCHANGED,
        WPARAM(0),
        LPARAM(&pos as *const _ as isize),
    );
}

thread_local! {
    static POSITION_TRACE: RefCell<Option<(HWND, Vec<RECT>)>> = const { RefCell::new(None) };
}

struct PositionTrace(HWND);

impl PositionTrace {
    fn start(hwnd: HWND) -> Self {
        POSITION_TRACE.with(|trace| {
            assert!(trace.borrow().is_none());
        });
        // SAFETY: register only on this fixture's HWND on its owning thread.
        assert!(unsafe { SetWindowSubclass(hwnd, Some(trace_position), 1, 0) }.as_bool());
        POSITION_TRACE.with(|trace| trace.replace(Some((hwnd, Vec::new()))));
        Self(hwnd)
    }

    fn read(&self) -> Vec<RECT> {
        POSITION_TRACE.with(|trace| std::mem::take(&mut trace.borrow_mut().as_mut().unwrap().1))
    }
}

impl Drop for PositionTrace {
    fn drop(&mut self) {
        POSITION_TRACE.with(|trace| trace.take());
        // SAFETY: same fixture thread/handle and exactly our registration.
        let removed = unsafe { RemoveWindowSubclass(self.0, Some(trace_position), 1) };
        if !std::thread::panicking() {
            assert!(removed.as_bool(), "remove fixture's position observer");
        }
    }
}

unsafe extern "system" fn trace_position(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_WINDOWPOSCHANGED
        && let Some(raw) = window_state::window_rect(hwnd)
    {
        // Sample before the production WndProc. It could correct the position
        // synchronously before the caller of SetWindowPos gets back.
        let _ = POSITION_TRACE.try_with(|trace| {
            if let Ok(mut trace) = trace.try_borrow_mut()
                && let Some((traced, samples)) = trace.as_mut()
                && *traced == hwnd
            {
                samples.push(raw);
            }
        });
    }
    // SAFETY: forward the unaltered message to the production chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn wait_until(hwnd: HWND, timeout: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        // SAFETY: dispatch messages only for this test-owned HWND.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        if ready() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for(hwnd: HWND, label: &str, ready: impl FnMut() -> bool) {
    assert!(
        wait_until(hwnd, Duration::from_secs(2), ready),
        "timed out waiting for {label}, hwnd={hwnd:?}"
    );
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    // windows-rs maps successful HRESULT values to (). Keep the raw result for this diagnostic.
    #[link_name = "DwmGetWindowAttribute"]
    fn get_dwm_attribute(
        hwnd: HWND,
        attribute: u32,
        output: *mut std::ffi::c_void,
        bytes: u32,
    ) -> HRESULT;
}
fn dwm_bounds(hwnd: HWND, phase: &str, visible_run: Option<&VisibleRun>) -> RECT {
    let mut raw = None;
    let mut visible = RECT::default();
    let mut hresult = 0;
    let mut dpi = 0;
    let mut deltas = [0; 4];
    let mut calls = 0;
    let mut successes = 0;
    let mut raw_valid = false;
    let mut frame_valid = false;
    let mut frame_inside_raw = false;
    let mut in_tolerance = false;
    let ready = wait_until(hwnd, Duration::from_secs(2), || {
        if let Some(run) = visible_run {
            run.assert_foreground(hwnd);
        }
        raw = window_state::window_rect(hwnd);
        visible = RECT::default();
        // SAFETY: the exact live fixture HWND and a writable RECT as DWM output.
        let result = unsafe {
            get_dwm_attribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS.0 as u32,
                (&mut visible as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
        };
        calls += 1;
        successes += usize::from(result.is_ok());
        hresult = result.0;
        dpi = crate::window::dpi(hwnd);
        frame_valid = visible.right > visible.left && visible.bottom > visible.top;
        raw_valid = raw.is_some_and(|rect| rect.right > rect.left && rect.bottom > rect.top);
        frame_inside_raw = raw.is_some_and(|rect| contained(visible, rect));
        deltas = [0; 4];
        in_tolerance = raw.is_some_and(|rect| {
            deltas = [
                visible.left - rect.left,
                visible.top - rect.top,
                rect.right - visible.right,
                rect.bottom - visible.bottom,
            ];
            let limit = 16 * dpi as i32 / 96;
            deltas.iter().all(|&edge| edge <= limit)
        });
        result.is_ok() && raw_valid && frame_valid && frame_inside_raw && in_tolerance
    });
    // SAFETY: query visibility only on this fixture's HWND.
    let shown = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let sample = format!(
        "dwm phase={phase} hwnd={hwnd:?} ready={ready} calls={calls} successes={successes} \
         last_hresult=0x{:08X} raw={raw:?} frame={visible:?} dpi={dpi} \
         native_positive={raw_valid} frame_positive={frame_valid} contained={frame_inside_raw} \
         edge_delta={deltas:?} within_existing_tolerance={in_tolerance} shown={shown}",
        hresult as u32
    );
    if let Some(run) = visible_run {
        run.log(format_args!("{sample}"));
    }
    eprintln!("{sample}");
    assert!(
        ready,
        "DWM frame prerequisite unresolved at {phase}; {sample}"
    );
    visible
}

fn assert_same_edges(actual: RECT, expected: RECT) {
    assert!(
        (actual.left - expected.left).abs() <= 1
            && (actual.top - expected.top).abs() <= 1
            && (actual.right - expected.right).abs() <= 1
            && (actual.bottom - expected.bottom).abs() <= 1,
        "actual={actual:?}, expected={expected:?}"
    );
}

fn client_rect_on_screen(hwnd: HWND) -> Option<RECT> {
    let mut client = RECT::default();
    // SAFETY: this is the fixture's live HWND and the output is a local RECT.
    unsafe { GetClientRect(hwnd, &mut client) }.ok()?;
    let mut top_left = POINT {
        x: client.left,
        y: client.top,
    };
    let mut bottom_right = POINT {
        x: client.right,
        y: client.bottom,
    };
    // SAFETY: both writable points are client coordinates of this fixture HWND.
    let mapped = unsafe {
        ClientToScreen(hwnd, &mut top_left).as_bool()
            && ClientToScreen(hwnd, &mut bottom_right).as_bool()
    };
    (mapped && bottom_right.x > top_left.x && bottom_right.y > top_left.y)
        .then(|| rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y))
}

fn controls_reachable_now(
    fixture: &Fixture,
    window: &AppWindow,
    screen: &Screen,
    phase: &str,
    visible: Option<&VisibleRun>,
) -> bool {
    assert_eq!(screen.display.scale_factor, screen.scale);
    let state = window_state::state(window.hwnd).expect("real current window state");
    let surface = fixture.app.surface();
    let reachable = controls_reachable(surface, window, CLOSE, state, &screen.display);
    let close = control_with_id(&window.view, CLOSE)
        .and_then(|button| view_bounds(&button, state, &screen.display))
        .map(|bounds| screen.native_bounds(bounds));
    let native_client = client_rect_on_screen(window.hwnd);
    let close_inside_work = close.is_some_and(|close| contained(close, screen.work));
    let close_inside_client = close.zip(native_client).is_some_and(|(close, client)| {
        close.right > close.left && close.bottom > close.top && contained(close, client)
    });
    let close_inside = close_inside_work && close_inside_client;
    let scale = state.scale_factor;
    let mut cursor = POINT {
        x: (60.0 * scale).round() as i32,
        y: (19.0 * scale).round() as i32,
    };
    // SAFETY: translate a client point of this fixture window without moving the cursor.
    let client_point_valid = unsafe { ClientToScreen(window.hwnd, &mut cursor) }.as_bool()
        && i16::try_from(cursor.x).is_ok()
        && i16::try_from(cursor.y).is_ok();
    let caption_hit = client_point_valid.then(|| {
        let coordinates = ((cursor.y as u16 as u32) << 16) | cursor.x as u16 as u32;
        send(
            window.hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(coordinates as isize),
        )
        .0
    });
    let sample = format!(
        "controls phase={phase} hwnd={:?} work={:?} client={:?} close={close:?} \
         close_inside={close_inside} caption_point={cursor:?} caption_hit={caption_hit:?} reachable={reachable:?} \
         native_client={native_client:?} close_inside_work={close_inside_work} close_inside_client={close_inside_client}",
        window.hwnd, screen.work, state.content_bounds,
    );
    if let Some(run) = visible {
        run.log(format_args!("{sample}"));
    }
    eprintln!("{sample}");
    reachable == Some(true) && close_inside && caption_hit == Some(HTCAPTION as isize)
}

fn is_per_monitor_v2(context: DPI_AWARENESS_CONTEXT) -> bool {
    // SAFETY: compare Windows DPI awareness tokens without dereferencing them.
    unsafe { AreDpiAwarenessContextsEqual(context, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
        .as_bool()
}

struct FixtureDpi(DPI_AWARENESS_CONTEXT);

impl FixtureDpi {
    fn enter(visible: Option<&VisibleRun>) -> Self {
        // SAFETY: the exact ignored test runs in its own process. Do the same
        // setup as the desktop entry point before creating any HWND or reading screens.
        let (process_before, thread_before) = unsafe {
            (
                GetDpiAwarenessContextForProcess(GetCurrentProcess()),
                GetThreadDpiAwarenessContext(),
            )
        };
        if !is_per_monitor_v2(process_before) {
            // SAFETY: only this fixture's default DPI context is changed.
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
                .expect("set fixture process to PerMonitorV2 before USER geometry");
        }
        // The libtest worker can have its own context, distinct from the process default.
        // SAFETY: scope the worker override until after all fixture HWNDs are destroyed.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        assert!(
            !previous.0.is_null(),
            "cannot set fixture thread DPI context"
        );
        let dpi = Self(previous);
        // SAFETY: read back the current process and current fixture thread.
        let (process_after, thread_after) = unsafe {
            (
                GetDpiAwarenessContextForProcess(GetCurrentProcess()),
                GetThreadDpiAwarenessContext(),
            )
        };
        let process_pmv2 = is_per_monitor_v2(process_after);
        let thread_pmv2 = is_per_monitor_v2(thread_after);
        let sample = format!(
            "dpi stage=before-screens process_before={process_before:?} thread_before={thread_before:?} \
             process_after={process_after:?} thread_after={thread_after:?} \
             process_pmv2={process_pmv2} thread_pmv2={thread_pmv2}"
        );
        if let Some(run) = visible {
            run.log(format_args!("{sample}"));
        }
        eprintln!("{sample}");
        assert!(process_pmv2 && thread_pmv2, "fixture DPI preflight failed");
        dpi
    }

    fn check_window(hwnd: HWND, screen: &Screen, visible: Option<&VisibleRun>) {
        // SAFETY: query the fixture's own window and the current owning thread.
        let (context, dpi, thread_context) = unsafe {
            (
                GetWindowDpiAwarenessContext(hwnd),
                GetDpiForWindow(hwnd),
                GetThreadDpiAwarenessContext(),
            )
        };
        let hwnd_pmv2 = is_per_monitor_v2(context);
        let thread_pmv2 = is_per_monitor_v2(thread_context);
        let screen_dpi = (screen.scale * 96.0).round() as u32;
        let sample = format!(
            "dpi stage=hwnd hwnd={hwnd:?} hwnd_context={context:?} \
             hwnd_pmv2={hwnd_pmv2} thread_pmv2={thread_pmv2} hwnd_dpi={dpi} \
             screen_dpi={screen_dpi} screen_px={:?} work_px={:?}",
            screen.native, screen.work
        );
        if let Some(run) = visible {
            run.log(format_args!("{sample}"));
        }
        eprintln!("{sample}");
        assert!(
            hwnd_pmv2 && thread_pmv2 && dpi > 0 && dpi == screen_dpi,
            "fixture HWND and screen DPI disagree"
        );
    }
}

impl Drop for FixtureDpi {
    fn drop(&mut self) {
        // SAFETY: restore the context returned by Windows on this same thread.
        let restored = unsafe { SetThreadDpiAwarenessContext(self.0) };
        if !std::thread::panicking() {
            debug_assert!(!restored.0.is_null());
        }
    }
}

fn run_order(position_first: bool, late_move: bool, visible: Option<&VisibleRun>) {
    let _dpi = FixtureDpi::enter(visible);
    let topology = Topology::read();
    let screen_read = TestScreenRead::install(topology.before.clone());
    let fixture = Fixture::new();
    let opted = fixture.open(
        7010,
        BLITZ,
        topology.seed(SOURCE, topology.source_origin),
        visible.map(VisibleRun::title),
    );
    let ordinary_peer = visible.is_none().then(|| {
        let peer = fixture.open(
            7020,
            "ordinary-window",
            topology.seed(
                SOURCE,
                (topology.source_origin.0, topology.source_origin.1 + 270),
            ),
            None,
        );
        FixtureDpi::check_window(peer.hwnd, &topology.physical, None);
        assert_eq!(peer.state.get().unwrap().display, Some(SOURCE));
        let before = window_state::window_rect(peer.hwnd).unwrap();
        (peer, before)
    });
    let check_peer = || {
        if let Some((peer, before)) = &ordinary_peer {
            assert_eq!(window_state::window_rect(peer.hwnd), Some(*before));
        }
    };
    let hwnd = opted.hwnd;
    // SAFETY: query the real monitor of the fixture's HWND. No synthetic handle reaches Win32.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    assert_eq!(monitor, topology.physical.monitor);
    assert!(!monitor.is_invalid());
    FixtureDpi::check_window(hwnd, &topology.physical, visible);
    assert_eq!(opted.state.get().unwrap().display, Some(SOURCE));
    if let Some(run) = visible {
        run.ready(hwnd, &topology);
    }
    let check_visible = |phase| {
        if let Some(run) = visible {
            run.checkpoint(phase, hwnd, &topology);
        }
    };
    let initial_controls = controls_reachable_now(
        &fixture,
        &opted,
        topology.before.by_id(SOURCE).unwrap(),
        "initial",
        visible,
    );
    let initial = dwm_bounds(hwnd, "initial", visible);
    assert!(
        initial_controls,
        "initial close control and title drag must be reachable"
    );
    let expected = topology.expected_center(initial);
    assert!(
        fixture
            .reports(opted.id)
            .iter()
            .any(|state| state.display == Some(SOURCE))
    );

    check_visible("before-native-motion");
    if position_first {
        move_native(hwnd, topology.survivor_origin.0, topology.survivor_origin.1);
        wait_for(hwnd, "the actual pre-broadcast SURVIVOR report", || {
            if let Some(run) = visible {
                run.assert_foreground(hwnd);
            }
            opted.state.get().unwrap().display == Some(SURVIVOR)
        });
        assert!(
            fixture
                .reports(opted.id)
                .iter()
                .any(|state| state.display == Some(SURVIVOR))
        );
    }
    check_visible("before-display-broadcast");
    screen_read.set_next(topology.after.clone());
    // Keep both normal production dispatch lanes under test.
    println!(
        "position_first={position_first} late_move={late_move} initial={initial:?} expected={expected:?}"
    );
    if let Some(run) = visible {
        run.log(format_args!(
            "scene position_first={position_first} late_move={late_move} initial={initial:?} expected={expected:?}"
        ));
    }
    topology.broadcast(if position_first {
        hwnd
    } else {
        fixture.app.hwnd()
    });
    wait_for(hwnd, "the native fitted PRIMARY report", || {
        if let Some(run) = visible {
            run.assert_foreground(hwnd);
        }
        opted.state.get().unwrap().display == Some(PRIMARY)
    });
    let fitted = dwm_bounds(hwnd, "fit", visible);
    assert!(contained(fitted, topology.work));
    assert_same_edges(fitted, expected);
    let primary = topology.after.by_id(PRIMARY).unwrap();
    let reports = fixture.reports(opted.id);
    let published = reports
        .last()
        .expect("native fit must publish through Surface::event");
    assert_eq!(published.display, Some(PRIMARY));
    assert!(published.visible && !published.minimized);
    assert_eq!(
        published.focused,
        visible.is_some_and(VisibleRun::expects_own_foreground)
    );
    assert_same_edges(primary.native_bounds(published.placement.bounds), fitted);
    let fitted_raw = window_state::window_rect(hwnd).unwrap();
    assert!(controls_reachable_now(
        &fixture, &opted, primary, "fit", visible
    ));
    check_peer();

    let position_trace = PositionTrace::start(hwnd);
    notify_same_position(hwnd);
    assert_eq!(position_trace.read(), [fitted_raw]);
    assert_eq!(window_state::window_rect(hwnd), Some(fitted_raw));
    assert_eq!(dwm_bounds(hwnd, "duplicate-notification", visible), fitted);
    assert_eq!(opted.state.get(), Some(*published));
    if let Some(run) = visible {
        run.log(format_args!(
            "published_state={published:?} duplicate_notification_kept_geometry=true"
        ));
    }

    check_visible("after-duplicate-notification");
    if late_move {
        // A real second displacement, unlike notify_same_position. The whole
        // title now leaves the synthetic work area while HWND stays on P.
        let displaced_y = topology.work.top - (60.0 * primary.scale).ceil() as i32;
        move_native(hwnd, fitted_raw.left, displaced_y);
        let received = position_trace.read();
        assert!(
            received
                .iter()
                .any(|raw| raw.top == displaced_y && raw.left == fitted_raw.left),
            "fixture did not deliver the second native move: {received:?}"
        );
        if let Some(run) = visible {
            run.log(format_args!(
                "actual_late_position={received:?} previously_published={published:?}"
            ));
        }
        println!("actual_late_position={received:?} previously_published={published:?}");
        wait_for(hwnd, "correction of an actual late displacement", || {
            if let Some(run) = visible {
                run.assert_foreground(hwnd);
            }
            window_state::window_rect(hwnd).is_some_and(|raw| raw.top >= topology.work.top)
        });
        let corrected = dwm_bounds(hwnd, "late-recovery", visible);
        let current = opted.state.get().unwrap();
        assert!(contained(corrected, topology.work));
        assert_eq!(current.display, Some(PRIMARY));
        assert_same_edges(primary.native_bounds(current.placement.bounds), corrected);
        assert!(controls_reachable_now(
            &fixture,
            &opted,
            primary,
            "late-recovery",
            visible
        ));
        check_peer();
    }
    drop(position_trace);

    check_visible("before-close");
    fixture.close(&opted);
    check_peer();
    if let Some((peer, _)) = &ordinary_peer {
        fixture.close(peer);
    }
    let host = fixture.app.hwnd();
    drop(fixture);
    // SAFETY: query only the exact hidden fixture host after cleanup.
    assert!(!unsafe { IsWindow(Some(host)) }.as_bool());
    if let Some(run) = visible {
        run.finished(&topology);
    }
    println!(
        "position_first={position_first} late_move={late_move} initial={initial:?} fitted={fitted:?} published={published:?}"
    );
}

#[test]
#[ignore = "requires the Texzi QA private non-input desktop and DWM"]
fn native_topology_preserves_blitz_in_both_message_orders() {
    require_private_desktop();
    run_order(true, false, None);
    run_order(false, false, None);
}

#[test]
#[ignore = "requires the Texzi QA private non-input desktop and DWM"]
fn native_topology_recovers_an_actual_late_displacement() {
    require_private_desktop();
    run_order(false, true, None);
}
