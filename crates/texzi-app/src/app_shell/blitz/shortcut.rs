//! A Windows hot key binds to the source observed by the native dispatch.

pub(super) mod migration;
mod presentation;
use super::{probe, trace};
pub(super) use presentation::FirstClaim;
use std::{
    future::Future,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::{
    desktop::{DisplayId, Shortcut},
    element::{cleanup, run_on_main_thread, spawn, timer, untracked},
};
use nsh_platform_windows::{
    NativeShortcutError, NativeShortcutOwner, NativeShortcutRegistration, display_for_window,
    register_native_shortcut, unregister_native_shortcut,
};
use tokio::sync::mpsc;

use super::{Blitz, Feedback, Invocation, RETRY_SHORTCUT_INTERVAL, ShortcutRegistration, windows};

// Every eligibility transition invalidates queued recalls, including an
// edit followed by clear, or close and reopen of another empty draft.
#[derive(Default)]
pub(super) struct RecallEpoch(std::sync::atomic::AtomicU64);

impl RecallEpoch {
    pub(super) fn set(&self, ready: bool) {
        // Single writer on the engine thread. Odd epochs are eligible.
        if self.current().is_some() != ready {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(super) fn current(&self) -> Option<u64> {
        let epoch = self.0.load(Ordering::Acquire);
        (epoch & 1 != 0).then_some(epoch)
    }
}

struct QueuedRecall {
    received: Instant,
    epoch: u64,
    opening: presentation::Opening,
    source: windows::ShortcutSource,
    timing: Option<(Instant, u32)>,
}

// A visible draft has no first paint to separate WM_HOTKEY from activation.
// Sample through two short focus-settling turns, measured from receipt (not
// dequeue). No activation is attempted until both checks pass. A slow queue
// cannot extend the original shortcut deadline or cause a second attempt.
async fn settle_recall(received: Instant, until: Instant, mut valid: impl FnMut() -> bool) -> bool {
    use nsh_core::{element::timer_until, time::now};
    for turn in [1, 2] {
        let at = received + super::FOCUS_SETTLE_INTERVAL * turn;
        if at >= until || now() >= until {
            return false;
        }
        if now() < at {
            timer_until(at).await;
        }
        if now() >= until || !valid() {
            return false;
        }
    }
    now() < until
}

impl QueuedRecall {
    // Called only via the platform task queue, after the engine commit.
    // No UIA preflight, Invocation or writeback ticket is created here.
    fn present(
        self,
        owner: Arc<NativeShortcutOwner>,
        registration: NativeShortcutRegistration,
        ready: Arc<RecallEpoch>,
    ) -> Option<String> {
        let current =
            || owner.is_active() && ready.current() == Some(self.epoch) && self.source.is_current();
        let claim = FirstClaim::default();
        let requested = current()
            && registration.recall_visible_draft(|| {
                claim.prepare(self.opening, &self.source, Arc::downgrade(&owner), current)
            });
        self.timing.map(|(start, age)| {
            let elapsed = start.elapsed().as_millis().min(9999);
            let outcome = if requested {
                focus_sample(registration)
            } else {
                String::new()
            };
            format!(
                "/hot{}/a{age}/t{elapsed}{outcome}/p{}",
                if requested { 2 } else { 1 },
                claim.stage()
            )
        })
    }
}

fn focus_sample(registration: NativeShortcutRegistration) -> String {
    registration
        .draft_focus_snapshot()
        .map(|(requested, fg, input, result, _)| {
            format!(
                "/k{}{}{}/s{}",
                u8::from(requested),
                u8::from(fg),
                u8::from(input),
                match result {
                    Some(true) => "1",
                    Some(false) => "0",
                    None => "-",
                }
            )
        })
        .unwrap_or_else(|| "/k-".into())
}

pub(super) fn install(
    blitz: Rc<Blitz>,
    keystroke: &str,
    retry: bool,
    still_current: impl Fn() -> bool + 'static,
) {
    let default_key = keystroke == super::DEFAULT_SHORTCUT;
    let parsed = Shortcut::parse(keystroke, false).ok();
    let owner = Arc::new(NativeShortcutOwner::default());
    let open = blitz.draft_open.clone();
    let ready = blitz.recall_ready.clone();
    let serial = blitz.binding.serial.clone();
    let revoke = Rc::downgrade(&blitz);
    cleanup({
        let owner = owner.clone();
        move || {
            owner.revoke();
            if let Some(b) = revoke.upgrade() {
                b.revoke();
            }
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
            default_key.then_some(|| migration::after_exit(&active)),
            &active,
            |available| blitz.registration.try_set(available),
            || {
                let owner = owner.clone();
                let shortcut = parsed;
                let open = open.clone();
                let ready = ready.clone();
                let serial = serial.clone();
                async move {
                    register(
                        owner,
                        open,
                        ready,
                        serial,
                        shortcut.ok_or(NativeShortcutError::Unavailable)?,
                    )
                    .await
                }
            },
        )
        .await
        else {
            return;
        };
        probe::warm_client();
        if untracked(|| blitz.feedback.try_get()).flatten() == Some(Feedback::ShortcutUnavailable) {
            let _ = blitz.feedback.try_set(None);
        }
        while let Some(mut notice) = queued.recv().await {
            if !active() {
                return;
            }
            if let Capture::Queued(mut recall) = notice.source {
                let epoch = recall.epoch;
                if notice.registration != registration
                    || !Arc::ptr_eq(&owner, &notice.owner)
                    || blitz.window.borrow().is_none()
                    || blitz.recall_ready.current() != Some(epoch)
                    || !untracked(|| blitz.empty_internal_draft())
                {
                    continue;
                }
                if !settle_recall(recall.received, recall.opening.until, || {
                    active()
                        && blitz.window.borrow().is_some()
                        && blitz.recall_ready.current() == Some(epoch)
                        && untracked(|| blitz.empty_internal_draft())
                        && recall.source.is_current()
                        && recall.opening.observe_releases()
                })
                .await
                {
                    continue;
                }
                let held = owner.clone();
                let gate = blitz.recall_ready.clone();
                let sample =
                    run_on_main_thread(move || recall.present(held, registration, gate)).await;
                if active()
                    && blitz.recall_ready.current() == Some(epoch)
                    && let Ok(Some(sample)) = sample
                    && let Some(line) = blitz.active_report.get()
                    && let Some(old) = untracked(|| line.try_get())
                {
                    let base = old.split("/hot").next().unwrap_or_default();
                    let _ = line.try_set(format!("{base}{sample}"));
                }
                // A refusal, disappearance or queue error consumes this chord.
                continue;
            }
            if let Capture::Recall { direct, ref sample } = notice.source {
                if notice.registration == registration
                    && Arc::ptr_eq(&owner, &notice.owner)
                    && blitz.window.borrow().is_some()
                    && let Some(line) = blitz.active_report.get()
                    && let Some(old) = untracked(|| line.try_get())
                {
                    let base = old.split("/hot").next().unwrap_or_default();
                    let _ = line.try_set(format!("{base}{sample}"));
                }
                // A diagnostic message from a completed direct call must
                // never fall through to the engine's ordinary focus request.
                if direct {
                    continue;
                }
            }
            let mut report = None;
            if blitz.window.borrow().is_none()
                && let Capture::Bound(source) = &mut notice.source
            {
                if !source.identity.is_current() {
                    continue;
                }
                let generation = blitz.generation.get();
                let (evidence, target, trace) = {
                    let Some(pending) = source.preflight.take() else {
                        continue;
                    };
                    probe::preflight(pending, source.until, source.started).await
                };
                report = trace.map(|line| {
                    format!(
                        "{line}/g{}/e{}",
                        u8::from(source.foreground_grant),
                        source.grant_error
                    )
                });
                if !active() || generation != blitz.generation.get() {
                    continue;
                }
                source.evidence = evidence;
                source.target = target.map(|t| t.on_display(source.display));
                if cfg!(debug_assertions)
                    && std::env::var_os("TEXZI_TRACE_BLITZ").as_deref()
                        == Some(std::ffi::OsStr::new("1"))
                {
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "blitz stage=probe evidence={evidence:?} permit={} elapsed_ms={}",
                        source.target.is_some(),
                        source.started.elapsed().as_millis()
                    );
                }
            }
            let draft_open = blitz.window.borrow().is_some();
            let mut anchor = None;
            // Keep the pinned foreground only for a one-shot opening request.
            // This is independent of adapter eligibility and never issues a permit.
            let opening = match &notice.source {
                Capture::Bound(source) if !draft_open => Some(source.identity.clone()),
                _ => None,
            };
            let mut presentation = None;
            let started = match &notice.source {
                Capture::Bound(source) if report.is_some() => Some(source.started),
                _ => None,
            };
            let action = notice.consume(
                &owner,
                registration,
                draft_open,
                windows::foreground_is,
                |source| source.confirm(&mut presentation, &mut anchor),
            );
            if !active() {
                return;
            }
            match action {
                Some(Action::Local(serial, input, until)) => {
                    let generation = blitz.generation.get();
                    if run_on_main_thread(move || registration.foreground_input())
                        .await
                        .ok()
                        == Some(Some(input))
                        && active()
                        && generation == blitz.generation.get()
                        && Instant::now() < until
                    {
                        blitz.open(blitz.local_invocation(serial, input));
                    }
                }
                Some(Action::FocusDraft) => blitz.focus_window(),
                Some(Action::Open(invocation)) => {
                    if let (Some(line), Some(start)) = (&mut report, started) {
                        let confirmed = u8::from(matches!(&invocation, Invocation::External(_)));
                        let ms = start.elapsed().as_millis().min(9999);
                        line.push_str(&format!("/b{confirmed}/h{ms}"));
                    }
                    if let (Some(source), Invocation::External(target), Some(presentation)) =
                        (opening.clone(), &invocation, presentation)
                        && !blitz.motion.folding.get_untracked()
                        && !draft_open
                    {
                        let target = target.clone();
                        let expires = presentation.until;
                        let claimed = Arc::new(FirstClaim::default());
                        let used = claimed.clone();
                        let active = Arc::downgrade(&owner);
                        let guard: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
                            let current = || {
                                Instant::now() < expires
                                    && source.is_current()
                                    && target.has_focus()
                                    && active.upgrade().is_some_and(|r| r.is_active())
                                    && Instant::now() < expires
                            };
                            used.prepare(presentation, &source, active.clone(), current)
                        });
                        owner.arm_first_draft(&guard);
                        blitz.first_focus.replace(Some(guard));
                        blitz.first_claimed.replace(Some(claimed));
                    }
                    blitz.opening_source.replace(opening);
                    blitz.opening_registration.set(Some(registration));
                    blitz.opening_report.replace(report);
                    blitz.open_at(invocation, anchor);
                }
                None => {}
            }
        }
    });
}

