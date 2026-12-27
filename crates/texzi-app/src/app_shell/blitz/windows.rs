//! Guarded native Edit and retained UIA caret delivery. No clipboard access.

mod console;
pub(super) mod landing;

use std::{
    mem::{MaybeUninit, size_of},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::Arc,
    time::{Duration, Instant},
};

use nsh_core::desktop::DisplayId;
#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use windows_sys::Win32::UI::WindowsAndMessaging::WM_GETTEXT;
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, HWND, WAIT_TIMEOUT},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
    },
    System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
        WaitForSingleObject,
    },
    UI::{
        Controls::{EM_GETLIMITTEXT, EM_GETPASSWORDCHAR, EM_GETSEL, EM_REPLACESEL},
        WindowsAndMessaging::{
            ES_LOWERCASE, ES_MULTILINE, ES_NUMBER, ES_OEMCONVERT, ES_PASSWORD, ES_READONLY,
            ES_UPPERCASE, GA_ROOT, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
            GUITHREADINFO, GWL_STYLE, GetAncestor, GetClassNameW, GetForegroundWindow,
            GetGUIThreadInfo, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
            IsWindowUnicode, IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
            SendMessageTimeoutW, SetForegroundWindow, WM_GETTEXTLENGTH, WS_DISABLED,
        },
    },
};

const TIMEOUT_MS: u32 = 180;
// A native Edit can synchronously notify its owner after inserting but
// before returning. Bound this single worker call independently of admission.
const EDIT_REPLY_MS: u32 = 600;
const SHORTCUT_READ_BUDGET: Duration = Duration::from_millis(60);

#[derive(Clone, Copy, PartialEq, Eq)]
struct WindowIdentity {
    hwnd: usize,
    thread: u32,
    pid: u32,
}

impl WindowIdentity {
    fn read(hwnd: HWND) -> Option<Self> {
        let (thread, pid) = thread_process(hwnd)?;
        Some(Self {
            hwnd: hwnd as usize,
            thread,
            pid,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FocusIdentity {
    mapped: bool,
    root: WindowIdentity,
    focus: Option<WindowIdentity>,
    caret: Option<WindowIdentity>,
    caret_rect: Option<[i32; 4]>,
}

impl FocusIdentity {
    fn receiver_state(&self, now: &Self, returning_caret: bool) -> TargetFocus {
        if now.root != self.root || now.focus != self.focus || now.mapped != self.mapped {
            return TargetFocus::Changed;
        }
        // A root-hosted edit can regain keyboard focus before Windows
        // recreates the original caret. Never freeze that gap as the
        // submission identity, or accept a different owner or position.
        if returning_caret && self.caret.is_some() {
            if now.caret.is_none() {
                return TargetFocus::Waiting;
            }
            if now.caret != self.caret || now.caret_rect != self.caret_rect {
                return TargetFocus::Changed;
            }
        }
        TargetFocus::Ready
    }

    fn read(window: HWND) -> Option<Self> {
        if foreground() != window {
            return None;
        }
        let root = WindowIdentity::read(window)?;
        // SAFETY: GetAncestor takes a borrowed window handle.
        if unsafe { GetAncestor(window, GA_ROOT) } != window {
            return None;
        }
        let (info, mapped) = console::queue(root)?;
        if info.hwndActive != window
            || info.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) != 0
        {
            return None;
        }
        let optional = |hwnd: HWND| {
            if hwnd.is_null() {
                Some(None)
            } else {
                WindowIdentity::read(hwnd).map(Some)
            }
        };
        let caret = optional(info.hwndCaret)?;
        let result = Self {
            mapped,
            root,
            focus: optional(info.hwndFocus)?,
            caret,
            caret_rect: caret.map(|_| {
                let rect = info.rcCaret;
                [rect.left, rect.top, rect.right, rect.bottom]
            }),
        };
        (foreground() == window).then_some(result)
    }
}

#[derive(Clone)]
struct ProcessIdentity {
    pid: u32,
    handle: Arc<OwnedHandle>,
    created: u64,
}

#[derive(Clone)]
pub(super) struct ShortcutSource {
    console_pid: Option<u32>,
    focus: FocusIdentity,
    processes: Vec<ProcessIdentity>,
}

impl ShortcutSource {
    pub(super) fn capture(window: usize) -> Option<Self> {
        let focus = FocusIdentity::read(window as HWND)?;
        let mut processes = Vec::<ProcessIdentity>::with_capacity(3);
        for window in [Some(focus.root), focus.focus, focus.caret]
            .into_iter()
            .flatten()
        {
            if processes.iter().any(|process| process.pid == window.pid) {
                continue;
            }
            let handle = Arc::new(pin_process(window.pid)?);
            let created = process_creation(&handle)?;
            processes.push(ProcessIdentity {
                pid: window.pid,
                handle,
                created,
            });
        }
        let console_pid = if focus.mapped {
            let provider = console::pin(processes.first()?)?;
            let pid = provider.pid;
            processes.push(provider);
            Some(pid)
        } else {
            None
        };
        let source = Self {
            focus,
            processes,
            console_pid,
        };
        (!source.focus.mapped || source.is_current()).then_some(source)
    }

    pub(super) fn original_window(&self) -> (usize, u32) {
        (self.focus.root.hwnd, self.focus.root.thread)
    }

    pub(super) fn console_pair(&self) -> Option<(usize, u32, u32)> {
        Some((self.focus.root.hwnd, self.focus.root.pid, self.console_pid?))
    }

    pub(super) fn is_current(&self) -> bool {
        console::bound(self)
            && self.processes.iter().all(|process| {
                process_alive(&process.handle)
                    && process_creation(&process.handle) == Some(process.created)
            })
            && FocusIdentity::read(self.focus.root.hwnd as HWND).as_ref() == Some(&self.focus)
    }

    pub(super) fn known_host(&self) -> Option<&'static str> {
        // A pinned foreground process tells us which host was seen, not which
        // field owns its renderer. This information never grants write access.
        let process = self
            .processes
            .iter()
            .find(|p| p.pid == self.focus.root.pid)?;
        host_label(&process_name(&process.handle)?)
    }

    // The original control is no longer foreground during the handoff.
    // Check its lifetime and ownership here, then the exact UIA leaf and
    // caret again after returning, before any delivery.
    pub(super) fn receiver_alive(&self) -> bool {
        let root = self.focus.root;
        let Some(field) = self.focus.focus else {
            return false;
        };
        // SAFETY: identity-only query on the original borrowed child.
        let parent = unsafe { GetAncestor(field.hwnd as HWND, GA_ROOT) };
        console::bound(self)
            && self
                .processes
                .iter()
                .all(|p| process_alive(&p.handle) && process_creation(&p.handle) == Some(p.created))
            && WindowIdentity::read(root.hwnd as HWND) == Some(root)
            && WindowIdentity::read(field.hwnd as HWND) == Some(field)
            && parent as usize == root.hwnd
    }

    pub(super) fn ordinary_peer(&self) -> bool {
        let medium = Some(0x2000);
        self.focus.root.pid != std::process::id() &&
        // SAFETY: the pseudo handle is borrowed.
        integrity(unsafe{GetCurrentProcess()})==medium && self.processes.iter().all(|p|integrity_of(&p.handle)==medium)
    }

    pub(super) fn owns(&self, hwnd: usize, pid: u32) -> bool {
        let root = self.focus.root;
        (root.hwnd == hwnd && root.pid == pid) || self.exact_leaf(hwnd, pid)
    }

    // Only for a host reached through the focused provider's own raw
    // ancestry. Placement and native Edit still require their exact handles.
    pub(super) fn renderer_host(&self, handle: usize, pid: u32) -> bool {
        let Some(focus) = self.focus.focus else {
            return false;
        };
        let root = self.focus.root;
        let Some(host) = WindowIdentity::read(handle as HWND) else {
            return false;
        };
        // SAFETY: non-mutating queries on borrowed handles. Reject popups,
        // sibling branches and windows whose owner or GUI thread changed.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::IsChild;
            IsWindowVisible(handle as HWND) != 0
                && renderer_branch(
                    root,
                    focus,
                    host,
                    pid,
                    GetAncestor(handle as HWND, GA_ROOT) as usize,
                    IsChild(focus.hwnd as HWND, handle as HWND) != 0,
                )
        }
    }

    pub(super) fn exact_leaf(&self, hwnd: usize, pid: u32) -> bool {
        self.focus
            .focus
            .is_some_and(|f| f.hwnd == hwnd && f.pid == pid)
    }

    // After dispatch the expected edit itself moves the native caret.
    // Only the receipt may tolerate this; it still needs the same focused
    // child and the independently checked original UIA leaf and endpoints.
    pub(super) fn same_receiver(&self) -> bool {
        self.receiver_state(false) == TargetFocus::Ready
    }

    fn receiver_state(&self, returning_caret: bool) -> TargetFocus {
        if !console::bound(self) || !self.processes.iter().all(|p| process_alive(&p.handle)) {
            return TargetFocus::Changed;
        }
        FocusIdentity::read(self.focus.root.hwnd as HWND).map_or(TargetFocus::Changed, |now| {
            self.focus.receiver_state(&now, returning_caret)
        })
    }

    fn returned(&self) -> Option<Self> {
        let fresh = Self::capture(self.focus.root.hwnd)?;
        (console::bound(self)
            && self.console_pid == fresh.console_pid
            && self.focus.root == fresh.focus.root
            && self.focus.focus == fresh.focus.focus
            && self.processes.iter().all(|p| process_alive(&p.handle)))
        .then_some(fresh)
    }
    pub(super) fn focused_handle(&self) -> Option<usize> {
        Some(self.focus.focus?.hwnd)
    }

    pub(super) fn standard_edit(&self) -> bool {
        let root = self.focus.root;
        self.focus.focus.is_some_and(|field| {
            field != root
                && verify_window(root.hwnd as HWND, field.hwnd as HWND, root.thread, root.pid)
                    == Some(EditKind::Standard)
        })
    }

    // Only the witnessed, visible Unicode RichEdit50W child is eligible.
    // A renderer proxy or a D2D implementation needs its own evidence.
    pub(super) fn rich_field(&self) -> bool {
        let root = self.focus.root;
        let Some(field) = self.focus.focus else {
            return false;
        };
        field != root
            && self.focus.caret == Some(field)
            && verify_window(root.hwnd as HWND, field.hwnd as HWND, root.thread, root.pid)
                == Some(EditKind::Rich)
            && rich50(field.hwnd as HWND)
    }

    pub(super) fn target(&self, until: Instant) -> Option<Target> {
        Target::capture(self, until.min(Instant::now() + SHORTCUT_READ_BUDGET))
    }
}

fn renderer_branch(
    root: WindowIdentity,
    focus: WindowIdentity,
    host: WindowIdentity,
    provider_pid: u32,
    actual_root: usize,
    under_focus: bool,
) -> bool {
    root == focus
        && under_focus
        && actual_root == root.hwnd
        && host.pid == provider_pid
        && host.pid == focus.pid
        && focus.pid == root.pid
        && host.thread == focus.thread
        && focus.thread == root.thread
}

#[test]
fn raw_renderer_must_descend_from_the_focused_branch_of_the_same_window() {
    let root = WindowIdentity {
        hwnd: 10,
        pid: 20,
        thread: 30,
    };
    let field = WindowIdentity { hwnd: 11, ..root };
    let renderer = WindowIdentity { hwnd: 12, ..root };
    assert!(!renderer_branch(root, field, renderer, 20, 10, true));
    let focus = root;
    {
        assert!(renderer_branch(root, focus, renderer, 20, 10, true));
        assert!(!renderer_branch(root, focus, renderer, 20, 10, false));
        assert!(!renderer_branch(root, focus, renderer, 20, 13, true));
        assert!(!renderer_branch(root, focus, renderer, 21, 10, true));
        assert!(!renderer_branch(
            root,
            focus,
            WindowIdentity {
                thread: 31,
                ..renderer
            },
            20,
            10,
            true
        ));
        assert!(!renderer_branch(
            root,
            focus,
            WindowIdentity {
                pid: 21,
                ..renderer
            },
            21,
            10,
            true
        ));
    }
}

fn host_label(stem: &str) -> Option<&'static str> {
    match stem.to_ascii_lowercase().as_str() {
        "code" | "code - insiders" => Some("VS Code"),
        "chatgpt" => Some("ChatGPT"),
        "wechat" | "weixin" => Some("WeChat"),
        "notepad" => Some("Notepad"),
        _ => None,
    }
}

