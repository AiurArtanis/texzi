//! A separate writing window with its own Markdown document and history.

#[cfg(windows)]
use std::collections::HashSet;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

#[cfg(windows)]
use nsh_base::editor::ExternalSnapshot;
use nsh_base::{
    button,
    editor::{ExternalDocument, ExternalSelections, editor},
    rich_editor::view::rich_editor,
};
#[cfg(not(windows))]
use nsh_core::element::{create_root, desktop::register_global_shortcut};
use nsh_core::{
    EllipsizeMode,
    desktop::{DisplayId, Shortcut, TitleBarOptions, TitleBarStyle, WindowKind},
    element::{
        ClipboardWrite, KeyOptions, SignalEquals, blocking,
        desktop::{WindowRef, current_window, displays, open_window, window},
        on_key_with, run_on_main_thread, timer,
    },
    keymap::When,
    prelude::*,
    storage::Storage,
};
#[cfg(windows)]
use sha2::{Digest, Sha256};

use crate::{editor_owner::NativeView, origami::color, rich_owner::ModeGate};

#[cfg(windows)]
mod delivery;
mod motion;
mod placement;
#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
mod submit_keys;
#[cfg(windows)]
mod windows;
mod workbench;

pub(super) const DEFAULT_SHORTCUT: &str = crate::settings::DEFAULT_BLITZ_SHORTCUT;
const WINDOW_ID: &str = "texzi-blitz";
const CLOSE_CONTROL_ID: &str = "texzi.blitz.close";
#[cfg(windows)]
pub(crate) const BLITZ_KEYBOARD_INPUT_ID: &str = "texzi.blitz.keyboard-input";
#[cfg(windows)]
const FIRST_PRESENT_LIMIT: Duration = Duration::from_millis(1500);
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryDecision {
    Pending,
    Automatic,
    Manual,
    Lost,
}

#[cfg(windows)]
fn entry_decision(
    visible_focused: bool,
    (requested, foreground, body, result, first): (
        bool,
        bool,
        bool,
        Option<bool>,
        Option<[bool; 3]>,
    ),
) -> EntryDecision {
    use EntryDecision::*;
    match (requested, result) {
        (true, Some(false)) => {
            // WM_SETFOCUS can be local to a background queue (w010).
            // Only the platform can arm, after rechecking the live source.
            if !foreground && matches!(first, None | Some([false, true, false])) {
                Manual
            } else {
                Lost
            }
        }
        (true, Some(true)) if foreground && body => Automatic,
        (false, None)
            if visible_focused && foreground && body && matches!(first, Some([true, true, _])) =>
        {
            Automatic
        }
        _ => Pending,
    }
}
#[cfg(windows)]
#[test]
fn a_rejected_activation_never_becomes_automatic_on_early_switch() {
    use EntryDecision::*;
    let focus = Some([true; 3]);
    for early in [true, false] {
        let local = Some([false, true, false]);
        assert_eq!(
            entry_decision(early, (true, false, false, Some(false), local)),
            Manual
        );
        assert_eq!(
            entry_decision(early, (true, true, false, Some(false), local)),
            Lost
        );
        assert_eq!(
            entry_decision(
                early,
                (true, false, false, Some(false), Some([true, true, false]))
            ),
            Lost
        );
        assert_eq!(
            entry_decision(early, (true, true, true, Some(false), focus)),
            Lost
        );
        assert_eq!(
            entry_decision(early, (true, false, false, Some(false), focus)),
            Lost
        );
        assert_eq!(
            entry_decision(early, (true, false, false, Some(false), None)),
            Manual
        );
        assert_eq!(
            entry_decision(early, (true, true, false, Some(true), focus)),
            Pending
        );
        assert_eq!(
            entry_decision(early, (true, true, true, Some(true), focus)),
            Automatic
        );
    }
    assert_eq!(
        entry_decision(true, (false, true, true, None, focus)),
        Automatic
    );
    assert_eq!(
        entry_decision(false, (false, true, true, None, focus)),
        Pending
    );
}

#[cfg(windows)]
pub(crate) const WORK_AREA_WINDOW: nsh_platform_windows::WorkAreaWindow =
    nsh_platform_windows::WorkAreaWindow {
        window_id: WINDOW_ID,
        close_control: CLOSE_CONTROL_ID,
    };
const LAST_DISPLAY_KEY: &str = "texzi.blitz.lastDisplay";
const RETRY_SHORTCUT_INTERVAL: Duration = Duration::from_secs(3);
const FOCUS_SETTLE_INTERVAL: Duration = Duration::from_millis(24);
#[cfg(test)]
const FOCUS_SETTLE_STEPS: u8 = 9;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DraftWarning {
    Changed,
    PreviousInserted,
    RestoreFailed,
    Refused,
    InsertRefused,
    Unavailable,
    Unknown,
}

// Only fixed internal stage codes are accepted. Never format window,
// control, COM, clipboard, input, or document objects into diagnostics.
#[cfg(windows)]
fn trace(stage: &'static str, outcome: &'static str) {
    if cfg!(debug_assertions)
        && std::env::var_os("TEXZI_TRACE_BLITZ").as_deref() == Some(std::ffi::OsStr::new("1"))
    {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "blitz stage={stage} outcome={outcome}"
        );
    }
}
const SHORTCUT_UNAVAILABLE: &str = "系统未注册闪写快捷键，请检查占用。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShortcutRegistration {
    Cleared,
    Registered,
    Failed(Option<u32>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Feedback {
    ShortcutUnavailable,
    CopyPending(u64),
    Copy(u64, ClipboardWrite),
}

fn copy_status(result: ClipboardWrite) -> &'static str {
    match result {
        ClipboardWrite::Written => crate::i18n::text("blitz.draftCopied"),
        ClipboardWrite::Failed => crate::i18n::text("blitz.clipboardUnavailableDraftRetained"),
        ClipboardWrite::Requested => crate::i18n::text("blitz.copyRequested"),
    }
}

