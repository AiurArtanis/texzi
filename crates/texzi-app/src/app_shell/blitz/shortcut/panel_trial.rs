//! Hosted, opt-in activation experiment only. Neither the worker nor its
//! channel ever receives a draft HWND, an activation callback or user text.
use super::{Arc, AtomicBool, Duration, Instant, Ordering, Shortcut, windows::ShortcutSource};
use std::sync::{atomic::AtomicU8, mpsc};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VK_F9, VK_LBUTTON, VK_MBUTTON,
        VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
    },
    WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo},
};

const LIMIT: Duration = Duration::from_millis(20);
static BUSY: AtomicBool = AtomicBool::new(false);

pub(super) fn enabled(trace: bool, chord: Shortcut) -> bool {
    !cfg!(test)
        && trace
        && Shortcut::parse("ctrl+alt+f9", false).ok() == Some(chord)
        && [
            ("GITHUB_ACTIONS", "true"),
            ("RUNNER_ENVIRONMENT", "github-hosted"),
            ("RUNNER_OS", "Windows"),
            ("TEXZI_BLITZ_PANEL_TRIAL", "1"),
        ]
        .iter()
        .all(|(k, v)| std::env::var_os(k).as_deref() == Some(std::ffi::OsStr::new(v)))
}

#[derive(Clone, Copy, PartialEq)]
struct InputStamp(u32);