pub(super) enum ObservedDelta {
    Text(String),
    Measured(String),
    Proxy(String),
}
pub(super) const MAX_RECEIPT_BYTES: usize = 32768;

/// Limits known from the original target. Passing these checks never grants
/// authority to insert; the original position and capacity are checked again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputLimit {
    UnicodeLine,
    Standard { multiline: bool, remaining: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PayloadIssue {
    LineBreak,
    Control,
    TooLong,
    Capacity,
    Unavailable,
}

impl InputLimit {
    pub(super) fn single_line(self) -> bool {
        !matches!(
            self,
            Self::Standard {
                multiline: true,
                ..
            }
        )
    }

    pub(super) fn check<'a>(
        self,
        bytes: usize,
        chunks: impl Iterator<Item = &'a str>,
    ) -> Option<PayloadIssue> {
        if bytes > MAX_RECEIPT_BYTES {
            return Some(PayloadIssue::TooLong);
        }
        let mut expanded = bytes;
        let mut units = 0usize;
        for chunk in chunks {
            for c in chunk.chars() {
                if self.single_line() && matches!(c, '\n' | '\r')
                    || self == Self::UnicodeLine && matches!(c, '\u{2028}' | '\u{2029}')
                {
                    return Some(PayloadIssue::LineBreak);
                }
                if matches!(c, '\r' | '\0') || self == Self::UnicodeLine && c.is_control() {
                    return Some(PayloadIssue::Control);
                }
                if c == '\n' {
                    expanded += 1;
                    units += 1;
                }
                units += c.len_utf16();
            }
        }
        if expanded > MAX_RECEIPT_BYTES {
            return Some(PayloadIssue::TooLong);
        }
        if let Self::Standard { remaining, .. } = self
            && units > remaining
        {
            return Some(PayloadIssue::Capacity);
        }
        None
    }
}

// Bound the CRLF-expanded UTF-8 needle separately from native UTF-16 capacity.
fn receipt_text(text: &str) -> Option<String> {
    if text.is_empty() || text.len() > MAX_RECEIPT_BYTES || text.contains(['\r', '\0']) {
        return None;
    }
    let bytes = text.len() + text.bytes().filter(|&b| b == b'\n').count();
    (bytes <= MAX_RECEIPT_BYTES).then(|| text.replace('\n', "\r\n"))
}

#[test]
fn rich_paragraph_receipts_split_native_lengths_from_logical_carets() {
    let text = "## 标题\n\n  - 列表";
    for (caret, length) in [(0, 0), (3, 5), (6, 9)] {
        let before = EditFacts {
            caret,
            length,
            capacity: 100,
            multiline: true,
        };
        let mut payload = replacement(text, before).unwrap();
        assert_eq!(payload.pop(), Some(0));
        assert_eq!(payload.len(), 15);
        let point = (caret + 13, caret + 13);
        assert!(EditKind::Rich.confirms(before, &payload, point, length + 15));
        assert!(!EditKind::Rich.confirms(before, &payload, point, length + 14));
        assert!(!EditKind::Rich.confirms(before, &payload, (caret + 15, caret + 15), length + 15));
        assert!(!EditKind::Standard.confirms(before, &payload, point, length + 15));
        assert!(
            replacement(
                text,
                EditFacts {
                    capacity: length + 14,
                    ..before
                }
            )
            .is_none()
        );
    }
}

#[test]
fn preview_matches_the_external_transport_for_unicode_and_expanded_limits() {
    let line = InputLimit::UnicodeLine;
    for text in [
        "你好😀",
        "e\u{301}👩‍💻",
        "甲\n乙",
        "甲\t乙",
        "\0",
        "\r",
        "\u{2028}",
        "\u{2029}",
        "\u{1b}",
    ] {
        assert_eq!(
            line.check(text.len(), std::iter::once(text)).is_none(),
            unicode_batch(text).is_some()
        );
    }
    let standard = |multiline, remaining| InputLimit::Standard {
        multiline,
        remaining,
    };
    let issue = |limit: InputLimit, text: &str| limit.check(text.len(), std::iter::once(text));
    assert_eq!(issue(standard(false, 3), "中😀"), None);
    assert_eq!(
        issue(standard(false, 2), "中😀"),
        Some(PayloadIssue::Capacity)
    );
    assert_eq!(
        issue(standard(false, 99), "中\n😀"),
        Some(PayloadIssue::LineBreak)
    );
    assert_eq!(
        issue(standard(true, 4), "中\n😀"),
        Some(PayloadIssue::Capacity)
    );
    assert_eq!(issue(standard(true, 5), "中\n😀"), None);
    assert_eq!(issue(standard(true, 5), "中\t😀"), None);
    for multiline in [false, true] {
        for remaining in [2, 4, 5, 99] {
            let facts = EditFacts {
                multiline,
                caret: 1,
                length: 3,
                capacity: 3 + remaining,
            };
            for text in [
                "你好",
                "中😀",
                "中\n😀",
                "a\tb",
                "e\u{301}",
                "a\r",
                "\0",
                "a\u{2028}b",
            ] {
                assert_eq!(
                    issue(standard(multiline, remaining), text).is_none(),
                    receipt_text(text).is_some() && replacement(text, facts).is_some()
                );
            }
        }
    }
    let prefix = "中".repeat(10922);
    let edit = standard(true, 32768);
    assert_eq!(
        edit.check(prefix.len() + 1, [prefix.as_str(), "\n"].into_iter()),
        None
    );
    assert_eq!(
        edit.check(prefix.len() + 2, [prefix.as_str(), "a", "\n"].into_iter()),
        Some(PayloadIssue::TooLong)
    );
    assert_eq!(issue(line, &"😀".repeat(8192)), None);
    assert_eq!(issue(line, &"😀".repeat(8193)), Some(PayloadIssue::TooLong));
}