#[derive(Clone)]
enum Invocation {
    Workbench(Rc<workbench::Origin>),
    Internal,
    Unavailable(Option<DisplayId>),
    NoAdapter(Option<DisplayId>, Option<&'static str>),
    TextArea(Option<DisplayId>),
    Expired(Option<DisplayId>, Option<&'static str>),
    UnverifiedHost(Option<DisplayId>, &'static str),
    #[cfg(windows)]
    External(windows::Target),
    #[cfg(all(windows, test))]
    WritebackProbe(Rc<tests::WritebackProbe>),
}

impl Invocation {
    #[cfg(windows)]
    fn input_limit(&self) -> Option<windows::InputLimit> {
        match self {
            Self::External(target) => Some(target.input_limit()),
            #[cfg(test)]
            Self::WritebackProbe(probe) if probe.prompt.get() => {
                Some(windows::InputLimit::UnicodeLine)
            }
            #[cfg(test)]
            Self::WritebackProbe(probe) => probe.limit.get(),
            _ => None,
        }
    }

    fn external(&self) -> bool {
        !matches!(self, Self::Internal)
    }

    fn caption(&self) -> String {
        match self {
            Self::Workbench(_) => crate::i18n::text("blitz.originalEditor").into(),
            Self::Internal => {
                crate::i18n::text("blitz.internalDraftCurrentDocumentUnchanged").into()
            }
            Self::UnverifiedHost(_, name) => {
                crate::i18n::format("blitz.unverifiedHost", &[("name", name)])
            }
            Self::TextArea(_) => crate::i18n::text("blitz.textArea").into(),
            Self::Expired(_, Some(name)) => {
                crate::i18n::format("blitz.previousHost", &[("name", name)])
            }
            Self::Expired(_, None) => crate::i18n::text("blitz.previousField").into(),
            Self::NoAdapter(_, Some(name)) => {
                crate::i18n::format("blitz.identifiedHost", &[("name", name)])
            }
            Self::NoAdapter(_, None) => crate::i18n::text("blitz.fieldDetected").into(),
            Self::Unavailable(_) => crate::i18n::text("blitz.writebackTargetUnavailable").into(),
            #[cfg(windows)]
            Self::External(target) => target.caption(),
            #[cfg(all(windows, test))]
            Self::WritebackProbe(_) => "回填目标：测试输入框".into(),
        }
    }

    fn display(&self) -> Option<DisplayId> {
        match self {
            Self::Internal | Self::Workbench(_) => None,
            Self::NoAdapter(display, _)
            | Self::TextArea(display)
            | Self::Expired(display, _)
            | Self::Unavailable(display)
            | Self::UnverifiedHost(display, _) => *display,
            #[cfg(windows)]
            Self::External(target) => target.display(),
            #[cfg(all(windows, test))]
            Self::WritebackProbe(_) => None,
        }
    }

    #[cfg(windows)]
    fn can_write_back(&self) -> bool {
        match self {
            Self::External(_) | Self::Workbench(_) => true,
            #[cfg(test)]
            Self::WritebackProbe(_) => true,
            Self::NoAdapter(..)
            | Self::TextArea(..)
            | Self::Expired(..)
            | Self::Internal
            | Self::Unavailable(_)
            | Self::UnverifiedHost(..) => false,
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Default, PartialEq, Eq)]
struct UnconfirmedDrafts {
    retained: bool,
    fingerprints: HashSet<[u8; 32]>,
    placed: HashSet<texzi_document::StateToken>,
}

#[cfg(windows)]
fn draft_fingerprint(snapshot: &ExternalSnapshot) -> [u8; 32] {
    let mut hash = Sha256::new();
    for chunk in snapshot.rope.chunks() {
        hash.update(chunk.as_bytes());
    }
    hash.finalize().into()
}

pub(super) struct Blitz {
    binding: workbench::Binding,
    draft_plain: Cell<Option<ComponentRef<nsh_base::editor::Editor>>>,
    draft_rich: Cell<Option<ComponentRef<nsh_base::rich_editor::view::RichEditor>>>,
    motion: motion::Motion,
    source: Rc<NativeView>,
    gate: Rc<ModeGate>,
    invocation: Signal<Option<Invocation>>,
    warning: Signal<Option<DraftWarning>>,
    prompt_confirmation: Signal<Option<(u64, u64)>>,
    #[cfg(windows)]
    unconfirmed_drafts: Signal<UnconfirmedDrafts>,
    #[cfg(windows)]
    blocked_draft: Memo<bool>,
    #[cfg(windows)]
    payload_issue: Memo<Option<windows::PayloadIssue>>,
    feedback: Signal<Option<Feedback>>,
    copy_request: Cell<u64>,
    show_safety: Signal<bool>,
    sending: Signal<bool>,
    #[cfg(windows)]
    ticket: RefCell<Option<delivery::Permit>>,
    #[cfg(windows)]
    pending: RefCell<Option<delivery::Attempt>>,
    #[cfg(windows)]
    submit_keys: submit_keys::Keys,
    generation: Cell<u64>,
    #[cfg(windows)]
    draft_open: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    recall_ready: std::sync::Arc<shortcut::RecallEpoch>,
    #[cfg(windows)]
    first_focus: RefCell<Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>>>,
    #[cfg(windows)]
    first_claimed: RefCell<Option<std::sync::Arc<shortcut::FirstClaim>>>,
    editor_generation: Signal<u64>,
    registration: Signal<Option<ShortcutRegistration>>,
    opened_once: Cell<bool>,
    #[cfg(windows)]
    completed: Cell<Option<(u64, bool)>>,
    #[cfg(windows)]
    previous_unconfirmed: Signal<Vec<String>>,
    native_title: Cell<&'static str>,
    #[cfg(windows)]
    opening_source: RefCell<Option<windows::ShortcutSource>>,
    opening_report: RefCell<Option<String>>,
    #[cfg(windows)]
    active_report: Cell<Option<Signal<String>>>,
    #[cfg(windows)]
    switch_pending: Signal<bool>,
    #[cfg(windows)]
    auto_pending: Signal<bool>,
    #[cfg(windows)]
    pending_entry: RefCell<Option<nsh_platform_windows::DraftEntry>>,
    #[cfg(windows)]
    opening_registration: Cell<Option<nsh_platform_windows::NativeShortcutRegistration>>,
    host: WindowRef,
    window: RefCell<Option<WindowRef>>,
}

impl Blitz {
    pub(super) fn new() -> Rc<Self> {
        let source = NativeView::reader_placeholder();
        let gate = ModeGate::new(
            source.clone(),
            source
                .sibling()
                .expect("scratch document has a sibling view"),
        );
        #[cfg(windows)]
        let unconfirmed_drafts = signal(UnconfirmedDrafts::default());
        let invocation: Signal<Option<Invocation>> = signal_with(None, SignalEquals::Never);
        #[cfg(windows)]
        let payload_issue = {
            let source = source.clone();
            computed(move || {
                let limit =
                    invocation.with(|mode| mode.as_ref().and_then(Invocation::input_limit))?;
                source.track();
                match source.snapshot() {
                    Ok(snapshot) => limit.check(snapshot.rope.len_bytes(), snapshot.rope.chunks()),
                    Err(_) => Some(windows::PayloadIssue::Unavailable),
                }
            })
        };
        #[cfg(windows)]
        let blocked_draft = {
            let source = source.clone();
            computed(move || {
                unconfirmed_drafts.with(|drafts| {
                    if drafts.retained {
                        return true;
                    }
                    if !drafts.placed.is_empty() {
                        source.track();
                        if source
                            .body_snapshot()
                            .is_none_or(|s| drafts.placed.contains(&s.token))
                        {
                            return true;
                        }
                    }
                    if drafts.fingerprints.is_empty() {
                        return false;
                    }
                    source.track();
                    source.snapshot().map_or(true, |snapshot| {
                        drafts.fingerprints.contains(&draft_fingerprint(&snapshot))
                    })
                })
            })
        };
        Rc::new(Self {
            binding: Default::default(),
            draft_plain: Cell::new(None),
            draft_rich: Cell::new(None),
            motion: motion::Motion::new(),
            source,
            gate,
            invocation,
            #[cfg(windows)]
            payload_issue,
            warning: signal(None),
            prompt_confirmation: signal(None),
            #[cfg(windows)]
            unconfirmed_drafts,
            #[cfg(windows)]
            blocked_draft,
            feedback: signal(None),
            copy_request: Cell::new(0),
            show_safety: signal(false),
            sending: signal(false),
            #[cfg(windows)]
            ticket: RefCell::default(),
            #[cfg(windows)]
            pending: RefCell::default(),
            #[cfg(windows)]
            submit_keys: submit_keys::Keys::default(),
            generation: Cell::default(),
            #[cfg(windows)]
            draft_open: Default::default(),
            #[cfg(windows)]
            recall_ready: Default::default(),
            #[cfg(windows)]
            first_focus: Default::default(),
            #[cfg(windows)]
            first_claimed: Default::default(),
            editor_generation: signal(0),
            registration: signal(None),
            opened_once: Cell::new(false),
            #[cfg(windows)]
            completed: Cell::new(None),
            #[cfg(windows)]
            previous_unconfirmed: signal(Vec::new()),
            native_title: Cell::new(""),
            #[cfg(windows)]
            opening_source: RefCell::default(),
            opening_report: RefCell::default(),
            #[cfg(windows)]
            active_report: Cell::default(),
            #[cfg(windows)]
            switch_pending: signal(false),
            #[cfg(windows)]
            auto_pending: signal(false),
            #[cfg(windows)]
            pending_entry: RefCell::default(),
            #[cfg(windows)]
            opening_registration: Cell::default(),
            host: current_window(),
            window: RefCell::default(),
        })
    }

    pub(super) fn shortcut_available(&self) -> Option<bool> {
        self.registration
            .get()
            .filter(|state| *state != ShortcutRegistration::Cleared)
            .map(|state| state == ShortcutRegistration::Registered)
    }

    #[cfg(windows)]
    pub(crate) fn shortcut_registration_message(&self) -> (String, &'static str) {
        match self.registration.get() {
            Some(ShortcutRegistration::Cleared) => (
                crate::i18n::text("blitz.shortcutCleared").into(),
                "muted-readable",
            ),
            Some(ShortcutRegistration::Registered) => (
                crate::i18n::text("blitz.texziRegisteredThisShortcut").into(),
                "success-fg",
            ),
            Some(ShortcutRegistration::Failed(Some(0x8007_0581))) => (
                crate::i18n::text("blitz.windowsCouldNotRegisterTheUse1409").into(),
                "warning-fg",
            ),
            Some(ShortcutRegistration::Failed(Some(code))) => (
                crate::i18n::format(
                    "blitz.shortcutError",
                    &[("code", &format_args!("{code:08X}"))],
                ),
                "warning-fg",
            ),
            Some(ShortcutRegistration::Failed(None)) => (
                crate::i18n::text("blitz.thisShortcutIsNotRegisteredYet").into(),
                "warning-fg",
            ),
            None => (
                crate::i18n::text("blitz.waitingForTexziToRegisterThisShortcut").into(),
                "muted-readable",
            ),
        }
    }

    /// The owner of the settings effect is also the owner of the registration.
    /// NSH releases the old registration as the configured shortcut changes.
    pub(super) fn install(self: &Rc<Self>, shortcut: impl Fn() -> String + 'static) {
        let blitz = self.clone();
        let disabled = self.clone();
        observe_shortcut(
            shortcut,
            move || {
                #[cfg(windows)]
                disabled.revoke();
                disabled
                    .registration
                    .set(Some(ShortcutRegistration::Cleared));
                if disabled.feedback.get_untracked() == Some(Feedback::ShortcutUnavailable) {
                    disabled.feedback.set(None);
                }
            },
            move |keystroke, shortcut| {
                let retry = custom_shortcut(&keystroke);
                #[cfg(windows)]
                {
                    let preference = shortcut;
                    let expected = keystroke.clone();
                    shortcut::install(blitz.clone(), &keystroke, retry, move || {
                        preference.get_untracked() == expected
                    });
                }
                #[cfg(not(windows))]
                blitz.install_portable(keystroke, retry);
            },
        );
    }

    #[cfg(not(windows))]
    fn install_portable(self: &Rc<Self>, keystroke: String, retry: bool) {
        let attempt = Rc::new(Cell::new(None::<Owner>));
        cleanup({
            let attempt = attempt.clone();
            move || {
                if let Some(owner) = attempt.take() {
                    owner.dispose();
                }
            }
        });

        let blitz = self.clone();
        spawn(async move {
            loop {
                blitz.registration.set(None);
                let open = blitz.clone();
                let (owner, answer) = create_root(|| {
                    register_global_shortcut(&keystroke, move || {
                        if open.window.borrow().is_some() {
                            open.focus_window();
                        } else {
                            open.open(Invocation::Unavailable(None));
                        }
                    })
                });
                attempt.set(Some(owner));
                let available = answer.await;
                let state = if available {
                    ShortcutRegistration::Registered
                } else {
                    ShortcutRegistration::Failed(None)
                };
                if !blitz.registration.try_set(Some(state)) {
                    return;
                }
                if available {
                    if untracked(|| blitz.feedback.try_get()).flatten()
                        == Some(Feedback::ShortcutUnavailable)
                    {
                        let _ = blitz.feedback.try_set(None);
                    }
                    return;
                }
                attempt.take();
                owner.dispose();
                if !retry {
                    return;
                }
                timer(RETRY_SHORTCUT_INTERVAL).await;
            }
        });
    }

    pub(super) fn open_internal(self: &Rc<Self>) {
        if self.motion.folding.get_untracked() {
            return;
        }
        if self.window.borrow().is_some() && !self.sending.get_untracked() {
            #[cfg(windows)]
            self.revoke();
            self.invocation.set(Some(Invocation::Internal));
            self.warning.set(None);
            self.feedback.set(self.shortcut_feedback());
            self.show_safety.set(false);
            self.focus_window();
            return;
        }
        self.open(Invocation::Internal);
    }

    #[cfg(windows)]
    fn empty_internal_draft(&self) -> bool {
        self.source.track();
        matches!(self.invocation.get(), Some(Invocation::Internal))
            && !self.sending.get()
            && !self.motion.folding()
            && !self.show_safety.get()
            && !self.switch_pending.get()
            && !self.auto_pending.get()
            && !self.blocked_draft.get()
            && !self.gate.busy()
            && self.ticket.borrow().is_none()
            && self
                .source
                .snapshot()
                .is_ok_and(|s| s.rope.len_bytes() == 0)
    }

    fn focus_window(&self) {
        if self.motion.folding.get_untracked() {
            return;
        }
        if let Some(window) = self.window.borrow().clone() {
            window.focus();
        }
    }

    fn open(self: &Rc<Self>, invocation: Invocation) {
        self.open_at(invocation, None);
    }
    // A new confirmed receiver starts a separate undoable edit. Closing by
    // hand, losing a receipt or merely bringing a live draft forward never
    // crosses this boundary. Keep the previous state in the original Store.
    #[cfg(windows)]
    fn start_next(&self, bound: bool) {
        let Some((revision, uncertain)) = self.completed.take() else {
            return;
        };
        if !bound
            || self.gate.busy()
            || !self.source.snapshot().is_ok_and(|s| s.revision == revision)
        {
            return;
        }
        if uncertain {
            // Separate from Undo: never evict an unresolved handoff to admit
            // another one. At capacity keep the latest locked draft visible.
            let Ok(text) = self.draft() else { return };
            if !self.previous_unconfirmed.with(|items| {
                items.len() < 32
                    && items
                        .iter()
                        .map(String::len)
                        .sum::<usize>()
                        .saturating_add(text.len())
                        <= 1024 * 1024
            }) {
                return;
            }
            self.previous_unconfirmed.update(|items| items.push(text));
        }
        self.clear();
    }

    #[cfg(windows)]
    fn recover_previous(&self) {
        if self.has_draft()
            || self.gate.busy()
            || self.sending.get_untracked()
            || self.motion.folding.get_untracked()
            || self.auto_pending.get_untracked()
            || self.switch_pending.get_untracked()
        {
            return;
        }
        let Some(text) = self
            .previous_unconfirmed
            .with(|items| items.last().cloned())
        else {
            return;
        };
        self.gate.to_source();
        if self.gate.rich_mode.get_untracked() {
            return;
        }
        let Ok(snapshot) = self.source.snapshot() else {
            return;
        };
        if snapshot.rope.len_bytes() != 0 {
            return;
        }
        let end = text.len();
        if let Err(error) = self.source.edit_scoped(
            snapshot.revision,
            snapshot.view_epoch,
            vec![(0..0, text)],
            ExternalSelections {
                ranges: vec![(end, end)],
                primary: 0,
            },
            texzi_document::InputKind::Structural,
        ) {
            self.gate.status.set(error);
            return;
        }
        self.unconfirmed_drafts.update(|d| {
            d.retained = true;
            if let Some(body) = self.source.body_snapshot() {
                d.placed.insert(body.token);
            }
        });
        self.source.notify();
        self.previous_unconfirmed.update(|items| {
            items.pop();
        });
        self.warning.set(Some(DraftWarning::Unknown));
    }

    fn open_at(self: &Rc<Self>, invocation: Invocation, anchor: Option<placement::Anchor>) {
        if self.motion.folding.get_untracked() {
            return;
        }
        if self.window.borrow().is_some() {
            self.focus_window();
            return;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        if !self.opened_once.replace(true) {
            self.gate.to_rich();
        }
        #[cfg(windows)]
        self.submit_keys.reset();
        #[cfg(windows)]
        {
            self.switch_pending.set(false);
            self.auto_pending.set(
                self.opening_registration.get().is_some()
                    && matches!(invocation, Invocation::External(_)),
            );
            self.draft_open
                .store(true, std::sync::atomic::Ordering::Release);
            self.ticket.replace(
                invocation
                    .can_write_back()
                    .then_some(delivery::Permit { generation }),
            );
        }
        let internal = matches!(invocation, Invocation::Internal | Invocation::Workbench(_));
        let saved_display = Storage::get_item(LAST_DISPLAY_KEY)
            .and_then(|raw| raw.parse().ok())
            .map(DisplayId);
        let connected = displays();
        let recovered_display = saved_display
            .filter(|saved| connected.iter().all(|display| display.id != *saved))
            .and_then(|_| {
                connected
                    .iter()
                    .find(|display| display.primary)
                    .or(connected.first())
            })
            .map(|display| display.id);
        let display = recovered_display
            .or(saved_display)
            .or(invocation.display())
            .or_else(|| self.host.state().and_then(|state| state.display));
        self.warning.set(
            matches!(
                invocation,
                Invocation::NoAdapter(..)
                    | Invocation::Expired(..)
                    | Invocation::TextArea(..)
                    | Invocation::Unavailable(_)
                    | Invocation::UnverifiedHost(..)
            )
            .then_some(DraftWarning::Unavailable),
        );
        self.feedback.set(if internal {
            self.shortcut_feedback()
        } else {
            None
        });
        self.show_safety.set(false);
        self.invocation.set(Some(invocation));

        let initial_size = size(px(440.), px(214.));
        let plan = placement::plan(anchor, &connected, display, saved_display, initial_size);
        self.motion.prepare(plan.anchor, plan.center);
        let mut attributes = crate::origami::VisualPreferences::window_attributes();
        let mut title = TitleBarOptions::default();
        title.style = TitleBarStyle::Hidden;
        title.height = Some(px(36.0));
        attributes.title_bar = Some(title);
        attributes.min_size = Some(Some(size(px(360.0), px(214.0))));
        #[cfg(windows)]
        if self.first_focus.borrow().is_some() {
            // A single guarded native request follows the first painted frame.
            attributes.activate = Some(false);
        }
        attributes.close_on_press = Some(false);
        attributes.close_on_escape = Some(false);
        attributes.maximizable = Some(false);
        attributes.minimizable = Some(false);

        let content = self.clone();
        let close = self.clone();
        let ended = Rc::downgrade(self);
        // Preserve the exact window title across locale changes and worker hops.
        self.native_title
            .set(crate::i18n::text("framecontext.blitz"));
        let mut window = window()
            .id(WINDOW_ID)
            .kind(WindowKind::Normal)
            .title(self.native_title.get())
            .attributes(attributes)
            .default_size(initial_size)
            .default_position(plan.position)
            .restore_bounds(true)
            .on_close_press(move |_| close.close_draft())
            .on_open_change(move |_| {
                if let Some(ended) = ended.upgrade() {
                    ended.closed();
                }
            })
            .content(move || content.clone().view());
        if let Some(display) = plan.display {
            window = window.display(display);
        }
        if internal {
            window = window.parent(self.host.id());
        }
        let opened = open_window(window);
        if let (Some(window), Some(recovered_display)) = (&opened, recovered_display) {
            // Preserve the usual restored dimensions, and move before first
            // show only when the saved monitor actually disconnected.
            window.center(Some(recovered_display));
        }
        #[cfg(windows)]
        trace(
            "open",
            if opened.is_some() {
                "created"
            } else {
                "failed"
            },
        );
        if opened.is_none() {
            self.closed();
        }
        self.window.replace(opened);
    }

    fn close_draft(&self) {
        if self.motion.folding.get_untracked() {
            return;
        }
        #[cfg(windows)]
        if self.sending.get_untracked() {
            self.revoke();
            return;
        }
        if !self.sending.get_untracked() {
            let window = self.window.borrow().clone();
            if let Some(window) = window {
                window.close();
            }
        }
    }

    fn shortcut_feedback(&self) -> Option<Feedback> {
        (self.shortcut_available() == Some(false)).then_some(Feedback::ShortcutUnavailable)
    }

    fn closed(&self) {
        #[cfg(windows)]
        {
            self.recall_ready.set(false);
            self.opening_source.take();
            self.draft_open
                .store(false, std::sync::atomic::Ordering::Release);
            self.revoke();
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        self.window.take();
        let _ = self.motion.folding.try_set(false);
        let _ = self.invocation.try_set(None);
        let _ = self.sending.try_set(false);
        let _ = self.feedback.try_set(None);
    }

    fn toggle_mode(&self) {
        self.set_mode(!self.gate.rich_mode.get_untracked());
    }

    fn set_mode(&self, rich: bool) {
        if self.motion.folding.get_untracked() {
            return;
        }
        if self.sending.get_untracked() {
            return;
        }
        if rich {
            self.gate.to_rich();
        } else {
            self.gate.to_source();
        }
    }

    // Both actions deliver the committed Markdown. A rich-view serialization
    // would lose source spelling and could apply a rejected edit a second time.
    fn markdown_payload(&self) -> Result<(nsh_base::editor::ExternalSnapshot, String), String> {
        let snapshot = self.source.snapshot()?;
        let text = snapshot.rope.to_string();
        Ok((snapshot, text))
    }

    fn draft(&self) -> Result<String, String> {
        self.markdown_payload().map(|(_, text)| text)
    }

    fn has_draft(&self) -> bool {
        self.source.track();
        self.source
            .snapshot()
            .is_ok_and(|snapshot| snapshot.rope.len_bytes() != 0)
    }

    fn has_clearable_draft(&self) -> bool {
        #[cfg(windows)]
        if self.blocked_draft.get() {
            return true;
        }
        self.has_draft()
    }

    pub(super) fn blocks_restart(&self) -> bool {
        #[cfg(windows)]
        if self.previous_unconfirmed.with(|items| !items.is_empty()) {
            return true;
        }
        self.source.track();
        self.invocation.with(Option::is_some)
            || self.sending.get()
            || self.gate.busy()
            || !self
                .source
                .snapshot()
                .is_ok_and(|snapshot| snapshot.rope.len_bytes() == 0)
    }

    fn clear(&self) {
        if self.motion.folding.get_untracked() {
            return;
        }
        if self.gate.busy() || self.sending.get_untracked() {
            return;
        }
        let rich = self.gate.rich_mode.get_untracked();
        if rich {
            self.gate.to_source();
            if self.gate.rich_mode.get_untracked() {
                return;
            }
        }
        let result = (|| {
            let snapshot = self.source.snapshot()?;
            if snapshot.rope.len_bytes() == 0 {
                return Ok(());
            }
            self.source.edit_scoped(
                snapshot.revision,
                snapshot.view_epoch,
                vec![(0..snapshot.rope.len_bytes(), String::new())],
                ExternalSelections {
                    ranges: vec![(0, 0)],
                    primary: 0,
                },
                texzi_document::InputKind::Structural,
            )?;
            self.source.notify();
            Ok::<_, String>(())
        })();
        if rich {
            self.gate.to_rich();
            self.editor_generation.update(|generation| *generation += 1);
        }
        match result {
            Ok(()) => {
                #[cfg(windows)]
                self.unconfirmed_drafts
                    .update(|drafts| drafts.retained = false);
            }
            Err(error) => self.gate.status.set(error),
        }
    }

    fn copy(&self) {
        if self.motion.folding.get_untracked() {
            return;
        }
        if self.gate.busy() || self.sending.get_untracked() {
            return;
        }
        let Ok(text) = self.draft() else { return };
        if text.is_empty() {
            return;
        }
        let request = self.copy_request.get().wrapping_add(1);
        self.copy_request.set(request);
        let pending = Some(Feedback::CopyPending(request));
        self.feedback.set(pending);
        let copy = nsh_core::element::set_clipboard(text);
        let feedback = self.feedback;
        spawn(async move {
            let result = copy.await;
            if feedback.try_get() == Some(pending) {
                let _ = feedback.try_set(Some(Feedback::Copy(request, result)));
                // Transient clipboard feedback must not replace a refusal or
                // an uncertain receipt for the remaining life of the draft.
                timer(Duration::from_secs(3)).await;
                if feedback.try_get() == Some(Some(Feedback::Copy(request, result))) {
                    let _ = feedback.try_set(None);
                }
            }
        });
    }

    #[cfg(windows)]
    fn payload_hint(&self) -> Option<&'static str> {
        use windows::PayloadIssue::*;
        Some(match self.payload_issue.get()? {
            LineBreak => "blitz.removeBreaks",
            Control => "blitz.removeControls",
            TooLong => "blitz.draftTooLong",
            Capacity => "blitz.fieldFull",
            Unavailable => "blitz.unavailableDraft",
        })
    }

    fn footer_status(&self) -> String {
        #[cfg(windows)]
        if self.switch_pending.get() {
            return crate::i18n::text("blitz.switchDraft").into();
        }
        if self.sending.get() {
            return crate::i18n::text("blitz.inserting").into();
        }
        let edit_status = self.gate.status.get();
        #[cfg(windows)]
        if self.show_insert()
            && !self.gate.busy()
            && let Some(key) = self.payload_hint()
        {
            let hint = crate::i18n::text(key);
            if !edit_status.is_empty() {
                return format!("{hint} · {edit_status}");
            }
            match self.feedback.get() {
                Some(Feedback::Copy(_, result)) => {
                    return format!("{hint} · {}", copy_status(result));
                }
                Some(Feedback::CopyPending(_)) => {
                    return format!("{hint} · {}", crate::i18n::text("blitz.copyingDraft"));
                }
                _ => return hint.into(),
            }
        }
        match self.feedback.get() {
            Some(Feedback::Copy(_, result)) => {
                let message = copy_status(result);
                if edit_status.is_empty() {
                    message.into()
                } else {
                    format!("{message} · {edit_status}")
                }
            }
            _ if !edit_status.is_empty() => edit_status,
            Some(Feedback::ShortcutUnavailable) => {
                crate::i18n::registry_text("blitz.unregistered", SHORTCUT_UNAVAILABLE).into()
            }
            Some(Feedback::CopyPending(_)) => crate::i18n::text("blitz.copyingDraft").into(),
            None => crate::i18n::text(match self.draft_warning() {
                Some(DraftWarning::Unknown) => "blitz.unknownStatus",
                Some(DraftWarning::RestoreFailed) => "blitz.restoreFailed",
                Some(DraftWarning::Changed) => "blitz.targetLost",
                Some(DraftWarning::PreviousInserted) => "blitz.previousInserted",
                Some(DraftWarning::Refused) => "blitz.notInserted",
                Some(DraftWarning::InsertRefused) => "blitz.insertRefused",
                _ if self.show_insert() && self.needs_prompt_confirmation() => {
                    "blitz.promptWarning"
                }
                #[cfg(windows)]
                _ if self.previous_unconfirmed.with(|items| !items.is_empty())
                    && !self.has_draft() =>
                {
                    "blitz.undoPrevious"
                }
                #[cfg(windows)]
                _ if self.show_insert()
                    && self.invocation.with(|i| {
                        i.as_ref()
                            .and_then(Invocation::input_limit)
                            .is_some_and(windows::InputLimit::single_line)
                    }) =>
                {
                    "blitz.singleLineInsert"
                }
                _ if self.show_insert() => "blitz.ctrlShiftCCopyCtrlEnterInsert",
                _ => self.invocation.with(|mode| match mode {
                    Some(Invocation::NoAdapter(..)) => "blitz.noAdapter",
                    Some(Invocation::TextArea(..)) => "blitz.textAreaStatus",
                    Some(Invocation::Expired(..)) => "blitz.targetLost",
                    Some(Invocation::Internal) => "blitz.independent",
                    _ => "blitz.unboundStatus",
                }),
            })
            .into(),
        }
    }

    fn external(&self) -> bool {
        self.invocation
            .with(|mode| mode.as_ref().is_some_and(Invocation::external))
    }

    fn draft_warning(&self) -> Option<DraftWarning> {
        #[cfg(windows)]
        if self.blocked_draft.get() {
            return Some(DraftWarning::Unknown);
        }
        self.warning.get()
    }

    #[cfg(test)]
    pub(super) fn test_refused(&self, text: &str, after_focus: bool) -> bool {
        self.window.borrow().is_some()
            && !self.show_insert()
            && !self.sending.get()
            && self.draft().as_deref() == Ok(text)
            && self.draft_warning()
                == Some(if after_focus {
                    DraftWarning::InsertRefused
                } else {
                    DraftWarning::Refused
                })
            && self.footer_status()
                == crate::i18n::text(if after_focus {
                    "blitz.insertRefused"
                } else {
                    "blitz.notInserted"
                })
    }
    fn show_insert(&self) -> bool {
        #[cfg(windows)]
        {
            self.invocation
                .with(|mode| mode.as_ref().is_some_and(Invocation::can_write_back))
                && self.draft_warning().is_none()
                && (self.sending.get() || self.ticket.borrow().is_some())
        }
        #[cfg(not(windows))]
        false
    }

    fn is_console(&self) -> bool {
        #[cfg(windows)]
        {
            self.invocation.with(|i| match i {
                Some(Invocation::External(t)) => t.console(),
                #[cfg(test)]
                Some(Invocation::WritebackProbe(t)) => t.prompt.get(),
                _ => false,
            })
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    fn needs_prompt_confirmation(&self) -> bool {
        if !self.is_console() {
            return false;
        }
        self.source.track();
        self.source.snapshot().map_or(true, |s| {
            self.prompt_confirmation.get() != Some((self.generation.get(), s.revision))
        })
    }
    fn confirm_prompt(&self) {
        if self.is_console()
            && self.can_send()
            && self.needs_prompt_confirmation()
            && let Ok((snapshot, text)) = self.markdown_payload()
            && prompt_line(&text)
        {
            // This action never sends. Only a separate explicit insertion
            // can consume this confirmation for the same draft revision.
            self.prompt_confirmation
                .set(Some((self.generation.get(), snapshot.revision)));
        }
    }

    fn can_send(&self) -> bool {
        #[cfg(windows)]
        {
            self.show_insert()
                && !self.switch_pending.get()
                && !self.auto_pending.get()
                && !self.motion.folding()
                && !self.sending.get()
                && !self.gate.busy()
                && self.has_draft()
                && self.payload_issue.get().is_none()
        }
        #[cfg(not(windows))]
        false
    }

    fn send(self: &Rc<Self>, shortcut: bool) {
        #[cfg(not(windows))]
        let _ = shortcut;
        #[cfg(windows)]
        {
            if !self.can_send() {
                return;
            }
            let Some(invocation) = self.invocation.get_untracked() else {
                return;
            };
            let Ok((snapshot, text)) = self.markdown_payload() else {
                return;
            };
            // Reject locally before taking the ticket even when a queued
            // command precedes the UI update for this exact revision.
            if invocation.input_limit().is_some_and(|limit| {
                limit
                    .check(text.len(), std::iter::once(text.as_str()))
                    .is_some()
            }) {
                return;
            }
            if self.is_console()
                && !prompt_ready(
                    self.prompt_confirmation.get_untracked(),
                    self.generation.get(),
                    snapshot.revision,
                    &text,
                )
            {
                return;
            }
            let Some(permit) = self.ticket.take() else {
                return;
            };
            if permit.generation != self.generation.get() {
                return;
            }
            let attempt =
                delivery::Attempt::new(permit, snapshot.revision, draft_fingerprint(&snapshot));
            self.pending.replace(Some(attempt.clone()));
            self.feedback.set(None);
            self.sending.set(true);
            #[cfg(test)]
            if let Invocation::WritebackProbe(probe) = invocation {
                let blitz = self.clone();
                spawn(async move {
                    let guard = blitz.clone();
                    let check = attempt.clone();
                    let request = probe.clone();
                    let observed = probe.clone();
                    let prewrite = blitz.clone();
                    let writing = attempt.clone();
                    if probe.delivery == Err(windows::InsertError::BeforeRestore) {
                        blitz.finish_writeback(probe.delivery, &attempt, None);
                        return;
                    }
                    let result = send_when_target_is_ready(
                        async move {
                            timer(Duration::from_millis(1)).await;
                            guard.current_attempt(&check)
                                && check.start_restore()
                                && request.restore_focus()
                        },
                        move || match observed.focus.get() {
                            tests::ProbeFocus::Waiting => windows::TargetFocus::Waiting,
                            tests::ProbeFocus::Ready => windows::TargetFocus::Ready,
                            tests::ProbeFocus::Changed => windows::TargetFocus::Changed,
                        },
                        move || async move {
                            probe.write_checks.update(|checks| checks + 1);
                            if !prewrite.current_attempt(&writing)
                                || probe.delivery == Err(windows::InsertError::NotDelivered)
                                || !writing.begin()
                            {
                                return Err(windows::InsertError::NotDelivered);
                            }
                            probe.insertions.borrow_mut().push(text);
                            probe.delivery
                        },
                    )
                    .await;
                    blitz.finish_writeback(result, &attempt, None);
                });
                return;
            }
            if let Invocation::Workbench(origin) = invocation {
                if !self.submit_keys.begin(shortcut) {
                    self.revoke();
                    return;
                }
                let blitz = self.clone();
                spawn(async move {
                    let result = blitz.deliver_local(origin, &attempt, &text).await;
                    blitz.finish_writeback(result, &attempt, None);
                });
                return;
            }
            let Invocation::External(target) = invocation else {
                return;
            };
            let Some(origin) = windows::active_blitz(self.native_title.get()) else {
                self.revoke();
                return;
            };
            if !self.submit_keys.begin(shortcut) {
                self.revoke();
                return;
            }
            // Keep the window and source bytes in place until the target
            // confirms the full insert. A failed or uncertain delivery can
            // never turn into a second attempt against the same ticket.
            let blitz = self.clone();
            spawn(async move {
                if !delivery::wait_release(|| {
                    if !blitz.current_attempt(&attempt)
                        || !windows::active_blitz(blitz.native_title.get())
                            .is_some_and(|o| o == origin)
                    {
                        return None;
                    }
                    blitz.submit_keys.released()
                })
                .await
                {
                    trace("release", "timeout_or_changed");
                    blitz.finish_writeback(
                        Err(windows::InsertError::BeforeRestore),
                        &attempt,
                        None,
                    );
                    return;
                }
                let cue = windows::landing::Cue::new(&target, &text);
                let receipt = target.receipt_stage.clone();
                let activate = target.clone();
                let observed = target.clone();
                let prewrite = blitz.clone();
                let writing = attempt.clone();
                let alive = attempt.clone();
                let deadline = std::time::Instant::now() + Duration::from_millis(200);
                let result = send_when_target_is_ready(
                    async move {
                        run_on_main_thread(move || {
                            alive.live()
                                && std::time::Instant::now() < deadline
                                && delivery::released()
                                && alive.start_restore()
                                && activate.request_focus(origin)
                        })
                        .await
                        .unwrap_or(false)
                    },
                    move || observed.focus_state(Some(origin)),
                    move || async move {
                        if target.provider_source().is_some() {
                            if !prewrite.current_attempt(&writing) {
                                return Err(windows::InsertError::NotDelivered);
                            }
                            return probe::submit(target, origin, text, writing, deadline).await;
                        }
                        if !prewrite.current_attempt(&writing)
                            || !target.revalidate(deadline).await
                            || !prewrite.current_attempt(&writing)
                        {
                            return Err(windows::InsertError::NotDelivered);
                        }
                        let original = target.clone();
                        let delta =
                            blocking(move || target.insert(origin, &text, &writing, deadline))
                                .await
                                .unwrap_or(Err(windows::InsertError::Unconfirmed))?;
                        original.confirm_delta(delta).await
                    },
                )
                .await;
                if matches!(
                    result,
                    Err(windows::InsertError::Unconfirmed | windows::InsertError::NotDelivered)
                ) && blitz.generation.get() == attempt.generation
                    && let (Some(report), Some(stage)) = (blitz.active_report.get(), receipt)
                    && let Some(line) = untracked(|| report.try_get())
                {
                    let code = stage.load(std::sync::atomic::Ordering::Relaxed);
                    let _ = report.try_set(format!("{line}/r{code}"));
                }
                blitz.finish_writeback(result, &attempt, cue);
            });
        }
    }

    #[cfg(windows)]
    fn current_attempt(&self, attempt: &delivery::Attempt) -> bool {
        attempt.live()
            && self.generation.get() == attempt.generation
            && !self.gate.busy()
            && self
                .source
                .snapshot()
                .is_ok_and(|s| s.revision == attempt.revision)
    }

    #[cfg(windows)]
    fn focus_changed(&self, acquired: &Cell<bool>, focused: bool) {
        if focused {
            acquired.set(true);
        } else if acquired.get()
            && (self.ticket.borrow().is_some()
                || self
                    .pending
                    .borrow()
                    .as_ref()
                    .is_some_and(|a| !a.restoring()))
        {
            trace("activation", "lost_after_acquire");
            self.revoke();
        }
    }

    #[cfg(windows)]
    fn revoke(&self) {
        self.first_focus.take();
        self.first_claimed.take();
        let armed = self.ticket.take().is_some();
        if let Some(entry) = self.pending_entry.take() {
            entry.cancel();
        }
        let _ = self.switch_pending.try_set(false);
        let _ = self.auto_pending.try_set(false);
        if let Some(attempt) = self.pending.take() {
            if !attempt.cancel() {
                trace("cancel", "already_dispatched");
                self.remember_unknown(attempt.fingerprint);
            } else {
                let _ = self.warning.try_set(Some(DraftWarning::Changed));
            }
            let _ = self.sending.try_set(false);
        } else if armed {
            let _ = self.warning.try_set(Some(DraftWarning::Changed));
        }
    }

    #[cfg(windows)]
    fn finish_writeback(
        self: &Rc<Self>,
        result: Result<(), windows::InsertError>,
        attempt: &delivery::Attempt,
        cue: Option<windows::landing::Cue>,
    ) {
        if self.generation.get() != attempt.generation || self.pending.take().is_none() {
            return;
        }
        if !self.sending.try_set(false) {
            return;
        }
        match result {
            Ok(()) => match self.source.snapshot() {
                Ok(snapshot) if snapshot.revision == attempt.revision => {
                    trace("verify", "full_range_confirmed");
                    self.verified_close(attempt.revision);
                    if let Some(cue) = cue {
                        cue.present();
                    }
                }
                Ok(_) => self.warning.set(Some(DraftWarning::PreviousInserted)),
                Err(_) => self.warning.set(Some(DraftWarning::Changed)),
            },
            Err(windows::InsertError::BeforeRestore) => {
                self.warning.set(Some(DraftWarning::Refused))
            }
            Err(windows::InsertError::FocusFailed) => {
                self.warning.set(Some(DraftWarning::RestoreFailed))
            }
            Err(windows::InsertError::NotDelivered) => {
                trace("dispatch", "rejected_prewrite");
                self.warning.set(Some(DraftWarning::InsertRefused))
            }
            Err(windows::InsertError::PlacementObserved) => {
                // The destination only proved placement. Retain the draft and
                // replay guard even though the writing surface can be dismissed.
                trace("verify", "placement_only");
                if !self.gate.busy()
                    && self
                        .source
                        .snapshot()
                        .is_ok_and(|s| s.revision == attempt.revision)
                    && let Some(body) = self.source.body_snapshot()
                {
                    // Undo must not re-arm this state. Independently typing
                    // the same characters creates a distinct Store token.
                    self.unconfirmed_drafts.update(|drafts| {
                        drafts.retained = true;
                        drafts.placed.insert(body.token);
                    });
                    self.completed.set(Some((attempt.revision, true)));
                    self.close_draft();
                } else {
                    self.remember_unknown(attempt.fingerprint);
                }
            }
            Err(windows::InsertError::Unconfirmed) => {
                trace("verify", "unconfirmed");
                self.remember_unknown(attempt.fingerprint)
            }
        }
    }

    #[cfg(windows)]
    fn remember_unknown(&self, fingerprint: [u8; 32]) {
        self.unconfirmed_drafts.update(|drafts| {
            drafts.retained = true;
            // Clear starts a different draft; Undo can still restore these exact bytes.
            drafts.fingerprints.insert(fingerprint);
        });
    }

    #[cfg(windows)]
    fn submit_edge(&self, event: &nsh_core::KeyEvent, down: bool) {
        let waiting = self.sending.get_untracked();
        self.submit_keys
            .edge(event, down, self.gate.busy(), waiting);
        if waiting && self.submit_keys.released().is_none() {
            // Also rescind a queued restore before the main thread claims it.
            self.revoke();
        }
    }

    fn bind_shortcuts(self: &Rc<Self>) {
        let options = KeyOptions {
            when: When::Always,
            over_focused: true,
            ..Default::default()
        };
        let toggle = self.clone();
        on_key_with("mod+e", options, move |_| toggle.toggle_mode());
        let copy = self.clone();
        on_key_with("mod+shift+c", options, move |_| copy.copy());
        let send = self.clone();
        let dismiss = self.clone();
        let draft_owner = Owner::current();
        // Keep the editor's own IME/Enter routing for an in-progress
        // composition and keep normal Ctrl+Enter in the internal editor.
        effect(move || {
            if !send.gate.busy() {
                let dismiss = dismiss.clone();
                on_key_with("escape", options, move |_| dismiss.close_draft());
                if !send.sending.get() && send.show_insert() {
                    let send = send.clone();
                    // Sending drops this binding. The pending insert belongs to the draft.
                    on_key_with("ctrl+enter", options, move |_| {
                        draft_owner.run(|| send.send(true))
                    });
                }
            }
        });
    }

    fn view(self: Rc<Self>) -> impl IntoElement {
        #[cfg(windows)]
        self.start_next(self.ticket.borrow().is_some());
        self.bind_shortcuts();
        #[cfg(windows)]
        {
            let draft = self.clone();
            effect(move || {
                if draft.sending.get() {
                    draft.source.track();
                    let stale = draft.pending.borrow().as_ref().is_some_and(|a| {
                        !draft
                            .source
                            .snapshot()
                            .is_ok_and(|s| s.revision == a.revision)
                    });
                    if stale || draft.gate.busy() {
                        draft.revoke()
                    }
                }
            });
        }
        let window = current_window();
        let report = self
            .opening_report
            .take()
            .or_else(|| {
                (std::env::var_os("TEXZI_TRACE_BLITZ").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                    && matches!(self.invocation.get_untracked(), Some(Invocation::Internal)))
                .then(|| "internal".to_owned())
            })
            .map(signal);
        #[cfg(windows)]
        self.active_report.set(report);
        #[cfg(windows)]
        let registration = self.opening_registration.take();
        #[cfg(windows)]
        {
            let b = self.clone();
            let generation = b.generation.get();
            effect(move || {
                let ready = b.empty_internal_draft();
                if b.generation.get() == generation {
                    b.recall_ready.set(ready);
                }
            });
        }
        #[cfg(windows)]
        let switch_source = registration
            .zip(self.opening_source.borrow().clone())
            .filter(|_| {
                matches!(
                    self.invocation.get_untracked(),
                    Some(Invocation::External(_))
                )
            });
        #[cfg(windows)]
        if let (Some(report), Some(registration)) = (report, registration) {
            let owner = Rc::downgrade(&self);
            let generation = self.generation.get();
            spawn(async move {
                for delay in [100, 400, 1100, 2400] {
                    timer(Duration::from_millis(delay)).await;
                    if owner.upgrade().is_none_or(|b| {
                        b.generation.get() != generation || b.window.borrow().is_none()
                    }) {
                        return;
                    }
                    let (sample, show) = run_on_main_thread(move || {
                        (
                            registration.draft_focus_snapshot(),
                            registration.draft_show_stage(),
                        )
                    })
                    .await
                    .unwrap_or_default();
                    if owner.upgrade().is_none_or(|b| {
                        b.generation.get() != generation || b.window.borrow().is_none()
                    }) {
                        return;
                    }
                    let bits = sample
                        .map(|(requested, foreground, input, result, first)| {
                            let first = first
                                .map(|[f, h, i]| {
                                    format!("/w{}{}{}", u8::from(f), u8::from(h), u8::from(i))
                                })
                                .unwrap_or_default();
                            format!(
                                "{}{}{}/s{}{first}",
                                u8::from(requested),
                                u8::from(foreground),
                                u8::from(input),
                                match result {
                                    Some(true) => "1",
                                    Some(false) => "0",
                                    None => "-",
                                }
                            )
                        })
                        .unwrap_or_else(|| "-".into());
                    if let Some(line) = untracked(|| report.try_get()) {
                        let _ = report.try_set(format!("{line}/k{bits}/j{}", show.unwrap_or(99)));
                    }
                }
            });
        }
        #[cfg(windows)]
        if let Some(source) = self.opening_source.take() {
            // A known foreground may have no safe insertion adapter. It still
            // gets the same normal activation request, only while unchanged.
            let source = Rc::new(RefCell::new(Some(source)));
            let blitz = self.clone();
            let draft = window.clone();
            let generation = self.generation.get();
            let requested = nsh_core::time::now();
            let deadline = requested + FIRST_PRESENT_LIMIT;
            let first = self.first_claimed.borrow().clone();
            let watch = first.clone();
            // Native first_show drains and paints before the first visible
            // report. While waiting, never reacquire a departed source.
            let early = Rc::new(Cell::new(false));
            let seen = early.clone();
            let pending = Rc::downgrade(&source);
            let owner = Rc::downgrade(&self);
            spawn(async move {
                loop {
                    timer(Duration::from_millis(20)).await;
                    let (Some(slot), Some(owner)) = (pending.upgrade(), owner.upgrade()) else {
                        return;
                    };
                    if generation != owner.generation.get() || slot.borrow().is_none() {
                        return;
                    }
                    let current = if let Some(claim) = watch.clone() {
                        // Serialize the pre-show observation with the OS request.
                        // Do not hold a borrow or the activation guard across await.
                        let Some(original) = slot.borrow().clone() else {
                            return;
                        };
                        let result = run_on_main_thread(move || {
                            claim.observe_before_show(
                                || {
                                    registration
                                        .and_then(|r| r.draft_focus_snapshot())
                                        .is_some_and(|(_, foreground, ..)| foreground)
                                },
                                || original.is_current(),
                            )
                        })
                        .await;
                        if generation != owner.generation.get() || slot.borrow().is_none() {
                            return;
                        }
                        match result {
                            Ok(None) => return, // Native guard owns the transition.
                            Ok(Some(same)) => same,
                            Err(_) => false,
                        }
                    } else if windows::active_blitz(owner.native_title.get()).is_some() {
                        seen.set(true);
                        // Actual activation may precede the engine's state report.
                        if let Some(report) = report {
                            report.update(|line| line.push_str("/native"));
                        }
                        return;
                    } else {
                        slot.borrow()
                            .as_ref()
                            .is_some_and(windows::ShortcutSource::is_current)
                    };
                    if nsh_core::time::now() >= deadline || !current {
                        slot.take();
                        owner.revoke();
                        if let Some(report) = report {
                            report.update(|line| line.push_str("/interrupted"));
                        }
                        return;
                    }
                }
            });
            effect(move || {
                let Some(state) = draft.state().filter(|s| s.visible) else {
                    return;
                };
                let Some(source) = source.take() else { return };
                let visible = nsh_core::time::now()
                    .saturating_duration_since(requested)
                    .as_millis()
                    .min(9999);
                let result = if generation != blitz.generation.get()
                    || blitz.motion.folding.get_untracked()
                {
                    "stale"
                } else if nsh_core::time::now() >= deadline {
                    "late"
                } else if first.as_ref().is_some_and(|claim| claim.stage() == 3) {
                    "changed"
                } else if state.focused {
                    "active"
                } else if let Some(claimed) = &first {
                    // An attempted OS request consumes this opening even if
                    // denied. Never issue a second request from the engine.
                    blitz.first_focus.take();
                    blitz.first_claimed.take();
                    if claimed.requested() {
                        "request"
                    } else {
                        "guard"
                    }
                } else if early.get() || !source.is_current() {
                    "changed"
                } else if !match blitz.invocation.get_untracked() {
                    Some(Invocation::External(target)) => target.has_focus(),
                    Some(
                        Invocation::NoAdapter(..)
                        | Invocation::Expired(..)
                        | Invocation::TextArea(..)
                        | Invocation::UnverifiedHost(..)
                        | Invocation::Unavailable(_),
                    ) => true,
                    _ => false,
                } {
                    "guard"
                } else if nsh_core::time::now() >= deadline {
                    "late"
                } else {
                    draft.focus();
                    "request"
                };
                if !matches!(result, "active" | "request" | "stale") {
                    blitz.revoke();
                }
                if let Some(report) = report {
                    report.update(|line| {
                        line.push_str(&format!("/v{visible}/{result}"));
                        if let Some(claim) = &first {
                            line.push_str(&format!("/p{}", claim.stage()));
                        }
                    });
                }
            });
        }
        #[cfg(windows)]
        {
            // Once the draft has acquired focus, leaving it outside our one
            // restore request invalidates the old binding even if focus returns.
            let draft = window.clone();
            let owner = self.clone();
            // First presentation can precede the activation reply. Bound this
            // handoff as well: a much later click cannot revive an old ticket.
            let acquired = Rc::new(Cell::new(false));
            let generation = self.generation.get();
            let opened = nsh_core::time::now();
            // The total cap covers presentation and focus. The second
            // deadline can only shorten it and starts at first visibility.
            let until = Rc::new(Cell::new(opened + FIRST_PRESENT_LIMIT));
            let presented = Cell::new(false);
            if self.ticket.borrow().is_some() {
                let cutoff = until.get();
                let activated = acquired.clone();
                let weak = Rc::downgrade(&self);
                spawn(async move {
                    timer(cutoff.saturating_duration_since(nsh_core::time::now())).await;
                    if !activated.get()
                        && let Some(owner) = weak.upgrade()
                        && owner.generation.get() == generation
                        && owner.ticket.borrow().is_some()
                    {
                        if owner.switch_pending.get_untracked() {
                            return;
                        }
                        trace("activation", "presentation_timeout");
                        owner.revoke();
                    }
                });
            }
            // One handoff per mounted draft. A WindowState update disposes
            // the previous effect run, including any tasks it owns.
            let draft_owner = Owner::current();
            effect(move || {
                let state = draft.state();
                let focused = state.as_ref().is_some_and(|s| s.visible && s.focused);
                if state.is_some_and(|s| s.visible)
                    && !presented.replace(true)
                    && owner.generation.get() == generation
                {
                    trace(
                        "activation",
                        if focused {
                            "visible_focused"
                        } else {
                            "visible_pending"
                        },
                    );
                    until.set(
                        until
                            .get()
                            .min(nsh_core::time::now() + Duration::from_millis(200)),
                    );
                    let weak = Rc::downgrade(&owner);
                    let active = acquired.clone();
                    let fallback = switch_source.clone();
                    let limit = until.get();
                    let handoff = async move {
                        let Some(b) = weak.upgrade() else { return };
                        let valid =
                            || b.generation.get() == generation && b.ticket.borrow().is_some();
                        if let Some((reg, source)) = fallback {
                            // A window focus event tracks loss only. Authorize the original
                            // draft input via a fresh native sample, never via that event.
                            loop {
                                if !valid() {
                                    return;
                                }
                                let state = run_on_main_thread(move || reg.draft_focus_snapshot())
                                    .await
                                    .ok()
                                    .flatten();
                                if !valid() {
                                    return;
                                }
                                if nsh_core::time::now() >= limit
                                    || b.motion.folding.get_untracked()
                                {
                                    b.revoke();
                                    return;
                                }
                                match state.map(|x| entry_decision(focused, x)) {
                                    Some(EntryDecision::Automatic) => {
                                        active.set(true);
                                        b.auto_pending.set(false);
                                        return;
                                    }
                                    Some(EntryDecision::Manual) => break,
                                    Some(EntryDecision::Lost) => {
                                        b.revoke();
                                        return;
                                    }
                                    _ => timer(Duration::from_millis(8)).await,
                                }
                            }
                            let mut last_source = std::time::Instant::now();
                            if source.is_current() {
                                b.switch_pending.set(true);
                                b.auto_pending.set(false);
                                let until = std::time::Instant::now() + Duration::from_secs(6);
                                let original = source.clone();
                                let lift = report.map(|_| {
                                    std::sync::Arc::new(
                                        [const { std::sync::atomic::AtomicU8::new(0) }; 2],
                                    )
                                });
                                let trace_lift = lift.clone();
                                let entry = run_on_main_thread(move || {
                                    reg.await_draft_entry(
                                        original.original_window(),
                                        until,
                                        move || original.is_current(),
                                        trace_lift,
                                    )
                                })
                                .await
                                .ok()
                                .flatten();
                                if let Some(entry) = entry {
                                    if b.generation.get() != generation
                                        || b.ticket.borrow().is_none()
                                    {
                                        entry.cancel();
                                        return;
                                    }
                                    b.pending_entry.replace(Some(entry.clone()));
                                    let mut diagnostic = report.zip(lift);
                                    if let Some((line, lift)) = &diagnostic {
                                        let code =
                                            lift[0].load(std::sync::atomic::Ordering::Relaxed);
                                        line.update(|v| v.push_str(&format!("/wait/z{code}")));
                                    }
                                    // Piggyback on the existing wait. No separate task or
                                    // extension of the ticket to observe late cleanup.
                                    let mut withdrawal = || {
                                        if let Some((line, lift)) = &diagnostic {
                                            let code =
                                                lift[1].load(std::sync::atomic::Ordering::Relaxed);
                                            if code != 0 {
                                                if let Some(old) = untracked(|| line.try_get()) {
                                                    let _ = line.try_set(format!("{old}/q{code}"));
                                                }
                                                diagnostic = None;
                                            }
                                        }
                                    };
                                    let reason = loop {
                                        withdrawal();
                                        if b.generation.get() != generation {
                                            entry.cancel();
                                            return;
                                        }
                                        if entry.cancelled() || b.ticket.borrow().is_none() {
                                            break entry.failure_tag();
                                        }
                                        if std::time::Instant::now() >= until {
                                            break match entry.failure_tag() {
                                                "/dnoswitch" => "/dtime-noswitch",
                                                "/dnotready" => "/dtime-notready",
                                                _ => "/dtime",
                                            };
                                        }
                                        // The foreground can move without another
                                        // WM_ACTIVATEAPP on an already-active queue.
                                        let checked = std::time::Instant::now();
                                        if !entry.switched() && source.is_current() {
                                            last_source = checked;
                                        } else {
                                            if !source.receiver_alive()
                                                || windows::active_blitz(b.native_title.get())
                                                    .is_none()
                                            {
                                                break "/dsource";
                                            }
                                            let pending = entry.clone();
                                            if run_on_main_thread(move || {
                                                reg.settle_draft(&pending, last_source)
                                            })
                                            .await
                                            .is_err()
                                            {
                                                break "/dplatform";
                                            }
                                            if b.generation.get() != generation
                                                || b.ticket.borrow().is_none()
                                            {
                                                entry.cancel();
                                                return;
                                            }
                                        }
                                        withdrawal();
                                        if entry.cancelled() {
                                            break entry.failure_tag();
                                        }
                                        match entry.entered() {
                                            Some(true) => {
                                                if !source.receiver_alive()
                                                    || windows::active_blitz(b.native_title.get())
                                                        .is_none()
                                                {
                                                    break "/dfocus";
                                                }
                                                active.set(true);
                                                b.pending_entry.take();
                                                b.switch_pending.set(false);
                                                if let Some(line) = report {
                                                    line.update(|v| {
                                                        v.push_str("/entry111");
                                                    });
                                                }
                                                return;
                                            }
                                            _ => {}
                                        }
                                        timer(Duration::from_millis(24)).await;
                                    };
                                    if let Some(line) = report
                                        && let Some(old) = untracked(|| line.try_get())
                                    {
                                        let _ = line.try_set(format!("{old}{reason}"));
                                    }
                                    entry.cancel();
                                }
                            }
                            if b.generation.get() == generation {
                                trace("activation", "visible_timeout");
                                b.revoke();
                            }
                        } else {
                            #[cfg(test)]
                            let probe = b.invocation.get_untracked();
                            timer(Duration::from_millis(200)).await;
                            #[cfg(test)]
                            if let Some(Invocation::WritebackProbe(probe)) = probe {
                                probe.wait_completions.update(|n| n + 1);
                            }
                            if !active.get() && valid() {
                                b.revoke();
                            }
                        }
                    };
                    draft_owner.run(|| {
                        spawn(handoff);
                    });
                }
                if owner.generation.get() != generation {
                    return;
                }
                if !acquired.get()
                    && focused
                    && nsh_core::time::now() >= until.get()
                    && !owner.switch_pending.get_untracked()
                {
                    trace("activation", "late_focus");
                    owner.revoke();
                }
                if focused
                    && !acquired.get()
                    && let Some(report) = report
                {
                    let elapsed = nsh_core::time::now()
                        .saturating_duration_since(opened)
                        .as_millis()
                        .min(9999);
                    report.update(|line| line.push_str(&format!("/f{elapsed}")));
                }
                owner.focus_changed(&acquired, focused);
            });
        }
        let display = computed(move || window.state().and_then(|state| state.display));
        effect(move || {
            if let Some(display) = display.get() {
                let _ = Storage::set_item(LAST_DISPLAY_KEY, display.0.to_string());
            }
        });
        let header = self.clone();
        let draft_plain = component_ref();
        let draft_rich = component_ref();
        self.draft_plain.set(Some(draft_plain));
        self.draft_rich.set(Some(draft_rich));
        let editor_ui = self.clone();
        let generation = self.editor_generation;
        let rich_mode = self.gate.rich_mode;
        let safety = self.show_safety;
        let safety_window = self.clone();
        let opening = signal(!nsh_core::element::reduce_motion());
        let footer = self.clone();
        provide_context(self.source.buffer());

        let sheet = view()
            .test_id("texzi.blitz")
            .child(crate::i18n::chrome(move || header.header()))
            .child(motion::ribbon(opening, self.sending))
            .child(when(
                move || safety_window.external() && safety.get(),
                || {
                    text(crate::i18n::text(
                        "blitz.insertPlacesThisDraftInDraftManually",
                    ))
                    .test_id("texzi.blitz.safety")
                    .px(px(12.0))
                    .py(px(6.0))
                    .text_color(move || color("muted-readable"))
                    .text_size(px(11.0))
                    .flex_shrink_0()
                },
            ))
            .child(
                view()
                    .test_id("texzi.blitz.body")
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .child(dynamic(move || {
                        generation.get();
                        if rich_mode.get() {
                            let editor = rich_editor().component_ref(&draft_rich);
                            #[cfg(windows)]
                            let editor = editor.keyboard_input_id(Some(SharedString::from(
                                BLITZ_KEYBOARD_INPUT_ID,
                            )));
                            editor
                                .editor(editor_ui.gate.session())
                                .classes(crate::app::rich_classes_with_inset(
                                    14.5,
                                    "px-4 pt-4 pb-4",
                                    false,
                                ))
                                .placeholder(crate::i18n::text("blitz.writeAThought"))
                                .application_shortcuts(vec!["mod+e".into(), "mod+shift+c".into()])
                                .auto_focus(true)
                                .editable({
                                    let sending = editor_ui.sending;
                                    let folding = editor_ui.motion.folding;
                                    move || !sending.get() && !folding.get()
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(px(0.0))
                                .into_element()
                        } else {
                            editor_ui.gate.source_mounted();
                            let sending = editor_ui.sending;
                            let folding = editor_ui.motion.folding;
                            let editor = editor().component_ref(&draft_plain);
                            #[cfg(windows)]
                            let editor = editor.keyboard_input_id(Some(SharedString::from(
                                BLITZ_KEYBOARD_INPUT_ID,
                            )));
                            editor
                                .language(Some(SharedString::from("markdown")))
                                .font_size(px(14.5))
                                .line_height(px(24.0))
                                .line_numbers(false)
                                .auto_focus(true)
                                .read_only(move || sending.get() || folding.get())
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(px(0.0))
                                .into_element()
                        }
                    })),
            )
            .child(crate::i18n::chrome(move || footer.actions(report)));
        #[cfg(windows)]
        let sheet = {
            let down = self.clone();
            let up = self.clone();
            sheet
                .on_key_down(move |event: &nsh_core::KeyEvent| down.submit_edge(event, true))
                .on_key_up(move |event: &nsh_core::KeyEvent| up.submit_edge(event, false))
        };
        self.origami_sheet(sheet, opening)
    }

    fn header(self: &Rc<Self>) -> impl IntoElement + use<> {
        let safety = self.show_safety;
        let close = self.clone();
        let title = self.clone();
        let clear = self.clone();
        let folding = self.motion.folding;
        view()
            .window_drag(true)
            .h(px(36.))
            .pl(px(12.))
            .pr(px(10.))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .border_b(px(1.))
            .border_color(|| color("seam"))
            .child(crate::origami_icons::duotone_glyph("blitz-bolt", 17.))
            .child(text(crate::i18n::text("framecontext.blitz")).text_size(px(13.)).text_color(|| color("ink-1")).app_class("font-semibold"))
            .child(view().min_w(px(0.)).flex_1().child(dynamic(move || {
                let mode = title.invocation.get();
                let caption = mode.as_ref().map(Invocation::caption).unwrap_or_default();
                let compact = matches!(mode.as_ref(), Some(Invocation::Internal))
                    && crate::i18n::current() == crate::i18n::Language::English;
                let badge = text(if compact {
                    crate::i18n::text("blitz.internalDraftShort").to_owned()
                } else {
                    caption.clone()
                })
                    .text_color(|| color("muted-readable"))
                    .text_size(px(11.5))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail);
                if mode.as_ref().is_some_and(Invocation::external) {
                    button()
                        .test_id("texzi.blitz.origin")
                        .accessibility_label(caption)
                        .accessibility_hint(crate::i18n::text("blitz.aboutSafeInsertion"))
                        .app_class("rounded hover:bg-(--pill-hover) focus-visible:ring-2 focus-visible:ring-(--iris)")
                        .on_press(move |_: &()| safety.update(|expanded| *expanded = !*expanded))
                        .child(badge)
                        .into_element()
                } else {
                    let clear = clear.clone();
                    let enabled = clear.clone();
                    let badge = if compact {
                        badge.role(nsh_core::AccessibilityRole::Text)
                            .accessible(true)
                            .label(caption.clone())
                            .tooltip(nsh_base::tooltip().child(text(caption).max_w(px(300.))))
                            .into_element()
                    } else {
                        badge.into_element()
                    };
                    view().flex_row().items_center().gap(px(4.))
                        .child(view().min_w(px(0.)).flex_1().child(badge))
                        .child(button()
                            .test_id("texzi.blitz.clear")
                            .accessibility_label(crate::i18n::text("blitz.clear"))
                            .h(px(24.)).px(px(4.)).flex_shrink_0().justify_center()
                            .app_class("rounded hover:bg-(--pill-hover) disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-(--iris)")
                            .disabled(move || !enabled.has_clearable_draft() || enabled.gate.busy())
                            .on_press(move |_: &()| clear.clear())
                            .child(text(crate::i18n::text("blitz.clear")).text_size(px(11.)).text_color(||color("ink-2"))))
                        .into_element()
                }
            })))
            .child(
                view()
                    .test_id("texzi.blitz.mode")
                    .h(px(24.))
                    .p(px(2.))
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .bg(|| color("surface-recessed"))
                    .border(px(1.))
                    .border_color(|| color("seam-strong"))
                    .rounded(px(7.))
                    .child(mode_button(self.clone(), crate::i18n::text("shell.richText"), true))
                    .child(mode_button(self.clone(), crate::i18n::text("shell.plainText"), false)),
            )
            .child(
                button()
                    .test_id(CLOSE_CONTROL_ID)
                    .accessibility_label(crate::i18n::text("blitz.closeBlitz"))
                    .w(px(24.)).h(px(24.)).flex_shrink_0()
                    .items_center().justify_center()
                    .text_color(|| color("ink-2"))
                    .disabled(move ||folding.get())
                    .app_class("rounded hover:bg-(--pill-hover) hover:text-(--ink-1) focus-visible:ring-2 focus-visible:ring-(--iris)")
                    .on_press(move |_: &()| close.close_draft())
                    .child(crate::origami_icons::glyph("close",14.)),
            )
    }

    fn actions(self: &Rc<Self>, report: Option<Signal<String>>) -> impl IntoElement + use<> {
        let copy = self.clone();
        let send = self.clone();
        let status = self.clone();
        let message = computed(move || status.footer_status());
        let tone = self.clone();
        let empty = self.clone();
        let actions = self.clone();
        #[cfg(windows)]
        let waiting = self.switch_pending;
        #[cfg(not(windows))]
        let waiting = signal(false);
        let insert = computed(move || !waiting.get() && actions.show_insert());
        let prompt = self.clone();
        let confirming = computed(move || insert.get() && prompt.needs_prompt_confirmation());
        let confirm = self.clone();
        #[cfg(windows)]
        let recover = {
            let visible = self.clone();
            let load = self.clone();
            when(
                move || {
                    visible.previous_unconfirmed.with(|items| !items.is_empty())
                        && !visible.has_draft()
                        && !visible.gate.busy()
                        && !visible.sending.get()
                        && !visible.motion.folding()
                        && !visible.switch_pending.get()
                        && !visible.auto_pending.get()
                },
                move || {
                    let load = load.clone();
                    action_button(
                        "texzi.blitz.recover",
                        crate::i18n::text("blitz.recover"),
                        || false,
                        || false,
                        move || load.recover_previous(),
                    )
                },
            )
        };
        #[cfg(not(windows))]
        let recover = ();
        view()
            .test_id("texzi.blitz.actions")
            .h(px(38.))
            .px(px(12.))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .border_t(px(1.))
            .border_color(|| color("seam"))
            .child(
                text(move || message.get())
                    .test_id("texzi.blitz.status")
                    .role(nsh_core::AccessibilityRole::Text)
                    .accessible(true)
                    .label(move || {
                        let label = message.get();
                        match &report {
                            Some(report) => format!("{label} · {}", report.get()),
                            None => label,
                        }
                    })
                    .text_color(move || color(tone.footer_ink()))
                    .text_size(px(11.5))
                    .min_w(px(0.))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .flex_1()
                    .tooltip(
                        nsh_base::tooltip().child(text(move || message.get()).max_w(px(300.))),
                    ),
            )
            .child(recover)
            .child(action_button(
                "texzi.blitz.copy",
                crate::i18n::text("blitz.copy"),
                move || {
                    !empty.has_draft()
                        || empty.gate.busy()
                        || empty.sending.get()
                        || empty.motion.folding()
                },
                move || !insert.get(),
                move || copy.copy(),
            ))
            .child(when(
                move || confirming.get(),
                move || {
                    let confirm = confirm.clone();
                    let available = confirm.clone();
                    action_button(
                        "texzi.blitz.confirm-prompt",
                        crate::i18n::text("blitz.confirmPrompt"),
                        move || !available.can_send(),
                        || true,
                        move || confirm.confirm_prompt(),
                    )
                },
            ))
            .child(when(
                move || insert.get() && !confirming.get(),
                move || {
                    let send = send.clone();
                    let availability = send.clone();
                    action_button(
                        "texzi.blitz.send",
                        crate::i18n::text("blitz.insert"),
                        move || !availability.can_send() || availability.motion.folding(),
                        || true,
                        move || send.send(false),
                    )
                },
            ))
    }

    fn footer_ink(&self) -> &'static str {
        let warning = self.draft_warning();
        #[cfg(windows)]
        if warning == Some(DraftWarning::Unknown) {
            return "error-fg";
        }
        #[cfg(windows)]
        if self.show_insert() && self.payload_issue.get().is_some() {
            return "warning-fg";
        }
        if warning.is_some_and(|message| message != DraftWarning::Unavailable) {
            return "warning-fg";
        }
        match self.feedback.get() {
            Some(Feedback::Copy(_, ClipboardWrite::Written)) => "success-fg",
            Some(Feedback::Copy(_, ClipboardWrite::Failed)) => "error-fg",
            _ => "muted-readable",
        }
    }
}

fn mode_button(blitz: Rc<Blitz>, label: &'static str, rich: bool) -> impl IntoElement {
    let active = blitz.gate.rich_mode;
    let unavailable = {
        let blitz = blitz.clone();
        move || blitz.gate.busy() || blitz.sending.get() || blitz.motion.folding()
    };
    button()
        .test_id(if rich {
            "texzi.blitz.rich"
        } else {
            "texzi.blitz.source"
        })
        .accessibility_label(label)
        .h(px(18.0))
        .px(px(7.0))
        .flex_row()
        .gap(px(4.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .border(px(1.0))
        .border_color(AdaptiveColor::TRANSPARENT)
        .selected(move || active.get() == rich)
        .disabled(unavailable.clone())
        // The animated SVG's currentColor and the label inherit one foreground.
        .text_color(move || {
            color(if active.get() == rich {
                "selected-text"
            } else {
                "ink-2"
            })
        })
        .app_class("focus-visible:outline-2 focus-visible:outline-ring")
        .hover(move |style| {
            let contrast =
                || nsh_core::element::tokens().number("workbench-high-contrast") == Some(1.0);
            style
                .text_color(move || {
                    color(if active.get() == rich {
                        "selected-text"
                    } else {
                        "ink-1"
                    })
                })
                .bg(move || {
                    color(if active.get() == rich {
                        "tab-active-bg"
                    } else if contrast() {
                        "paper"
                    } else {
                        "pill-hover"
                    })
                })
                .border_color(move || {
                    if active.get() == rich {
                        color("iris-border")
                    } else if contrast() {
                        color("ink-1")
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
        })
        .style_when(
            move || active.get() == rich,
            |style| {
                style
                    .bg(|| color("tab-active-bg"))
                    .border_color(|| color("iris-border"))
            },
        )
        .style_when(
            move || {
                active.get() == rich
                    && nsh_core::element::tokens().number("workbench-high-contrast") != Some(1.0)
            },
            |style| {
                style.shadow([nsh_core::BoxShadow {
                    offset_y: px(1.0),
                    blur: px(2.0),
                    color: nsh_core::Color(0x0000001a),
                    ..Default::default()
                }])
            },
        )
        .style_when(unavailable, |style| {
            style.opacity(0.45).cursor(nsh_core::Cursor::NotAllowed)
        })
        .on_press(move |_: &()| blitz.set_mode(rich))
        .child(crate::origami_icons::control_glyph(
            if rich { "rich-mode" } else { "source-mode" },
            12.0,
        ))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .style_when(
                    move || active.get() == rich,
                    |style| style.font_weight(FontWeight::BOLD),
                ),
        )
}

// NSH runs the previous effect cleanup (revoke + native unregister) before
// publishing the disabled state. Unrelated settings must not cycle the owner.
fn observe_shortcut(
    read: impl Fn() -> String + 'static,
    cleared: impl Fn() + 'static,
    register: impl Fn(String, Memo<String>) + 'static,
) {
    let shortcut = computed(move || read().trim().to_owned());
    effect(move || {
        let value = shortcut.get();
        if value.is_empty() {
            cleared();
        } else {
            register(value, shortcut);
        }
    });
}

fn custom_shortcut(keystroke: &str) -> bool {
    let Ok(shortcut) = Shortcut::parse(keystroke, false) else {
        return false;
    };
    // Ask NSH/Windows once for the public default. If the system claims it,
    // retry only a custom shortcut carried over from an earlier release.
    Shortcut::parse(DEFAULT_SHORTCUT, false).is_ok_and(|default| default != shortcut)
}

#[cfg(windows)]
async fn send_when_target_is_ready<F>(
    request: impl std::future::Future<Output = bool>,
    focus: impl Fn() -> windows::TargetFocus,
    insert: impl FnOnce() -> F,
) -> Result<(), windows::InsertError>
where
    F: std::future::Future<Output = Result<(), windows::InsertError>>,
{
    use nsh_core::time::now;
    let until = now() + Duration::from_millis(200);
    if !request.await {
        trace("restore", "foreground_denied");
        return Err(windows::InsertError::FocusFailed);
    }
    loop {
        let state = focus();
        let remaining = until.saturating_duration_since(now());
        if remaining.is_zero() {
            trace("restore", "focus_timeout");
            return Err(windows::InsertError::FocusFailed);
        }
        match state {
            windows::TargetFocus::Ready => {
                trace("restore", "focused");
                return insert().await;
            }
            windows::TargetFocus::Changed => {
                trace("restore", "target_changed");
                return Err(windows::InsertError::FocusFailed);
            }
            windows::TargetFocus::Waiting => timer(FOCUS_SETTLE_INTERVAL.min(remaining)).await,
        }
    }
}

fn prompt_line(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32768
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}
fn prompt_ready(
    confirmation: Option<(u64, u64)>,
    generation: u64,
    revision: u64,
    text: &str,
) -> bool {
    confirmation == Some((generation, revision)) && prompt_line(text)
}
#[test]
fn console_confirmation_is_local_to_one_opening_and_one_ordinary_line() {
    let proof = Some((2, 8));
    assert!(prompt_ready(proof, 2, 8, "nihao"));
    assert!(prompt_ready(proof, 2, 8, "你好🧭"));
    assert!(!prompt_ready(None, 2, 8, "nihao"));
    assert!(!prompt_ready(proof, 3, 8, "nihao"));
    assert!(!prompt_ready(proof, 2, 9, "nihao"));
    for unsafe_line in [
        "",
        "a\r",
        "a\n",
        "a\t",
        "a\x1b",
        "a\0",
        "a\u{85}",
        "a\u{2028}",
        "a\u{2029}",
    ] {
        assert!(!prompt_ready(proof, 2, 8, unsafe_line));
    }
}

fn action_button(
    id: &'static str,
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    primary: impl Fn() -> bool + Copy + 'static,
    action: impl Fn() + 'static,
) -> impl IntoElement {
    // The primary surface owns its ink, even in the colored icon edition.
    let art = if id == "texzi.blitz.copy" {
        "copy"
    } else {
        "check-confirm"
    };
    button()
        .test_id(id)
        .accessibility_label(label)
        .h(px(26.))
        .px(px(10.))
        .flex_shrink_0()
        .flex_row()
        .gap(px(5.))
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .text_color(move || color(if primary() { "on-primary" } else { "ink-1" }))
        .bg(move || {
            color(if primary() {
                "iris"
            } else {
                "surface-recessed"
            })
        })
        .hover(move |style| style.bg(move || color(if primary() { "iris" } else { "pill-hover" })))
        .app_class("disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-(--iris)")
        .disabled(disabled)
        .on_press(move |_: &()| action())
        .child(crate::origami_icons::control_glyph(art, 14.))
        .child(
            text(label)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .style_when(primary, |style| style.font_weight(FontWeight::BOLD)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
        ROOT_ID,
        desktop::{DesktopCommand, Display, WindowRequest},
        element::{Environment, Root},
        platform::Os,
        time::{Clock, now},
    };
    use std::time::SystemTime;

    mod live_topology;

    #[test]
    fn clearing_the_global_shortcut_releases_the_owner_before_reporting_disabled() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let events = Rc::new(RefCell::new(Vec::new()));
        let (owner, key) = nsh_core::element::create_root(|| {
            let key = signal(DEFAULT_SHORTCUT.to_owned());
            let cleared = events.clone();
            let registered = events.clone();
            observe_shortcut(
                move || key.get(),
                move || cleared.borrow_mut().push("disabled"),
                move |chord, _| {
                    assert_eq!(
                        Shortcut::parse(&chord, false).unwrap(),
                        Shortcut::parse("ctrl+meta+b", false).unwrap()
                    );
                    registered.borrow_mut().push("register");
                    let released = registered.clone();
                    cleanup(move || released.borrow_mut().push("release"));
                },
            );
            key
        });
        key.set(format!(" {DEFAULT_SHORTCUT} "));
        key.set(String::new());
        owner.dispose();
        assert_eq!(*events.borrow(), ["register", "release", "disabled"]);
    }

    #[derive(Clone, PartialEq, Props)]
    struct ModeFaceProps {
        sending: bool,
        rich: bool,
        selected: bool,
        contrast: bool,
    }

    #[component]
    fn ModeFace(props: ModeFaceProps) -> impl IntoElement {
        if props.contrast {
            crate::origami::VisualPreferences::install_spotlight_fixture()(
                Some(false),
                false,
                Some([0x000000, 0xffffff, 0xffff00, 0x000000]),
            );
            crate::origami::install(Default::default);
        }
        let blitz = Blitz::new();
        blitz.gate.rich_mode.set(props.rich == props.selected);
        blitz.sending.set(props.sending);
        mode_button(
            blitz,
            if props.rich { "富文本" } else { "纯文本" },
            props.rich,
        )
    }

    #[test]
    fn unavailable_blitz_mode_buttons_keep_the_disabled_cursor_and_opacity() {
        for rich in [true, false] {
            let mut core = Core::new(ApproxTextEngine, Size::new(px(120.0), px(48.0)));
            core.mount_root(&Root::new::<ModeFace>(move || ModeFaceProps {
                sending: true,
                rich,
                selected: rich,
                contrast: false,
            }));
            let mut items = Vec::new();
            crate::app_shell::reading_column_tests::settle_layout(&mut core, |item| {
                items.push(item)
            });
            let id = items
                .iter()
                .find_map(|item| label(item, if rich { "富文本" } else { "纯文本" }))
                .unwrap();
            let style = items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::ViewStyle { id: node, style } if *node == id => Some(style),
                    _ => None,
                })
                .unwrap();
            assert_eq!(style.cursor, nsh_core::Cursor::NotAllowed);
            assert_eq!(style.opacity, 0.45);
        }
    }

    #[test]
    fn blitz_mode_glyph_strokes_follow_label_and_contrast_hover_keeps_window_colors() {
        use nsh_core::{
            Color,
            canvas::{CanvasOp, Paint},
            tailwind::{ClassEnvironment, state::HOVERED},
        };
        let size = Size::new(px(120.0), px(48.0));
        for rich in [true, false] {
            for (selected, contrast, edition) in [
                (true, false, 1.),
                (false, false, 1.),
                (true, false, 2.),
                (false, false, 2.),
                (true, true, 2.),
                (false, true, 2.),
            ] {
                let mut core = Core::new(ApproxTextEngine, size);
                core.set_environment(Environment {
                    window: size,
                    dark: true,
                    reduce_motion: true,
                    ..Default::default()
                });
                core.set_class_environment(ClassEnvironment {
                    dark: true,
                    reduce_motion: true,
                    ..Default::default()
                });
                let mut tokens = nsh_base::tokens_of(None).unwrap();
                tokens.set_number("origami-edition", edition);
                for (name, value) in [
                    ("selected-text", 0xe9edf6ff),
                    ("ink-1", 0xf1f2f3ff),
                    ("ink-2", 0xbabccaff),
                ] {
                    tokens.set_color(name, Color(value).into());
                }
                core.set_tokens(tokens);
                core.mount_root(&Root::new::<ModeFace>(move || ModeFaceProps {
                    sending: false,
                    rich,
                    selected,
                    contrast,
                }));
                let mut button = None;
                let mut glyph = Vec::new();
                let mut label = None;
                let mut styles = std::collections::HashMap::new();
                for hover in [false, true] {
                    if hover {
                        core.set_states(button.unwrap(), HOVERED);
                    }
                    for _ in 0..4 {
                        core.run_component_tasks();
                        if let Some(batch) = core.commit() {
                            for item in batch.items {
                                match item {
                                    MountItem::ViewProps { id, props }
                                        if props.test_id.as_deref()
                                            == Some(if rich {
                                                "texzi.blitz.rich"
                                            } else {
                                                "texzi.blitz.source"
                                            }) =>
                                    {
                                        button = Some(id)
                                    }
                                    MountItem::ViewStyle { id, style } => {
                                        styles.insert(id, *style);
                                    }
                                    MountItem::Canvas { drawing, .. } => {
                                        glyph = drawing
                                            .ops
                                            .iter()
                                            .filter_map(|op| match op {
                                                CanvasOp::StrokeStyle(Paint::Color(value)) => {
                                                    Some(*value)
                                                }
                                                _ => None,
                                            })
                                            .collect()
                                    }
                                    MountItem::Text { text, .. }
                                        if text.visible_text()
                                            == if rich { "富文本" } else { "纯文本" } =>
                                    {
                                        label = Some(text.spans[0].style.color)
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    let ink = Color(match (contrast, selected, hover) {
                        (true, true, _) => 0x000000ff,
                        (true, false, _) => 0xffffffff,
                        (false, true, _) => 0xe9edf6ff,
                        (false, false, true) => 0xf1f2f3ff,
                        (false, false, false) => 0xbabccaff,
                    });
                    assert_eq!(
                        label,
                        Some(ink),
                        "rich={rich} selected={selected} contrast={contrast} hover={hover}"
                    );
                    assert!(
                        !glyph.is_empty() && glyph.iter().all(|c| *c == ink),
                        "strokes={glyph:?} expected={ink:?}"
                    );
                    if contrast && hover {
                        let style = &styles[&button.unwrap()];
                        assert_eq!(
                            style.background_color,
                            Color(if selected { 0xffff00ff } else { 0x000000ff })
                        );
                        if !selected {
                            assert_eq!(style.borders.colors, [ink; 4]);
                        }
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    const CUSTOM_SHORTCUT: &str = "ctrl+alt+f9";

    #[cfg(not(windows))]
    #[component]
    fn ShortcutHost() -> impl IntoElement {
        let blitz = Blitz::new();
        blitz.install(|| CUSTOM_SHORTCUT.to_owned());
        view()
    }

    #[cfg(not(windows))]
    #[test]
    fn a_contended_custom_global_shortcut_retries_then_keeps_the_new_owner() {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let dimensions = size(px(800.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, dimensions);
        core.set_environment(Environment {
            os: Os::Windows,
            window: dimensions,
            ..Default::default()
        });
        core.mount_root(&Root::of::<ShortcutHost>());
        let registered = registration_requests(&mut core);
        let [first] = registered.as_slice() else {
            panic!("expected the initial registration")
        };
        respond_to_registration(&mut core, *first, false);
        assert!(registration_requests(&mut core).is_empty());
        clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL - Duration::from_millis(1));
        assert!(registration_requests(&mut core).is_empty());
        clock.advance_to(now() + Duration::from_millis(1));
        let retried = registration_requests(&mut core);
        let [next] = retried.as_slice() else {
            panic!("expected one retry")
        };
        assert_ne!(*next, *first);

        respond_to_registration(&mut core, *next, true);
        assert!(registration_requests(&mut core).is_empty());
        for _ in 0..3 {
            clock.advance_to(now() + RETRY_SHORTCUT_INTERVAL);
            assert!(
                registration_requests(&mut core).is_empty(),
                "the owner must not register again"
            );
        }
        assert!(custom_shortcut(CUSTOM_SHORTCUT));
        assert!(!custom_shortcut(DEFAULT_SHORTCUT));
        assert!(!custom_shortcut("not-a-shortcut"));
    }

    #[cfg(not(windows))]
    fn registration_requests(core: &mut Core<ApproxTextEngine>) -> Vec<u32> {
        let mut requests = Vec::new();
        for _ in 0..8 {
            core.run_component_tasks();
            core.run_frame(now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Command {
                        command: Command::Desktop(command),
                        ..
                    } = item
                    {
                        if let DesktopCommand::RegisterGlobalShortcut { id, shortcut } = *command {
                            assert_eq!(shortcut, Shortcut::parse(CUSTOM_SHORTCUT, false).unwrap());
                            requests.push(id);
                        }
                    }
                }
            }
        }
        requests
    }

    #[cfg(not(windows))]
    fn respond_to_registration(core: &mut Core<ApproxTextEngine>, id: u32, available: bool) {
        assert!(core.component_event(
            ROOT_ID,
            EventKind::Menu,
            &EventPayload::Map(vec![
                ("id", PayloadValue::Number(f64::from(id))),
                ("registered", PayloadValue::Bool(available)),
            ]),
        ));
    }

    #[test]
    fn rejected_external_target_keeps_its_opening_display_without_a_writeback_ticket() {
        let display = DisplayId(42);
        let mode = Invocation::Unavailable(Some(display));
        assert_eq!(mode.display(), Some(display));
        assert!(mode.external());
        for name in ["VS Code", "Notepad", "WeChat", "ChatGPT"] {
            let window_only = Invocation::UnverifiedHost(Some(display), name);
            assert_eq!(window_only.display(), Some(display));
            assert!(window_only.external());
            assert!(window_only.caption().contains(name));
            #[cfg(windows)]
            assert!(!window_only.can_write_back());
        }
        assert_eq!(Invocation::Internal.display(), None);
        #[cfg(windows)]
        assert_eq!(nsh_platform_windows::display_for_window(0), None);
    }

    thread_local! {
        static DISPLAY_TEST_OPEN: Cell<(Option<DisplayId>, bool)> = const { Cell::new((None, true)) };
    }

    #[component]
    fn DisplayBlitzHost() -> impl IntoElement {
        let blitz = Blitz::new();
        let (saved, external) = DISPLAY_TEST_OPEN.get();
        if let Some(saved) = saved {
            Storage::set_item(LAST_DISPLAY_KEY, saved.0.to_string()).unwrap();
        } else {
            Storage::remove_item(LAST_DISPLAY_KEY);
        }
        button()
            .accessibility_label("测试闪写显示器")
            .on_press(move |_: &()| {
                if external {
                    blitz.open(Invocation::Unavailable(Some(DisplayId(42))));
                } else {
                    blitz.open_internal();
                }
            })
    }

    fn blitz_open_display(
        saved: Option<DisplayId>,
        external: bool,
    ) -> (Option<DisplayId>, Option<DisplayId>) {
        let dimensions = size(px(800.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, dimensions);
        core.set_environment(Environment {
            os: Os::Windows,
            window: dimensions,
            ..Default::default()
        });
        let primary = Bounds::new(point(px(0.0), px(0.0)), dimensions);
        let secondary = Bounds::new(point(px(800.0), px(0.0)), dimensions);
        core.set_displays(
            [
                Display::new(DisplayId(1), primary, primary, true),
                Display::new(DisplayId(42), secondary, secondary, false),
            ]
            .into(),
        );
        DISPLAY_TEST_OPEN.set((saved, external));
        core.mount_root(&Root::of::<DisplayBlitzHost>());
        let host = core.commit().expect("host mounts");
        let trigger = host
            .items
            .iter()
            .find_map(|item| label(item, "测试闪写显示器"))
            .unwrap();
        assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
        let opened = core.commit().expect("external window mounts");
        let mut opens = None;
        let mut display = None;
        let mut centers = None;
        for item in &opened.items {
            let MountItem::Command {
                id,
                command: Command::Desktop(command),
            } = item
            else {
                continue;
            };
            match command.as_ref() {
                DesktopCommand::OpenWindow(open) if open.options.id == WINDOW_ID => {
                    assert!(open.options.restore_bounds);
                    opens = Some(*id);
                    display = open.options.display;
                }
                DesktopCommand::Request(WindowRequest::Center { display }) => {
                    assert_eq!(opens, Some(*id), "center follows the restore/open command");
                    centers = *display;
                }
                _ => {}
            }
        }
        assert!(opens.is_some());
        (display, centers)
    }

    #[test]
    fn first_external_open_defaults_to_the_captured_display() {
        assert_eq!(blitz_open_display(None, true), (Some(DisplayId(42)), None));
    }

    #[test]
    fn both_entries_keep_the_saved_monitor_while_it_is_connected() {
        for external in [false, true] {
            assert_eq!(
                blitz_open_display(Some(DisplayId(1)), external),
                (Some(DisplayId(1)), None)
            );
        }
    }

    #[test]
    fn a_disconnected_saved_monitor_centers_both_entries_on_the_primary_display() {
        for external in [false, true] {
            assert_eq!(
                blitz_open_display(Some(DisplayId(12)), external),
                (Some(DisplayId(1)), Some(DisplayId(1))),
            );
        }
    }

    #[cfg(windows)]
    thread_local! {
        static INTERNAL_TEST_DRAFT: RefCell<Option<Rc<Blitz>>> = const { RefCell::new(None) };
    }

    #[component]
    fn BlitzHost() -> impl IntoElement {
        let blitz = Blitz::new();
        #[cfg(windows)]
        INTERNAL_TEST_DRAFT.with(|draft| draft.replace(Some(blitz.clone())));
        button()
            .accessibility_label("打开测试闪写")
            .on_press(move |_: &()| blitz.open_internal())
    }

    #[test]
    fn internal_blitz_opens_one_native_window_and_closes_via_its_button() {
        #[cfg(windows)]
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        #[cfg(windows)]
        let _runtime = runtime.enter();
        let dimensions = size(px(800.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, dimensions);
        core.set_environment(Environment {
            os: Os::Windows,
            window: dimensions,
            ..Default::default()
        });
        core.mount_root(&Root::of::<BlitzHost>());
        let initial = core.commit().expect("host mounts");
        let launcher = initial
            .items
            .iter()
            .find_map(|item| label(item, "打开测试闪写"))
            .unwrap();
        assert!(core.component_event(launcher, EventKind::Press, &EventPayload::None));

        let opened = core.commit().expect("new Blitz window mounts");
        let windows = opened
            .items
            .iter()
            .filter_map(|item| {
                let MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } = item
                else {
                    return None;
                };
                let DesktopCommand::OpenWindow(opened) = &**command else {
                    return None;
                };
                assert_eq!(opened.options.id, WINDOW_ID);
                assert_eq!(
                    opened.options.default_size,
                    Some(size(px(440.0), px(214.0)))
                );
                assert_eq!(
                    opened.options.attributes.min_size,
                    Some(Some(size(px(360.0), px(214.0)))),
                );
                Some(*id)
            })
            .collect::<Vec<_>>();
        let [new_window] = windows.as_slice() else {
            panic!("expected one independent window")
        };
        let new_window = *new_window;
        assert!(
            !opened
                .items
                .iter()
                .any(|item| label(item, "回填").is_some())
        );
        let close = opened
            .items
            .iter()
            .find_map(|item| label(item, "关闭闪写"))
            .unwrap();
        #[cfg(windows)]
        {
            let draft = INTERNAL_TEST_DRAFT.with(|draft| draft.take().unwrap());
            assert_blitz_document(&mut core, &draft, true, "");
            let initial_rich = keyboard_input(&opened.items, "open in default rich mode");
            let source_mode = opened
                .items
                .iter()
                .find_map(|item| label(item, "纯文本"))
                .unwrap();
            assert!(core.component_event(source_mode, EventKind::Press, &EventPayload::None));
            let switched = settle_blitz_layout(&mut core);
            let source = keyboard_input(&switched, "switch to source");
            assert_ne!(source, initial_rich);
            assert_blitz_document(&mut core, &draft, false, "");

            type_into_keyboard_input(&mut core, source, "source🙂");
            let typed = settle_blitz_layout(&mut core);
            assert_blitz_document(&mut core, &draft, false, "source🙂");
            assert_rendered_text(&typed, "source🙂");

            let rich_mode = opened
                .items
                .iter()
                .find_map(|item| label(item, "富文本"))
                .unwrap();
            assert!(core.component_event(rich_mode, EventKind::Press, &EventPayload::None));
            let switched = settle_blitz_layout(&mut core);
            let rich = keyboard_input(&switched, "switch to rich");
            assert_ne!(source, rich, "rich text has its own native input");
            assert_blitz_document(&mut core, &draft, true, "source🙂");
            assert_rendered_text(&switched, "source🙂");

            type_into_keyboard_input(&mut core, rich, "rich🙂");
            let typed = settle_blitz_layout(&mut core);
            assert_blitz_document(&mut core, &draft, true, "source🙂rich🙂");
            assert_rendered_text(&typed, "source🙂rich🙂");

            assert!(core.component_event(source_mode, EventKind::Press, &EventPayload::None));
            let switched = settle_blitz_layout(&mut core);
            let source = keyboard_input(&switched, "return to source");
            assert_ne!(source, rich);
            assert_blitz_document(&mut core, &draft, false, "source🙂rich🙂");
            assert_rendered_text(&switched, "source🙂rich🙂");
        }
        assert!(core.component_event(close, EventKind::Press, &EventPayload::None));
        let closed = core.commit().expect("window closes");
        assert!(closed.items.iter().any(|item| {
            matches!(item, MountItem::Remove { id } | MountItem::Delete { id } if *id == new_window)
        }));
    }

    #[cfg(windows)]
    fn settle_blitz_layout(core: &mut Core<ApproxTextEngine>) -> Vec<MountItem> {
        let mut items = Vec::new();
        crate::app_shell::reading_column_tests::settle_layout(core, |item| items.push(item));
        items
    }

    #[cfg(windows)]
    fn keyboard_input(items: &[MountItem], stage: &str) -> NodeId {
        let mut ids = items.iter().filter_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some(BLITZ_KEYBOARD_INPUT_ID) =>
            {
                Some(*id)
            }
            _ => None,
        });
        let id = ids
            .next()
            .unwrap_or_else(|| panic!("{stage}: missing keyboard input"));
        assert!(
            ids.all(|found| found == id),
            "{stage}: multiple keyboard inputs"
        );
        assert!(items.iter().any(|item| matches!(
            item,
            MountItem::Create { id: node, kind: nsh_core::ViewKind::Input } if *node == id
        )));
        id
    }

    #[cfg(windows)]
    fn type_into_keyboard_input(core: &mut Core<ApproxTextEngine>, input: NodeId, text: &str) {
        core.input_changed(input, text, 1);
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: text.into(),
                count: 1,
            }
        ));
    }

    #[cfg(windows)]
    fn assert_blitz_document(
        core: &mut Core<ApproxTextEngine>,
        blitz: &Rc<Blitz>,
        rich: bool,
        expected: &str,
    ) {
        let blitz = blitz.clone();
        let (actual_mode, actual) =
            crate::app_shell::reading_column_tests::inspect(core, move || {
                (blitz.gate.rich_mode.get_untracked(), blitz.draft().unwrap())
            });
        assert_eq!(actual_mode, rich, "mode for {expected:?}");
        assert_eq!(actual, expected, "draft in rich={rich}");
    }

    #[cfg(windows)]
    fn assert_rendered_text(items: &[MountItem], expected: &str) {
        assert!(
            items.iter().any(|item| matches!(
                item,
                MountItem::Text { text, .. } if text.visible_text() == expected
            )),
            "rendered editor text should be {expected:?}"
        );
    }

    fn label(item: &MountItem, wanted: &str) -> Option<NodeId> {
        match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(wanted) =>
            {
                Some(*id)
            }
            _ => None,
        }
    }

    #[cfg(windows)]
    mod writeback {
        use self::windows::InsertError;
        use super::*;
        use crate::app_shell::reading_column_tests::inspect;
        use nsh_core::keymap::{Keymap, Keystroke};
        use std::collections::HashMap;
        use std::sync::Arc;

        const DRAFT: &str = "原应用草稿😀\n第二行 &amp;";

        #[derive(Clone, Copy)]
        pub(in super::super) enum ProbeFocus {
            Waiting,
            Ready,
            Changed,
        }

        pub(in super::super) struct WritebackProbe {
            pub(in super::super) prompt: Cell<bool>,
            pub(in super::super) limit: Cell<Option<windows::InputLimit>>,
            pub(in super::super) delivery: Result<(), InsertError>,
            pub(in super::super) insertions: RefCell<Vec<String>>,
            focus_restored: bool,
            pub(in super::super) focus: Cell<ProbeFocus>,
            focus_attempts: Cell<usize>,
            pub(in super::super) wait_completions: Cell<usize>,
            pub(in super::super) write_checks: Cell<usize>,
        }

        impl WritebackProbe {
            pub(in super::super) fn restore_focus(&self) -> bool {
                self.focus_attempts.update(|attempts| attempts + 1);
                self.focus_restored
            }
        }

        thread_local! {
            static TARGET: RefCell<Option<Rc<WritebackProbe>>> = const { RefCell::new(None) };
            static BLITZ: RefCell<Option<Rc<Blitz>>> = const { RefCell::new(None) };
            static DECLINED: RefCell<Option<Invocation>> = const { RefCell::new(None) };
            static INITIAL_DRAFT: Cell<&'static str> = const { Cell::new(DRAFT) };
        }

        #[component]
        fn WritebackHost() -> impl IntoElement {
            let blitz = Blitz::new();
            let draft = INITIAL_DRAFT.replace(DRAFT);
            let snapshot = blitz.source.snapshot().unwrap();
            blitz
                .source
                .edit_scoped(
                    snapshot.revision,
                    snapshot.view_epoch,
                    vec![(0..0, draft.into())],
                    ExternalSelections {
                        ranges: vec![(0, 0)],
                        primary: 0,
                    },
                    texzi_document::InputKind::Structural,
                )
                .unwrap();
            BLITZ.with(|state| state.replace(Some(blitz.clone())));
            button()
                .accessibility_label("打开回写夹具")
                .on_press(move |_: &()| {
                    if let Some(mode) = DECLINED.with(|mode| mode.take()) {
                        blitz.open(mode);
                    } else if let Some(target) = TARGET.with(|target| target.take()) {
                        blitz.open(Invocation::WritebackProbe(target));
                    } else {
                        blitz.open_internal();
                    }
                })
        }

        struct MountedWriteback {
            core: Core<ApproxTextEngine>,
            blitz: Rc<Blitz>,
            launcher: NodeId,
            controls: HashMap<String, (NodeId, bool)>,
            input: Option<NodeId>,
            keys: Option<Arc<Keymap>>,
            window: Option<NodeId>,
            closed: usize,
            footer: Option<(NodeId, String)>,
            _runtime: tokio::runtime::Runtime,
        }

        impl MountedWriteback {
            fn new(probe: Option<Rc<WritebackProbe>>) -> Self {
                Self::with_draft(probe, DRAFT)
            }

            fn with_draft(probe: Option<Rc<WritebackProbe>>, draft: &'static str) -> Self {
                Self::with_motion(probe, draft, false)
            }
            fn with_motion(
                probe: Option<Rc<WritebackProbe>>,
                draft: &'static str,
                reduce_motion: bool,
            ) -> Self {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let dimensions = size(px(800.0), px(600.0));
                let mut core = Core::new(ApproxTextEngine, dimensions);
                core.set_task_runtime(runtime.handle().clone());
                core.set_environment(Environment {
                    os: Os::Windows,
                    window: dimensions,
                    reduce_motion,
                    clipboard_write_result: true,
                    ..Default::default()
                });
                INITIAL_DRAFT.set(draft);
                core.mount_root(&Root::of::<WritebackHost>());
                let launcher = core
                    .commit()
                    .expect("host mounts")
                    .items
                    .iter()
                    .find_map(|item| label(item, "打开回写夹具"))
                    .unwrap();
                let blitz = BLITZ.with(|state| state.take().expect("host was committed"));
                let mut mounted = Self {
                    core,
                    blitz,
                    launcher,
                    controls: HashMap::new(),
                    input: None,
                    keys: None,
                    window: None,
                    closed: 0,
                    footer: None,
                    _runtime: runtime,
                };
                mounted.open(probe);
                mounted
            }

            fn open(&mut self, probe: Option<Rc<WritebackProbe>>) -> NodeId {
                TARGET.with(|target| target.replace(probe));
                assert!(self.core.component_event(
                    self.launcher,
                    EventKind::Press,
                    &EventPayload::None
                ));
                self.pump();
                self.window.expect("the draft opens separately")
            }

            fn press(&mut self, label: &str) {
                let (id, disabled) = self.controls[label];
                assert!(!disabled, "{label} is enabled");
                assert!(
                    self.core
                        .component_event(id, EventKind::Press, &EventPayload::None)
                );
                self.pump();
            }

            fn draft_and_warning(&mut self) -> (String, Option<DraftWarning>) {
                let blitz = self.blitz.clone();
                inspect(&mut self.core, move || {
                    (blitz.draft().unwrap(), blitz.draft_warning())
                })
            }

            fn settle(&mut self) -> Vec<MountItem> {
                let items = settle_blitz_layout(&mut self.core);
                for item in &items {
                    match item {
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("texzi.blitz.status") =>
                        {
                            if self.footer.as_ref().is_none_or(|(node, _)| node != id) {
                                self.footer = Some((*id, String::new()));
                            }
                        }
                        MountItem::Text { id, text, .. } => {
                            if let Some((_, content)) =
                                self.footer.as_mut().filter(|(node, _)| *node == *id)
                            {
                                *content = text.visible_text().into_owned();
                            }
                        }
                        MountItem::Remove { id } | MountItem::Delete { id }
                            if self.footer.as_ref().is_some_and(|(node, _)| node == id) =>
                        {
                            self.footer = None;
                        }
                        _ => {}
                    }
                }
                items
            }

            fn footer(&self) -> &str {
                self.footer
                    .as_ref()
                    .expect("mounted Blitz status")
                    .1
                    .as_str()
            }

            fn pump(&mut self) {
                self.observe(|_| {});
            }

            fn observe(&mut self, mut observe: impl FnMut(&MountItem)) {
                for item in self.settle() {
                    observe(&item);
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label.as_deref()
                                && matches!(
                                    label,
                                    "关闭闪写"
                                        | "富文本"
                                        | "纯文本"
                                        | "清空"
                                        | "找回上稿"
                                        | "复制"
                                        | "回填"
                                        | "已确认普通提示符"
                                        | "继续写入"
                                )
                            {
                                self.controls.insert(
                                    label.to_owned(),
                                    (id, props.accessibility.state.disabled),
                                );
                            }
                            match props.test_id.as_deref() {
                                Some(BLITZ_KEYBOARD_INPUT_ID) => self.input = Some(id),
                                Some("texzi.blitz") => {
                                    self.controls.insert("sheet".to_owned(), (id, false));
                                }
                                _ => {}
                            }
                        }
                        MountItem::Command {
                            id,
                            command: Command::Desktop(command),
                        } if matches!(command.as_ref(), DesktopCommand::OpenWindow(open) if open.options.id == WINDOW_ID) =>
                        {
                            assert_eq!(self.window.replace(id), None);
                        }
                        MountItem::Remove { id } | MountItem::Delete { id } => {
                            if self.window == Some(id) {
                                self.window = None;
                                self.closed += 1;
                                self.controls.clear();
                                self.input = None;
                            } else {
                                self.controls.retain(|_, (control, _)| *control != id);
                                if self.input == Some(id) {
                                    self.input = None;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }

            fn ctrl_enter(&mut self, window: NodeId) -> bool {
                let stroke = Keystroke::parse_with("ctrl+enter", false).unwrap();
                let Some(binding) = self
                    .keys
                    .as_ref()
                    .and_then(|keys| keys.find_in(window, stroke, true, false).fired())
                else {
                    return false;
                };
                assert!(self.core.component_event(
                    ROOT_ID,
                    EventKind::KeyCommand,
                    &EventPayload::Value(PayloadValue::Number(binding as f64)),
                ));
                self.pump();
                true
            }
        }

        pub(super) fn probe(
            delivery: Result<(), InsertError>,
            focus_restored: bool,
        ) -> Rc<WritebackProbe> {
            Rc::new(WritebackProbe {
                prompt: Cell::new(false),
                limit: Cell::new(None),
                delivery,
                insertions: RefCell::default(),
                focus_restored,
                focus: Cell::new(ProbeFocus::Ready),
                focus_attempts: Cell::new(0),
                wait_completions: Cell::new(0),
                write_checks: Cell::new(0),
            })
        }

        #[test]
        fn window_only_evidence_does_not_offer_or_bind_insert() {
            let mut mounted = MountedWriteback::new(None);
            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || {
                blitz
                    .invocation
                    .set(Some(Invocation::UnverifiedHost(None, "Notepad")));
            });
            mounted.pump();
            let window = mounted.window.unwrap();
            let bound = mounted.ctrl_enter(window);
            assert_eq!(
                (mounted.footer(), bound),
                ("未锁定原输入框，可手动复制", false)
            );
            assert_eq!(mounted.draft_and_warning().0, DRAFT);
        }

        #[test]
        fn blitz_external_evidence_matches_the_header_and_copy_only_status_in_both_languages() {
            use super::super::probe::Evidence;
            use crate::i18n::Language::{Chinese, English};
            for language in [Chinese, English] {
                let english = language == English;
                let denied = |evidence, expired| {
                    shortcut::declined(evidence, expired, None, Some("Notepad"))
                };
                for (mode, header, status) in [
                    (
                        denied(Evidence::Unrelated, false),
                        if english {
                            "Detected Notepad window. The original input could not be verified."
                        } else {
                            "已识别 Notepad 窗口，无法确认原输入控件"
                        },
                        "blitz.unboundStatus",
                    ),
                    (
                        denied(Evidence::NoReceipt, false),
                        if english {
                            "Notepad field detected"
                        } else {
                            "已识别 Notepad 输入框"
                        },
                        "blitz.noAdapter",
                    ),
                    (
                        denied(Evidence::FocusedDocument, false),
                        if english {
                            "Text area detected"
                        } else {
                            "已检测到文本区域"
                        },
                        "blitz.textAreaStatus",
                    ),
                    (
                        denied(Evidence::NativeEdit, true),
                        if english {
                            "Previous field in Notepad"
                        } else {
                            "曾识别 Notepad 输入框"
                        },
                        "blitz.targetLost",
                    ),
                    (
                        shortcut::declined(Evidence::Timeout, false, None, None),
                        if english {
                            "Writeback target unavailable"
                        } else {
                            "回填目标不可用"
                        },
                        "blitz.unboundStatus",
                    ),
                ] {
                    let mut mounted = MountedWriteback::new(None);
                    assert_eq!(mounted.footer(), crate::i18n::text("blitz.independent"));
                    mounted.press("关闭闪写");
                    let expected = inspect(&mut mounted.core, move || {
                        nsh_core::prelude::global::<crate::i18n::Language>().set(language);
                        crate::i18n::text(status)
                    });
                    assert!(!mode.can_write_back());
                    DECLINED.with(|next| next.replace(Some(mode)));
                    assert!(mounted.core.component_event(
                        mounted.launcher,
                        EventKind::Press,
                        &EventPayload::None
                    ));
                    assert!(mounted.blitz.ticket.borrow().is_none());
                    let mut seen = [false; 4];
                    mounted.observe(|item| match item {
                        MountItem::ViewProps { props, .. } => match props.test_id.as_deref() {
                            Some("texzi.blitz.origin") => seen[0] |= label(item, header).is_some(),
                            Some("texzi.blitz.status") => {
                                seen[1] |= label(item, expected).is_some()
                            }
                            Some("texzi.blitz.copy") => {
                                seen[2] |= !props.accessibility.state.disabled
                            }
                            Some("texzi.blitz.send") => panic!("copy-only mode exposed Send"),
                            _ => {}
                        },
                        MountItem::Text { text, .. } => seen[3] |= text.visible_text() == header,
                        MountItem::Command {
                            command: Command::SetClipboard(_),
                            ..
                        } => panic!("implicit clipboard write"),
                        _ => {}
                    });
                    assert_eq!(seen, [true; 4], "{header}");
                    assert_eq!(mounted.footer(), expected);
                    assert!(!mounted.ctrl_enter(mounted.window.unwrap()));
                    assert_eq!(mounted.draft_and_warning().0, DRAFT);
                }
            }
        }

        #[test]
        fn detected_field_without_adapter_keeps_copy_only() {
            let mut mounted = MountedWriteback::new(None);
            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || {
                blitz
                    .invocation
                    .set(Some(Invocation::NoAdapter(None, None)))
            });
            mounted.pump();
            assert_eq!(mounted.footer(), crate::i18n::text("blitz.noAdapter"));
            assert!(!mounted.ctrl_enter(mounted.window.unwrap()));
            assert_eq!(mounted.draft_and_warning().0, DRAFT);
        }
        fn inject_edit(mounted: &mut MountedWriteback) {
            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || {
                let before = blitz.source.snapshot().unwrap();
                blitz
                    .source
                    .edit_scoped(
                        before.revision,
                        before.view_epoch,
                        vec![(0..0, "X".into())],
                        ExternalSelections {
                            ranges: vec![(1, 1)],
                            primary: 0,
                        },
                        texzi_document::InputKind::Structural,
                    )
                    .unwrap();
            });
        }

        #[test]
        fn late_edit_during_fold_stays_open_without_a_second_write() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let target = probe(Ok(()), true);
            let mut mounted = MountedWriteback::new(Some(target.clone()));
            let window = mounted.window.unwrap();
            assert!(mounted.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(&*target.insertions.borrow(), &[DRAFT]);
            assert!(!mounted.ctrl_enter(window));
            inject_edit(&mut mounted);
            clock.advance_to(now() + Duration::from_millis(260));
            mounted.pump();
            assert_eq!(mounted.window, Some(window));
            assert_eq!(
                mounted.draft_and_warning(),
                (format!("X{DRAFT}"), Some(DraftWarning::PreviousInserted))
            );
            assert_eq!(
                mounted.footer(),
                crate::i18n::text("blitz.previousInserted")
            );
            assert!(!mounted.ctrl_enter(window));
            assert_eq!(target.insertions.borrow().len(), 1);
        }

        #[test]
        fn reduced_motion_closes_on_verified_receipt_without_a_fold_delay() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let target = probe(Ok(()), true);
            let mut mounted = MountedWriteback::with_motion(Some(target.clone()), DRAFT, true);
            assert!(mounted.ctrl_enter(mounted.window.unwrap()));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(&*target.insertions.borrow(), &[DRAFT]);
            assert_eq!(mounted.closed, 1);
        }

        fn draft_focus(mounted: &mut MountedWriteback, focused: bool) {
            draft_state(mounted, focused, 440.);
        }

        fn draft_state(mounted: &mut MountedWriteback, focused: bool, width: f32) {
            use nsh_core::desktop::{WindowEvent, WindowMode, WindowPlacement, WindowState};
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(214.)));
            let mut state =
                WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
            state.visible = true;
            state.focused = focused;
            mounted.core.component_event(
                mounted.window.unwrap(),
                EventKind::Window,
                &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
            );
            mounted.pump();
        }

        #[test]
        fn first_visible_wait_survives_window_state_updates_without_restarting() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for resize in [false, true] {
                let target = probe(Ok(()), true);
                let mut mounted = MountedWriteback::new(Some(target.clone()));
                draft_focus(&mut mounted, false);
                clock.advance_to(now() + Duration::from_millis(120));
                mounted.pump();
                if resize {
                    draft_state(&mut mounted, false, 462.);
                }
                assert!(mounted.blitz.ticket.borrow().is_some());
                clock.advance_to(now() + Duration::from_millis(90));
                mounted.pump();
                assert!(
                    mounted.blitz.ticket.borrow().is_none(),
                    "lost first-visible deadline on resize={resize}"
                );
                assert_eq!(target.focus_attempts.get(), 0);
                assert!(target.insertions.borrow().is_empty());
            }
        }

        #[test]
        fn focus_rerun_keeps_the_wait_but_closing_the_draft_cancels_it() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for close in [false, true] {
                let target = probe(Ok(()), true);
                let mut mounted = MountedWriteback::new(Some(target.clone()));
                draft_focus(&mut mounted, false);
                clock.advance_to(now() + Duration::from_millis(75));
                draft_focus(&mut mounted, true);
                clock.advance_to(now() + Duration::from_millis(25));
                draft_focus(&mut mounted, false);
                assert!(mounted.blitz.ticket.borrow().is_none());
                if close {
                    mounted.press("关闭闪写");
                    assert_eq!(mounted.window, None);
                }
                clock.advance_to(now() + Duration::from_millis(250));
                mounted.pump();
                assert_eq!(target.wait_completions.get(), usize::from(!close));
                assert_eq!(target.focus_attempts.get(), 0);
                assert!(target.insertions.borrow().is_empty());
            }
        }

        #[test]
        fn early_window_focus_alone_cannot_release_an_external_ticket() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let target = probe(Ok(()), true);
            let mut mounted = MountedWriteback::new(Some(target.clone()));
            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || blitz.auto_pending.set(true));
            clock.advance_to(now() + Duration::from_millis(100));
            draft_focus(&mut mounted, true);
            assert!(mounted.ctrl_enter(mounted.window.unwrap()));
            mounted.pump();
            assert_eq!(target.focus_attempts.get(), 0);
            assert!(target.insertions.borrow().is_empty());
            assert!(mounted.blitz.ticket.borrow().is_some());
            draft_focus(&mut mounted, false);
            assert!(mounted.blitz.ticket.borrow().is_none());
        }

        #[test]
        fn window_focus_without_a_verified_body_handoff_cannot_send() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let target = probe(Ok(()), true);
            let mut mounted = MountedWriteback::new(Some(target.clone()));
            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || blitz.switch_pending.set(true));
            mounted.pump();
            draft_focus(&mut mounted, true);
            assert!(!mounted.footer().contains("继续写入"));
            assert!(!mounted.controls.contains_key("回填"));
            // The binding must consume Ctrl+Enter rather than let Enter
            // fall through to the editor. Check actual effects separately.
            assert!(mounted.ctrl_enter(mounted.window.unwrap()));
            clock.advance_to(now() + Duration::from_millis(20));
            mounted.pump();
            assert_eq!(target.focus_attempts.get(), 0);
            assert!(target.insertions.borrow().is_empty());
            assert!(mounted.blitz.ticket.borrow().is_some());
            assert!(mounted.blitz.pending.borrow().is_none());
            assert_eq!(mounted.draft_and_warning(), (DRAFT.into(), None));
            draft_focus(&mut mounted, false);
            assert!(mounted.blitz.ticket.borrow().is_none());
        }

        #[test]
        fn paint_before_first_visibility_does_not_spend_the_focus_window() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for (paint, focus, accepted) in [
                (296, 40, true),
                (296, 201, false),
                (1490, 30, false),
                (1501, 0, false),
            ] {
                let target = probe(Ok(()), true);
                let mut mounted = MountedWriteback::new(Some(target.clone()));
                clock.advance_to(now() + Duration::from_millis(paint));
                mounted.pump();
                draft_focus(&mut mounted, false);
                clock.advance_to(now() + Duration::from_millis(focus));
                draft_focus(&mut mounted, true);
                assert_eq!(
                    mounted.ctrl_enter(mounted.window.unwrap()),
                    accepted,
                    "paint={paint} focus={focus}"
                );
                clock.advance_to(now() + Duration::from_millis(10));
                mounted.pump();
                assert_eq!(target.insertions.borrow().len(), usize::from(accepted));
            }
        }

        #[test]
        fn only_prompt_first_activation_can_keep_the_original_ticket() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for late in [true, false] {
                let target = probe(Ok(()), true);
                let mut mounted = MountedWriteback::new(Some(target.clone()));
                draft_focus(&mut mounted, false);
                if !late {
                    draft_focus(&mut mounted, true);
                }
                clock.advance_to(now() + Duration::from_secs(1));
                mounted.pump();
                if late {
                    assert_eq!(
                        mounted.draft_and_warning(),
                        (DRAFT.into(), Some(DraftWarning::Changed))
                    );
                    draft_focus(&mut mounted, true);
                }
                let window = mounted.window.unwrap();
                assert_eq!(mounted.ctrl_enter(window), !late);
                clock.advance_to(now() + Duration::from_millis(10));
                mounted.pump();
                assert_eq!(target.insertions.borrow().len(), usize::from(!late));
            }
        }

        #[test]
        fn loss_before_restore_consumes_even_an_unchanged_empty_target_ticket() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for waiting in [false, true] {
                let target = probe(Ok(()), true);
                let mut mounted = MountedWriteback::new(Some(target.clone()));
                let window = mounted.window.unwrap();
                draft_focus(&mut mounted, false);
                draft_focus(&mut mounted, true);
                if waiting {
                    assert!(mounted.ctrl_enter(window));
                }
                draft_focus(&mut mounted, false);
                draft_focus(&mut mounted, true);
                clock.advance_to(now() + Duration::from_millis(40));
                mounted.pump();
                assert!(!mounted.ctrl_enter(window));
                assert_eq!(target.focus_attempts.get(), 0);
                assert!(target.insertions.borrow().is_empty());
                assert_eq!(
                    mounted.draft_and_warning(),
                    (DRAFT.into(), Some(DraftWarning::Changed))
                );
            }
        }

        #[test]
        fn draft_revision_change_while_waiting_prevents_dispatch_and_close() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let target = probe(Ok(()), true);
            let mut mounted = MountedWriteback::new(Some(target.clone()));
            let window = mounted.window.unwrap();
            assert!(mounted.ctrl_enter(window));
            inject_edit(&mut mounted);
            clock.advance_to(now() + Duration::from_millis(25));
            mounted.pump();
            assert_eq!((target.insertions.borrow().len(), mounted.closed), (0, 0));
            assert_eq!(mounted.draft_and_warning().0, format!("X{DRAFT}"));
        }

        #[test]
        fn external_line_limit_blocks_before_restore_then_allows_the_corrected_draft() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let target = probe(Ok(()), true);
            target.limit.set(Some(windows::InputLimit::UnicodeLine));
            let mut m = MountedWriteback::with_draft(Some(target.clone()), "你好😀\n第二行");
            let window = m.window.unwrap();
            assert_eq!(m.footer(), "仅限单行，请移除换行");
            assert!(m.controls["回填"].1);
            assert!(!m.controls["复制"].1);
            // Consume the shortcut locally. Letting it fall through can edit the draft.
            assert!(m.ctrl_enter(window));
            assert_eq!(m.draft_and_warning(), ("你好😀\n第二行".into(), None));
            assert_eq!(target.focus_attempts.get(), 0);
            assert!(target.insertions.borrow().is_empty());
            assert!(m.blitz.ticket.borrow().is_some());
            m.press("纯文本");
            let b = m.blitz.clone();
            inspect(&mut m.core, move || {
                let before = b.source.snapshot().unwrap();
                b.source
                    .edit_scoped(
                        before.revision,
                        before.view_epoch,
                        vec![("你好😀".len()..before.rope.len_bytes(), String::new())],
                        ExternalSelections {
                            ranges: vec![(0, 0)],
                            primary: 0,
                        },
                        texzi_document::InputKind::Structural,
                    )
                    .unwrap();
                // edit_scoped returns the update; the editing caller publishes it.
                b.source.notify();
            });
            m.pump();
            assert!(!m.controls["回填"].1);
            assert_eq!(m.footer(), "仅限单行 · Ctrl+Enter 回填");
            for composing in [true, false] {
                let b = m.blitz.clone();
                inspect(&mut m.core, move || b.source.set_composing(composing));
                m.pump();
                assert_eq!(m.controls["回填"].1, composing);
                if composing {
                    assert!(!m.ctrl_enter(window));
                    assert_eq!(target.focus_attempts.get(), 0);
                }
            }
            assert!(m.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(1));
            m.pump();
            clock.advance_to(now() + FOCUS_SETTLE_INTERVAL);
            m.pump();
            assert_eq!(target.focus_attempts.get(), 1);
            assert_eq!(&*target.insertions.borrow(), &["你好😀"]);
        }