async fn acquire_registration<R, F, H: Future<Output = bool>>(
    retry: bool,
    mut handoff: Option<impl FnOnce() -> H>,
    active: impl Fn() -> bool,
    publish: impl Fn(Option<ShortcutRegistration>) -> bool,
    mut register: impl FnMut() -> F,
) -> Option<R>
where
    F: Future<Output = Result<R, NativeShortcutError>>,
{
    while active() && publish(None) {
        let registration = register().await;
        let state = match &registration {
            Ok(_) => ShortcutRegistration::Registered,
            Err(NativeShortcutError::Windows(code)) => {
                ShortcutRegistration::Failed(Some(*code as u32))
            }
            Err(NativeShortcutError::Unavailable) => ShortcutRegistration::Failed(None),
        };
        trace(
            "registration",
            if registration.is_ok() {
                "registered"
            } else {
                "denied"
            },
        );
        if !active() || !publish(Some(state)) {
            return None;
        }
        if registration.is_ok() {
            return registration.ok();
        }
        if !retry {
            if state != ShortcutRegistration::Failed(Some(0x8007_0581)) || !handoff.take()?().await
            {
                return None;
            }
            // Re-enter the ordinary registration path once. It rechecks both
            // the binding owner and the current preference before dispatch.
            continue;
        }
        timer(RETRY_SHORTCUT_INTERVAL).await;
    }
    None
}