#[test]
fn receipt_budget_checks_expanded_bytes_before_any_native_write() {
    let near = "中".repeat(10922);
    assert_eq!(near.len(), 32766);
    let exact = receipt_text(&format!("{near}\n")).unwrap();
    assert_eq!(exact.len(), 32768);
    assert!(exact.ends_with("\r\n"));
    assert!(receipt_text(&format!("{near}。")).is_none());
    assert!(receipt_text(&format!("{near}a\n")).is_none());
    assert!(receipt_text(&format!("{near}\r")).is_none());
}

#[derive(Clone)]
pub(super) struct Target {
    pub(super) token: Arc<()>,
    pub(super) receipt_stage: Option<Arc<std::sync::atomic::AtomicU8>>,
    window: usize,
    edit: usize,
    thread: u32,
    pid: u32,
    process: Arc<OwnedHandle>,
    native: Option<(EditKind, InsertionPoint)>,
    provider: Option<ShortcutSource>,
    restore_root_caret: bool,
    prompt: bool,
    integrity: u32,
    source_name: Option<Arc<str>>,
    display: Option<DisplayId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Standard,
    Rich,
}

impl EditKind {
    fn from_class(class: &[u16]) -> Option<Self> {
        let class = String::from_utf16(class).ok()?;
        if class.eq_ignore_ascii_case("Edit") {
            return Some(Self::Standard);
        }
        // Only named Unicode RichEdit implementations with the Edit message ABI.
        // A browser render HWND is not an editable control, even with a caret.
        ["RichEditD2DPT", "RichEdit50W", "RichEdit20W"]
            .iter()
            .any(|name| class.eq_ignore_ascii_case(name))
            .then_some(Self::Rich)
    }

    fn accepts_caret(self, edit: HWND, caret: HWND) -> bool {
        // D2D can draw its own caret. We still require keyboard focus on
        // that exact child and a collapsed EM_GETSEL before every dispatch.
        caret == edit || (self == Self::Rich && caret.is_null())
    }

    fn confirms(
        self,
        before: EditFacts,
        payload: &[u16],
        selection: (usize, usize),
        length: usize,
    ) -> bool {
        // RichEdit 2+ stores a paragraph mark as one CR. Its WM_GETTEXTLENGTH
        // compatibility result may still include the expanded LF.
        let units = payload.len();
        let logical = match self {
            Self::Standard => units,
            Self::Rich => units - payload.windows(2).filter(|pair| *pair == [13, 10]).count(),
        };
        let caret = before.caret + logical;
        selection == (caret, caret)
            && (length == before.length + logical || length == before.length + units)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EditFacts {
    caret: usize,
    length: usize,
    capacity: usize,
    multiline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InsertError {
    BeforeRestore,
    FocusFailed,
    NotDelivered,
    PlacementObserved,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TargetFocus {
    Waiting,
    Ready,
    Changed,
}

impl Target {
    // Only the explicit synthetic trace owns a stage cell. No coordinates,
    // identities, length or text leave the observer.
    pub(super) fn stage(&self, step: u8) {
        if let Some(stage) = &self.receipt_stage {
            use std::sync::atomic::Ordering::Relaxed;
            let _ = stage.fetch_update(Relaxed, Relaxed, |prior| (prior < 128).then_some(step));
        }
    }

    fn capture(source: &ShortcutSource, deadline: Instant) -> Option<Self> {
        let WindowIdentity { hwnd, thread, pid } = source.focus.root;
        let window = hwnd as HWND;
        if pid == std::process::id() {
            return None;
        }
        let edit = source.focus.focus?.hwnd as HWND;
        let kind = verify_window(window, edit, thread, pid)?;
        let caret = source
            .focus
            .caret
            .map_or(null_mut(), |owner| owner.hwnd as HWND);
        if !kind.accepts_caret(edit, caret) {
            return None;
        }
        let process = source
            .processes
            .iter()
            .find(|process| process.pid == pid)?
            .handle
            .clone();
        // SAFETY: GetCurrentProcess supplies a non-owning pseudo-handle.
        let integrity = integrity(unsafe { GetCurrentProcess() })?;
        if integrity_of(&process)? != integrity {
            return None;
        }
        if edit == window
            || (kind == EditKind::Rich && !source.rich_field())
            || !source.ordinary_peer()
        {
            return None;
        }
        let anchor = native_point(edit, kind, deadline)?;
        if kind == EditKind::Rich && !anchor.facts.multiline {
            return None;
        }
        Some(Self {
            token: Arc::new(()),
            receipt_stage: None,
            window: window as usize,
            edit: edit as usize,
            thread,
            pid,
            process,
            native: Some((kind, anchor)),
            provider: None,
            restore_root_caret: false,
            prompt: false,
            integrity,
            source_name: None,
            display: None,
        })
    }

    pub(super) fn at_caret(source: &ShortcutSource, prompt: bool, root_edit: bool) -> Option<Self> {
        let root = source.focus.root;
        let edit = source.focus.focus?;
        let host = source.known_host();
        if !source.ordinary_peer() || !source.is_current() || edit.pid != root.pid {
            return None;
        }
        Some(Self {
            token: Arc::new(()),
            receipt_stage: None,
            window: root.hwnd,
            edit: edit.hwnd,
            thread: root.thread,
            pid: root.pid,
            process: source
                .processes
                .iter()
                .find(|p| p.pid == root.pid)?
                .handle
                .clone(),
            native: None,
            provider: Some(source.clone()),
            restore_root_caret: root_edit
                && !prompt
                && edit == root
                && source.focus.caret == Some(root),
            prompt,
            integrity: 0x2000,
            source_name: host.map(Into::into),
            display: None,
        })
    }

    pub(super) fn on_display(mut self, display: Option<DisplayId>) -> Self {
        self.display = display;
        self
    }

    pub(super) fn input_limit(&self) -> InputLimit {
        match &self.native {
            Some((_, anchor)) => InputLimit::Standard {
                multiline: anchor.facts.multiline,
                remaining: anchor.facts.capacity.saturating_sub(anchor.facts.length),
            },
            None => InputLimit::UnicodeLine,
        }
    }

    pub(super) fn console(&self) -> bool {
        self.prompt || self.mapped_console()
    }
    fn mapped_console(&self) -> bool {
        self.provider
            .as_ref()
            .is_some_and(|s| s.console_pid.is_some())
    }

    pub(super) fn caption(&self) -> String {
        if self.console() {
            return crate::i18n::text("blitz.promptTarget").into();
        }
        self.source_name.as_deref().map_or_else(
            || crate::i18n::text("blitz.originalField").to_owned(),
            |name| crate::i18n::format("blitz.target", &[("name", &name)]),
        )
    }

    pub(super) fn display(&self) -> Option<DisplayId> {
        self.display
    }

    pub(super) fn submission_source(&self) -> Option<ShortcutSource> {
        let source = self.provider_source()?;
        if self.restore_root_caret {
            // Recheck the hotkey snapshot after the readiness poll. Keep
            // its original process pins for every subsequent current().
            return source.is_current().then(|| source.clone());
        }
        source.returned()
    }

    pub(super) fn provider_source(&self) -> Option<&ShortcutSource> {
        self.provider.as_ref()
    }

    pub(super) async fn revalidate(&self, deadline: Instant) -> bool {
        if !self.has_focus() {
            return false;
        }
        let Some(source) = ShortcutSource::capture(self.window) else {
            return false;
        };
        if !source.exact_leaf(self.edit, self.pid) {
            return false;
        }
        let fresh = super::probe::recheck(
            &source,
            deadline.min(Instant::now() + super::probe::BUDGET),
            self.token.clone(),
        )
        .await;
        fresh.is_some_and(|t| {
            t.edit == self.edit
                && t.window == self.window
                && t.thread == self.thread
                && t.pid == self.pid
                && t.native == self.native
                && source.is_current()
                && self.has_focus()
        })
    }

    pub(super) async fn confirm_delta(&self, delta: ObservedDelta) -> Result<(), InsertError> {
        self.stage(2);
        let missing = InsertError::Unconfirmed;
        if !self.has_focus() {
            return Err(missing);
        }
        let source = ShortcutSource::capture(self.window).ok_or(missing)?;
        if !source.exact_leaf(self.edit, self.pid) {
            return Err(missing);
        }
        self.stage(3);
        let receipt = super::probe::receipt(&source, self.clone(), delta).await;
        if !(if self.provider.is_some() {
            source.same_receiver()
        } else {
            source.is_current()
        }) || !self.has_focus()
        {
            self.stage(4);
            return Err(missing);
        }
        match receipt {
            super::probe::Evidence::Confirmed => Ok(()),
            super::probe::Evidence::PlacementObserved => Err(InsertError::PlacementObserved),
            _ => Err(missing),
        }
    }

    pub(super) fn rich_receipt(&self) -> bool {
        matches!(self.native, Some((EditKind::Rich, _)))
    }

    pub(super) fn native_delta(&self, expected: &str, deadline: Instant) -> bool {
        let Some((kind, anchor)) = &self.native else {
            return false;
        };
        let edit = self.edit as HWND;
        let query = |msg, w, l| {
            message_with_timeout(edit, msg, w, l, message_budget(deadline, Instant::now())?)
        };
        self.has_focus()
            && edit_facts_with(edit, query).is_some_and(|after| {
                let units: Vec<_> = expected.encode_utf16().collect();
                after.capacity == anchor.facts.capacity
                    && after.multiline == anchor.facts.multiline
                    && kind.confirms(
                        anchor.facts,
                        &units,
                        (after.caret, after.caret),
                        after.length,
                    )
            })
            && self.has_focus()
            && Instant::now() < deadline
    }

    // GetWindowTextW can synchronously consult our window thread. Finish
    // that call and all allocation before the worker re-reads the UIA leaf.
    pub(super) fn prepare_unicode(
        &self,
        origin: Origin,
        text: &str,
    ) -> Option<PreparedUnicode<'_>> {
        if self.native.is_some()
            || self.provider.is_none()
            || !is_blitz(origin.hwnd as HWND, origin.title)
            || !self.has_focus()
        {
            return None;
        }
        receipt_text(text)?;
        Some(PreparedUnicode {
            target: self,
            inputs: unicode_batch(text)?,
        })
    }

    pub(super) fn insert(
        &self,
        origin: Origin,
        text: &str,
        attempt: &super::delivery::Attempt,
        until: Instant,
    ) -> Result<ObservedDelta, InsertError> {
        let edit = self.edit as HWND;
        let not_sent = InsertError::NotDelivered;
        if !is_blitz(origin.hwnd as HWND, origin.title) || !self.has_focus() {
            return Err(not_sent);
        }
        let expected = receipt_text(text).ok_or(not_sent)?;
        let (kind, anchor) = self.native.as_ref().ok_or(not_sent)?;
        let payload = replacement(text, anchor.facts).ok_or(not_sent)?;
        let deadline = until.min(Instant::now() + Duration::from_millis(TIMEOUT_MS.into()));
        anchor.dispatch(
            native_point(edit, *kind, deadline),
            || {
                self.has_focus()
                    && super::delivery::released()
                    && Instant::now() < until
                    && attempt.begin()
            },
            // EM_REPLACESEL is a system-range message. User32 marshals its
            // terminated Unicode buffer to the identified Edit process. The
            // buffer stays live for the entire synchronous bounded dispatch.
            || {
                message_with_timeout(
                    edit,
                    EM_REPLACESEL,
                    1,
                    payload.as_ptr() as isize,
                    EDIT_REPLY_MS,
                )
            },
        )?;
        let caret = selection(edit).ok_or(InsertError::Unconfirmed)?;
        let length = message(edit, WM_GETTEXTLENGTH, 0, 0).ok_or(InsertError::Unconfirmed)?;
        if !self.has_focus()
            || !kind.confirms(anchor.facts, &payload[..payload.len() - 1], caret, length)
        {
            return Err(InsertError::Unconfirmed);
        }
        super::trace("verify", "observed_delta");
        Ok(ObservedDelta::Text(expected))
    }

    pub(super) fn request_focus(&self, origin: Origin) -> bool {
        let title = origin.title;
        let origin = origin.hwnd as HWND;
        if !self.verify_identity() || !is_blitz(origin, title) || foreground() != origin {
            return false;
        }
        // This user-initiated request is made only while this draft is in front.
        unsafe { SetForegroundWindow(self.window as HWND) != 0 }
    }

    pub(super) fn has_focus(&self) -> bool {
        self.focus_state(None) == TargetFocus::Ready
    }

    pub(super) fn focus_state(&self, origin: Option<Origin>) -> TargetFocus {
        if !self.verify_identity() {
            return TargetFocus::Changed;
        }
        let window = self.window as HWND;
        let edit = self.edit as HWND;
        let active = foreground();
        if active != window {
            return if origin.is_some_and(|o| o.hwnd == active as usize && is_blitz(active, o.title))
            {
                TargetFocus::Waiting
            } else {
                TargetFocus::Changed
            };
        }
        if self.mapped_console() {
            return if self
                .provider
                .as_ref()
                .is_some_and(ShortcutSource::same_receiver)
            {
                TargetFocus::Ready
            } else {
                TargetFocus::Changed
            };
        }
        let Some(focus) = gui_thread(self.thread) else {
            return TargetFocus::Changed;
        };
        if foreground() != window {
            return TargetFocus::Changed;
        }
        if let Some((kind, _)) = &self.native {
            if *kind == EditKind::Rich && focus.hwndCaret.is_null() && focus.hwndFocus == edit {
                return if origin.is_some() {
                    TargetFocus::Waiting
                } else {
                    TargetFocus::Changed
                };
            }
            return classify_edit_focus(*kind, window, edit, &focus, origin.is_some());
        }
        if focus.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) != 0 {
            return TargetFocus::Changed;
        }
        if focus.hwndActive != window
            || focus.hwndFocus.is_null()
            || (focus.hwndFocus == window && window != edit)
        {
            return TargetFocus::Waiting;
        }
        self.provider
            .as_ref()
            .map_or(TargetFocus::Changed, |source| {
                source.receiver_state(origin.is_some() && self.restore_root_caret)
            })
    }

    fn verify_identity(&self) -> bool {
        let Some((kind, _)) = &self.native else {
            return self.provider.as_ref().is_some_and(|s| {
                // SAFETY: both handles are only borrowed for identity checks.
                let owner = unsafe { GetAncestor(self.edit as HWND, GA_ROOT) };
                s.ordinary_peer()
                    && console::bound(s)
                    && s.processes.iter().all(|p| process_alive(&p.handle))
                    && WindowIdentity::read(self.window as HWND) == Some(s.focus.root)
                    && WindowIdentity::read(self.edit as HWND) == s.focus.focus
                    && owner == self.window as HWND
            });
        };
        process_alive(&self.process)
            && (*kind == EditKind::Standard || rich50(self.edit as HWND))
            && integrity_of(&self.process) == Some(self.integrity)
            && verify_window(
                self.window as HWND,
                self.edit as HWND,
                self.thread,
                self.pid,
            ) == Some(*kind)
    }
}

// Borrow the exact request's receiver; never keep a prepared batch on a ticket.
pub(super) struct PreparedUnicode<'a> {
    target: &'a Target,
    inputs: Vec<windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT>,
}

impl PreparedUnicode<'_> {
    pub(super) fn dispatch(
        self,
        attempt: &super::delivery::Attempt,
        until: Instant,
        same_leaf: impl FnOnce() -> bool,
    ) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, SendInput};
        claim_batch(
            attempt,
            until,
            same_leaf,
            || super::delivery::released() && self.target.has_focus(),
            || {
                // SAFETY: no intermediate logging or waits after the one claim.
                // A short send consumes the claim too; submit reports it as uncertain.
                let sent = unsafe {
                    SendInput(
                        self.inputs.len() as u32,
                        self.inputs.as_ptr(),
                        size_of::<INPUT>() as i32,
                    )
                };
                sent as usize == self.inputs.len()
            },
        )
    }
}