        #[test]
        fn external_limits_are_accessible_and_never_revive_a_lost_ticket() {
            let target = probe(Ok(()), true);
            target.limit.set(Some(windows::InputLimit::UnicodeLine));
            let mut m = MountedWriteback::new(None);
            m.press("关闭闪写");
            inspect(&mut m.core, || {
                nsh_core::prelude::global::<crate::i18n::Language>()
                    .set(crate::i18n::Language::English)
            });
            TARGET.with(|slot| slot.replace(Some(target.clone())));
            assert!(
                m.core
                    .component_event(m.launcher, EventKind::Press, &EventPayload::None)
            );
            let mut seen = [false; 2];
            m.observe(|item| {
                if let MountItem::ViewProps { props, .. } = item {
                    match props.test_id.as_deref() {
                        Some("texzi.blitz.send") => {
                            seen[0] |= props.accessibility.state.disabled
                                && label(item, "Insert").is_some()
                        }
                        Some("texzi.blitz.status") => {
                            seen[1] |=
                                label(item, "Single line only. Remove line breaks.").is_some()
                        }
                        _ => {}
                    }
                }
            });
            assert_eq!(seen, [true, true]);
            let b = m.blitz.clone();
            inspect(&mut m.core, move || {
                b.revoke();
                b.clear();
            });
            m.pump();
            inject_edit(&mut m);
            m.pump();
            assert!(m.blitz.ticket.borrow().is_none());
            assert!(!m.ctrl_enter(m.window.unwrap()));
            assert_eq!(target.focus_attempts.get(), 0);
            assert!(target.insertions.borrow().is_empty());
        }

