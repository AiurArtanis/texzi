use std::sync::atomic::AtomicU64;

use windows::Win32::{
    Graphics::Gdi::ClientToScreen,
    UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
};

use super::*;
use crate::window_state::window_rect;

/// Authority to leave the Zen session of one mounted workbench. A copied
/// token cannot affect another window or a later session of the same window.
#[derive(Clone, Copy)]
pub struct ZenFullScreen {
    host: NodeId,
    hwnd: usize,
    serial: u64,
}

#[derive(Clone, Copy)]
pub(super) struct ActiveSession {
    serial: u64,
    windowed: Option<OriginalFrame>,
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
struct OriginalFrame {
    monitor: HMONITOR,
    screen: RECT,
    work_area: RECT,
    monitor_dpi: Option<u32>,
    outer: RECT,
    maximized: bool,
}

impl OriginalFrame {
    fn capture(hwnd: HWND) -> Result<Self, &'static str> {
        // SAFETY: the caller resolved a live top-level window on this thread.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let info = monitor_info(monitor).ok_or("无法读取工作台所在屏幕")?;
        Ok(Self {
            monitor,
            screen: info.rcMonitor,
            work_area: info.rcWork,
            monitor_dpi: monitor_dpi(monitor),
            outer: window_rect(hwnd).ok_or("无法读取工作台外框")?,
            // SAFETY: a plain query of that window.
            maximized: unsafe { IsZoomed(hwnd).as_bool() },
        })
    }

    fn restore(self, hwnd: HWND) -> Result<(), &'static str> {
        // SAFETY: a plain query of the same window just restored by placement.
        if unsafe { IsZoomed(hwnd).as_bool() } != self.maximized {
            return Err("无法恢复原窗口模式");
        }
        let restored = window_rect(hwnd).ok_or("无法读取还原后的工作台外框")?;

        // WINDOWPLACEMENT restores the system's normal rectangle, which may
        // differ from the frame that was actually visible when snapped. Keep
        // Windows' normal restored placement on a changed display topology.
        if restored == self.outer
            || !monitor_info(self.monitor)
                .is_some_and(|info| info.rcMonitor == self.screen && info.rcWork == self.work_area)
            || !self
                .monitor_dpi
                .is_some_and(|dpi| monitor_dpi(self.monitor) == Some(dpi))
        {
            return Ok(());
        }

        let r = self.outer;
        // SAFETY: the live window, its unchanged monitor, and its previous rect.
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            )
        }
        .map_err(|_| "无法恢复工作台原先的可见位置")?;
        if window_rect(hwnd) != Some(r) {
            return Err("Windows 未还原工作台原先的可见位置");
        }
        // SAFETY: SetWindowPos must preserve the restored maximize state.
        if unsafe { IsZoomed(hwnd).as_bool() } != self.maximized {
            return Err("无法恢复原窗口模式");
        }
        Ok(())
    }
}

fn monitor_dpi(monitor: HMONITOR) -> Option<u32> {
    let (mut x, mut y) = (0, 0);
    // SAFETY: a monitor query with local output values, also used by Screens.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }
        .is_ok()
        .then_some(x)
        .filter(|dpi| *dpi > 0)
}

fn mounted_workbench(host: NodeId) -> Result<HWND, &'static str> {
    let surface = crate::surface::task_surface().ok_or("找不到工作台界面")?;
    let view = surface
        .view(host)
        .filter(|view| view.attached())
        .ok_or("工作台界面已关闭")?;
    let owner = crate::app_window::window_of(&surface, &view);
    let hwnd = crate::app_window::hwnd_of(&surface, owner)
        .filter(|hwnd| app_window_root(*hwnd) == Some(owner))
        .ok_or("工作台窗口已关闭")?;
    // SAFETY: queries of the exact mounted workbench, without the hidden host.
    if unsafe { !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() } {
        return Err("工作台窗口当前不可见");
    }
    Ok(hwnd)
}

/// Enters borderless full screen on the current monitor of the mounted
/// workbench. Call from `run_on_main_thread`, with a node inside that window.
pub fn enter_zen_full_screen(host: NodeId) -> Result<ZenFullScreen, &'static str> {
    enter(host, mounted_workbench(host)?)
}

fn enter(host: NodeId, hwnd: HWND) -> Result<ZenFullScreen, &'static str> {
    let data = data(hwnd).ok_or("工作台窗口已关闭")?;
    if data.zen_full_screen.get().is_some() {
        return Err("工作台已在全屏 Zen 中");
    }
    let previous = OriginalFrame::capture(hwnd)?;
    let already_full = is_full_screen(hwnd);
    if already_full {
        verify_full_frame(hwnd, previous.screen)?;
    } else {
        enter_from_windowed(hwnd, previous)?;
    }

    let serial = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    data.zen_full_screen.set(Some(ActiveSession {
        serial,
        windowed: (!already_full).then_some(previous),
    }));
    if !already_full {
        full_screen_changed(hwnd);
    }
    Ok(ZenFullScreen {
        host,
        hwnd: hwnd.0 as usize,
        serial,
    })
}

fn enter_from_windowed(hwnd: HWND, original: OriginalFrame) -> Result<(), &'static str> {
    let result = toggle_full_screen_inner(hwnd, true)
        .and_then(|()| verify_full_frame(hwnd, original.screen));
    if result.is_err() && is_full_screen(hwnd) {
        let rolled_back =
            toggle_full_screen_inner(hwnd, true).and_then(|()| original.restore(hwnd));
        full_screen_changed(hwnd);
        rolled_back.map_err(|_| "全屏失败，且无法恢复原窗口")?;
    }
    result
}

