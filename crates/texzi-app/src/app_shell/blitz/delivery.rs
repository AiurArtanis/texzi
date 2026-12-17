//! A displayable invocation never owns a replayable write capability.
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RETURN, VK_RWIN,
    VK_SHIFT,
};

pub(super) struct Permit {
    pub generation: u64,
}
const WAITING: u8 = 0;
const REVOKED: u8 = 1;
const DISPATCHED: u8 = 2;
const RESTORING: u8 = 3;

#[derive(Clone)]
pub(super) struct Attempt {
    pub generation: u64,
    pub revision: u64,
    pub fingerprint: [u8; 32],
    phase: Arc<AtomicU8>,
}

impl Attempt {
    pub fn new(permit: Permit, revision: u64, fingerprint: [u8; 32]) -> Self {
        Self {
            generation: permit.generation,
            revision,
            fingerprint,
            phase: Arc::new(AtomicU8::new(WAITING)),
        }
    }
    pub fn live(&self) -> bool {
        matches!(self.phase.load(Ordering::Acquire), WAITING | RESTORING)
    }
    pub fn restoring(&self) -> bool {
        matches!(self.phase.load(Ordering::Acquire), RESTORING | DISPATCHED)
    }
    pub fn start_restore(&self) -> bool {
        self.phase
            .compare_exchange(WAITING, RESTORING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn begin(&self) -> bool {
        self.phase
            .compare_exchange(RESTORING, DISPATCHED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn cancel(&self) -> bool {
        self.phase
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |p| {
                (p != DISPATCHED).then_some(REVOKED)
            })
            != Err(DISPATCHED)
    }
}

// Observe the high bit only. Never replay the chord or synthesize input.
pub(super) fn released() -> bool {
    // SAFETY: these virtual-key state queries take no pointers.
    [
        VK_CONTROL,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_MENU,
        VK_SHIFT,
        VK_LWIN,
        VK_RWIN,
        VK_RETURN,
    ]
    .into_iter()
    .all(|key| unsafe { GetAsyncKeyState(key.into()) } >= 0)
}

pub(super) async fn wait_release(current: impl Fn() -> Option<bool>) -> bool {
    let until = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < until {
        match current() {
            None => return false,
            Some(true) if released() => return Instant::now() < until,
            Some(_) => {}
        }
        nsh_core::element::timer(Duration::from_millis(20)).await;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_and_dispatch_cannot_both_win() {
        for cancel_first in [true, false] {
            let a = Attempt::new(Permit { generation: 2 }, 7, [0; 32]);
            let worker = a.clone();
            assert!(!worker.begin());
            assert!(worker.start_restore());
            assert!(!worker.start_restore());
            if cancel_first {
                assert!(a.cancel())
            } else {
                assert!(worker.begin())
            }
            assert_eq!(a.cancel(), cancel_first);
            assert!(!worker.begin());
            assert!(!a.live());
        }
    }
}