async fn register(
    owner: Arc<NativeShortcutOwner>,
    open: Arc<AtomicBool>,
    ready: Arc<RecallEpoch>,
    serial: Arc<std::sync::atomic::AtomicU64>,
    shortcut: Shortcut,
) -> Result<
    (
        NativeShortcutRegistration,
        mpsc::Receiver<Notice<NativeShortcutRegistration, Source>>,
    ),
    NativeShortcutError,
> {
    let (transmit, queued) = mpsc::channel(1);
    let observe =
        std::env::var_os("TEXZI_TRACE_BLITZ").as_deref() == Some(std::ffi::OsStr::new("1"));
    let result = run_on_main_thread(move || {
        register_native_shortcut(owner.clone(), &shortcut, move |registration| {
            // SAFETY: only the current WM_HOTKEY message timestamp is queried.
            let age = unsafe {
                windows_sys::Win32::System::SystemInformation::GetTickCount().wrapping_sub(
                    windows_sys::Win32::UI::WindowsAndMessaging::GetMessageTime() as u32,
                )
            };
            if age >= probe::BUDGET.as_millis() as u32 {
                trace("hotkey", "expired");
                return;
            }
            let received = Instant::now();
            let started = observe.then_some(received);
            let mut eligible = false;
            if open.load(Ordering::Acquire)
                && let Some(epoch) = ready.current()
            {
                eligible = true;
                let Ok(slot) = transmit.try_reserve() else {
                    return;
                };
                if registration.foreground_input().is_none() {
                    let until = received + (probe::BUDGET - Duration::from_millis(age.into()));
                    let Some(window) = windows::foreground_window() else {
                        return;
                    };
                    let opening = presentation::Opening::capture(registration, until);
                    let Some(source) = windows::ShortcutSource::capture(window) else {
                        return;
                    };
                    if source.is_current()
                        && ready.current() == Some(epoch)
                        && Instant::now() < until
                    {
                        slot.send(Notice {
                            owner: owner.clone(),
                            registration,
                            source: Capture::Queued(Box::new(QueuedRecall {
                                received,
                                epoch,
                                opening,
                                source,
                                timing: started.map(|time| (time, age)),
                            })),
                        });
                    }
                    return;
                }
                if registration.recall_visible_draft(|| {
                    owner.is_active()
                        && open.load(Ordering::Acquire)
                        && ready.current() == Some(epoch)
                }) {
                    if let Some(start) = started {
                        let elapsed = start.elapsed().as_millis().min(9999);
                        let outcome = focus_sample(registration);
                        slot.send(Notice {
                            owner: owner.clone(),
                            registration,
                            source: Capture::Recall {
                                direct: true,
                                sample: format!("/hot2/a{age}/t{elapsed}{outcome}"),
                            },
                        });
                    }
                    return;
                }
                drop(slot);
            }
            Notice::enqueue(&transmit, &owner, registration, || {
                if open.load(Ordering::Acquire) {
                    if let Some(start) = started {
                        return Capture::Recall {
                            direct: false,
                            sample: format!(
                                "/hot{}/a{age}/t{}",
                                u8::from(eligible),
                                start.elapsed().as_millis().min(9999)
                            ),
                        };
                    }
                    // Consume as FocusDraft only. If closed in the meantime, discard it.
                    Capture::Changed
                } else {
                    let budget = probe::BUDGET - Duration::from_millis(age.into());
                    if let Some(input) = registration.foreground_input() {
                        Capture::Local(
                            serial.load(Ordering::Acquire),
                            input,
                            Instant::now() + budget,
                        )
                    } else {
                        Source::capture(budget, registration)
                    }
                }
            });
        })
    })
    .await
    .map_err(|_| NativeShortcutError::Unavailable)??;
    Ok((result, queued))
}

