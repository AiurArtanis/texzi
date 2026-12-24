//! A short-lived, non-activating marker beside the *returned* caret.
//! No NSH window registration, input, text capture, owner or host drawing.
use super::{EditKind, Target, gui_thread, message_with_timeout, selection_with};
use ::windows::{
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::Gdi::{
            BLENDFUNCTION, ClientToScreen, CreateBitmap, CreateCompatibleDC, DeleteDC,
            DeleteObject, HGDIOBJ, SelectObject,
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};
use std::{
    thread,
    time::{Duration, Instant},
};

const LIFETIME: Duration = Duration::from_millis(520);
const FIRST_FRAME: Duration = Duration::from_millis(80);

pub(in crate::app_shell::blitz) struct Cue {
    target: Target,
    end: usize,
}

// This optional visual only knows where free space is for an unambiguous
// left-to-right run ending at EOF. Refusal never affects the write permit.
fn end_offset(text: &str) -> Option<usize> {
    if text.is_empty() || text.len() > 8192 {
        return None;
    }
    text.chars().try_fold(0, |n, c| match c {
        '\n' => Some(n + 2), // The standard EDIT receives CRLF.
        ' '..='~' | '。' | '，' | '！' | '？' | '一'..='鿿' => Some(n + 1),
        _ => None,
    })
}

impl Cue {
    pub(in crate::app_shell::blitz) fn new(target: &Target, text: &str) -> Option<Self> {
        let (kind, anchor) = target.native.as_ref()?;
        if *kind != EditKind::Standard || anchor.facts.length != 0 {
            return None;
        }
        Some(Self {
            target: target.clone(),
            end: end_offset(text)?,
        })
    }

    /// Called only after the confirmed, unchanged draft has begun folding.
    pub(in crate::app_shell::blitz) fn present(self) {
        if nsh_core::element::reduce_motion()
            || nsh_core::element::tokens().number("workbench-high-contrast") == Some(1.)
        {
            return;
        }
        let start = Instant::now();
        let Some(at) = self.position(false) else {
            return;
        };
        let rgb = nsh_core::Color::from(crate::origami::current_color("iris")).0 >> 8;
        let _ = thread::Builder::new()
            .name("blitz-cue".into())
            .spawn(move || {
                let _ = self.draw(start, at, rgb);
            });
    }

    fn position(&self, verify_visible: bool) -> Option<Position> {
        let target = &self.target;
        let edit = HWND(target.edit as _);
        let info = gui_thread(target.thread)?;
        if info.hwndCaret != edit.0
            || info.hwndFocus != edit.0
            || info.hwndActive as usize != target.window
            || info.flags & !GUI_CARETBLINKING.0 != 0
        {
            return None;
        }
        let r = info.rcCaret;
        let caret = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        let mut client = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: read-only queries on borrowed handles with stack outputs.
        unsafe {
            let context = GetThreadDpiAwarenessContext();
            if GetForegroundWindow().0 as usize != target.window
                || GetAwarenessFromDpiAwarenessContext(context) != DPI_AWARENESS_PER_MONITOR_AWARE
                || GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(edit))
                    != DPI_AWARENESS_PER_MONITOR_AWARE
                || GetWindowLongPtrW(edit, GWL_EXSTYLE) as u32
                    & (WS_EX_LAYOUTRTL | WS_EX_RTLREADING | WS_EX_RIGHT).0
                    != 0
                || GetWindowLongPtrW(edit, GWL_STYLE) as i32 & (ES_CENTER | ES_RIGHT) != 0
                || !ClientToScreen(edit, &mut origin).as_bool()
            {
                return None;
            }
            GetClientRect(edit, &mut client).ok()?;
            let dpi = GetDpiForWindow(edit);
            let dot = beside(caret, client, origin, dpi)?;
            // The engine records geometry only. All visibility checks and
            // cross-process Edit queries run on the disposable cue thread.
            let at = Position {
                caret,
                origin,
                dot,
                dpi,
            };
            if !verify_visible {
                return Some(at);
            }
            // The complete marker and both caret endpoints must still belong
            // to the original visible Edit, not a popup or an adjacent window.
            for x in [
                origin.x.checked_add(caret.left)?,
                origin.x.checked_add(caret.right - 1)?,
            ] {
                for y in [
                    origin.y.checked_add(caret.top)?,
                    origin.y.checked_add(caret.bottom - 1)?,
                ] {
                    if WindowFromPhysicalPoint(POINT { x, y }) != edit {
                        return None;
                    }
                }
            }
            for x in dot.left..dot.right {
                for y in dot.top..dot.bottom {
                    if WindowFromPhysicalPoint(POINT { x, y }) != edit {
                        return None;
                    }
                }
            }
            (GetForegroundWindow().0 as usize == target.window).then_some(at)
        }
    }

    fn current(&self, at: Position) -> bool {
        let edit = self.target.edit as windows_sys::Win32::Foundation::HWND;
        let mut animate = 0_i32;
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL, with no system change.
        if unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut animate as *mut i32).cast()),
                Default::default(),
            )
        }
        .is_err()
            || animate == 0
        {
            return false;
        }
        self.target.has_focus()
            && message_with_timeout(edit, WM_GETTEXTLENGTH, 0, 0, 3) == Some(self.end)
            && selection_with(|msg, w, l| message_with_timeout(edit, msg, w, l, 3))
                == Some((self.end, self.end))
            && self.position(true) == Some(at)
    }

    fn draw(self, start: Instant, at: Position, rgb: u32) -> Option<()> {
        if start.elapsed() >= FIRST_FRAME || !self.current(at) {
            return None;
        }
        let dot = at.dot;
        let dst = POINT {
            x: dot.left,
            y: dot.top,
        };
        let size = SIZE {
            cx: dot.right - dot.left,
            cy: dot.bottom - dot.top,
        };
        let pixels = vec![rgb; (size.cx * size.cy) as usize];
        // SAFETY: a hidden, unowned system STATIC on this thread, with a
        // constant-alpha 32-bit memory bitmap sized exactly to the marker.
        // Nothing below sends paint or input to another application's HWND.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                dst.x,
                dst.y,
                size.cx,
                size.cy,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let dc = CreateCompatibleDC(None);
            let bmp = CreateBitmap(size.cx, size.cy, 1, 32, Some(pixels.as_ptr().cast()));
            let run = || -> Option<()> {
                if dc.is_invalid()
                    || bmp.is_invalid()
                    || SelectObject(dc, HGDIOBJ(bmp.0)).is_invalid()
                    || GetDpiForWindow(hwnd) != at.dpi
                {
                    return None;
                }
                let mut shown = false;
                while start.elapsed() < LIFETIME && self.current(at) {
                    let elapsed = start.elapsed();
                    if elapsed >= LIFETIME || (!shown && elapsed >= FIRST_FRAME) {
                        break;
                    }
                    let blend = BLENDFUNCTION {
                        SourceConstantAlpha: pulse(elapsed),
                        ..Default::default()
                    };
                    UpdateLayeredWindow(
                        hwnd,
                        None,
                        Some(&dst),
                        Some(&size),
                        Some(dc),
                        Some(&POINT::default()),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                    .ok()?;
                    if !shown {
                        if !self.current(at) || start.elapsed() >= FIRST_FRAME {
                            break;
                        }
                        SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            dst.x,
                            dst.y,
                            size.cx,
                            size.cy,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
                        )
                        .ok()?;
                        shown = true;
                    }
                    let mut bounds = RECT::default();
                    GetWindowRect(hwnd, &mut bounds).ok()?;
                    if bounds != dot
                        || GetDpiForWindow(hwnd) != at.dpi
                        || GetForegroundWindow().0 as usize != self.target.window
                    {
                        break;
                    }
                    let mut msg = MSG::default();
                    if PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                        if msg.message != WM_PAINT {
                            return None;
                        }
                        let _ = DispatchMessageW(&msg);
                    }
                    thread::sleep(
                        Duration::from_millis(14).min(LIFETIME.saturating_sub(start.elapsed())),
                    );
                }
                Some(())
            };
            let result = run();
            let _ = DestroyWindow(hwnd);
            if !dc.is_invalid() {
                let _ = DeleteDC(dc);
            }
            if !bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bmp.0));
            }
            result
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Position {
    caret: RECT,
    origin: POINT,
    dot: RECT,
    dpi: u32,
}

