//! One native updater per Windows session. Only the process owning the staged
//! file can install it. Peer markers are advisory and never convey authority.
use super::*;
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    System::Threading::{CreateEventW, OpenEventW},
};

const PERIOD: Duration = Duration::from_secs(4 * 3600);
const RETRY: [u64; 4] = [300, 900, 1800, 3600];

struct Marker(HANDLE);
impl Drop for Marker {
    fn drop(&mut self) {
        // SAFETY: each successful create/open transfers one handle.
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn name(stage: &str) -> Vec<u16> {
    let mut name = format!(r"Local\dev.texzi.native-update.v1.{stage}");
    if cfg!(test) {
        name.push_str(&format!(
            ".{}.{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
    }
    name.encode_utf16().chain([0]).collect()
}
impl Marker {
    fn claim(key: &str) -> Result<Option<Self>, ()> {
        // SAFETY: a live NUL-terminated name and default non-inheritable security.
        let name = name(key);
        let handle = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(());
        }
        let marker = Self(handle);
        Ok((unsafe { GetLastError() } != ERROR_ALREADY_EXISTS).then_some(marker))
    }
    fn present(key: &str) -> bool {
        // SAFETY: SYNCHRONIZE only. The temporary handle closes immediately.
        let handle = unsafe { OpenEventW(0x0010_0000, 0, name(key).as_ptr()) };
        if handle.is_null() {
            return false;
        }
        drop(Self(handle));
        true
    }
}

#[derive(Default)]
pub(super) struct Background {
    phase: RefCell<Option<Marker>>,
    lease: RefCell<Option<Marker>>,
    failures: Cell<usize>,
    due: Cell<Option<nsh_core::time::Instant>>,
}
impl Background {
    pub(super) fn claim(&self) -> Result<bool, ()> {
        if self.lease.borrow().is_none() {
            self.lease.replace(Marker::claim("owner")?);
        }
        Ok(self.lease.borrow().is_some())
    }
    pub(super) fn phase(&self, key: &str) {
        if self.lease.borrow().is_some() {
            self.phase.replace(Marker::claim(key).ok().flatten());
        }
    }
    pub(super) fn release(&self, failed: bool) {
        self.phase.take();
        self.lease.take();
        let failures = self.failures.get();
        let delay = if failed {
            self.failures.set((failures + 1).min(RETRY.len() - 1));
            RETRY[failures]
        } else {
            self.failures.set(0);
            PERIOD.as_secs()
        };
        self.due
            .set(Some(nsh_core::time::now() + Duration::from_secs(delay)));
    }
    fn peer(&self) -> Option<&'static str> {
        if self.lease.borrow().is_some() || !Marker::present("owner") {
            return None;
        }
        Some(
            [
                "updates.preparing",
                "updates.updateReady",
                "updates.fetching",
            ]
            .into_iter()
            .find(|key| Marker::present(key))
            .unwrap_or("updates.checking"),
        )
    }
}

impl Controller {
    pub(super) fn acquire(&self) -> bool {
        if self.distribution != Distribution::Native {
            return true;
        }
        match self.background.claim() {
            Ok(true) => true,
            Ok(false) => {
                self.state.set(State::Peer(
                    self.background.peer().unwrap_or("updates.checking"),
                ));
                false
            }
            Err(()) => {
                self.background.release(true);
                self.state.set(State::Failed(
                    crate::i18n::text("updates.nativeBlocked").into(),
                ));
                false
            }
        }
    }
    pub(in crate::app_shell) fn watch_native(self: &Rc<Self>, shell: &Rc<Shell>) {
        if self.distribution != Distribution::Native {
            return;
        }
        let weak = Rc::downgrade(shell);
        let enabled = auto_enabled(shell);
        let previous = Cell::new(enabled);
        self.background
            .due
            .set(Some(nsh_core::time::now() + PERIOD));
        shell.owner.run(|| {
            let task = set_interval(Duration::from_secs(5), move || {
                let Some(shell) = weak.upgrade() else { return };
                let model = &shell.updates;
                let enabled = auto_enabled(&shell);
                let started = !previous.replace(enabled) && enabled;
                if model.background.lease.borrow().is_some() {
                    return;
                }
                if let Some(key) = model.background.peer() {
                    if model.state.get_untracked() != State::Peer(key) {
                        model.state.set(State::Peer(key));
                    }
                    return;
                }
                let former = model.state.get_untracked();
                if matches!(former, State::Peer(_)) {
                    model.state.set(State::Idle);
                }
                if enabled
                    && (started
                        || matches!(former, State::Peer("updates.updateReady"))
                        || model
                            .background
                            .due
                            .get()
                            .is_some_and(|deadline| nsh_core::time::now() >= deadline))
                {
                    model
                        .background
                        .due
                        .set(Some(nsh_core::time::now() + PERIOD));
                    model.check(&shell, true);
                }
            });
            cleanup(move || task.cancel());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_owner_reports_ready_until_released_and_failure_backs_off() {
        let a = Background::default();
        let b = Background::default();
        assert!(a.claim().unwrap());
        assert!(!b.claim().unwrap());
        a.phase("updates.updateReady");
        assert_eq!(b.peer(), Some("updates.updateReady"));
        a.release(true);
        assert_eq!(b.peer(), None);
        assert!(b.claim().unwrap());
        let first = a.due.get().unwrap();
        a.release(true);
        assert!(a.due.get().unwrap() >= first + Duration::from_secs(600));
        a.release(false);
        assert_eq!(a.failures.get(), 0);
    }
}