struct Source {
    presentation: presentation::Opening,
    preflight: Option<probe::Preflight>,
    foreground_grant: bool,
    grant_error: u8,
    started: Instant,
    until: Instant,
    identity: windows::ShortcutSource,
    target: Option<windows::Target>,
    evidence: probe::Evidence,
    display: Option<DisplayId>,
}

// Called only after confirmation refused the ticket. A known host never
// upgrades the proof of a field, and a lost ticket takes precedence.
pub(super) fn declined(
    evidence: probe::Evidence,
    lost_ticket: bool,
    display: Option<DisplayId>,
    host: Option<&'static str>,
) -> Invocation {
    if lost_ticket {
        Invocation::Expired(display, host)
    } else if matches!(
        evidence,
        probe::Evidence::FocusedDocument | probe::Evidence::ReadOnly
    ) {
        Invocation::TextArea(display)
    } else if evidence.identified() {
        Invocation::NoAdapter(display, host)
    } else if let Some(name) = host {
        Invocation::UnverifiedHost(display, name)
    } else {
        Invocation::Unavailable(display)
    }
}

impl Source {
    fn capture(budget: Duration, registration: NativeShortcutRegistration) -> Capture<Self> {
        let started = Instant::now();
        let Some(window) = windows::foreground_window() else {
            return Capture::CopyOnly {
                window: None,
                display: None,
            };
        };
        let presentation = presentation::Opening::capture(registration, started + budget);
        if !windows::foreground_is(window) {
            return Capture::Changed;
        }
        // The draft does not exist yet. Preserve only this process's
        // WM_HOTKEY foreground entitlement across the UIA and mount hops.
        // Windows rejects an ineligible caller and revokes the grant on
        // intervening user input. Never grant another PID or synthesize keys.
        // SAFETY: own non-reserved PID, only in the active registered callback.
        let (foreground_grant, grant_error) = unsafe {
            let granted = windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                std::process::id(),
            ) != 0;
            let category = if granted {
                0
            } else {
                match windows_sys::Win32::Foundation::GetLastError() {
                    5 => 1,
                    87 => 2,
                    0 => 3,
                    _ => 4,
                }
            };
            (granted, category)
        };
        let Some(identity) = windows::ShortcutSource::capture(window) else {
            if !windows::foreground_is(window) {
                return Capture::Changed;
            }
            let display = display_for_window(window);
            return if windows::foreground_is(window) {
                Capture::CopyOnly {
                    window: Some(window),
                    display,
                }
            } else {
                Capture::Changed
            };
        };
        if !identity.is_current() {
            return Capture::Changed;
        }