        #[test]
        fn multiline_needs_native_room_and_never_confirms_a_prompt() {
            for (multiline, remaining, disabled) in
                [(false, 99, true), (true, 4, true), (true, 5, false)]
            {
                let target = probe(Ok(()), true);
                target.limit.set(Some(windows::InputLimit::Standard {
                    multiline,
                    remaining,
                }));
                let mut m = MountedWriteback::with_draft(Some(target.clone()), "中\n😀");
                assert_eq!(m.controls["回填"].1, disabled);
                if disabled {
                    assert!(m.ctrl_enter(m.window.unwrap()));
                    assert!(m.blitz.ticket.borrow().is_some());
                }
                assert_eq!(target.focus_attempts.get(), 0);
                assert_eq!(m.draft_and_warning(), ("中\n😀".to_owned(), None));
            }
            let target = probe(Ok(()), true);
            target.prompt.set(true);
            let mut m = MountedWriteback::with_draft(Some(target.clone()), "a\nb");
            assert!(m.controls["已确认普通提示符"].1);
            assert!(m.ctrl_enter(m.window.unwrap()));
            assert!(!m.controls.contains_key("回填"));
            assert!(m.blitz.ticket.borrow().is_some());
            assert_eq!(target.focus_attempts.get(), 0);
        }

