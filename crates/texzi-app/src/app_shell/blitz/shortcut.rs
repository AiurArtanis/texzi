//! A Windows hot key binds to the source observed by the native dispatch.

use std::{future::Future, rc::Rc, sync::Arc};

use nsh_core::{
    desktop::{DisplayId, Shortcut},
    element::{cleanup, run_on_main_thread, spawn, timer, untracked},
};
use nsh_platform_windows::{
    NativeShortcutOwner, NativeShortcutRegistration, display_for_window, register_native_shortcut,
    unregister_native_shortcut,
};
use tokio::sync::mpsc;

use super::{Blitz, Invocation, RETRY_SHORTCUT_INTERVAL, SHORTCUT_UNAVAILABLE, windows};

pub(super) fn install(
    blitz: Rc<Blitz>,
    keystroke: &str,
    retry: bool,
    still_current: impl Fn() -> bool + 'static,
) {
    let parsed = Shortcut::parse(keystroke, false).ok();
    let owner = Arc::new(NativeShortcutOwner::default());
    cleanup({
        let owner = owner.clone();
        move || {
            owner.revoke();
            let native = owner.clone();
            drop(run_on_main_thread(move || {
                unregister_native_shortcut(&native)
            }));
        }
    });

    spawn(async move {
        let active = || owner.is_active() && untracked(&still_current);
        let Some((registration, mut queued)) = acquire_registration(
            retry,
            &active,
            |available| blitz.registration.try_set(available),
            || {
                let owner = owner.clone();
                let shortcut = parsed;
                async move { register(owner, shortcut?).await }
            },
        )
        .await
        else {
            return;
        };
        if untracked(|| blitz.feedback.try_get()).flatten() == Some(SHORTCUT_UNAVAILABLE) {
            let _ = blitz.feedback.try_set(None);
        }
        while let Some(notice) = queued.recv().await {
            if !active() {
                return;
            }
            let draft_open = blitz.window.borrow().is_some();
            let action = notice.consume(&owner, registration, draft_open, Source::confirm);
            if !active() {
                return;
            }
            match action {
                Some(Action::FocusDraft) => blitz.focus_window(),
                Some(Action::Open(invocation)) => blitz.open(invocation),
                None => {}
            }
        }
    });
}

async fn acquire_registration<R, F>(
    retry: bool,
    active: impl Fn() -> bool,
    publish: impl Fn(Option<bool>) -> bool,
    mut register: impl FnMut() -> F,
) -> Option<R>
where
    F: Future<Output = Option<R>>,
{
    while active() && publish(None) {
        let registration = register().await;
        if !active() || !publish(Some(registration.is_some())) {
            return None;
        }
        if registration.is_some() || !retry {
            return registration;
        }
        timer(RETRY_SHORTCUT_INTERVAL).await;
    }
    None
}

async fn register(
    owner: Arc<NativeShortcutOwner>,
    shortcut: Shortcut,
) -> Option<(
    NativeShortcutRegistration,
    mpsc::Receiver<Notice<NativeShortcutRegistration, Source>>,
)> {
    let (transmit, queued) = mpsc::channel(1);
    let result = run_on_main_thread(move || {
        register_native_shortcut(owner.clone(), &shortcut, move |registration| {
            Notice::enqueue(&transmit, &owner, registration, Source::capture);
        })
    })
    .await
    .ok()
    .flatten()?;
    Some((result, queued))
}

struct Source {
    identity: windows::ShortcutSource,
    target: Option<windows::Target>,
    display: Option<DisplayId>,
}

impl Source {
    fn capture() -> Option<Self> {
        let identity = windows::ShortcutSource::capture()?;
        let display = display_for_window(identity.window());
        let target = identity.target(display);
        identity.is_current().then_some(Self {
            identity,
            target,
            display,
        })
    }

    fn confirm(self) -> Option<Invocation> {
        if !self.identity.is_current() {
            return None;
        }
        let invocation = match self.target {
            Some(target) => Invocation::External(target.confirm_shortcut()?),
            None => Invocation::Unavailable(self.display),
        };
        self.identity.is_current().then_some(invocation)
    }
}

struct Notice<I, S> {
    owner: Arc<NativeShortcutOwner>,
    registration: I,
    source: Option<S>,
}

enum Action {
    FocusDraft,
    Open(Invocation),
}

impl<I: Eq, S> Notice<I, S> {
    fn enqueue(
        transmit: &mpsc::Sender<Self>,
        owner: &Arc<NativeShortcutOwner>,
        registration: I,
        capture: impl FnOnce() -> Option<S>,
    ) {
        if !owner.is_active() {
            return;
        }
        // Never query another control just to drop its result behind a pending notice.
        let Ok(permit) = transmit.try_reserve() else {
            return;
        };
        let source = capture();
        if owner.is_active() {
            permit.send(Self {
                owner: owner.clone(),
                registration,
                source,
            });
        }
    }

