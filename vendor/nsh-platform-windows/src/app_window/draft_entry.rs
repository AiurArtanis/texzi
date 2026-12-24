//! A verified direct window switch can complete an unsuccessful hotkey handoff.
//! No foreground request, event synthesis or input queue manipulation here.
use super::*;
use std::{
    sync::{Arc, atomic::AtomicU8},
    time::Instant,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus};

#[derive(Clone)]
pub struct DraftEntry(Arc<AtomicU8>);
const WAIT: u8 = 0;
const PRESS: u8 = 1;
const READY: u8 = 2;
const LOST: u8 = 10;
const THREAD: u8 = 11;
const PREVIOUS: u8 = 12;
const FOCUS: u8 = 13;
const BODY: u8 = 14;
const TIMEOUT: u8 = 15;
const HIT: u8 = 16;
const FIRST: u8 = 17;
const SWITCH: u8 = 4;
const BINDING: u8 = 5;

impl DraftEntry {
    pub fn entered(&self) -> Option<bool> {
        match self.0.load(Ordering::Acquire) {
            WAIT => Some(false),
            PRESS | SWITCH | BINDING => None,
            READY => Some(true),
            _ => None,
        }
    }
    pub fn switched(&self) -> bool {
        self.0.load(Ordering::Acquire) == SWITCH
    }
    // Missing notification is distinct from a conflicting one. Only use
    // fresh adjacent source and destination observations for this path.
    fn direct(&self, fresh: bool, same: bool, active: bool) {
        let from = self.0.load(Ordering::Acquire);
        if !matches!(from, WAIT | PRESS) {
            return;
        }
        if !fresh || !same {
            self.reject(PREVIOUS);
        } else if active {
            self.change(from, SWITCH);
        }
    }
    fn begin(&self, facts: [bool; 3]) -> bool {
        matches!(facts, [true, true, _]) && self.change(SWITCH, BINDING)
    }
    fn switch(&self, expected: u32, previous: u32) {
        let from = self.0.load(Ordering::Acquire);
        if previous == 0 || previous != expected {
            self.reject(THREAD);
        } else if !matches!(from, WAIT | PRESS) || !self.change(from, SWITCH) {
            self.cancel();
        }
    }
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) >= LOST
    }
    fn change(&self, from: u8, to: u8) -> bool {
        self.0
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn cancel(&self) {
        self.reject(LOST);
    }
    fn reject(&self, reason: u8) {
        // Keep the first failure even when engine cleanup also cancels.
        let _ = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |s| {
                (s < LOST).then_some(reason)
            });
    }
    /// Fixed diagnostic categories only. They never grant entry.
    pub fn failure_tag(&self) -> &'static str {
        match self.0.load(Ordering::Acquire) {
            THREAD => "/dthread",
            PREVIOUS => "/dprevious",
            FOCUS => "/dfocus",
            BODY => "/dbody",
            TIMEOUT => "/dtime",
            HIT => "/dhit",
            FIRST => "/dfirst",
            WAIT => "/dnoswitch",
            PRESS | SWITCH | BINDING => "/dnotready",
            _ => "/dcancel",
        }
    }
}

pub(super) struct Entry {
    state: DraftEntry,
    lifted: Cell<bool>,
    trace: Option<Arc<[AtomicU8; 2]>>,
    previous: (usize, u32),
    original: Box<dyn Fn() -> bool>,
    until: Instant,
}

