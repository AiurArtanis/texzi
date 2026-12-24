//! A real client-area click can complete an unsuccessful hotkey handoff.
//! No foreground request, event synthesis or input queue manipulation here.
use super::*;
use std::{
    sync::{Arc, atomic::AtomicU8},
    time::Instant,
};
use windows::Win32::UI::Input::{
    GetCurrentInputMessageSource, IMDT_MOUSE, IMO_HARDWARE, IMO_INJECTED, INPUT_MESSAGE_SOURCE,
    KeyboardAndMouse::GetFocus,
};

#[derive(Clone)]
pub struct DraftClick(Arc<AtomicU8>);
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
const CONTINUE: u8 = 5;

impl DraftClick {
    pub fn entered(&self) -> Option<bool> {
        match self.0.load(Ordering::Acquire) {
            WAIT => Some(false),
            PRESS | SWITCH => None,
            READY | CONTINUE => Some(true),
            _ => None,
        }
    }
    pub fn continued(&self) -> bool {
        self.0.load(Ordering::Acquire) == CONTINUE
    }
    // Engine action only. Match this exact one-shot registration, not any
    // draft that opened while its task was queued.
    pub fn continue_here(&self) {
        let Some(surface) = crate::surface::task_surface() else {
            return;
        };
        let target = surface.windows.try_borrow().ok().and_then(|all| {
            all.iter()
                .find(|w| {
                    w.role == EditorWindow::Draft
                        && w.click
                            .borrow()
                            .as_ref()
                            .is_some_and(|e| Arc::ptr_eq(&e.state.0, &self.0))
                })
                .cloned()
        });
        if let Some(w) = target
            && let Some(entry) = w.click.take()
        {
            complete(&surface, &w, entry, CONTINUE);
        }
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
            PRESS | SWITCH => "/dnoaction",
            _ => "/dcancel",
        }
    }
}

pub(super) struct Entry {
    state: DraftClick,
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
) -> Option<DraftClick> {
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
    let state = DraftClick(Arc::new(AtomicU8::new(WAIT)));
    w.click.replace(Some(Entry {
        state: state.clone(),
        previous,
        original,
        until,
    }));
    Some(state)
}

pub(crate) fn activating(surface: &Surface, id: NodeId, detail: LPARAM) {
    let Some(w) = draft(surface, id) else { return };
    let slot = w.click.borrow();
    let Some(entry) = slot.as_ref() else { return };
    let client = (detail.0 as u16 as u32) == HTCLIENT && (detail.0 as u32 >> 16) == WM_LBUTTONDOWN;
    if !client
        || Instant::now() >= entry.until
        || !(entry.original)()
        || !entry.state.change(WAIT, PRESS)
    {
        entry.state.reject(HIT);
    }
}

// Switching with the keyboard/assistive technology is not itself consent.
// Require the outgoing thread, reject a conflicting non-null HWND, then
// require an explicit action in this window before the original deadline.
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
        if let Some(entry) = w.click.borrow().as_ref()
            && entry.state.0.load(Ordering::Acquire) != SWITCH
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
pub(crate) fn down(surface: &Rc<Surface>, id: NodeId, x: f32, y: f32) {
    let Some(w) = draft(surface, id) else { return };
    if w.click.borrow().is_none() {
        return;
    }
    if crate::input::draft_continue_at(surface, x, y) {
        return;
    }
    let Some(entry) = w.click.take() else { return };
    let mut source = INPUT_MESSAGE_SOURCE::default();
    // SAFETY: classify only the current client button message. A posted
    // message or UIA activation alone is not a system mouse click.
    if unsafe { GetCurrentInputMessageSource(&mut source) }.is_err()
        || source.deviceType != IMDT_MOUSE
        || !matches!(source.originId, IMO_HARDWARE | IMO_INJECTED)
        || !crate::input::draft_body_at(surface, x, y)
    {
        entry.state.reject(HIT);
        return;
    }
    complete(surface, &w, entry, READY);
}
fn complete(surface: &Rc<Surface>, w: &AppWindow, entry: Entry, finished: u8) {
    let from = entry.state.0.load(Ordering::Acquire);
    if from != SWITCH
        || w.hidden.get()
        || w.closed.get()
        || Instant::now() >= entry.until
        || crate::system::dialog_shown(surface)
        || !matches!(sample(surface, &w), [true, true, _])
    {
        entry.state.reject(if Instant::now() >= entry.until {
            TIMEOUT
        } else {
            FOCUS
        });
        return;
    }
    let _root = enter(surface, w.id);
    // The OS already activated this HWND via the actual click. Target only
    // this draft's input, never a sibling window or an arbitrary field.
    if let Some(field) = control_with_id(&w.view, "texzi.blitz.keyboard-input")
        && field.kind() == nsh_core::ViewKind::Input
        && field.attached()
        && window_of(surface, &field) == w.id
        && !crate::text_input::diagnostic_target(surface, &field)
    {
        crate::text_input::restore_menu_focus(surface, &field);
    }
    match sample(surface, w) {
        [true, true, true] if Instant::now() >= entry.until => entry.state.reject(TIMEOUT),
        [true, true, true] => {
            if !entry.state.change(from, finished) {
                entry.state.cancel()
            }
        }
        [true, true, false] => entry.state.reject(BODY),
        _ => entry.state.reject(FOCUS),
    }
}

#[test]
fn manual_entry_is_one_way_and_only_completes_a_real_press() {
    let click = DraftClick(Arc::new(AtomicU8::new(WAIT)));
    assert!(!click.change(PRESS, READY));
    assert!(click.change(WAIT, PRESS));
    click.switch(11, 11);
    assert!(click.change(SWITCH, READY));
    assert_eq!(click.entered(), Some(true));
    assert!(!click.change(WAIT, PRESS));
    let auxiliary = DraftClick(Arc::new(AtomicU8::new(WAIT)));
    assert!(auxiliary.change(WAIT, SWITCH));
    assert_eq!(auxiliary.entered(), None);
    auxiliary.cancel();
    assert!(!auxiliary.change(SWITCH, CONTINUE));
    click.cancel();
    assert!(!click.change(PRESS, READY));
    assert!(click.cancelled());
}

#[test]
fn prior_thread_must_match_even_for_direct_client_click() {
    for initial in [WAIT, PRESS] {
        for previous in [0, 12] {
            let input = DraftClick(Arc::new(AtomicU8::new(initial)));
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
    let entry = DraftClick(Arc::new(AtomicU8::new(WAIT)));
    entry.switch(11, 11);
    assert_eq!(entry.entered(), None);
    // No second WM_SETFOCUS. Only the later verified action completes.
    assert!(entry.change(SWITCH, CONTINUE));
    assert!(entry.continued());
}