fn claim_batch(
    attempt: &super::delivery::Attempt,
    until: Instant,
    same_leaf: impl FnOnce() -> bool,
    ready: impl FnOnce() -> bool,
    send: impl FnOnce() -> bool,
) -> bool {
    same_leaf() && ready() && Instant::now() < until && attempt.begin() && send()
}

#[test]
fn prepared_packets_cannot_outlive_the_leaf_deadline_or_permit() {
    use super::delivery::{Attempt, Permit};
    use std::cell::Cell;
    let start = || {
        let attempt = Attempt::new(Permit { generation: 1 }, 1, [0; 32]);
        assert!(attempt.start_restore());
        attempt
    };
    let leaf = Cell::new(1);
    let until = Instant::now() + Duration::from_secs(2);
    let attempt = start();
    let original = leaf.get();
    let batch = unicode_batch("你好").unwrap();
    assert_eq!(batch.len(), 4);
    leaf.set(2); // Same native host, different UIA input after preparation.
    let yes = || true;
    let never = || panic!("refused batch reached delivery");
    let same = || leaf.get() == original;
    assert!(!claim_batch(&attempt, until, same, never, never));
    assert!(attempt.live());
    assert!(!claim_batch(&attempt, until, yes, || false, never));
    assert!(!claim_batch(&attempt, Instant::now(), yes, yes, never));
    assert!(attempt.cancel());
    assert!(!claim_batch(&attempt, until, yes, yes, never));

    let partial = start();
    let sent = Cell::new(0);
    let short_send = || {
        sent.set(sent.get() + 1);
        false
    };
    assert!(!claim_batch(&partial, until, yes, yes, short_send));
    assert_eq!(sent.get(), 1);
    assert!(!partial.cancel());
    assert!(!claim_batch(&partial, until, yes, yes, never));
}

fn unicode_batch(
    text: &str,
) -> Option<Vec<windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT>> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    if text.is_empty()
        || text.len() > MAX_RECEIPT_BYTES
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    Some(
        text.encode_utf16()
            .flat_map(|unit| {
                [0, KEYEVENTF_KEYUP].map(|flag| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | flag,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                })
            })
            .collect(),
    )
}