fn draft(surface: &Surface, id: NodeId) -> Option<Rc<AppWindow>> {
    surface
        .windows
        .try_borrow()
        .ok()?
        .iter()
        .find(|w| w.id == id && w.role == EditorWindow::Draft && !w.hidden.get() && !w.closed.get())
        .cloned()
}
// WM_SETFOCUS alone is local to an input queue. A background w010
// may be the only such message even after a later foreground switch.
fn can_arm(first: Option<[bool; 3]>, was_foreground: bool) -> bool {
    !was_foreground && matches!(first, None | Some([false, true, false]))
}
pub(crate) fn arm(
    surface: &Surface,
    previous: (usize, u32),
    until: Instant,
    original: Box<dyn Fn() -> bool>,
    trace: Option<Arc<[AtomicU8; 2]>>,
) -> Option<DraftEntry> {
    let w = {
        let all = surface.windows.try_borrow().ok()?;
        let mut drafts = all.iter().filter(|w| w.role == EditorWindow::Draft);
        let w = drafts.next()?.clone();
        if drafts.next().is_some() {
            return None;
        }
        w
    };
    if !w.opened.get()
        || w.hidden.get()
        || w.closed.get()
        || !can_arm(w.draft_first_focus.get(), w.draft_was_foreground.get())
        || w.draft_foreground_result.get() != Some(false)
        || w.click.borrow().is_some()
        || Instant::now() >= until
        || !original()
    {
        return None;
    }
    let state = DraftEntry(Arc::new(AtomicU8::new(WAIT)));
    let e = Rc::new(Entry {
        state: state.clone(),
        lifted: Cell::new(false),
        trace,
        previous,
        original,
        until,
    });
    w.click.replace(Some(e.clone()));
    offer(surface, &w, &e);
    Some(state)
}

// A rejected activation can leave an otherwise ready draft completely
// covered. This lease changes only z-order, never focus or entry permission.
pub(super) const LIFT_TIMER: usize = 0x4e53_4844;

fn pending_lift(state: u8, expired: bool, source_current: bool) -> bool {
    matches!(state, WAIT | PRESS) && !expired && source_current
}