fn stamp() -> Option<InputStamp> {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: initialized, correctly sized output buffers; only high bits of
    // the configured chord and mouse buttons are inspected.
    unsafe {
        if GetGUIThreadInfo(0, &mut gui) == 0
            || gui.hwndFocus.is_null()
            || !gui.hwndCapture.is_null()
            || !gui.hwndMenuOwner.is_null()
            || !gui.hwndMoveSize.is_null()
            || !super::super::delivery::released()
            || [
                VK_F9,
                VK_LBUTTON,
                VK_RBUTTON,
                VK_MBUTTON,
                VK_XBUTTON1,
                VK_XBUTTON2,
            ]
            .into_iter()
            .any(|v| GetAsyncKeyState(i32::from(v)) < 0)
            || GetLastInputInfo(&mut last) == 0
        {
            return None;
        }
    }
    Some(InputStamp(last.dwTime))
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultCode {
    Entered = 1,
    Busy,
    Changed,
    Expired,
    Unavailable,
    Returned,
    InputChanged,
    Ready,
    NotReleased,
    BeforeChanged,
}

pub(in crate::app_shell::blitz) struct Trial {
    owner: std::sync::Weak<super::NativeShortcutOwner>,
    initial: Option<InputStamp>,
    until: Instant,
    stage: AtomicU8,
}

impl Trial {
    pub(super) fn capture(owner: &Arc<super::NativeShortcutOwner>, until: Instant) -> Arc<Self> {
        Arc::new(Self {
            owner: Arc::downgrade(owner),
            initial: stamp(),
            until,
            stage: AtomicU8::new(0),
        })
    }
    pub(in crate::app_shell::blitz) fn stage(&self) -> u8 {
        self.stage.load(Ordering::Acquire)
    }

    pub(super) fn allow(&self, source: Option<ShortcutSource>, current: impl Fn() -> bool) -> bool {
        if self
            .stage
            .compare_exchange(
                0,
                ResultCode::Entered as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return false;
        }
        let result = match (source, self.initial) {
            (Some(s), Some(initial)) if current() && s.ordinary_peer() && s.is_current() => {
                let registration = self.owner.clone();
                let verify = s.clone();
                let deadline = self.until.min(Instant::now() + LIMIT);
                let code = bounded(&BUSY, deadline, move || {
                    if !verify.is_current()
                        || !registration
                            .upgrade()
                            .is_some_and(|owner| owner.is_active())
                    {
                        return ResultCode::Changed;
                    }
                    if stamp() != Some(initial) {
                        return ResultCode::BeforeChanged;
                    }
                    if Instant::now() >= deadline {
                        return ResultCode::Expired;
                    }
                    send_empty_mouse()
                });
                finish(
                    code,
                    deadline,
                    || current() && s.is_current(),
                    initial,
                    stamp,
                )
            }
            (_, None) => ResultCode::NotReleased,
            _ => ResultCode::Changed,
        };
        self.stage.store(result as u8, Ordering::Release);
        result == ResultCode::Ready
    }
}

fn finish(
    code: ResultCode,
    deadline: Instant,
    current: impl FnOnce() -> bool,
    initial: InputStamp,
    read: impl FnOnce() -> Option<InputStamp>,
) -> ResultCode {
    if code != ResultCode::Returned {
        return code;
    }
    if !current() {
        return ResultCode::Changed;
    }
    // SendInput can itself advance the input timestamp. Never guess its origin.
    if read() != Some(initial) {
        return ResultCode::InputChanged;
    }
    if Instant::now() >= deadline {
        return ResultCode::Expired;
    }
    ResultCode::Ready
}

fn bounded(
    busy: &'static AtomicBool,
    deadline: Instant,
    send: impl FnOnce() -> ResultCode + Send + 'static,
) -> ResultCode {
    if Instant::now() >= deadline {
        return ResultCode::Expired;
    }
    if busy.swap(true, Ordering::AcqRel) {
        return ResultCode::Busy;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("texzi-panel-trial".into())
        .spawn(move || {
            let result = if Instant::now() < deadline {
                send()
            } else {
                ResultCode::Expired
            };
            busy.store(false, Ordering::Release);
            let _ = tx.send(result);
        })
        .is_err()
    {
        busy.store(false, Ordering::Release);
        return ResultCode::Unavailable;
    }
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(ResultCode::Expired)
}

#[cfg(not(test))]
fn send_empty_mouse() -> ResultCode {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
    let input = INPUT {
        r#type: INPUT_MOUSE,
        ..Default::default()
    };
    // SAFETY: one initialized INPUT, all mouse flags, data and coordinates zero.
    if unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) } == 1 {
        ResultCode::Returned
    } else {
        ResultCode::Unavailable
    }
}
#[cfg(test)]
fn send_empty_mouse() -> ResultCode {
    panic!("no native input in tests")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_unchanged_input_and_live_origin_can_continue() {
        let same = InputStamp(9);
        let until = Instant::now() + Duration::from_secs(2);
        for (current, tick, expected) in [
            (false, Some(same), ResultCode::Changed),
            (true, None, ResultCode::InputChanged),
            (true, Some(InputStamp(10)), ResultCode::InputChanged),
            (true, Some(same), ResultCode::Ready),
        ] {
            assert_eq!(
                finish(ResultCode::Returned, until, || current, same, || tick),
                expected
            );
        }
        assert_eq!(
            finish(
                ResultCode::Returned,
                Instant::now(),
                || true,
                same,
                || Some(same)
            ),
            ResultCode::Expired
        );
        assert_eq!(
            finish(ResultCode::Unavailable, until, || true, same, || Some(same)),
            ResultCode::Unavailable
        );
    }
    #[test]
    fn a_declined_trial_cannot_be_used_by_the_other_branch() {
        let trial = Trial {
            owner: std::sync::Weak::new(),
            initial: Some(InputStamp(1)),
            until: Instant::now() + LIMIT,
            stage: AtomicU8::new(0),
        };
        assert!(!trial.allow(None, || true));
        assert_eq!(trial.stage(), ResultCode::Changed as u8);
        assert!(!trial.allow(None, || panic!("re-entry")));
        assert_eq!(trial.stage(), ResultCode::Changed as u8);
    }

    #[test]
    fn no_second_worker_or_late_activation() {
        static RUNNING: AtomicBool = AtomicBool::new(true);
        assert_eq!(
            bounded(
                &RUNNING,
                Instant::now() + Duration::from_secs(2),
                || panic!("second worker")
            ),
            ResultCode::Busy
        );
        RUNNING.store(false, Ordering::Release);
        let (release, gate) = mpsc::channel();
        let result = bounded(
            &RUNNING,
            Instant::now() + Duration::from_millis(100),
            move || {
                let _ = gate.recv_timeout(Duration::from_secs(3));
                ResultCode::Returned
            },
        );
        assert_eq!(result, ResultCode::Expired);
        let _ = release.send(());
        assert_eq!(
            bounded(&RUNNING, Instant::now(), || panic!("late")),
            ResultCode::Expired
        );
    }
}
