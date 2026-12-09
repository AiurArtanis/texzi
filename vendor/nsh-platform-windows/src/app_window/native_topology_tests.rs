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
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{ClientToScreen, HMONITOR, MONITOR_DEFAULTTONEAREST},
        },
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{GetActiveWindow, GetFocus},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        },
    },
    core::BOOL,
};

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

fn require_private_desktop() {
    let name = std::env::var("TEXZI_QA_PROVISIONED_DESKTOP")
        .expect("run only through the Texzi QA private-desktop runner");
    assert!(
        name.strip_prefix("TexziQA_").is_some_and(
            |suffix| suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        ),
        "expected the runner's unique private-desktop name"
    );
    // SAFETY: station and thread desktop are borrowed handles. OpenInputDesktop
    // uses DESKTOP_READOBJECTS only and the returned handle is closed below.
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
    assert_eq!(object_name(current).as_deref(), Some(name.as_str()));
    let input_name = input_name.expect("cannot identify the input desktop");
    assert!(
        !input_name.eq_ignore_ascii_case(&name),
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
        let tile = |id: DisplayId, left, right, tile_work| Screen {
            // MonitorFromWindow still returns the real physical monitor. Leave
            // these entries unmapped so production uses native rectangle overlap.
            monitor: HMONITOR::default(),
            native: rect(left, work.top, right, work.bottom),
            work: tile_work,
            scale: physical.scale,
            display: Display::new(id, Bounds::default(), Bounds::default(), id == PRIMARY),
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

    fn open(&self, id: NodeId, name: &str, placement: WindowPlacement) -> Rc<AppWindow> {
        let surface = self.app.surface();
        let root = NshView::new(id, ViewKind::Modal);
        let mut options = OpenWindow::default();
        options.options.id = name.into();
        options.options.kind = WindowKind::Normal;
        options.options.attributes.activate = Some(false);
        options.options.attributes.title = Some(format!("Texzi #69 private fixture {name}"));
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

fn wait_for(hwnd: HWND, label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        // SAFETY: dispatch messages only for this test-owned HWND.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        if ready() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {label}, hwnd={hwnd:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn dwm_bounds(hwnd: HWND) -> RECT {
    let mut visible = RECT::default();
    wait_for(hwnd, "current DWM frame for the fixture HWND", || {
        let raw = window_state::window_rect(hwnd).unwrap();
        // SAFETY: the exact live HWND and a writable RECT as the DWM output.
        let result = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut visible as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
        };
        let limit = 16 * crate::window::dpi(hwnd) as i32 / 96;
        result.is_ok()
            && contained(visible, raw)
            && visible.right > visible.left
            && visible.bottom > visible.top
            && raw.right - visible.right <= limit
            && raw.bottom - visible.bottom <= limit
            && visible.left - raw.left <= limit
            && visible.top - raw.top <= limit
    });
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

fn assert_reachable(fixture: &Fixture, window: &AppWindow, screen: &Screen) {
    let state = window_state::state(window.hwnd).expect("real current window state");
    let surface = fixture.app.surface();
    assert_eq!(
        controls_reachable(surface, window, CLOSE, state, &screen.display),
        Some(true)
    );
    let button = control_with_id(&window.view, CLOSE).unwrap();
    let close = view_bounds(&button, state, &screen.display).unwrap();
    assert!(contained(screen.native_bounds(close), screen.work));
    let scale = state.scale_factor;
    let mut cursor = POINT {
        x: (60.0 * scale).round() as i32,
        y: (19.0 * scale).round() as i32,
    };
    // SAFETY: translate a client point of this test window without moving the cursor.
    assert!(unsafe { ClientToScreen(window.hwnd, &mut cursor) }.as_bool());
    assert!(i16::try_from(cursor.x).is_ok() && i16::try_from(cursor.y).is_ok());
    let coordinates = ((cursor.y as u16 as u32) << 16) | cursor.x as u16 as u32;
    assert_eq!(
        send(
            window.hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(coordinates as isize)
        )
        .0,
        HTCAPTION as isize
    );
}

fn run_order(position_first: bool, late_move: bool) {
    let topology = Topology::read();
    let screen_read = TestScreenRead::install(topology.before.clone());
    let fixture = Fixture::new();
    let opted = fixture.open(7010, BLITZ, topology.seed(SOURCE, topology.source_origin));
    let peer = fixture.open(
        7020,
        "ordinary-window",
        topology.seed(
            SOURCE,
            (topology.source_origin.0, topology.source_origin.1 + 270),
        ),
    );
    let hwnd = opted.hwnd;
    // SAFETY: query the real monitor of the fixture's HWND. No synthetic handle reaches Win32.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    assert_eq!(monitor, topology.physical.monitor);
    assert!(!monitor.is_invalid());
    assert_eq!(opted.state.get().unwrap().display, Some(SOURCE));
    assert_eq!(peer.state.get().unwrap().display, Some(SOURCE));
    let initial = dwm_bounds(hwnd);
    let peer_before = window_state::window_rect(peer.hwnd).unwrap();
    let expected = topology.expected_center(initial);
    assert_reachable(&fixture, &opted, topology.before.by_id(SOURCE).unwrap());
    assert!(
        fixture
            .reports(opted.id)
            .iter()
            .any(|state| state.display == Some(SOURCE))
    );

    if position_first {
        move_native(hwnd, topology.survivor_origin.0, topology.survivor_origin.1);
        wait_for(hwnd, "the actual pre-broadcast SURVIVOR report", || {
            opted.state.get().unwrap().display == Some(SURVIVOR)
        });
        assert!(
            fixture
                .reports(opted.id)
                .iter()
                .any(|state| state.display == Some(SURVIVOR))
        );
    }
    screen_read.set_next(topology.after.clone());
    // Keep both normal production dispatch lanes under test.
    println!(
        "position_first={position_first} late_move={late_move} initial={initial:?} expected={expected:?}"
    );
    topology.broadcast(if position_first {
        hwnd
    } else {
        fixture.app.hwnd()
    });
    wait_for(hwnd, "the native fitted PRIMARY report", || {
        opted.state.get().unwrap().display == Some(PRIMARY)
    });
    let fitted = dwm_bounds(hwnd);
    assert!(contained(fitted, topology.work));
    assert_same_edges(fitted, expected);
    let primary = topology.after.by_id(PRIMARY).unwrap();
    let reports = fixture.reports(opted.id);
    let published = reports
        .last()
        .expect("native fit must publish through Surface::event");
    assert_eq!(published.display, Some(PRIMARY));
    assert!(published.visible && !published.focused && !published.minimized);
    assert_same_edges(primary.native_bounds(published.placement.bounds), fitted);
    let fitted_raw = window_state::window_rect(hwnd).unwrap();
    assert_reachable(&fixture, &opted, primary);
    assert_eq!(window_state::window_rect(peer.hwnd), Some(peer_before));

    let position_trace = PositionTrace::start(hwnd);
    notify_same_position(hwnd);
    assert_eq!(position_trace.read(), [fitted_raw]);
    assert_eq!(window_state::window_rect(hwnd), Some(fitted_raw));
    assert_eq!(dwm_bounds(hwnd), fitted);
    assert_eq!(opted.state.get(), Some(*published));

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
        println!("actual_late_position={received:?} previously_published={published:?}");
        wait_for(hwnd, "correction of an actual late displacement", || {
            window_state::window_rect(hwnd).is_some_and(|raw| raw.top >= topology.work.top)
        });
        let corrected = dwm_bounds(hwnd);
        let current = opted.state.get().unwrap();
        assert!(contained(corrected, topology.work));
        assert_eq!(current.display, Some(PRIMARY));
        assert_same_edges(primary.native_bounds(current.placement.bounds), corrected);
        assert_reachable(&fixture, &opted, primary);
        assert_eq!(window_state::window_rect(peer.hwnd), Some(peer_before));
    }
    drop(position_trace);

    fixture.close(&opted);
    assert_eq!(window_state::window_rect(peer.hwnd), Some(peer_before));
    fixture.close(&peer);
    println!(
        "position_first={position_first} late_move={late_move} initial={initial:?} fitted={fitted:?} published={published:?}"
    );
}

#[test]
#[ignore = "requires the Texzi QA private non-input desktop and DWM"]
fn native_topology_preserves_blitz_in_both_message_orders() {
    require_private_desktop();
    run_order(true, false);
    run_order(false, false);
}

#[test]
#[ignore = "requires the Texzi QA private non-input desktop and DWM"]
fn native_topology_recovers_an_actual_late_displacement() {
    require_private_desktop();
    run_order(false, true);
}