impl Entry {
    // Per invocation, opt-in only. Preserve initial outcome and first release.
    fn note(&self, index: usize, code: u8) {
        if let Some(trace) = &self.trace {
            let _ = trace[index].compare_exchange(0, code, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

fn normal(w: &AppWindow) -> Result<(), u8> {
    if w.role != EditorWindow::Draft || w.owner.is_some() || w.modal {
        return Err(3);
    }
    let shell = crate::window::shell(w.hwnd).ok_or(4u8)?;
    if shell.kind.get() != WindowKind::Normal {
        return Err(5);
    }
    if shell.attrs().level != nsh_core::desktop::WindowLevel::Normal {
        return Err(6);
    }
    Ok(())
}

fn topmost(hwnd: HWND) -> bool {
    // SAFETY: read only our UI thread's window style.
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

fn listed(surface: &Surface, w: &AppWindow) -> bool {
    surface
        .windows
        .try_borrow()
        .is_ok_and(|all| all.iter().any(|x| std::ptr::eq(x.as_ref(), w)))
}

// GW_ENABLEDPOPUP can return NULL even for the isolated draft. A missing
// handle is not evidence of absence. Walk only this UI thread's non-child
// windows; require a complete pass containing this exact enabled draft.
fn check_popups(draft: HWND) -> Result<(), u8> {
    use windows::{
        Win32::{
            System::Threading::GetCurrentThreadId, UI::Input::KeyboardAndMouse::IsWindowEnabled,
        },
        core::BOOL,
    };
    struct Scan {
        draft: HWND,
        seen: bool,
        veto: Option<u8>,
    }
    unsafe extern "system" fn inspect(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumThreadWindows calls synchronously on this thread;
        // the pointer belongs to this invocation and never escapes.
        let scan = unsafe { &mut *(data.0 as *mut Scan) };
        if hwnd == scan.draft {
            scan.seen = true;
        } else {
            // Query the owner relationship, never a title or window content.
            let root = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
            if root.is_invalid() {
                scan.veto = Some(15);
            } else if root == scan.draft && unsafe { IsWindowEnabled(hwnd).as_bool() } {
                scan.veto = Some(if unsafe { IsWindowVisible(hwnd).as_bool() } {
                    17
                } else {
                    16
                });
            }
        }
        BOOL::from(scan.veto.is_none())
    }
    let mut scan = Scan {
        draft,
        seen: false,
        veto: None,
    };
    // SAFETY: this is our window and thread. A positive popup result
    // outside the scan (e.g. another thread) still vetoes promotion.
    unsafe {
        if !IsWindowEnabled(draft).as_bool() {
            return Err(28);
        }
        let reported = GetWindow(draft, GW_ENABLEDPOPUP).is_ok_and(|popup| popup != draft);
        let complete = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(inspect),
            LPARAM(std::ptr::from_mut(&mut scan) as isize),
        );
        if !complete.as_bool() || !scan.seen || scan.veto.is_some() {
            return Err(scan.veto.unwrap_or(15));
        }
        if reported {
            return Err(29);
        }
    }
    Ok(())
}

fn eligible(surface: &Surface, w: &AppWindow, e: &Entry) -> Result<(), u8> {
    if !listed(surface, w) {
        return Err(1);
    }
    if !w.opened.get() || w.hidden.get() || w.closed.get() {
        return Err(2);
    }
    normal(w)?;
    if w.draft_was_foreground.get() || w.draft_foreground_result.get() != Some(false) {
        return Err(7);
    }
    if crate::window::in_background() {
        return Err(8);
    }
    {
        let all = surface.windows.try_borrow().map_err(|_| 9u8)?;
        if all.iter().any(|x| x.owner == Some(w.hwnd)) {
            return Err(10);
        }
        if all
            .iter()
            .any(|x| x.role == EditorWindow::Draft && !std::ptr::eq(x.as_ref(), w))
        {
            return Err(11);
        }
    }
    // SAFETY: only the registered draft itself.
    unsafe {
        if !IsWindowVisible(w.hwnd).as_bool() {
            return Err(12);
        }
        if IsIconic(w.hwnd).as_bool() {
            return Err(13);
        }
        if GetAncestor(w.hwnd, GA_ROOTOWNER) != w.hwnd {
            return Err(14);
        }
    }
    check_popups(w.hwnd)?;
    let _root = enter(surface, w.id);
    if crate::system::dialog_shown(surface) {
        return Err(18);
    }
    let state = e.state.0.load(Ordering::Acquire);
    let expired = Instant::now() >= e.until;
    if pending_lift(state, expired, (e.original)()) {
        Ok(())
    } else if !matches!(state, WAIT | PRESS) {
        Err(19)
    } else if expired {
        Err(20)
    } else {
        Err(21)
    }
}

fn order(hwnd: HWND, after: HWND) -> bool {
    // SAFETY: no registry or entry borrow crosses the synchronous messages.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .is_ok()
    }
}

fn offer(surface: &Surface, w: &AppWindow, e: &Entry) {
    if let Err(reason) = eligible(surface, w, e) {
        return e.note(0, reason);
    }
    if topmost(w.hwnd) {
        return e.note(0, 22);
    }
    // SAFETY: establish independent UI-thread cleanup before raising.
    if unsafe { SetTimer(Some(w.hwnd), LIFT_TIMER, 24, None) } == 0 {
        return e.note(0, 23);
    }
    if !order(w.hwnd, HWND_TOP) {
        e.note(0, 24);
    } else if let Err(reason) = eligible(surface, w, e) {
        e.note(0, 25);
        e.note(1, reason);
    } else if topmost(w.hwnd) {
        e.note(0, 26);
    } else {
        let raised = order(w.hwnd, HWND_TOPMOST);
        if !listed(surface, w) {
            return e.note(0, 27);
        }
        e.lifted.set(topmost(w.hwnd));
        e.note(0, 30 + 2 * u8::from(raised) + u8::from(e.lifted.get()));
        if raised && e.lifted.get() {
            match eligible(surface, w, e) {
                Ok(()) => return,
                Err(reason) => e.note(1, reason),
            }
        } else {
            e.note(1, 38);
        }
    }
    if listed(surface, w) {
        if e.lifted.get() {
            withdraw(surface, w, 38);
        } else {
            let _ = unsafe { KillTimer(Some(w.hwnd), LIFT_TIMER) };
        }
    }
}

pub(super) fn check_lift(surface: &Surface, w: &AppWindow) {
    let pending = w.click.borrow().clone();
    let Some(e) = pending.filter(|e| e.lifted.get()) else {
        return;
    };
    let reason = if Arc::strong_count(&e.state.0) == 1 {
        34
    } else if let Err(reason) = eligible(surface, w, &e) {
        reason
    } else if !topmost(w.hwnd) {
        35
    } else {
        return;
    };
    withdraw(surface, w, reason);
}

pub(super) fn withdraw(surface: &Surface, w: &AppWindow, reason: u8) {
    if w.role != EditorWindow::Draft {
        return;
    }
    let Some(e) = w.click.borrow().clone() else {
        return;
    };
    if !e.lifted.replace(false) {
        return;
    }
    e.note(1, reason);
    if normal(w).is_ok() && topmost(w.hwnd) {
        order(w.hwnd, HWND_NOTOPMOST);
        if !listed(surface, w) {
            return;
        }
        if normal(w).is_ok() && topmost(w.hwnd) {
            // Retain cleanup responsibility if Windows refused demotion.
            e.lifted.set(true);
            return;
        }
    }
    // SAFETY: this timer is private to this draft and this UI thread.
    let _ = unsafe { KillTimer(Some(w.hwnd), LIFT_TIMER) };
}

pub(crate) fn activating(surface: &Surface, id: NodeId, detail: LPARAM) {
    let Some(w) = draft(surface, id) else { return };
    let Some(entry) = w.click.borrow().clone() else {
        return;
    };
    let client = (detail.0 as u16 as u32) == HTCLIENT && (detail.0 as u32 >> 16) == WM_LBUTTONDOWN;
    if !client
        || Instant::now() >= entry.until
        || !(entry.original)()
        || !entry.state.change(WAIT, PRESS)
    {
        entry.state.reject(HIT);
    }
}

// A switch may only bind the draft input. Sending remains a separate action.
pub(crate) fn switching(surface: &Surface, id: NodeId, active: bool, previous_thread: u32) {
    let Some(w) = draft(surface, id) else { return };
    if crate::window::foreground() == w.hwnd {
        w.draft_was_foreground.set(true);
    }
    if let Some(e) = w.click.borrow().as_ref() {
        if !active || Instant::now() >= e.until {
            e.state.reject(if active { TIMEOUT } else { FOCUS });
        } else {
            e.state.switch(e.previous.1, previous_thread);
        }
    }
}
pub(crate) fn switched(surface: &Surface, id: NodeId, active: bool, previous: usize) {
    let Some(w) = draft(surface, id) else { return };
    if crate::window::foreground() == w.hwnd {
        w.draft_was_foreground.set(true);
    }
    if let Some(e) = w.click.borrow().as_ref()
        && (!active || (previous != 0 && previous != e.previous.0))
    {
        e.state.reject(if active { PREVIOUS } else { FOCUS });
    }
}
fn sample(surface: &Surface, w: &AppWindow) -> [bool; 3] {
    let foreground = crate::window::foreground() == w.hwnd;
    // SAFETY: only this calling UI thread's keyboard window.
    let keyboard = unsafe { GetFocus() } == w.hwnd;
    let input = control_with_id(&w.view, "texzi.blitz.keyboard-input").is_some_and(|field| {
        field.kind() == nsh_core::ViewKind::Input
            && crate::text_input::diagnostic_target(surface, &field)
    });
    [foreground, keyboard, input]
}
pub(crate) fn first(surface: &Surface, id: NodeId) {
    if let Some(w) = draft(surface, id) {
        let facts = sample(surface, &w);
        if facts[0] {
            w.draft_was_foreground.set(true);
        }
        if w.draft_first_focus.get().is_none() {
            w.draft_first_focus.set(Some(facts));
        }
        let pending = w.click.borrow().clone();
        if let Some(entry) = pending
            && !matches!(
                entry.state.0.load(Ordering::Acquire),
                SWITCH | BINDING | READY
            )
            // A foreground WM_SETFOCUS may precede (or lack) the app
            // notification. The sampled handoff still has to prove entry.
            && !facts[0]
            && !(can_arm(Some(facts), w.draft_was_foreground.get())
                && Instant::now() < entry.until
                && (entry.original)())
        {
            entry.state.reject(FIRST);
        }
    }
}
pub(crate) fn lost(surface: &Surface, id: NodeId) {
    if let Some(w) = draft(surface, id)
        && let Some(entry) = w.click.borrow().as_ref()
    {
        entry.state.reject(FOCUS);
    }
}
// Called on the registered UI thread after activation messages unwind.
// Background WM_SETFOCUS may never repeat. Never request foreground here.
pub(crate) fn settle(surface: &Rc<Surface>, state: &DraftEntry, last_source: Instant) {
    let target = surface.windows.try_borrow().ok().and_then(|all| {
        let mut drafts = all.iter().filter(|w| w.role == EditorWindow::Draft);
        let w = drafts.next()?;
        if drafts.next().is_some() {
            return None;
        }
        let slot = w.click.borrow();
        let e = slot.as_ref()?;
        Arc::ptr_eq(&e.state.0, &state.0).then(|| (w.clone(), e.until))
    });
    let Some((w, until)) = target else {
        state.cancel();
        return;
    };
    withdraw(surface, &w, 36);
    if !listed(surface, &w) {
        state.cancel();
        return;
    }
    if Instant::now() >= until {
        state.reject(TIMEOUT);
        return;
    }
    if !w.opened.get() || w.hidden.get() || w.closed.get() || crate::system::dialog_shown(surface) {
        state.reject(FOCUS);
        return;
    }
    let facts = sample(surface, &w);
    // SAFETY: the active HWND of this UI thread only, never an activation.
    let active = unsafe { GetActiveWindow() } == w.hwnd;
    // Accept at most three 24ms observation periods, never extend the deadline.
    state.direct(
        last_source.elapsed() <= std::time::Duration::from_millis(72),
        facts[0],
        active && facts[1],
    );
    if !active || !state.begin(facts) {
        return;
    }
    let _root = enter(surface, w.id);
    if let Some(field) = control_with_id(&w.view, "texzi.blitz.keyboard-input")
        && field.kind() == nsh_core::ViewKind::Input
        && field.attached()
        && window_of(surface, &field) == w.id
        && crate::keyboard::focused_in(surface, w.id).is_none()
    {
        let previous = crate::text_input::focused(surface);
        if previous.as_ref() == Some(&field) {
            if !crate::text_input::diagnostic_target(surface, &field) {
                crate::text_input::window_focus(surface, true);
            }
        } else if previous.as_ref().is_none_or(|v| {
            get(surface, window_of(surface, v))
                .is_some_and(|old| old.role == EditorWindow::Workbench)
        }) {
            crate::text_input::restore_menu_focus(surface, &field);
            if crate::text_input::focused(surface).as_ref() == Some(&field)
                && !crate::text_input::diagnostic_target(surface, &field)
                && matches!(sample(surface, &w), [true, true, _])
            {
                crate::text_input::window_focus(surface, true);
            }
        }
    } else {
        state.reject(BODY);
        return;
    }
    match sample(surface, &w) {
        [true, true, true] if Instant::now() >= until => state.reject(TIMEOUT),
        [true, true, true] => {
            state.change(BINDING, READY);
        }
        [true, true, false] => state.reject(BODY),
        _ => state.reject(FOCUS),
    }
}

#[test]
fn direct_activation_binds_once_and_loss_during_binding_wins() {
    let click = DraftEntry(Arc::new(AtomicU8::new(WAIT)));
    assert!(!click.change(PRESS, READY));
    assert!(click.change(WAIT, PRESS));
    click.switch(11, 11);
    assert!(click.begin([true, true, false]));
    assert!(!click.begin([true, true, false]));
    assert!(click.change(BINDING, READY));
    assert_eq!(click.entered(), Some(true));
    assert!(!click.change(WAIT, PRESS));
    let auxiliary = DraftEntry(Arc::new(AtomicU8::new(WAIT)));
    assert!(auxiliary.change(WAIT, SWITCH));
    assert_eq!(auxiliary.entered(), None);
    assert!(auxiliary.begin([true, true, true]));
    auxiliary.cancel();
    assert!(!auxiliary.change(BINDING, READY));
    click.cancel();
    assert!(!click.change(PRESS, READY));
    assert!(click.cancelled());
}

#[test]
fn prior_thread_must_match_even_for_direct_client_click() {
    for initial in [WAIT, PRESS] {
        for previous in [0, 12] {
            let input = DraftEntry(Arc::new(AtomicU8::new(initial)));
            input.switch(11, previous);
            assert!(input.cancelled());
            input.cancel();
            assert_eq!(input.failure_tag(), "/dthread");
            assert!(!input.change(SWITCH, READY));
        }
    }
}

#[test]
fn background_queue_focus_is_not_an_activation_or_permission() {
    let local = Some([false, true, false]);
    assert!(can_arm(local, false));
    assert!(!can_arm(local, true));
    assert!(!can_arm(Some([true, true, false]), false));
    assert!(!can_arm(Some([false, true, true]), false));
    let entry = DraftEntry(Arc::new(AtomicU8::new(WAIT)));
    entry.switch(11, 11);
    assert_eq!(entry.entered(), None);
    // No second WM_SETFOCUS. The OS and keyboard must both agree.
    assert!(!entry.begin([false, true, true]));
    assert!(!entry.begin([true, false, true]));
    assert!(entry.begin([true, true, false]));
    assert_eq!(entry.entered(), None);
    assert!(entry.change(BINDING, READY));
    assert_eq!(entry.entered(), Some(true));
}

#[test]
fn observed_switch_needs_both_fresh_source_and_exact_active_draft() {
    for from in [WAIT, PRESS] {
        let entry = DraftEntry(Arc::new(AtomicU8::new(from)));
        entry.direct(true, true, false);
        assert!(!entry.begin([true, true, true]));
        entry.direct(true, true, true);
        assert!(entry.begin([true, true, false]));
        assert!(!entry.begin([true, true, false]));
        for (fresh, same) in [(false, true), (true, false)] {
            let other = DraftEntry(Arc::new(AtomicU8::new(from)));
            other.direct(fresh, same, true);
            other.direct(true, true, true);
            assert!(!other.begin([true, true, true]));
            assert_eq!(other.failure_tag(), "/dprevious");
        }
        let conflict = DraftEntry(Arc::new(AtomicU8::new(from)));
        conflict.switch(1, 2);
        conflict.direct(true, true, true);
        assert!(!conflict.begin([true, true, true]));
        assert_eq!(conflict.failure_tag(), "/dthread");
    }
}

#[test]
fn denied_activation_only_offers_the_window_while_the_same_source_waits() {
    for state in [
        WAIT, PRESS, SWITCH, BINDING, READY, LOST, PREVIOUS, FOCUS, TIMEOUT, HIT, THREAD, FIRST,
        BODY,
    ] {
        assert_eq!(
            pending_lift(state, false, true),
            matches!(state, WAIT | PRESS)
        );
        assert!(!pending_lift(state, true, true));
        assert!(!pending_lift(state, false, false));
    }
}