        #[test]
        fn ordinary_prompt_confirmation_does_not_dispatch_until_separate_ctrl_enter() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let probe = probe(Ok(()), true);
            probe.prompt.set(true);
            let mut mounted = MountedWriteback::with_draft(Some(probe.clone()), "nihao");
            let window = mounted.window.unwrap();
            assert!(!mounted.controls.contains_key("回填"));
            assert!(mounted.ctrl_enter(window));
            mounted.pump();
            assert_eq!(probe.focus_attempts.get(), 0);
            mounted.press("已确认普通提示符");
            assert_eq!(probe.focus_attempts.get(), 0);
            assert!(probe.insertions.borrow().is_empty());
            assert!(mounted.controls.contains_key("回填"));
            assert!(mounted.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            clock.advance_to(now() + FOCUS_SETTLE_INTERVAL);
            mounted.pump();
            assert_eq!(probe.focus_attempts.get(), 1);
            assert_eq!(&*probe.insertions.borrow(), &["nihao"]);
        }

        #[test]
        fn ctrl_enter_closes_after_confirmed_writeback_to_the_restored_edit() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let probe = probe(Ok(()), true);
            probe.focus.set(ProbeFocus::Waiting);
            let mut mounted = MountedWriteback::new(Some(probe.clone()));
            let window = mounted.window.unwrap();
            assert!(mounted.ctrl_enter(window));
            assert_eq!(mounted.closed, 0, "wait for the external target");
            assert!(
                !mounted.ctrl_enter(window),
                "a pending insert cannot repeat"
            );
            assert!(
                probe.insertions.borrow().is_empty(),
                "the original Edit must regain focus before an insert"
            );

            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(probe.focus_attempts.get(), 1);
            assert!(probe.insertions.borrow().is_empty());