fn beside(caret: RECT, client: RECT, origin: POINT, dpi: u32) -> Option<RECT> {
    if !(96..=384).contains(&dpi)
        || caret.left < 0
        || caret.top < 0
        || caret.right > client.right
        || caret.bottom > client.bottom
    {
        return None;
    }
    let px = |v| (v * dpi as i32 + 48) / 96;
    let h = caret.bottom.checked_sub(caret.top)?;
    if !(1..=px(4)).contains(&caret.right.checked_sub(caret.left)?)
        || !(px(8)..=px(96)).contains(&h)
    {
        return None;
    }
    let left = caret.right.checked_add(px(4))?;
    if left.checked_add(px(2))? > client.right {
        return None;
    }
    let left = left.checked_add(origin.x)?;
    let top = origin.y.checked_add(caret.top + (h - px(4)) / 2)?;
    Some(RECT {
        left,
        top,
        right: left.checked_add(px(2))?,
        bottom: top.checked_add(px(4))?,
    })
}

fn pulse(elapsed: Duration) -> u8 {
    let t = (elapsed.as_secs_f32() / LIFETIME.as_secs_f32()).min(1.);
    (168. * (1. - t).powi(2)).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn landing_only_beside_an_unambiguous_end_caret() {
        assert_eq!(end_offset("文\nA"), Some(4));
        for text in ["", "abc\u{202e}", "\r", "ש"] {
            assert_eq!(end_offset(text), None);
        }
        let caret = RECT {
            left: 18,
            top: 10,
            right: 20,
            bottom: 30,
        };
        let mut client = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 40,
        };
        let origin = POINT { x: -500, y: 90 };
        assert_eq!(
            beside(caret, client, origin, 144),
            Some(RECT {
                left: -474,
                top: 107,
                right: -471,
                bottom: 113
            })
        );
        assert_eq!(beside(caret, client, origin, 0), None);
        client.right = 28;
        assert_eq!(beside(caret, client, origin, 144), None);
        assert_eq!(pulse(LIFETIME), 0);
        assert!(pulse(Duration::ZERO) > pulse(LIFETIME / 2));
    }
}