    fn consume(
        self,
        owner: &Arc<NativeShortcutOwner>,
        registration: I,
        draft_open: bool,
        confirm: impl FnOnce(S) -> Option<Invocation>,
    ) -> Option<Action> {
        if !Arc::ptr_eq(owner, &self.owner)
            || !owner.is_active()
            || self.registration != registration
        {
            return None;
        }
        if draft_open {
            return Some(Action::FocusDraft);
        }
        let invocation = confirm(self.source?)?;
        owner.is_active().then_some(Action::Open(invocation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core,
        element::Root,
        prelude::*,
        time::{Clock, now},
    };
    use std::{
        cell::RefCell,
        time::{Duration, SystemTime},
    };

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Registration(&'static str, u32, &'static str);

    const CHORD: Registration = Registration("workbench", 41, "ctrl+alt+f9");

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Snapshot {
        root: u32,
        focus: u32,
        caret: usize,
    }

    const A: Snapshot = Snapshot {
        root: 4,
        focus: 42,
        caret: 5,
    };
    const B: Snapshot = Snapshot {
        root: 7,
        focus: 75,
        caret: 2,
    };

    #[test]
    fn queued_blitz_shortcut_confirms_a_and_rejects_b_or_a_changed_caret() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (send, mut receive) = mpsc::channel(1);
        for (current, opens) in [(A, true), (B, false), (Snapshot { caret: 11, ..A }, false)] {
            Notice::enqueue(&send, &owner, CHORD, || Some(A));
            let queued = receive.try_recv().unwrap();
            let actual = queued.consume(&owner, CHORD, false, |snapshot| {
                (snapshot == current).then_some(Invocation::Unavailable(None))
            });
            assert_eq!(
                matches!(actual, Some(Action::Open(Invocation::Unavailable(None)))),
                opens
            );
        }
    }

    #[test]
    fn queued_blitz_shortcut_preserves_copy_only_and_refocuses_existing_draft() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (send, mut receive) = mpsc::channel(1);
        Notice::enqueue(&send, &owner, CHORD, || Some(A));
        Notice::enqueue(&send, &owner, CHORD, || {
            panic!("cannot capture behind a pending receipt")
        });
        let notice = receive.try_recv().unwrap();
        assert!(matches!(
            notice.consume(&owner, CHORD, false, |_| Some(Invocation::Unavailable(
                None
            ))),
            Some(Action::Open(Invocation::Unavailable(None)))
        ));
        assert!(receive.try_recv().is_err(), "one delivery, then empty");

        Notice::enqueue(&send, &owner, CHORD, || None::<Snapshot>);
        let notice = receive.try_recv().unwrap();
        assert!(matches!(
            notice.consume(&owner, CHORD, true, |_| panic!(
                "keep existing draft and ticket"
            )),
            Some(Action::FocusDraft)
        ));
    }

    #[test]
    fn queued_blitz_shortcut_rejects_revocation_wrong_owner_window_id_and_chord() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let newer = Arc::new(NativeShortcutOwner::default());
        let (send, mut receive) = mpsc::channel(1);
        for wrong in [
            Registration("new workbench", 41, "ctrl+alt+f9"),
            Registration("workbench", 42, "ctrl+alt+f9"),
            Registration("workbench", 41, "meta+b"),
        ] {
            Notice::enqueue(&send, &owner, CHORD, || Some(A));
            assert!(
                receive
                    .try_recv()
                    .unwrap()
                    .consume(&owner, wrong, true, |_| panic!(
                        "wrong registration reached confirm"
                    ))
                    .is_none()
            );
        }
        Notice::enqueue(&send, &owner, CHORD, || Some(A));
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(&newer, CHORD, true, |_| panic!("old owner reached confirm"))
                .is_none()
        );
        Notice::enqueue(&send, &owner, CHORD, || Some(A));
        owner.revoke();
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(&owner, CHORD, true, |_| panic!(
                    "revoked owner reached confirm"
                ))
                .is_none()
        );
        Notice::enqueue(&send, &owner, CHORD, || {
            panic!("revoked owner reached capture")
        });
        assert!(receive.try_recv().is_err());
    }

    type Publications = Rc<RefCell<Vec<Option<bool>>>>;

    thread_local! {
        static REGISTRATIONS: RefCell<Option<(Publications, Publications)>> = const { RefCell::new(None) };
    }

    #[component]
    fn RetryShortcuts() -> impl IntoElement {
        let default = Rc::new(RefCell::new(Vec::new()));
        let custom = Rc::new(RefCell::new(Vec::new()));
        REGISTRATIONS.with(|record| record.replace(Some((default.clone(), custom.clone()))));
        for (setting, publications) in [
            (super::super::DEFAULT_SHORTCUT, default),
            ("ctrl+alt+f9", custom),
        ] {
            spawn(async move {
                let retry = super::super::custom_shortcut(setting);
                let mut attempts = 0;
                let _ = acquire_registration(
                    retry,
                    || true,
                    |available| {
                        publications.borrow_mut().push(available);
                        true
                    },
                    || {
                        attempts += 1;
                        std::future::ready((attempts > 1).then_some(attempts))
                    },
                )
                .await;
            });
        }
        view()
    }

    #[test]
    fn native_shortcut_keeps_custom_retry_and_does_not_retry_default_conflict() {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
        core.mount_root(&Root::of::<RetryShortcuts>());
        let (default, custom) = REGISTRATIONS.with(|record| record.take().unwrap());
        let pump = |core: &mut Core<ApproxTextEngine>| {
            for _ in 0..8 {
                core.run_component_tasks();
                core.run_frame(now());
                core.commit();
            }
        };
        pump(&mut core);
        assert_eq!(*default.borrow(), [None, Some(false)]);
        assert_eq!(*custom.borrow(), [None, Some(false)]);
        clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL - Duration::from_millis(1));
        pump(&mut core);
        assert_eq!(*custom.borrow(), [None, Some(false)]);
        clock.advance_to(now() + Duration::from_millis(1));
        pump(&mut core);
        assert_eq!(*custom.borrow(), [None, Some(false), None, Some(true)]);
        clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL);
        pump(&mut core);
        assert_eq!(*default.borrow(), [None, Some(false)]);
        assert_eq!(*custom.borrow(), [None, Some(false), None, Some(true)]);
    }
}
