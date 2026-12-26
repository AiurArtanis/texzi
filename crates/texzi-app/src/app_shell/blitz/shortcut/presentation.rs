//! One first-presentation request for a verified external shortcut. The worker
//! cannot activate a window, issue a delivery permit, or access draft content.
use super::{
    AtomicBool, Duration, Instant, NativeShortcutOwner, NativeShortcutRegistration, Ordering,
    windows::ShortcutSource,
};
use std::sync::{Weak, atomic::AtomicU8, mpsc};
use windows_sys::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
            MOD_WIN, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MBUTTON, VK_RBUTTON,
            VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_XBUTTON1, VK_XBUTTON2,
        },
        WindowsAndMessaging::{
            GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUITHREADINFO, GetCursorPos,
            GetGUIThreadInfo,
        },
    },
};

const LIMIT: Duration = Duration::from_millis(20);
static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    tick: u32,
    point: (i32, i32),
    held: u16,
}

impl Stamp {
    fn read((key, mods): (u16, u16)) -> Option<Self> {
        let mut last = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut point = POINT::default();
        // SAFETY: only the high bit of the chord, submit key and mouse buttons.
        let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) < 0 };
        // SAFETY: initialized, correctly sized output buffers for this input desktop.
        if unsafe {
            GetGUIThreadInfo(0, &mut gui) == 0
                || GetCursorPos(&mut point) == 0
                || GetLastInputInfo(&mut last) == 0
        } || gui.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) != 0
            || gui.hwndFocus.is_null()
            || !gui.hwndCapture.is_null()
            || !gui.hwndMenuOwner.is_null()
            || !gui.hwndMoveSize.is_null()
            || [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
                .into_iter()
                .any(down)
            || (key != VK_RETURN && down(VK_RETURN))
        {
            return None;
        }
        let mut held = u16::from(down(key));
        for (index, (mask, left, right)) in [
            (MOD_CONTROL, VK_LCONTROL, VK_RCONTROL),
            (MOD_SHIFT, VK_LSHIFT, VK_RSHIFT),
            (MOD_ALT, VK_LMENU, VK_RMENU),
            (MOD_WIN, VK_LWIN, VK_RWIN),
        ]
        .into_iter()
        .enumerate()
        {
            let pair = u16::from(down(left)) | (u16::from(down(right)) << 1);
            if pair != 0 && u32::from(mods) & mask == 0 {
                return None;
            }
            held |= pair << (1 + 2 * index);
        }
        Some(Self {
            tick: last.dwTime,
            point: (point.x, point.y),
            held,
        })
    }

    // WM_HOTKEY is a down-edge. Never block waiting for key-up or confuse it
    // with Ctrl+Enter's separate, mandatory release barrier.
    fn follows(self, prior: Self, own_record: bool) -> bool {
        self.point == prior.point
            && self.held & !prior.held == 0
            && (own_record || self.tick == prior.tick || self.held != prior.held)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Opening {
    chord: (u16, u16),
    initial: Option<Stamp>,
    pub(super) until: Instant,
}

impl Opening {
    pub(super) fn capture(registration: NativeShortcutRegistration, until: Instant) -> Self {
        let chord = registration.registered_chord();
        Self {
            chord,
            initial: Stamp::read(chord),
            until,
        }
    }

    // Tighten the next comparison after each observed chord release. A
    // pressed-again key must not match the earlier, less restrictive stamp.
    pub(super) fn observe_releases(&mut self) -> bool {
        let Some(prior) = self.initial else {
            return false;
        };
        self.initial = Stamp::read(self.chord).filter(|s| s.follows(prior, false));
        self.initial.is_some()
    }

    // Called only for a newly admitted external target. Do not recapture
    // the user's input stamp or carry the UIA deadline into first paint.
    pub(super) fn for_first_show(self, admitted: Instant) -> Option<Self> {
        (admitted < self.until).then_some(Self {
            until: admitted + super::super::FIRST_PRESENT_LIMIT,
            ..self
        })
    }

    fn worker_deadline(self, now: Instant) -> Instant {
        self.until.min(now + LIMIT)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ResultCode {
    Busy,
    Changed,
    Expired,
    Unavailable,
    Returned(Stamp),
    InputChanged,
}

#[derive(Default)]
pub(in crate::app_shell::blitz) struct FirstClaim(AtomicU8);

impl FirstClaim {
    pub(in crate::app_shell::blitz) fn stage(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }
    pub(in crate::app_shell::blitz) fn requested(&self) -> bool {
        self.stage() == 8
    }

    // Called on the same UI queue as prepare and first_show. Once prepare
    // starts, it owns both source rechecks and the sole activation attempt.
    // A queued monitor must not interpret the resulting handoff as a loss.
    pub(in crate::app_shell::blitz) fn observe_before_show(
        &self,
        draft_foreground: impl FnOnce() -> bool,
        current: impl FnOnce() -> bool,
    ) -> Option<bool> {
        match self.stage() {
            8 if draft_foreground() => None,
            0 | 8 => {
                if current() {
                    return Some(true);
                }
                // Remember a real departure even if the engine has not yet
                // received this answer when first_show tries the guard.
                self.0.store(3, Ordering::Release);
                Some(false)
            }
            3 => Some(false),
            _ => None,
        }
    }

    pub(super) fn prepare(
        &self,
        opening: Opening,
        source: &ShortcutSource,
        owner: Weak<NativeShortcutOwner>,
        current: impl Fn() -> bool,
    ) -> bool {
        if self
            .0
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let result = match opening.initial {
            Some(initial) if current() && source.ordinary_peer() => {
                let deadline = opening.worker_deadline(Instant::now());
                let pinned = source.clone();
                let code = bounded(&BUSY, deadline, move || {
                    if !owner.upgrade().is_some_and(|r| r.is_active()) || !pinned.is_current() {
                        return ResultCode::Changed;
                    }
                    let Some(before) =
                        Stamp::read(opening.chord).filter(|s| s.follows(initial, false))
                    else {
                        return ResultCode::InputChanged;
                    };
                    if Instant::now() >= deadline {
                        return ResultCode::Expired;
                    }
                    // A single all-zero mouse record can advance LASTINPUTINFO.
                    // Permit this discontinuity only across the call itself.
                    if !send_empty_mouse() {
                        return ResultCode::Unavailable;
                    }
                    match Stamp::read(opening.chord).filter(|s| s.follows(before, true)) {
                        Some(after) => ResultCode::Returned(after),
                        None => ResultCode::InputChanged,
                    }
                });
                finish(code, deadline, current, || Stamp::read(opening.chord))
            }
            None => 9,
            _ => 3,
        };
        self.0.store(result, Ordering::Release);
        result == 8
    }
}

fn finish(
    code: ResultCode,
    deadline: Instant,
    current: impl FnOnce() -> bool,
    read: impl FnOnce() -> Option<Stamp>,
) -> u8 {
    match code {
        ResultCode::Busy => 2,
        ResultCode::Changed => 3,
        ResultCode::Expired => 4,
        ResultCode::Unavailable => 5,
        ResultCode::InputChanged => 7,
        ResultCode::Returned(after) => {
            if !current() {
                3
            } else if !read().is_some_and(|s| s.follows(after, false)) {
                7
            } else if Instant::now() >= deadline {
                4
            } else {
                8
            }
        }
    }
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
        .name("texzi-draft-presentation".into())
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

fn send_empty_mouse() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
    let input = INPUT {
        r#type: INPUT_MOUSE,
        ..Default::default()
    };
    // SAFETY: one initialized INPUT, no movement, buttons, wheel or extra data.
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) == 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HELD: Stamp = Stamp {
        tick: 10,
        point: (5, 6),
        held: 7,
    };
    #[test]
    fn a_late_source_poll_cannot_undo_a_native_handoff_or_revive_a_lost_source() {
        let claim = FirstClaim::default();
        assert_eq!(claim.observe_before_show(|| false, || true), Some(true));
        // A poll queued while the source still held focus runs only after
        // first_show on this queue. It cannot re-read the old HWND.
        for phase in [1, 8] {
            claim.0.store(phase, Ordering::Release);
            assert_eq!(
                claim.observe_before_show(|| true, || panic!("already claimed")),
                None
            );
        }
        assert!(claim.requested());
        // The OS request alone is insufficient: a third foreground is final.
        assert_eq!(claim.observe_before_show(|| false, || false), Some(false));
        assert_eq!(claim.observe_before_show(|| true, || true), Some(false));
        assert!(!claim.requested());

        let lost = FirstClaim::default();
        assert_eq!(lost.observe_before_show(|| false, || false), Some(false));
        assert_eq!(lost.observe_before_show(|| true, || true), Some(false));
        assert!(
            lost.0
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        );
        assert!(!lost.requested());
    }

    #[test]
    fn cold_open_accepts_only_releases_and_a_local_record_boundary() {
        let half = Stamp {
            tick: 11,
            held: 3,
            ..HELD
        };
        let up = Stamp {
            tick: 12,
            held: 0,
            ..HELD
        };
        assert!(half.follows(HELD, false) && up.follows(half, false));
        assert!(HELD.follows(HELD, false));
        assert!(!half.follows(up, true));
        let event = Stamp { tick: 13, ..up };
        assert!(event.follows(up, true));
        assert!(!event.follows(up, false));
        assert!(
            !Stamp {
                point: (6, 6),
                ..event
            }
            .follows(up, true)
        );
    }

    #[test]
    fn only_a_timely_cold_admission_can_outlive_the_probe_deadline() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let opening = Opening {
            chord: (0, 0),
            initial: Some(HELD),
            until: at(120),
        };
        assert!(opening.for_first_show(at(120)).is_none());
        assert!(opening.for_first_show(at(160)).is_none());
        // A 119 ms admission followed by window placement across the
        // boundary keeps the original input stamp and first-show cutoff.
        let admitted = opening.for_first_show(at(119)).unwrap();
        assert_eq!(admitted.initial, opening.initial);
        assert_eq!(admitted.worker_deadline(at(121)), at(141));
        assert_eq!(admitted.worker_deadline(at(1618)), at(1619));
        let cold = opening.for_first_show(at(20)).unwrap();
        assert_eq!(cold.initial, Some(HELD));
        for visible in [120, 160] {
            assert!(opening.worker_deadline(at(visible)) <= at(visible));
            assert_eq!(cold.worker_deadline(at(visible)), at(visible + 20));
        }
        assert_eq!(cold.worker_deadline(at(1519)), at(1520));
        assert_eq!(cold.worker_deadline(at(1520)), at(1520));
    }

    #[test]
    fn foreground_change_intervening_input_or_timeout_consume_the_opening() {
        let until = Instant::now() + Duration::from_secs(1);
        let sent = || ResultCode::Returned(HELD);
        assert_eq!(finish(sent(), until, || true, || Some(HELD)), 8);
        assert_eq!(finish(sent(), until, || false, || panic!()), 3);
        assert_eq!(
            finish(sent(), until, || true, || Some(Stamp { tick: 12, ..HELD })),
            7
        );
        assert_eq!(finish(sent(), Instant::now(), || true, || Some(HELD)), 4);
        assert_eq!(
            finish(ResultCode::Unavailable, until, || panic!(), || panic!()),
            5
        );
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
                ResultCode::Returned(HELD)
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