/// Leaves exactly the Zen session identified by `session`. A regular full
/// screen that preceded Zen is retained. Call from `run_on_main_thread`.
pub fn exit_zen_full_screen(host: NodeId, session: ZenFullScreen) -> Result<(), &'static str> {
    if session.host != host {
        return Err("全屏 Zen 的工作台已改变");
    }
    exit(mounted_workbench(host)?, session)
}

fn exit(hwnd: HWND, session: ZenFullScreen) -> Result<(), &'static str> {
    let data = data(hwnd).ok_or("工作台窗口已关闭")?;
    let active = data
        .zen_full_screen
        .get()
        .filter(|active| active.serial == session.serial && session.hwnd == hwnd.0 as usize)
        .ok_or("全屏 Zen 会话已失效")?;

    if let Some(original) = active.windowed {
        let placement = windowed(hwnd).ok_or("原窗口位置已无法恢复")?;
        let style = data.windowed_style.get();
        if let Err(error) =
            toggle_full_screen_inner(hwnd, true).and_then(|()| original.restore(hwnd))
        {
            // The window stays in Zen if restoring fails. Keep the first
            // placement and frame style for the next exit attempt.
            // SAFETY: read the monitor again; it may have changed since entry.
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            let rolled_back = monitor_info(monitor)
                .ok_or("无法读取工作台所在屏幕")
                .and_then(|info| {
                    toggle_full_screen_inner(hwnd, true)
                        .and_then(|()| verify_full_frame(hwnd, info.rcMonitor))
                });
            data.windowed.set(Some(placement));
            data.windowed_style.set(style);
            full_screen_changed(hwnd);
            rolled_back.map_err(|_| "恢复原窗口失败，且无法回到全屏")?;
            return Err(error);
        }
    }

    data.zen_full_screen.set(None);
    if active.windowed.is_some() {
        full_screen_changed(hwnd);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ReleaseTestGraphics;

    impl Drop for ReleaseTestGraphics {
        fn drop(&mut self) {
            crate::decor::probe::release_test_resources();
            crate::gfx::lost();
        }
    }

    struct TestWindow(HWND);

    impl TestWindow {
        fn new(surface: &Rc<Surface>) -> Self {
            Self(create(surface, "NSH Zen fullscreen test", (420, 300), None, false).unwrap())
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: the fixture owns this HWND on the current thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn zen_uses_the_monitor_and_restores_windowed_or_existing_full_screen() {
        // The windows and their surfaces must drop before the thread's
        // Direct3D device, including when an assertion fails.
        let _graphics = ReleaseTestGraphics;
        let surface = Surface::new(Default::default());
        let owner = TestWindow::new(&surface);
        // Creating a top-level window assigns its HWND as the surface's
        // render target. A second top-level window needs its own surface.
        let other_surface = Surface::new(Default::default());
        let other = TestWindow::new(&other_surface);
        assert_eq!(surface.hwnd(), owner.0);
        assert_eq!(other_surface.hwnd(), other.0);
        let hwnd = owner.0;
        // SAFETY: only query or show the fixture's windows. Ordinary showing
        // and Zen entry need no foreground activation.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        let initial = OriginalFrame::capture(hwnd).unwrap();

        let mut bad_screen = initial;
        bad_screen.screen.right -= 1;
        assert!(enter_from_windowed(hwnd, bad_screen).is_err());
        assert!(!is_full_screen(hwnd));
        assert_eq!(window_rect(hwnd), Some(initial.outer));

        let session = enter(ROOT_ID, hwnd).unwrap();
        verify_full_frame(hwnd, initial.screen).unwrap();
        assert!(enter(ROOT_ID, hwnd).is_err());
        assert!(exit(other.0, session).is_err());
        // Reproduce the difference between a snap's visible frame and the
        // normal placement that Win32 may report for it.
        let mut placement = windowed(hwnd).unwrap();
        placement.rcNormalPosition.left += 20;
        placement.rcNormalPosition.right += 20;
        set_windowed(hwnd, placement);
        exit(hwnd, session).unwrap();
        assert_eq!(window_rect(hwnd), Some(initial.outer));
        assert!(!is_full_screen(hwnd));

        // SAFETY: maximize the test's own window before the next session.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWMAXIMIZED) };
        let maximized = enter(ROOT_ID, hwnd).unwrap();
        assert!(exit(hwnd, session).is_err());
        exit(hwnd, maximized).unwrap();
        // SAFETY: a query of the fixture's restored window.
        assert!(unsafe { IsZoomed(hwnd).as_bool() });

        set_full_screen(hwnd, true);
        let borrowed = enter(ROOT_ID, hwnd).unwrap();
        exit(hwnd, borrowed).unwrap();
        assert!(is_full_screen(hwnd));
        set_full_screen(hwnd, false);
        // SAFETY: a query of the fixture's restored window.
        assert!(unsafe { IsZoomed(hwnd).as_bool() });
    }
}

fn verify_full_frame(hwnd: HWND, screen: RECT) -> Result<(), &'static str> {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: queries of a live window with local outputs.
    let covers = unsafe {
        GetWindowLongPtrW(hwnd, GWL_STYLE) & FULL_SCREEN_FRAME == WS_POPUP.0 as isize
            && GetClientRect(hwnd, &mut client).is_ok()
            && ClientToScreen(hwnd, &mut origin).as_bool()
    };
    if covers
        && window_rect(hwnd) == Some(screen)
        && origin.x == screen.left
        && origin.y == screen.top
        && client.right == screen.right - screen.left
        && client.bottom == screen.bottom - screen.top
    {
        Ok(())
    } else {
        Err("Windows 未将工作台铺满屏幕")
    }
}