#[test]
fn provider_batch_contains_only_paired_unicode_and_no_shortcuts() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    for refused in [
        "", "\r", "a\nb", "\t", "\0", "\u{1b}", "\u{2028}", "\u{2029}",
    ] {
        assert!(unicode_batch(refused).is_none());
    }
    let draft = "nihao你好🧭";
    let packets = unicode_batch(draft).unwrap();
    assert_eq!(packets.len(), draft.encode_utf16().count() * 2);
    for (pair, unit) in packets.chunks_exact(2).zip(draft.encode_utf16()) {
        for (p, flag) in pair.iter().zip([0, KEYEVENTF_KEYUP]) {
            assert_eq!(p.r#type, INPUT_KEYBOARD);
            // SAFETY: checked keyboard variant above.
            let key = unsafe { p.Anonymous.ki };
            assert_eq!(
                (key.wVk, key.wScan, key.dwFlags),
                (0, unit, KEYEVENTF_UNICODE | flag)
            );
        }
    }
}

fn classify_edit_focus(
    kind: EditKind,
    window: HWND,
    edit: HWND,
    focus: &GUITHREADINFO,
    returning: bool,
) -> TargetFocus {
    if focus.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) != 0
        || (!focus.hwndCaret.is_null() && focus.hwndCaret != edit)
    {
        return TargetFocus::Changed;
    }
    // The window may receive WM_SETFOCUS before it restores its Edit child.
    if returning
        && focus.hwndActive == window
        && focus.hwndFocus == window
        // During WM_SETFOCUS the original Edit may already own the caret.
        // Keep waiting for the child itself; this state never authorizes a send.
        && (focus.hwndCaret.is_null() || (kind == EditKind::Standard && focus.hwndCaret == edit))
    {
        return TargetFocus::Waiting;
    }
    if !focus.hwndFocus.is_null() && focus.hwndFocus != edit {
        return TargetFocus::Changed;
    }
    if focus.hwndActive == window
        && focus.hwndFocus == edit
        && kind.accepts_caret(edit, focus.hwndCaret)
    {
        TargetFocus::Ready
    } else {
        TargetFocus::Waiting
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Origin {
    hwnd: usize,
    title: &'static str,
}

impl Origin {
    pub(super) fn handle(self) -> usize {
        self.hwnd
    }
    pub(super) fn activate_workbench(self, hwnd: usize) -> bool {
        // SAFETY: a live attached input supplied this process's main window.
        active_blitz(self.title) == Some(self) && unsafe { SetForegroundWindow(hwnd as HWND) != 0 }
    }
}
pub(super) fn active_blitz(title: &'static str) -> Option<Origin> {
    let window = foreground();
    is_blitz(window, title).then_some(Origin {
        hwnd: window as usize,
        title,
    })
}

fn is_blitz(window: HWND, expected: &str) -> bool {
    if thread_process(window).is_none_or(|(_, pid)| pid != std::process::id()) {
        return false;
    }
    let mut title = [0u16; 16];
    // SAFETY: The buffer is writable and we only ask for our own title.
    let count = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    count > 0
        && title[..count as usize]
            .iter()
            .copied()
            .eq(expected.encode_utf16())
}

fn foreground() -> HWND {
    // SAFETY: No parameters or retained resources.
    unsafe { GetForegroundWindow() }
}

pub(super) fn foreground_window() -> Option<usize> {
    let window = foreground();
    (!window.is_null()).then_some(window as usize)
}

pub(super) fn foreground_is(window: usize) -> bool {
    foreground() == window as HWND
}

fn thread_process(window: HWND) -> Option<(u32, u32)> {
    let mut pid = 0;
    // SAFETY: pid is an initialized writable integer.
    let thread = unsafe { GetWindowThreadProcessId(window, &mut pid) };
    (thread != 0 && pid != 0).then_some((thread, pid))
}

fn gui_thread(thread: u32) -> Option<GUITHREADINFO> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is initialized and sized as required by GetGUIThreadInfo.
    (unsafe { GetGUIThreadInfo(thread, &mut info) } != 0).then_some(info)
}