            probe.focus.set(ProbeFocus::Ready);
            clock.advance_to(now() + FOCUS_SETTLE_INTERVAL);
            mounted.pump();
            assert_eq!(&*probe.insertions.borrow(), &[DRAFT]);
            assert_eq!(probe.focus_attempts.get(), 1);
            assert_eq!(mounted.closed, 0);
            assert!(!mounted.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(250));
            mounted.pump();
            assert_eq!(mounted.closed, 1, "confirmed insert must close the draft");
            assert!(!mounted.ctrl_enter(window));
            assert_eq!(&*probe.insertions.borrow(), &[DRAFT]);
        }

        #[test]
        fn submit_edges_reach_the_mounted_sheet_without_editing_the_document() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let mut mounted = MountedWriteback::new(Some(probe(Ok(()), true)));
            let sheet = mounted.controls["sheet"].0;
            let mut edge = |code: &'static str, kind, ctrl| {
                let mut e = nsh_core::KeyEvent::default();
                e.code = code.into();
                e.modifiers.ctrl = ctrl;
                assert!(
                    mounted
                        .core
                        .component_event(sheet, kind, &EventPayload::Key(e))
                );
            };
            edge("ControlRight", EventKind::KeyDown, true);
            edge("NumpadEnter", EventKind::KeyDown, true);
            assert!(mounted.blitz.submit_keys.begin(true));
            edge("ControlRight", EventKind::KeyUp, false);
            assert_eq!(mounted.blitz.submit_keys.released(), Some(false));
            edge("NumpadEnter", EventKind::KeyUp, false);
            assert_eq!(mounted.blitz.submit_keys.released(), Some(true));
            assert_eq!(mounted.draft_and_warning().0, DRAFT);
        }

        #[test]
        fn ctrl_enter_observes_late_focus_but_never_writes_at_or_after_deadline() {
            for (ready_ms, expected) in [(180, 1), (200, 0), (201, 0)] {
                let clock = Clock::manual(SystemTime::UNIX_EPOCH);
                let _clock = clock.enter();
                let probe = probe(Ok(()), true);
                probe.focus.set(ProbeFocus::Waiting);
                let mut mounted = MountedWriteback::new(Some(probe.clone()));
                let window = mounted.window.unwrap();
                let start = now();
                assert!(mounted.ctrl_enter(window));
                for ms in [1, 25, 49, 73, 97, 121, 145, 169] {
                    clock.advance_to(start + Duration::from_millis(ms));
                    mounted.pump();
                }
                clock.advance_to(start + Duration::from_millis(ready_ms));
                probe.focus.set(ProbeFocus::Ready);
                if ready_ms < 193 {
                    clock.advance_to(start + Duration::from_millis(193));
                }
                mounted.pump();
                assert_eq!(probe.insertions.borrow().len(), expected);
                assert_eq!(probe.focus_attempts.get(), 1);
                if expected == 0 {
                    assert_eq!(mounted.window, Some(window));
                    assert_eq!(mounted.closed, 0);
                }
            }
        }

        #[test]
        fn ctrl_enter_keeps_the_draft_when_activation_is_denied_or_focus_leaves_the_ticket() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for (request_succeeds, state) in [
                (false, ProbeFocus::Waiting),
                (true, ProbeFocus::Changed),
                (true, ProbeFocus::Waiting),
            ] {
                let probe = probe(Ok(()), request_succeeds);
                probe.focus.set(ProbeFocus::Waiting);
                let mut mounted = MountedWriteback::new(Some(probe.clone()));
                let window = mounted.window.unwrap();
                assert!(mounted.ctrl_enter(window));
                clock.advance_to(now() + Duration::from_millis(1));
                mounted.pump();
                probe.focus.set(state);
                for _ in 0..FOCUS_SETTLE_STEPS {
                    clock.advance_to(now() + FOCUS_SETTLE_INTERVAL);
                    mounted.pump();
                }

                let blitz = mounted.blitz.clone();
                let (draft, warning) = inspect(&mut mounted.core, move || {
                    (blitz.draft().unwrap(), blitz.draft_warning())
                });
                assert_eq!(draft, DRAFT);
                assert_eq!(warning, Some(DraftWarning::RestoreFailed));
                assert_eq!(mounted.footer(), crate::i18n::text("blitz.restoreFailed"));
                assert_eq!(mounted.window, Some(window));
                assert_eq!(mounted.closed, 0);
                assert_eq!(probe.focus_attempts.get(), 1);
                mounted.ctrl_enter(window);
                assert!(probe.insertions.borrow().is_empty());
                assert_eq!(probe.focus_attempts.get(), 1);
            }
        }

        #[test]
        fn ctrl_enter_keeps_the_draft_and_blocks_retries_on_refused_or_unconfirmed_writeback() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            for (error, warning_expected, key, checks) in [
                (
                    InsertError::BeforeRestore,
                    DraftWarning::Refused,
                    "blitz.notInserted",
                    0,
                ),
                (
                    InsertError::NotDelivered,
                    DraftWarning::InsertRefused,
                    "blitz.insertRefused",
                    1,
                ),
                (
                    InsertError::Unconfirmed,
                    DraftWarning::Unknown,
                    "blitz.unknownStatus",
                    1,
                ),
            ] {
                let probe = probe(Err(error), true);
                let mut mounted = MountedWriteback::new(Some(probe.clone()));
                let window = mounted.window.unwrap();
                assert!(mounted.ctrl_enter(window));
                clock.advance_to(now() + Duration::from_millis(1));
                mounted.pump();

                let blitz = mounted.blitz.clone();
                let (draft, warning) = inspect(&mut mounted.core, move || {
                    (blitz.draft().unwrap(), blitz.draft_warning())
                });
                assert_eq!(draft, DRAFT);
                assert_eq!(warning, Some(warning_expected));
                assert_eq!(mounted.footer(), crate::i18n::text(key));
                assert_eq!(probe.focus_attempts.get(), checks);
                assert_eq!(probe.write_checks.get(), checks);
                assert_eq!(mounted.window, Some(window));
                assert_eq!(mounted.closed, 0);
                assert!(!mounted.ctrl_enter(window));
                if error == InsertError::Unconfirmed {
                    mounted.press("复制");
                    assert!(mounted.core.component_event(
                        ROOT_ID,
                        EventKind::ClipboardWrite,
                        &EventPayload::Map(vec![("written", PayloadValue::Bool(true))]),
                    ));
                    mounted.pump();
                    assert_eq!(mounted.footer(), crate::i18n::text("blitz.draftCopied"));
                    clock.advance_to(now() + Duration::from_secs(4));
                    mounted.pump();
                    assert_eq!(mounted.footer(), crate::i18n::text("blitz.unknownStatus"));
                    assert!(!mounted.ctrl_enter(window));
                }
                assert_eq!(probe.write_checks.get(), checks);
                if error == InsertError::Unconfirmed {
                    assert_eq!(&*probe.insertions.borrow(), &[DRAFT]);
                } else {
                    assert!(probe.insertions.borrow().is_empty());
                }
            }
        }

        #[test]
        fn english_internal_header_keeps_the_full_accessible_explanation() {
            let mut mounted = MountedWriteback::new(None);
            let items = {
                inspect(&mut mounted.core, || {
                    nsh_core::prelude::global::<crate::i18n::Language>()
                        .set(crate::i18n::Language::English);
                });
                mounted.settle()
            };
            let id = items
                .iter()
                .find_map(|item| label(item, "Internal draft · Current document unchanged"))
                .expect("full draft description");
            assert!(
                items
                    .iter()
                    .any(|item| matches!(item, MountItem::Text { id: node, text, .. }
                if *node == id && text.visible_text() == "Internal draft"))
            );
        }

        #[test]
        fn visible_empty_recall_expires_on_edit_and_close_and_never_binds() {
            let mut mounted = MountedWriteback::new(None);
            let gate = mounted.blitz.recall_ready.clone();
            assert_eq!(gate.current(), None, "existing draft is not empty");
            mounted.press("纯文本");
            mounted.press("清空");
            let original = gate.current().expect("cleared internal draft");
            let window = mounted.window.unwrap();
            assert!(!mounted.ctrl_enter(window));
            assert!(mounted.blitz.ticket.borrow().is_none());
            assert_eq!(gate.current(), Some(original));

            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || {
                blitz.gate.shell_history(true).unwrap();
            });
            mounted.pump();
            assert_eq!(gate.current(), None);
            assert_eq!(mounted.draft_and_warning().0, DRAFT);
            mounted.press("清空");
            let cleared = gate.current().unwrap();
            assert_ne!(cleared, original, "old queued press must stay stale");
            mounted.press("关闭闪写");
            assert_eq!(gate.current(), None);
            let reopened = mounted.open(None);
            assert_ne!(gate.current().unwrap(), cleared);
            assert!(!mounted.ctrl_enter(reopened));
            assert_eq!(mounted.draft_and_warning().0, "");
            assert!(!mounted.controls.contains_key("回填"));
        }

        #[test]
        fn ctrl_enter_does_not_bind_external_writeback_in_an_internal_draft() {
            let mut mounted = MountedWriteback::new(None);
            let window = mounted.window.unwrap();
            assert!(!mounted.ctrl_enter(window));
            assert_eq!(mounted.window, Some(window));
        }

        #[test]
        fn internal_blitz_copies_exact_markdown_in_both_modes_and_reports_the_actual_result() {
            const COPY_DRAFT: &str = "# 中文笔记\n\n正文 😀 &amp;\n\n- [ ] 第一项\n- 第二项\n";
            const REJECTED_EDIT: &str = "该富文本操作不能保真往返；请在纯文本视图编辑此结构";
            let mut mounted = MountedWriteback::with_draft(None, COPY_DRAFT);

            for (switch, rich, written, readback) in [
                (None, true, true, "已复制，将替换当前剪贴板（不会代粘贴）"),
                (
                    Some("纯文本"),
                    false,
                    true,
                    "已复制，将替换当前剪贴板（不会代粘贴）",
                ),
                (
                    Some("富文本"),
                    true,
                    false,
                    "无法访问剪贴板，草稿已完整保留",
                ),
            ] {
                if let Some(mode) = switch {
                    mounted.press(mode);
                }
                let blitz = mounted.blitz.clone();
                let before = inspect(&mut mounted.core, move || {
                    blitz.gate.status.set(REJECTED_EDIT.into());
                    blitz.source.snapshot().unwrap()
                });
                mounted.pump();
                assert_blitz_document(&mut mounted.core, &mounted.blitz, rich, COPY_DRAFT);
                let (copy, disabled) = mounted.controls["复制"];
                assert!(!disabled);
                assert!(
                    mounted
                        .core
                        .component_event(copy, EventKind::Press, &EventPayload::None)
                );
                let items = mounted.settle();
                let writes = items
                    .iter()
                    .filter_map(|item| match item {
                        MountItem::Command {
                            command: Command::SetClipboard(text),
                            ..
                        } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(writes, [COPY_DRAFT]);
                assert_eq!(
                    mounted.footer(),
                    REJECTED_EDIT,
                    "pending copy in rich={rich}"
                );
                assert!(mounted.core.component_event(
                    ROOT_ID,
                    EventKind::ClipboardWrite,
                    &EventPayload::Map(vec![("written", PayloadValue::Bool(written))]),
                ));
                mounted.settle();
                assert_eq!(mounted.footer(), format!("{readback} · {REJECTED_EDIT}"));
                assert_blitz_document(&mut mounted.core, &mounted.blitz, rich, COPY_DRAFT);
                let blitz = mounted.blitz.clone();
                let after = inspect(&mut mounted.core, move || blitz.source.snapshot().unwrap());
                assert_eq!(before.revision, after.revision);
                assert_eq!(before.view_epoch, after.view_epoch);
                assert_eq!(before.selections, after.selections);
            }
        }

        #[test]
        fn formatted_blitz_copy_and_writeback_deliver_the_same_source_revision() {
            const SOURCE: &str =
                "# 中文\n\n**重点** 与 [链接](https://example.org)\n\n- 一\n- 二\n\n`let x = 3;`\n";
            for toggles in 0..=2 {
                let clock = Clock::manual(SystemTime::UNIX_EPOCH);
                let _clock = clock.enter();
                let target = probe(Ok(()), true);
                let mut mounted = MountedWriteback::with_draft(Some(target.clone()), SOURCE);
                for mode in ["纯文本", "富文本"].into_iter().take(toggles) {
                    mounted.press(mode);
                }
                assert_blitz_document(&mut mounted.core, &mounted.blitz, toggles != 1, SOURCE);
                let (copy, disabled) = mounted.controls["复制"];
                assert!(!disabled);
                assert!(
                    mounted
                        .core
                        .component_event(copy, EventKind::Press, &EventPayload::None)
                );
                let items = mounted.settle();
                let clipboard: Vec<_> = items
                    .iter()
                    .filter_map(|item| match item {
                        MountItem::Command {
                            command: Command::SetClipboard(text),
                            ..
                        } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(clipboard, [SOURCE]);
                assert!(target.insertions.borrow().is_empty());
                assert!(mounted.core.component_event(
                    ROOT_ID,
                    EventKind::ClipboardWrite,
                    &EventPayload::Map(vec![("written", PayloadValue::Bool(true))])
                ));
                mounted.settle();
                assert!(mounted.ctrl_enter(mounted.window.unwrap()));
                clock.advance_to(now() + Duration::from_millis(1));
                mounted.pump();
                assert_eq!(&*target.insertions.borrow(), &[SOURCE]);
            }
        }

        #[test]
        fn an_older_blitz_copy_reply_does_not_resolve_a_newer_request() {
            let mut mounted = MountedWriteback::new(None);
            for _ in 0..2 {
                let (copy, disabled) = mounted.controls["复制"];
                assert!(!disabled);
                assert!(
                    mounted
                        .core
                        .component_event(copy, EventKind::Press, &EventPayload::None)
                );
                let items = mounted.settle();
                assert_eq!(
                    items
                        .iter()
                        .filter(|item| matches!(item, MountItem::Command {
                    command: Command::SetClipboard(text), ..
                } if text == DRAFT))
                        .count(),
                    1
                );
                assert_eq!(mounted.footer(), "正在复制草稿…");
            }
            for (written, expected) in [
                (true, "正在复制草稿…"),
                (false, "无法访问剪贴板，草稿已完整保留"),
            ] {
                assert!(mounted.core.component_event(
                    ROOT_ID,
                    EventKind::ClipboardWrite,
                    &EventPayload::Map(vec![("written", PayloadValue::Bool(written))]),
                ));
                mounted.settle();
                assert_eq!(mounted.footer(), expected);
            }
            assert_blitz_document(&mut mounted.core, &mounted.blitz, true, DRAFT);
        }

        #[test]
        fn blitz_mode_and_copy_controls_are_disabled_during_composition() {
            let mut mounted = MountedWriteback::new(None);
            for composing in [true, false] {
                let blitz = mounted.blitz.clone();
                inspect(&mut mounted.core, move || {
                    blitz.source.set_composing(composing)
                });
                mounted.pump();
                for name in ["富文本", "纯文本", "复制"] {
                    assert_eq!(mounted.controls[name].1, composing, "{name}");
                }
            }
        }

        #[test]
        fn closing_and_reopening_does_not_retry_an_unconfirmed_blitz_draft() {
            for outcome in [InsertError::Unconfirmed, InsertError::PlacementObserved] {
                let clock = Clock::manual(SystemTime::UNIX_EPOCH);
                let _clock = clock.enter();
                let first = probe(Err(outcome), true);
                let mut mounted = MountedWriteback::new(Some(first.clone()));
                assert!(mounted.ctrl_enter(mounted.window.unwrap()));
                clock.advance_to(now() + Duration::from_millis(1));
                mounted.pump();
                assert_eq!(&*first.insertions.borrow(), &[DRAFT]);
                let (draft, warning) = mounted.draft_and_warning();
                assert_eq!(draft, DRAFT);
                assert!(warning.is_some());

                if outcome == InsertError::Unconfirmed {
                    assert!(mounted.window.is_some());
                    mounted.press("关闭闪写");
                }
                assert_eq!(mounted.window, None);
                assert_eq!(mounted.closed, 1);
                // Reopen manually to inspect the old draft first. This
                // must not discard the old text or give it a fresh permit.
                mounted.open(None);
                assert_eq!(mounted.draft_and_warning(), (DRAFT.to_owned(), warning));
                mounted.press("关闭闪写");
                let reopened = probe(Ok(()), true);
                let window = mounted.open(Some(reopened.clone()));
                mounted.ctrl_enter(window);
                clock.advance_to(now() + Duration::from_millis(1));
                mounted.pump();
                assert!(
                    reopened.insertions.borrow().is_empty(),
                    "reopening the retained draft must not dispatch it again"
                );
                assert_eq!(reopened.focus_attempts.get(), 0);
                assert_eq!(mounted.window, Some(window));
                assert_eq!(mounted.closed, 2);
                assert_eq!(mounted.draft_and_warning(), (DRAFT.to_owned(), warning));
                assert_eq!(mounted.footer(), crate::i18n::text("blitz.unknownStatus"));
                assert!(!mounted.controls.contains_key("回填"));
                assert!(!mounted.controls["复制"].1, "manual copy is available");

                assert_eq!(
                    mounted.open(None),
                    window,
                    "internal entry keeps the same window"
                );
                assert_eq!(mounted.draft_and_warning(), (DRAFT.to_owned(), warning));
                assert!(!mounted.controls.contains_key("回填"));
                assert!(!mounted.controls["复制"].1);
            }
        }

        #[test]
        fn completed_handoff_starts_empty_and_undo_preserves_the_placement_guard() {
            for result in [Ok(()), Err(InsertError::PlacementObserved)] {
                let clock = Clock::manual(SystemTime::UNIX_EPOCH);
                let _clock = clock.enter();
                let first = probe(result, true);
                let mut m = MountedWriteback::new(Some(first.clone()));
                assert!(m.ctrl_enter(m.window.unwrap()));
                for delay in [1, 250] {
                    clock.advance_to(now() + Duration::from_millis(delay));
                    m.pump();
                }
                assert_eq!(m.window, None);
                assert_eq!(&*first.insertions.borrow(), &[DRAFT]);
                let next = probe(Ok(()), true);
                let window = m.open(Some(next.clone()));
                assert_eq!(m.draft_and_warning(), (String::new(), None));
                m.ctrl_enter(window);
                m.pump();
                assert!(next.insertions.borrow().is_empty());
                m.press("纯文本");
                let b = m.blitz.clone();
                inspect(&mut m.core, move || b.gate.shell_history(true).unwrap());
                m.pump();
                assert_eq!(m.draft_and_warning().0, DRAFT);
                if result.is_err() {
                    assert_eq!(m.draft_and_warning().1, Some(DraftWarning::Unknown));
                    m.ctrl_enter(window);
                    m.pump();
                    assert!(next.insertions.borrow().is_empty());
                }
            }
        }

        #[test]
        fn placement_survives_history_churn_and_recovery_cannot_send_it() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let first = probe(Err(InsertError::PlacementObserved), true);
            let mut m = MountedWriteback::new(Some(first.clone()));
            assert!(m.ctrl_enter(m.window.unwrap()));
            for delay in [1, 250] {
                clock.advance_to(now() + Duration::from_millis(delay));
                m.pump();
            }
            let next = probe(Ok(()), true);
            let window = m.open(Some(next.clone()));
            m.press("纯文本");
            let b = m.blitz.clone();
            inspect(&mut m.core, move || {
                for _ in 0..2048 {
                    let s = b.source.snapshot().unwrap();
                    let end = s.rope.len_bytes();
                    b.source
                        .edit_scoped(
                            s.revision,
                            s.view_epoch,
                            vec![(
                                0..end,
                                if end == 0 {
                                    "新".into()
                                } else {
                                    String::new()
                                },
                            )],
                            ExternalSelections {
                                ranges: vec![(0, 0)],
                                primary: 0,
                            },
                            texzi_document::InputKind::Structural,
                        )
                        .unwrap();
                }
                b.source.notify();
                assert!(b.blocks_restart());
            });
            m.pump();
            m.press("找回上稿");
            assert_eq!(
                m.draft_and_warning(),
                (DRAFT.to_owned(), Some(DraftWarning::Unknown))
            );
            m.ctrl_enter(window);
            m.pump();
            assert!(next.insertions.borrow().is_empty());
        }

        #[test]
        fn a_fresh_ticket_can_send_a_blitz_draft_that_was_never_dispatched() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let refused = probe(Ok(()), false);
            let mut mounted = MountedWriteback::new(Some(refused.clone()));
            let window = mounted.window.unwrap();
            assert!(mounted.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(refused.focus_attempts.get(), 1);
            assert!(refused.insertions.borrow().is_empty());
            assert_eq!(
                mounted.draft_and_warning(),
                (DRAFT.to_owned(), Some(DraftWarning::RestoreFailed))
            );
            mounted.ctrl_enter(window);
            assert_eq!(
                refused.focus_attempts.get(),
                1,
                "the original ticket stays blocked"
            );

            mounted.press("关闭闪写");
            assert_eq!(mounted.closed, 1);
            let next = probe(Ok(()), true);
            let window = mounted.open(Some(next.clone()));
            assert_eq!(mounted.draft_and_warning(), (DRAFT.to_owned(), None));
            assert!(!mounted.controls["回填"].1);
            assert!(mounted.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(&*next.insertions.borrow(), &[DRAFT]);
            clock.advance_to(now() + Duration::from_millis(250));
            mounted.pump();
            assert_eq!(mounted.closed, 2);
            assert_eq!(mounted.window, None);
        }

        #[test]
        fn explicitly_clearing_an_unconfirmed_blitz_draft_allows_a_new_draft() {
            const NEW_DRAFT: &str = "全新的草稿";
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let first = probe(Err(InsertError::Unconfirmed), true);
            let mut mounted = MountedWriteback::new(Some(first.clone()));
            assert!(mounted.ctrl_enter(mounted.window.unwrap()));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(&*first.insertions.borrow(), &[DRAFT]);

            mounted.open(None);
            mounted.press("纯文本");
            mounted.press("清空");
            assert_eq!(mounted.draft_and_warning(), (String::new(), None));
            let input = mounted.input.expect("the source editor is mounted");
            type_into_keyboard_input(&mut mounted.core, input, NEW_DRAFT);
            mounted.pump();
            assert_eq!(mounted.draft_and_warning(), (NEW_DRAFT.to_owned(), None));
            mounted.press("关闭闪写");
            assert_eq!(mounted.closed, 1);

            let next = probe(Ok(()), true);
            let window = mounted.open(Some(next.clone()));
            assert!(!mounted.controls["回填"].1);
            assert!(mounted.ctrl_enter(window));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(&*next.insertions.borrow(), &[NEW_DRAFT]);
            clock.advance_to(now() + Duration::from_millis(250));
            mounted.pump();
            assert_eq!(mounted.closed, 2);
            assert_eq!(mounted.window, None);
        }

        #[test]
        fn undoing_clear_does_not_retry_the_original_uncertain_blitz_payload() {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let first = probe(Err(InsertError::Unconfirmed), true);
            let mut mounted = MountedWriteback::new(Some(first.clone()));
            assert!(mounted.ctrl_enter(mounted.window.unwrap()));
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert_eq!(&*first.insertions.borrow(), &[DRAFT]);
            let (_, warning) = mounted.draft_and_warning();
            assert!(warning.is_some());

            mounted.open(None);
            mounted.press("纯文本");
            mounted.press("清空");
            assert_eq!(mounted.draft_and_warning(), (String::new(), None));
            let blitz = mounted.blitz.clone();
            inspect(&mut mounted.core, move || {
                blitz.gate.shell_history(true).unwrap();
            });
            mounted.pump();
            assert_eq!(
                mounted.draft_and_warning().0,
                DRAFT,
                "clear remains undoable"
            );

            mounted.press("关闭闪写");
            let next = probe(Ok(()), true);
            let window = mounted.open(Some(next.clone()));
            mounted.ctrl_enter(window);
            clock.advance_to(now() + Duration::from_millis(1));
            mounted.pump();
            assert!(
                next.insertions.borrow().is_empty(),
                "undo restored the same unresolved payload, so a new ticket must not dispatch it"
            );
            assert_eq!(next.focus_attempts.get(), 0);
            assert_eq!(mounted.draft_and_warning(), (DRAFT.to_owned(), warning));
            assert!(!mounted.controls.contains_key("回填"));
            assert!(!mounted.controls["复制"].1);
            assert_eq!(mounted.window, Some(window));
        }
    }

    #[cfg(windows)]
    pub(super) use writeback::{ProbeFocus, WritebackProbe};

    #[test]
    fn closing_blitz_keeps_the_isolated_source_and_clear_undo_restores_it() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let workbench = NativeView::fixture("workbench stays here");
        let blitz = Blitz::new();
        assert!(
            !blitz.blocks_restart(),
            "an empty closed draft permits restart"
        );
        blitz.invocation.set(Some(Invocation::Internal));
        assert!(blitz.blocks_restart(), "an open window reserves its draft");
        blitz.closed();
        blitz.source.set_composing(true);
        assert!(
            blitz.blocks_restart(),
            "composition may produce unsaved text"
        );
        blitz.source.set_composing(false);
        assert!(!blitz.blocks_restart());
        let draft = "# 新标题\n\n- [ ] 草稿😀 &amp;\n";
        let snapshot = blitz.source.snapshot().unwrap();
        blitz
            .source
            .edit_scoped(
                snapshot.revision,
                snapshot.view_epoch,
                vec![(0..0, draft.into())],
                ExternalSelections {
                    ranges: vec![(0, 0)],
                    primary: 0,
                },
                texzi_document::InputKind::Structural,
            )
            .unwrap();

        blitz.invocation.set(Some(Invocation::Unavailable(None)));
        blitz.closed();
        assert_eq!(blitz.draft().unwrap(), draft);
        assert!(
            blitz.blocks_restart(),
            "a closed draft retains unsaved text"
        );
        assert_eq!(
            workbench.snapshot().unwrap().rope.to_string(),
            "workbench stays here"
        );

        blitz.toggle_mode();
        assert!(blitz.gate.rich_mode.get(), "{}", blitz.gate.status.get());
        assert_eq!(blitz.draft().unwrap(), draft);
        blitz.source.set_composing(true);
        blitz.clear();
        assert_eq!(
            blitz.draft().unwrap(),
            draft,
            "IME must retain committed source"
        );
        blitz.source.set_composing(false);
        blitz.clear();
        assert_eq!(blitz.draft().unwrap(), "");
        assert!(
            !blitz.blocks_restart(),
            "cleared closed draft permits restart"
        );
        blitz.gate.shell_history(true).unwrap();
        assert_eq!(blitz.draft().unwrap(), draft);
        assert!(
            blitz.blocks_restart(),
            "undo makes the retained draft unsaved again"
        );
        assert_eq!(
            workbench.snapshot().unwrap().rope.to_string(),
            "workbench stays here"
        );
    }
}