        let preflight = probe::begin_preflight(&identity, started + budget);
        let display = display_for_window(window);
        if identity.is_current() {
            Capture::Bound(Self {
                presentation,
                preflight: Some(preflight),
                foreground_grant,
                grant_error,
                identity,
                target: None,
                evidence: probe::Evidence::Unavailable,
                started,
                until: started + budget,
                display,
            })
        } else {
            Capture::Changed
        }
    }

    fn confirm(
        self,
        first: &mut Option<presentation::Opening>,
        anchor: &mut Option<super::placement::Anchor>,
    ) -> Option<Invocation> {
        if !self.identity.is_current() {
            return None;
        }
        let invocation = match self.target {
            Some(target)
                if Instant::now() < self.until
                    && target.has_focus()
                    && let Some(admitted) = self.presentation.for_first_show(Instant::now()) =>
            {
                *first = Some(admitted);
                Invocation::External(target)
            }
            rejected => declined(
                self.evidence,
                rejected.is_some(),
                self.display,
                self.identity.known_host(),
            ),
        };
        // Window geometry is for placement only. Sample after the timed
        // admission decision, still inside the original focus checks.
        *anchor = super::placement::sample(&self.identity);
        self.identity.is_current().then_some(invocation)
    }
}

enum Capture<S> {
    Queued(Box<QueuedRecall>),
    Recall {
        direct: bool,
        sample: String,
    },
    Local(u64, Option<nsh_core::NodeId>, Instant),
    Bound(S),
    CopyOnly {
        window: Option<usize>,
        display: Option<DisplayId>,
    },
    Changed,
}

struct Notice<I, S> {
    owner: Arc<NativeShortcutOwner>,
    registration: I,
    source: Capture<S>,
}

enum Action {
    Local(u64, Option<nsh_core::NodeId>, Instant),
    FocusDraft,
    Open(Invocation),
}

impl<I: Eq, S> Notice<I, S> {
    fn enqueue(
        transmit: &mpsc::Sender<Self>,
        owner: &Arc<NativeShortcutOwner>,
        registration: I,
        capture: impl FnOnce() -> Capture<S>,
    ) {
        if !owner.is_active() {
            return;
        }
        // Never query another control just to drop its result behind a pending notice.
        let Ok(permit) = transmit.try_reserve() else {
            trace("hotkey", "queue_full");
            return;
        };
        trace("hotkey", "accepted");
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
        same_window: impl FnOnce(usize) -> bool,
        confirm: impl FnOnce(S) -> Option<Invocation>,
    ) -> Option<Action> {
        if !Arc::ptr_eq(owner, &self.owner)
            || !owner.is_active()
            || self.registration != registration
        {
            return None;
        }
        if matches!(
            self.source,
            Capture::Queued(_) | Capture::Recall { direct: true, .. }
        ) {
            return None;
        }
        if draft_open {
            return Some(Action::FocusDraft);
        }
        let invocation = match self.source {
            Capture::Local(serial, input, until) => {
                return (Instant::now() < until).then_some(Action::Local(serial, input, until));
            }
            Capture::Bound(source) => confirm(source)?,
            Capture::CopyOnly { window, display } => {
                if let Some(window) = window
                    && !same_window(window)
                {
                    return None;
                }
                Invocation::Unavailable(display)
            }
            Capture::Changed | Capture::Queued(_) | Capture::Recall { .. } => return None,
        };
        owner.is_active().then_some(Action::Open(invocation))
    }
}