fn rich50(edit: HWND) -> bool {
    let mut class = [0u16; 32];
    // SAFETY: read only the class of the pinned field.
    let count = unsafe { GetClassNameW(edit, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16(&class[..count as usize])
        .is_ok_and(|s| s.eq_ignore_ascii_case("RichEdit50W"))
}

fn verify_window(window: HWND, edit: HWND, thread: u32, pid: u32) -> Option<EditKind> {
    if thread_process(edit) != Some((thread, pid)) || thread_process(window) != Some((thread, pid))
    {
        return None;
    }
    // SAFETY: These APIs accept a possibly invalid HWND and fail safely.
    if unsafe {
        GetAncestor(edit, GA_ROOT) != window
            || IsWindowUnicode(edit) == 0
            || IsWindowVisible(edit) == 0
            || IsWindowVisible(window) == 0
            || GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_DISABLED != 0
    } {
        return None;
    }
    let mut class = [0u16; 16];
    // SAFETY: The buffer provides the reported number of writable code units.
    let count = unsafe { GetClassNameW(edit, class.as_mut_ptr(), class.len() as i32) };
    EditKind::from_class(&class[..count as usize])
}

// One focused standard Unicode Edit, including non-empty fields. This
// identifies an insertion point and size, never a document revision.
#[derive(Clone, PartialEq, Eq)]
struct InsertionPoint {
    facts: EditFacts,
}

impl InsertionPoint {
    fn prove(facts: EditFacts) -> Option<Self> {
        (facts.caret <= facts.length && facts.length < facts.capacity).then_some(Self { facts })
    }
    fn dispatch(
        &self,
        current: Option<Self>,
        commit: impl FnOnce() -> bool,
        write: impl FnOnce() -> Option<usize>,
    ) -> Result<(), InsertError> {
        if current.as_ref() != Some(self) || !commit() {
            return Err(InsertError::NotDelivered);
        }
        write().map(|_| ()).ok_or(InsertError::Unconfirmed)
    }
}

fn native_point(edit: HWND, kind: EditKind, deadline: Instant) -> Option<InsertionPoint> {
    if kind == EditKind::Rich {
        // richedit.h: EM_GETTEXTMODE takes no pointers. Only the verified
        // 50W class may receive this control-specific, scalar query.
        const EM_GETTEXTMODE: u32 = 0x0400 + 90;
        const TM_PLAINTEXT: usize = 1;
        const TM_RICHTEXT: usize = 2;
        let mode = message_with_timeout(
            edit,
            EM_GETTEXTMODE,
            0,
            0,
            message_budget(deadline, Instant::now())?,
        )?;
        if mode & (TM_PLAINTEXT | TM_RICHTEXT) != TM_PLAINTEXT {
            return None;
        }
    }
    insertion_point(edit, deadline)
}

fn insertion_point(edit: HWND, deadline: Instant) -> Option<InsertionPoint> {
    let query = |msg, w, l| {
        message_with_timeout(edit, msg, w, l, message_budget(deadline, Instant::now())?)
    };
    let anchor = InsertionPoint::prove(edit_facts_with(edit, query)?)?;
    (edit_facts_with(edit, query)? == anchor.facts && Instant::now() < deadline).then_some(anchor)
}

// Historical comparison only, used with private HWND_MESSAGE controls.
#[cfg(test)]
const MAX_ANCHOR_UNITS: usize = 32 * 1024;

#[cfg(test)]
#[derive(Clone, PartialEq, Eq)]
struct EditAnchor {
    facts: EditFacts,
    digest: [u8; 32],
}

#[cfg(test)]
impl EditAnchor {
    fn dispatch(
        &self,
        current: Option<Self>,
        focused: impl FnOnce() -> bool,
        write: impl FnOnce() -> Option<usize>,
    ) -> Result<(), InsertError> {
        if current.as_ref() != Some(self) || !focused() {
            return Err(InsertError::NotDelivered);
        }
        write().map(|_| ()).ok_or(InsertError::Unconfirmed)
    }
}

#[cfg(test)]
fn edit_anchor_before(edit: HWND, salt: &[u8; 32], deadline: Instant) -> Option<EditAnchor> {
    let query = |msg, wparam, lparam| {
        let remaining = message_budget(deadline, Instant::now())?;
        message_with_timeout(edit, msg, wparam, lparam, remaining)
    };
    let facts = edit_facts_with(edit, query)?;
    let anchor = read_anchor(facts, salt, |buffer| {
        query(WM_GETTEXT, buffer.len(), buffer.as_mut_ptr() as isize)
    })?;
    // A window message may have pumped work in the remote process. Check
    // caret, editability and length again before trusting the read.
    (edit_facts_with(edit, query)? == facts && Instant::now() <= deadline).then_some(anchor)
}

#[cfg(test)]
fn read_anchor(
    facts: EditFacts,
    salt: &[u8; 32],
    read: impl FnOnce(&mut [u16]) -> Option<usize>,
) -> Option<EditAnchor> {
    if facts.length > MAX_ANCHOR_UNITS {
        return None;
    }
    // One spare unit beyond the terminator detects growth between the
    // length and content reads. An untouched empty buffer is not a reply.
    let mut buffer = vec![u16::MAX; facts.length + 2];
    let count = read(&mut buffer);
    let text = &buffer[..facts.length];
    let valid = count == Some(facts.length)
        && buffer[facts.length] == 0
        && !text.contains(&0)
        && char::decode_utf16(text.iter().copied()).all(|ch| ch.is_ok());
    let result = valid.then(|| {
        let mut hash = Sha256::new();
        hash.update(salt);
        // SAFETY: a u16 slice has no padding and Windows uses little endian.
        let bytes = unsafe {
            std::slice::from_raw_parts(text.as_ptr().cast::<u8>(), std::mem::size_of_val(text))
        };
        hash.update(bytes);
        EditAnchor {
            facts,
            digest: hash.finalize().into(),
        }
    });
    for unit in &mut buffer {
        // SAFETY: each pointer refers to a live, uniquely borrowed element.
        unsafe { std::ptr::write_volatile(unit, 0) };
    }
    result
}

fn message_budget(deadline: Instant, now: Instant) -> Option<u32> {
    let remaining = deadline.checked_duration_since(now)?.as_millis() as u32;
    (remaining > 0).then_some(remaining)
}

fn edit_facts_with(
    edit: HWND,
    query: impl Fn(u32, usize, isize) -> Option<usize>,
) -> Option<EditFacts> {
    // SAFETY: GWL_STYLE reads style bits, never the control value.
    let style = unsafe { GetWindowLongPtrW(edit, GWL_STYLE) } as u32;
    edit_facts_for_style(style, query)
}

fn edit_facts_for_style(
    style: u32,
    query: impl Fn(u32, usize, isize) -> Option<usize>,
) -> Option<EditFacts> {
    let forbidden =
        (ES_PASSWORD | ES_READONLY | ES_OEMCONVERT | ES_NUMBER | ES_UPPERCASE | ES_LOWERCASE)
            as u32;
    if style == 0 || style & (forbidden | WS_DISABLED) != 0 || query(EM_GETPASSWORDCHAR, 0, 0)? != 0
    {
        return None;
    }
    let length = query(WM_GETTEXTLENGTH, 0, 0)?;
    let capacity = query(EM_GETLIMITTEXT, 0, 0)?;
    let (start, end) = selection_with(&query)?;
    // An existing selection is user data: write-back never replaces it.
    (capacity > 0 && start == end && end <= length && length <= capacity).then_some(EditFacts {
        caret: start,
        length,
        capacity,
        multiline: style & ES_MULTILINE as u32 != 0,
    })
}

fn selection(edit: HWND) -> Option<(usize, usize)> {
    selection_with(|msg, wparam, lparam| message(edit, msg, wparam, lparam))
}

fn selection_with(
    query: impl FnOnce(u32, usize, isize) -> Option<usize>,
) -> Option<(usize, usize)> {
    let mut start = u32::MAX;
    let mut end = u32::MAX;
    query(
        EM_GETSEL,
        (&mut start as *mut u32) as usize,
        (&mut end as *mut u32) as isize,
    )?;
    (start != u32::MAX && end != u32::MAX).then_some((start as usize, end as usize))
}

fn replacement(text: &str, field: EditFacts) -> Option<Vec<u16>> {
    if text.is_empty() || text.contains('\0') || (!field.multiline && text.contains(['\n', '\r'])) {
        return None;
    }
    // Native multiline Edit requests use CRLF, while the Store's rope
    // contains logical LF. Refuse before dispatch if the full insert cannot fit.
    if text.contains('\r') {
        return None;
    }
    let mut payload: Vec<_> = text.replace('\n', "\r\n").encode_utf16().collect();
    if payload.len() > field.capacity.checked_sub(field.length)? {
        return None;
    }
    payload.push(0);
    Some(payload)
}

fn message(edit: HWND, msg: u32, wparam: usize, lparam: isize) -> Option<usize> {
    message_with_timeout(edit, msg, wparam, lparam, TIMEOUT_MS)
}

fn message_with_timeout(
    edit: HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
    timeout: u32,
) -> Option<usize> {
    let mut answer = 0;
    // SAFETY: Only system-range messages carry buffers. They remain live
    // throughout the call. The 50W mode query passes two zero scalars.
    let sent = unsafe {
        SendMessageTimeoutW(
            edit,
            msg,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            timeout,
            &mut answer,
        )
    };
    (sent != 0).then_some(answer)
}

fn pin_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: OpenProcess returns an owned handle, or NULL on refusal.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn process_alive(process: &OwnedHandle) -> bool {
    // SAFETY: The owned process handle is live for the call. Zero wait is a probe.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

fn process_creation(process: &OwnedHandle) -> Option<u64> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: All time records are initialized and writable for this call.
    let read = unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    (read != 0)
        .then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn process_path(process: &OwnedHandle) -> Option<String> {
    let mut buffer = [0u16; 32768];
    let mut length = buffer.len() as u32;
    // SAFETY: The handle and writable, bounded UTF-16 buffer are held
    // until the call returns. No window contents or title are requested.
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut length)
    } == 0
    {
        return None;
    }
    String::from_utf16(&buffer[..length as usize]).ok()
}

fn process_name(process: &OwnedHandle) -> Option<String> {
    let path = process_path(process)?;
    let name = std::path::Path::new(&path)
        .file_stem()?
        .to_str()?
        .to_owned();
    (!name.is_empty()).then_some(name)
}

fn integrity_of(process: &OwnedHandle) -> Option<u32> {
    integrity(process.as_raw_handle())
}

fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = null_mut();
    // SAFETY: OpenProcessToken writes an owned token handle on success.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: This handle came from the successful OpenProcessToken call.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut required = 0;
    // SAFETY: A null buffer and zero size query the required length.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            null_mut(),
            0,
            &mut required,
        );
    }
    if required < size_of::<TOKEN_MANDATORY_LABEL>() as u32 || required > 4096 {
        return None;
    }
    let mut storage =
        vec![MaybeUninit::<usize>::uninit(); (required as usize).div_ceil(size_of::<usize>())];
    let mut actual = 0;
    // SAFETY: storage has suitable alignment and at least required writable
    // bytes. The API returns a valid label and SID pointer in the buffer.
    unsafe {
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            storage.as_mut_ptr().cast(),
            required,
            &mut actual,
        ) == 0
            || actual < size_of::<TOKEN_MANDATORY_LABEL>() as u32
        {
            return None;
        }
        let sid = (*storage.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())
            .Label
            .Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return None;
        }
        let count = *GetSidSubAuthorityCount(sid);
        (count != 0).then(|| *GetSidSubAuthority(sid, u32::from(count - 1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_standard_edit_checks_the_anchor_inserts_once_and_undoes() {
        hidden_control_roundtrip("Edit", EditKind::Standard);
    }

    #[test]
    fn hidden_system_richedit_checks_the_anchor_inserts_once_and_undoes() {
        use ::windows::{
            Win32::{
                Foundation::{FreeLibrary, HMODULE},
                System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            },
            core::w,
        };
        struct Library(HMODULE);
        impl Drop for Library {
            fn drop(&mut self) {
                // SAFETY: the control's guard runs before this module guard.
                let _ = unsafe { FreeLibrary(self.0) };
            }
        }
        // SAFETY: fixed DLL name, System32-only search; no caller-controlled path.
        let _library = Library(
            unsafe { LoadLibraryExW(w!("msftedit.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .expect("system Unicode RichEdit"),
        );
        hidden_control_roundtrip("RICHEDIT50W", EditKind::Rich);
    }

    fn hidden_control_roundtrip(class: &str, kind: EditKind) {
        use windows_sys::Win32::UI::{
            Controls::{EM_EMPTYUNDOBUFFER, EM_SETSEL, EM_UNDO},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, ES_AUTOVSCROLL, HWND_MESSAGE, WM_SETTEXT, WS_CHILD,
                WS_EX_NOACTIVATE,
            },
        };
        struct Control(HWND);
        impl Drop for Control {
            fn drop(&mut self) {
                // SAFETY: owned by this test and destroyed on the creating thread.
                unsafe { DestroyWindow(self.0) };
            }
        }
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
        let class = wide(class);
        // SAFETY: a message-only, never-visible control. No desktop owner,
        // foreground request, keyboard, clipboard, or shortcut registration.
        let edit = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | (ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                0,
                0,
                320,
                100,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        assert!(
            !edit.is_null(),
            "create {kind:?}: {}",
            std::io::Error::last_os_error()
        );
        let _guard = Control(edit);
        // SAFETY: the live control and output buffer belong to this thread.
        let mut name = [0u16; 64];
        let n = unsafe { GetClassNameW(edit, name.as_mut_ptr(), name.len() as i32) };
        assert_eq!(EditKind::from_class(&name[..n as usize]), Some(kind));
        assert_eq!(unsafe { IsWindowVisible(edit) }, 0);

        if kind == EditKind::Rich {
            // Empty, private control. Exercise both native modes and restore
            // the fixture's original rich mode before the legacy round trip.
            const EM_SETTEXTMODE: u32 = 0x0400 + 89;
            let point = || native_point(edit, kind, Instant::now() + SHORTCUT_READ_BUDGET);
            assert!(rich50(edit));
            assert!(point().is_none());
            assert_eq!(message(edit, EM_SETTEXTMODE, 1, 0), Some(0));
            assert_eq!(point().unwrap().facts.caret, 0);
            assert_eq!(message(edit, EM_SETTEXTMODE, 2, 0), Some(0));
            assert!(point().is_none());
        }

        let capture = || {
            edit_anchor_before(edit, &[17; 32], Instant::now() + SHORTCUT_READ_BUDGET)
                .expect("complete edit anchor")
        };
        let read = || {
            let mut buffer = [0u16; 64];
            let count =
                message(edit, WM_GETTEXT, buffer.len(), buffer.as_mut_ptr() as isize).unwrap();
            String::from_utf16(&buffer[..count]).unwrap()
        };
        let seed = |text: &str| {
            // Fixture setup only; the production dispatch below uses EM_REPLACESEL.
            let value = wide(text);
            assert_ne!(
                message(edit, WM_SETTEXT, 0, value.as_ptr() as isize).unwrap(),
                0
            );
            message(edit, EM_SETSEL, 1, 1).unwrap();
            message(edit, EM_EMPTYUNDOBUFFER, 0, 0).unwrap();
            assert_eq!(read(), text);
            let anchor = capture();
            assert_eq!(anchor.facts.caret, 1);
            assert_eq!(anchor.facts.length, text.encode_utf16().count());
            anchor
        };
        let empty = insertion_point(edit, Instant::now() + SHORTCUT_READ_BUDGET)
            .expect("empty synthetic control");
        let initial = replacement("甲\n😀", empty.facts).unwrap();
        empty
            .dispatch(
                insertion_point(edit, Instant::now() + SHORTCUT_READ_BUDGET),
                || true,
                || message(edit, EM_REPLACESEL, 1, initial.as_ptr() as isize),
            )
            .unwrap();
        assert_eq!(read(), "甲\r\n😀");
        assert_ne!(
            insertion_point(edit, Instant::now() + SHORTCUT_READ_BUDGET)
                .unwrap()
                .facts,
            empty.facts
        );
        assert_ne!(message(edit, EM_UNDO, 0, 0).unwrap(), 0);
        assert_eq!(read(), "");
        let before = seed("左尾");
        assert_ne!(
            insertion_point(edit, Instant::now() + SHORTCUT_READ_BUDGET)
                .unwrap()
                .facts,
            empty.facts
        );
        let payload = replacement("甲\n😀", before.facts).unwrap();
        let writes = std::cell::Cell::new(0);
        let dispatch = || {
            before.dispatch(
                Some(capture()),
                // Only the OS foreground gate is substituted: this message-only
                // test deliberately never activates a window or changes focus.
                || true,
                || {
                    writes.set(writes.get() + 1);
                    message(edit, EM_REPLACESEL, 1, payload.as_ptr() as isize)
                },
            )
        };
        let changed = seed("另尾");
        assert_eq!(changed.facts, before.facts);
        assert_eq!(dispatch(), Err(InsertError::NotDelivered));
        assert_eq!(writes.get(), 0);
        assert_eq!(read(), "另尾");

        assert!(seed("左尾") == before);
        dispatch().unwrap();
        let after = capture();
        let selected = selection(edit).unwrap();
        eprintln!(
            "hidden {kind:?} before={:?} after={:?} selection={selected:?}",
            before.facts, after.facts
        );
        assert!(kind.confirms(
            before.facts,
            &payload[..payload.len() - 1],
            selected,
            after.facts.length
        ));
        assert_eq!(
            after.facts.caret,
            if kind == EditKind::Rich { 5 } else { 6 }
        );
        assert_eq!(read(), "左甲\r\n😀尾");
        assert_eq!(dispatch(), Err(InsertError::NotDelivered));
        assert_eq!(writes.get(), 1);
        assert_ne!(message(edit, EM_UNDO, 0, 0).unwrap(), 0);
        assert_eq!(read(), "左尾");
        assert_eq!(
            message(edit, WM_GETTEXTLENGTH, 0, 0),
            Some(before.facts.length)
        );
        if kind == EditKind::Standard {
            let draft = "# 中文标题\n\n- 第一行\n- 第二行";
            let expected = "# 中文标题\r\n\r\n- 第一行\r\n- 第二行";
            let anchor = capture();
            let payload = replacement(draft, anchor.facts).unwrap();
            assert_eq!(receipt_text(draft).as_deref(), Some(expected));
            assert!(
                replacement(
                    draft,
                    EditFacts {
                        multiline: false,
                        ..anchor.facts
                    }
                )
                .is_none()
            );
            assert!(unicode_batch(draft).is_none());
            anchor
                .dispatch(
                    Some(capture()),
                    || true,
                    || message(edit, EM_REPLACESEL, 1, payload.as_ptr() as isize),
                )
                .unwrap();
            let after = capture();
            assert!(kind.confirms(
                anchor.facts,
                &payload[..payload.len() - 1],
                selection(edit).unwrap(),
                after.facts.length
            ));
            assert_eq!(read(), format!("左{expected}尾"));
            assert_ne!(message(edit, EM_UNDO, 0, 0).unwrap(), 0);
            assert_eq!(read(), "左尾");
        }
        assert_eq!(unsafe { IsWindowVisible(edit) }, 0);
    }

    #[test]
    fn same_length_tab_switch_or_unreadable_value_never_reaches_the_insert() {
        let facts = EditFacts {
            caret: 1,
            length: 3,
            capacity: 8192,
            multiline: true,
        };
        let capture = |text: &str, salt: u8| {
            read_anchor(facts, &[salt; 32], |buffer| {
                let mut n = 0;
                for unit in text.encode_utf16() {
                    buffer[n] = unit;
                    n += 1;
                }
                buffer[n] = 0;
                Some(n)
            })
        };
        let original = capture("甲😀", 7).unwrap();
        let writes = std::cell::Cell::new(0);
        let write = || {
            writes.set(writes.get() + 1);
            Some(0)
        };
        for stale in [
            capture("乙😀", 7),
            capture("甲😀", 8),
            capture("abcd", 7),
            capture("ab", 7),
            read_anchor(facts, &[7; 32], |_| None),
            read_anchor(facts, &[7; 32], |_| Some(3)),
            read_anchor(facts, &[7; 32], |buffer| {
                buffer[..4].copy_from_slice(&[1, 2, 0xd800, 0]);
                Some(3)
            }),
        ] {
            assert_eq!(
                original.dispatch(stale, || true, write),
                Err(InsertError::NotDelivered)
            );
        }
        assert!(
            read_anchor(
                EditFacts {
                    length: MAX_ANCHOR_UNITS + 1,
                    ..facts
                },
                &[7; 32],
                |_| panic!("must not read an oversized target")
            )
            .is_none()
        );
        assert!(
            original
                .dispatch(capture("甲😀", 7), || false, write)
                .is_err()
        );
        assert_eq!(writes.get(), 0);
        assert_eq!(
            original.dispatch(capture("甲😀", 7), || true, write),
            Ok(())
        );
        assert_eq!(writes.get(), 1);
    }

    #[test]
    fn host_diagnostics_only_disclose_known_app_names() {
        for (exe, label) in [
            ("Code", "VS Code"),
            ("ChatGPT", "ChatGPT"),
            ("Weixin", "WeChat"),
            ("Notepad", "Notepad"),
        ] {
            assert_eq!(host_label(exe), Some(label));
        }
        assert_eq!(host_label("notepad-like"), None);
    }

    #[test]
    fn rich_edit_requires_its_own_focused_child_and_a_proven_collapsed_selection() {
        let kind = |name: &str| EditKind::from_class(&name.encode_utf16().collect::<Vec<_>>());
        assert_eq!(kind("Edit"), Some(EditKind::Standard));
        for name in ["RichEditD2DPT", "RICHEDIT50W", "RichEdit20W"] {
            assert_eq!(kind(name), Some(EditKind::Rich));
        }
        for name in [
            "Chrome_RenderWidgetHostHWND",
            "RichEdit20A",
            "RichEdit50WBox",
            "Static",
        ] {
            assert_eq!(kind(name), None);
        }
        let window = 1usize as HWND;
        let edit = 2usize as HWND;
        let other = 3usize as HWND;
        for (child, caret, expected) in [
            (edit, null_mut(), TargetFocus::Ready),
            (edit, edit, TargetFocus::Ready),
            (edit, other, TargetFocus::Changed),
            (other, null_mut(), TargetFocus::Changed),
        ] {
            let focus = GUITHREADINFO {
                hwndActive: window,
                hwndFocus: child,
                hwndCaret: caret,
                ..Default::default()
            };
            assert_eq!(
                classify_edit_focus(EditKind::Rich, window, edit, &focus, true),
                expected
            );
        }
        let facts = |style: u32, range: Option<(u32, u32)>| {
            edit_facts_for_style(style, |msg, wparam, lparam| match msg {
                EM_GETPASSWORDCHAR => Some(0),
                WM_GETTEXTLENGTH => Some(7),
                EM_GETLIMITTEXT => Some(40),
                EM_GETSEL => {
                    if let Some((start, end)) = range {
                        // SAFETY: selection_with supplies two writable DWORDs.
                        unsafe {
                            *(wparam as *mut u32) = start;
                            *(lparam as *mut u32) = end;
                        }
                    }
                    Some(0)
                }
                _ => None,
            })
        };
        let multiline = ES_MULTILINE as u32;
        assert_eq!(facts(multiline, Some((3, 3))).unwrap().caret, 3);
        for invalid in [None, Some((3, 4)), Some((8, 8))] {
            assert!(facts(multiline, invalid).is_none());
        }
        for forbidden in [
            ES_READONLY as u32,
            ES_PASSWORD as u32,
            ES_OEMCONVERT as u32,
            WS_DISABLED,
        ] {
            assert!(facts(multiline | forbidden, Some((3, 3))).is_none());
        }
    }

    #[test]
    fn rich_edit_confirms_utf16_caret_and_length_without_retrying_partial_writes() {
        let before = EditFacts {
            caret: 3,
            length: 7,
            capacity: 40,
            multiline: true,
        };
        let payload = replacement("甲\n😀", before).unwrap();
        let units = &payload[..payload.len() - 1];
        assert!(EditKind::Rich.confirms(before, units, (7, 7), 11));
        assert!(EditKind::Rich.confirms(before, units, (7, 7), 12));
        assert!(!EditKind::Rich.confirms(before, units, (6, 6), 11));
        assert!(!EditKind::Rich.confirms(before, units, (7, 8), 12));
        assert!(!EditKind::Rich.confirms(before, units, (7, 7), 10));
        assert!(EditKind::Standard.confirms(before, units, (8, 8), 12));
        assert!(!EditKind::Standard.confirms(before, units, (7, 7), 11));
    }

    #[test]
    fn standard_edit_pins_middle_or_empty_and_never_dispatches_a_stale_point() {
        for multiline in [false, true] {
            for (caret, length) in [(0, 0), (3, 5), (5, 5)] {
                let facts = EditFacts {
                    caret,
                    length,
                    capacity: 10,
                    multiline,
                };
                let anchor = InsertionPoint::prove(facts).unwrap();
                for changed in [
                    EditFacts {
                        caret: caret + 1,
                        ..facts
                    },
                    EditFacts {
                        length: length + 1,
                        ..facts
                    },
                    EditFacts {
                        capacity: 9,
                        ..facts
                    },
                    EditFacts {
                        multiline: !multiline,
                        ..facts
                    },
                ] {
                    assert_eq!(
                        anchor.dispatch(InsertionPoint::prove(changed), || panic!(), || panic!()),
                        Err(InsertError::NotDelivered)
                    );
                }
                let mut sends = 0;
                anchor
                    .dispatch(
                        InsertionPoint::prove(facts),
                        || true,
                        || {
                            sends += 1;
                            Some(0)
                        },
                    )
                    .unwrap();
                assert_eq!(sends, 1);
                let payload = replacement("nihao", facts).unwrap();
                assert!(EditKind::Standard.confirms(
                    facts,
                    &payload[..5],
                    (caret + 5, caret + 5),
                    length + 5
                ));
                assert!(!EditKind::Standard.confirms(
                    facts,
                    &payload[..5],
                    (caret + 4, caret + 4),
                    length + 5
                ));
                assert!(!EditKind::Standard.confirms(
                    facts,
                    &payload[..5],
                    (caret + 5, caret + 5),
                    length + 4
                ));
                assert!(
                    InsertionPoint::prove(EditFacts {
                        capacity: length,
                        ..facts
                    })
                    .is_none()
                );
            }
        }
    }

    #[test]
    fn missing_edit_reply_consumes_the_attempt_without_claiming_delivery() {
        use super::super::delivery::{Attempt, Permit};
        let anchor = InsertionPoint::prove(EditFacts {
            caret: 0,
            length: 0,
            capacity: 64,
            multiline: true,
        })
        .unwrap();
        let attempt = Attempt::new(Permit { generation: 1 }, 1, [0; 32]);
        assert!(attempt.start_restore());
        assert_eq!(
            anchor.dispatch(Some(anchor.clone()), || attempt.begin(), || None),
            Err(InsertError::Unconfirmed)
        );
        assert!(!attempt.cancel());
        assert_eq!(
            anchor.dispatch(
                Some(anchor.clone()),
                || attempt.begin(),
                || panic!("second write")
            ),
            Err(InsertError::NotDelivered)
        );
    }

    #[test]
    fn shortcut_edit_queries_share_one_deadline() {
        let start = Instant::now();
        let deadline = start + SHORTCUT_READ_BUDGET;
        for (elapsed, remaining) in [
            (0, Some(60)),
            (18, Some(42)),
            (33, Some(27)),
            (49, Some(11)),
            (60, None),
            (61, None),
        ] {
            assert_eq!(
                message_budget(deadline, start + Duration::from_millis(elapsed)),
                remaining
            );
        }
        assert_eq!(
            message_budget(deadline, deadline - Duration::from_micros(999)),
            None
        );
    }

    #[test]
    fn provider_return_waits_only_for_the_original_native_caret() {
        let root = WindowIdentity {
            hwnd: 1,
            thread: 7,
            pid: 2,
        };
        let other = WindowIdentity { hwnd: 2, ..root };
        let original = FocusIdentity {
            mapped: false,
            root,
            focus: Some(root),
            caret: Some(root),
            caret_rect: Some([30, 1, 31, 20]),
        };
        let pending = FocusIdentity {
            caret: None,
            caret_rect: None,
            ..original.clone()
        };
        let moved = FocusIdentity {
            caret_rect: Some([40, 1, 41, 20]),
            ..original.clone()
        };
        assert_eq!(
            original.receiver_state(&pending, true),
            TargetFocus::Waiting
        );
        assert_eq!(original.receiver_state(&original, true), TargetFocus::Ready);
        for changed in [
            moved.clone(),
            FocusIdentity {
                focus: Some(other),
                ..pending.clone()
            },
            FocusIdentity {
                root: other,
                ..pending.clone()
            },
            FocusIdentity {
                caret: Some(other),
                ..original.clone()
            },
            FocusIdentity {
                mapped: true,
                ..pending.clone()
            },
        ] {
            assert_eq!(
                original.receiver_state(&changed, true),
                TargetFocus::Changed
            );
        }
        // A text-only provider has no native restoration obligation.
        assert_eq!(pending.receiver_state(&pending, false), TargetFocus::Ready);
        // The dispatch itself moves the caret. Receipt still verifies the delta.
        assert_eq!(original.receiver_state(&moved, false), TargetFocus::Ready);
    }

    #[test]
    fn writeback_waits_through_the_target_windows_focus_handoff() {
        let window = 1usize as HWND;
        let edit = 2usize as HWND;
        let other_child = 3usize as HWND;
        let mut focus = GUITHREADINFO {
            hwndActive: window,
            ..Default::default()
        };
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, true),
            TargetFocus::Waiting
        );
        focus.hwndFocus = window;
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, true),
            TargetFocus::Waiting
        );
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, false),
            TargetFocus::Changed
        );
        focus.hwndFocus = edit;
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, true),
            TargetFocus::Waiting
        );
        focus.hwndCaret = other_child;
        focus.hwndFocus = window;
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, true),
            TargetFocus::Changed
        );
        focus.hwndCaret = edit;
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, true),
            TargetFocus::Waiting
        );
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, false),
            TargetFocus::Changed
        );
        assert_eq!(
            classify_edit_focus(EditKind::Rich, window, edit, &focus, true),
            TargetFocus::Changed
        );
        focus.hwndFocus = edit;
        for returning in [true, false] {
            assert_eq!(
                classify_edit_focus(EditKind::Standard, window, edit, &focus, returning),
                TargetFocus::Ready
            );
            focus.hwndFocus = other_child;
            assert_eq!(
                classify_edit_focus(EditKind::Standard, window, edit, &focus, returning),
                TargetFocus::Changed
            );
            focus.hwndFocus = edit;
        }
        focus.hwndFocus = window;
        focus.hwndCaret = null_mut();
        focus.flags = GUI_INMENUMODE;
        assert_eq!(
            classify_edit_focus(EditKind::Standard, window, edit, &focus, true),
            TargetFocus::Changed
        );
    }

    #[test]
    fn writeback_refuses_to_truncate_or_change_the_target_selection() {
        let field = EditFacts {
            caret: 1,
            length: 3,
            capacity: 6,
            multiline: true,
        };
        assert!(replacement("甲\n乙", field).is_none());
        assert_eq!(
            replacement("甲\n", field).map(|units| units[0..units.len() - 1].to_vec()),
            Some("甲\r\n".encode_utf16().collect()),
        );
        assert!(replacement("甲\0乙", field).is_none());
        assert!(replacement("甲\r乙", field).is_none());
        assert!(
            replacement(
                "甲\n",
                EditFacts {
                    multiline: false,
                    ..field
                }
            )
            .is_none()
        );
        assert!(
            replacement(
                "😀",
                EditFacts {
                    capacity: 4,
                    ..field
                }
            )
            .is_none()
        );
    }
}