#[cfg(test)]
impl Blitz {
    pub(in crate::app_shell) fn test_local_notice(self: &Rc<Self>, input: nsh_core::NodeId) {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (tx, mut rx) = mpsc::channel(1);
        Notice::<u8, ()>::enqueue(&tx, &owner, 1, || {
            Capture::Local(
                self.binding.serial.load(Ordering::Acquire),
                Some(input),
                Instant::now() + probe::BUDGET,
            )
        });
        let Some(Action::Local(serial, receiver, _)) =
            rx.try_recv()
                .unwrap()
                .consume(&owner, 1, false, |_| false, |_| None)
        else {
            panic!("expected local notice")
        };
        self.open(self.local_invocation(serial, receiver));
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
        caret_rect: [i32; 4],
    }

    const A: Snapshot = Snapshot {
        root: 4,
        focus: 42,
        caret: 5,
        caret_rect: [20, 10, 21, 29],
    };
    const B: Snapshot = Snapshot {
        root: 7,
        focus: 75,
        caret: 2,
        caret_rect: [8, 10, 9, 29],
    };

    thread_local! {
        static RECALL_CHECKS: RefCell<Vec<(usize, bool)>> = const { RefCell::new(Vec::new()) };
    }

    #[component]
    fn RecallTurns() -> impl IntoElement {
        let received = now();
        for (index, budget, invalidate) in [
            (0, 120, 0),
            (1, 120, 1),
            (2, 120, 2),
            (3, 48, 0),
            (4, 50, 0),
        ] {
            spawn(async move {
                let mut checks = 0;
                let ready =
                    settle_recall(received, received + Duration::from_millis(budget), || {
                        checks += 1;
                        checks != invalidate
                    })
                    .await;
                RECALL_CHECKS.with_borrow_mut(|log| log.push((index, ready)));
            });
        }
        view()
    }

    #[test]
    fn warm_recall_waits_for_both_checks_without_renewing_the_chord() {
        RECALL_CHECKS.with_borrow_mut(Vec::clear);
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(800.), px(600.)));
        let start = now();
        core.mount_root(&Root::of::<RecallTurns>());
        let mut at = |ms| {
            clock.advance_to(start + Duration::from_millis(ms));
            for _ in 0..8 {
                core.run_component_tasks();
                core.run_frame(now());
                core.commit();
            }
            let mut log = RECALL_CHECKS.with_borrow(Clone::clone);
            log.sort_unstable();
            log
        };
        // Mount and record receipt before advancing the simulated clock.
        assert!(at(0).is_empty());
        assert!(at(5).is_empty());
        assert_eq!(at(24), [(1, false), (3, false)]);
        assert_eq!(at(47), [(1, false), (3, false)]);
        // A busy engine misses the 50 ms deadline despite passing the first check.
        let expected = [(0, true), (1, false), (2, false), (3, false), (4, false)];
        assert_eq!(at(51), expected);
        assert_eq!(at(200), expected);
    }

    #[test]
    fn expired_local_notice_does_not_acquire_a_later_editor() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (tx, mut rx) = mpsc::channel(1);
        Notice::<u8, ()>::enqueue(&tx, &owner, 1, || {
            Capture::Local(1, Some(77), Instant::now())
        });
        assert!(
            rx.try_recv()
                .unwrap()
                .consume(&owner, 1, false, |_| true, |_| panic!())
                .is_none()
        );
    }
    #[test]
    fn queued_blitz_shortcut_confirms_a_and_rejects_b_or_a_changed_caret() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (send, mut receive) = mpsc::channel(1);
        for (current, opens) in [
            (A, true),
            (B, false),
            (Snapshot { caret: 11, ..A }, false),
            (
                Snapshot {
                    caret_rect: [30, 10, 31, 29],
                    ..A
                },
                false,
            ),
        ] {
            Notice::enqueue(&send, &owner, CHORD, || Capture::Bound(A));
            let queued = receive.try_recv().unwrap();
            let actual = queued.consume(
                &owner,
                CHORD,
                false,
                |_| unreachable!(),
                |snapshot| (snapshot == current).then_some(Invocation::Unavailable(None)),
            );
            assert_eq!(
                matches!(actual, Some(Action::Open(Invocation::Unavailable(None)))),
                opens
            );
        }
    }

    #[test]
    fn cold_shortcut_can_open_copy_only_without_a_source_but_rejects_a_known_change() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (send, mut receive) = mpsc::channel::<Notice<Registration, Snapshot>>(1);
        Notice::enqueue(&send, &owner, CHORD, || Capture::CopyOnly {
            window: None,
            display: None,
        });
        assert!(matches!(
            receive.try_recv().unwrap().consume(
                &owner,
                CHORD,
                false,
                |_| unreachable!(),
                |_| { panic!("a missing source must never trigger a late capture") }
            ),
            Some(Action::Open(Invocation::Unavailable(None)))
        ));

        let copy_on_a = || Capture::CopyOnly {
            window: Some(A.root as usize),
            display: Some(DisplayId(71)),
        };
        Notice::enqueue(&send, &owner, CHORD, copy_on_a);
        assert!(matches!(
            receive.try_recv().unwrap().consume(
                &owner,
                CHORD,
                false,
                |window| window == A.root as usize,
                |_| panic!("copy-only must never acquire an Edit")
            ),
            Some(Action::Open(Invocation::Unavailable(Some(DisplayId(71)))))
        ));
        Notice::enqueue(&send, &owner, CHORD, copy_on_a);
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(
                    &owner,
                    CHORD,
                    false,
                    |window| window == B.root as usize,
                    |_| panic!("copy-only must never rebind to B")
                )
                .is_none()
        );

        for direct in [false, true] {
            Notice::enqueue(&send, &owner, CHORD, || Capture::Recall {
                direct,
                sample: String::new(),
            });
            let action = receive.try_recv().unwrap().consume(
                &owner,
                CHORD,
                true,
                |_| unreachable!(),
                |_| unreachable!(),
            );
            assert_eq!(matches!(action, Some(Action::FocusDraft)), !direct);
        }
        Notice::enqueue(&send, &owner, CHORD, || Capture::Changed);
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(
                    &owner,
                    CHORD,
                    false,
                    |_| unreachable!(),
                    |_| { panic!("a changed native source must never trigger a late capture") }
                )
                .is_none()
        );

        Notice::enqueue(&send, &owner, CHORD, copy_on_a);
        owner.revoke();
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(
                    &owner,
                    CHORD,
                    false,
                    |_| unreachable!(),
                    |_| { panic!("an old registration cannot open even a copy-only draft") }
                )
                .is_none()
        );
    }

    #[test]
    fn queued_blitz_shortcut_preserves_copy_only_and_refocuses_existing_draft() {
        let owner = Arc::new(NativeShortcutOwner::default());
        let (send, mut receive) = mpsc::channel(1);
        Notice::enqueue(&send, &owner, CHORD, || Capture::Bound(A));
        Notice::enqueue(&send, &owner, CHORD, || {
            panic!("cannot capture behind a pending receipt")
        });
        let notice = receive.try_recv().unwrap();
        assert!(matches!(
            notice.consume(
                &owner,
                CHORD,
                false,
                |_| unreachable!(),
                |_| Some(Invocation::Unavailable(None))
            ),
            Some(Action::Open(Invocation::Unavailable(None)))
        ));
        assert!(receive.try_recv().is_err(), "one delivery, then empty");

        Notice::enqueue(&send, &owner, CHORD, || Capture::<Snapshot>::CopyOnly {
            window: Some(A.root as usize),
            display: Some(DisplayId(71)),
        });
        let notice = receive.try_recv().unwrap();
        assert!(matches!(
            notice.consume(
                &owner,
                CHORD,
                true,
                |_| unreachable!(),
                |_| panic!("keep existing draft and ticket")
            ),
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
            Notice::enqueue(&send, &owner, CHORD, || Capture::Bound(A));
            assert!(
                receive
                    .try_recv()
                    .unwrap()
                    .consume(
                        &owner,
                        wrong,
                        true,
                        |_| unreachable!(),
                        |_| panic!("wrong registration reached confirm")
                    )
                    .is_none()
            );
        }
        Notice::enqueue(&send, &owner, CHORD, || Capture::Bound(A));
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(
                    &newer,
                    CHORD,
                    true,
                    |_| unreachable!(),
                    |_| panic!("old owner reached confirm")
                )
                .is_none()
        );
        Notice::enqueue(&send, &owner, CHORD, || Capture::Bound(A));
        owner.revoke();
        assert!(
            receive
                .try_recv()
                .unwrap()
                .consume(
                    &owner,
                    CHORD,
                    true,
                    |_| unreachable!(),
                    |_| panic!("revoked owner reached confirm")
                )
                .is_none()
        );
        Notice::enqueue(&send, &owner, CHORD, || {
            panic!("revoked owner reached capture")
        });
        assert!(receive.try_recv().is_err());
    }

    thread_local! {
        static EXIT_RESULTS: std::cell::Cell<[Option<bool>;4]> = const {std::cell::Cell::new([None;4])};
    }

    #[component]
    fn EmptySnapshot() -> impl IntoElement {
        for (index, (complete, active_after, installed_after)) in [
            (true, true, false),
            (true, false, false),
            (true, true, true),
            (false, true, false),
        ]
        .into_iter()
        .enumerate()
        {
            spawn(async move {
                let start = now();
                let ok = migration::wait_snapshot(
                    complete.then_some((Vec::new(), false)),
                    || now() == start || active_after,
                    || installed_after,
                    Instant::now(),
                )
                .await;
                let mut results = EXIT_RESULTS.get();
                results[index] = Some(ok);
                EXIT_RESULTS.set(results);
            });
        }
        view()
    }

    #[test]
    fn normal_empty_snapshot_waits_once_and_keeps_clear_and_install_guards() {
        EXIT_RESULTS.set([None; 4]);
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(800.), px(600.)));
        core.mount_root(&Root::of::<EmptySnapshot>());
        let mut pump = || {
            for _ in 0..8 {
                core.run_component_tasks();
                core.run_frame(now());
                core.commit();
            }
            EXIT_RESULTS.get()
        };
        let waiting = [None, None, None, Some(false)];
        assert_eq!(pump(), waiting);
        clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL - Duration::from_millis(1));
        assert_eq!(pump(), waiting);
        clock.advance_to(now() + Duration::from_millis(1));
        assert_eq!(pump(), [Some(true), Some(false), Some(false), Some(false)]);
    }

    type Publications = Rc<RefCell<Vec<Option<ShortcutRegistration>>>>;

    const CONFLICT: u32 = 0x8007_0581;

    #[test]
    fn portable_handoff_retries_once_only_after_verified_exit_while_still_bound() {
        use std::cell::Cell;
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for (failure, exited, bound, succeeds, retries) in [
            (CONFLICT, true, true, true, 1),
            (CONFLICT, true, true, false, 1),
            (CONFLICT, false, true, false, 0),
            (CONFLICT, true, false, false, 0),
            (0x8007_0005, true, true, false, 0),
        ] {
            let active = Cell::new(true);
            let mut attempts = 0;
            let states = RefCell::new(Vec::new());
            let result = rt.block_on(acquire_registration(
                false,
                Some(|| {
                    assert_eq!(failure, CONFLICT);
                    active.set(bound);
                    std::future::ready(exited)
                }),
                || active.get(),
                |state| {
                    states.borrow_mut().push(state);
                    true
                },
                || {
                    attempts += 1;
                    std::future::ready(if attempts == 2 && succeeds {
                        Ok(())
                    } else {
                        Err(NativeShortcutError::Windows(failure as i32))
                    })
                },
            ));
            assert_eq!(attempts, 1 + retries);
            assert_eq!(result.is_some(), succeeds);
            let refused = Some(ShortcutRegistration::Failed(Some(failure)));
            let mut expected = vec![None, refused];
            if retries == 1 {
                expected.extend([
                    None,
                    if succeeds {
                        Some(ShortcutRegistration::Registered)
                    } else {
                        refused
                    },
                ]);
            }
            assert_eq!(states.into_inner(), expected);
        }
    }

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
                    None::<fn() -> std::future::Ready<bool>>,
                    || true,
                    |available| {
                        publications.borrow_mut().push(available);
                        true
                    },
                    || {
                        attempts += 1;
                        std::future::ready(if attempts > 1 {
                            Ok(attempts)
                        } else {
                            Err(NativeShortcutError::Windows(CONFLICT as i32))
                        })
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
        let pump = |core: &mut Core<ApproxTextEngine>| {
            for _ in 0..8 {
                core.run_component_tasks();
                core.run_frame(now());
                core.commit();
            }
        };
        pump(&mut core);
        let (default, custom) =
            REGISTRATIONS.with(|record| record.take().expect("mounted shortcut retry fixture"));
        let failure = Some(ShortcutRegistration::Failed(Some(CONFLICT)));
        assert_eq!(*default.borrow(), [None, failure]);
        assert_eq!(*custom.borrow(), [None, failure]);
        clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL - Duration::from_millis(1));
        pump(&mut core);
        assert_eq!(*custom.borrow(), [None, failure]);
        clock.advance_to(now() + Duration::from_millis(1));
        pump(&mut core);
        let recovered = [None, failure, None, Some(ShortcutRegistration::Registered)];
        assert_eq!(*custom.borrow(), recovered);
        clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL);
        pump(&mut core);
        assert_eq!(*default.borrow(), [None, failure]);
        assert_eq!(*custom.borrow(), recovered);
    }
}
