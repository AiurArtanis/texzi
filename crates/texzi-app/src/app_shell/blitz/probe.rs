//! Bounded COM apartment. A one-shot provider dispatch requires an explicit
//! Submit request and the original leaf and caret. Never read an input’s Name or Value.
mod console;
mod extent;
mod status;
use super::windows::{ObservedDelta, ShortcutSource, Target};
use std::{
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::*,
    },
    core::Interface,
};

pub(super) const BUDGET: Duration = Duration::from_millis(120);
// Only after a complete dispatch. Two proxy observations or two bounded
// cross-process extent measurements plus exact range verification. Never
// used to acquire focus, submit, or extend a ticket.
const EXTENDED_RECEIPT: Duration = Duration::from_millis(800);
const FIRST_SAMPLE: Duration = Duration::from_millis(48);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Evidence {
    Busy,
    Timeout,
    Unavailable,
    Protected,
    Unrelated,
    ReadOnly,
    NativeEdit,
    CaretEdit,
    VirtualEdit,
    MissingPosition,
    AmbiguousProxy,
    NoReceipt,
    Submitted,
    SubmittedProxy,
    SubmittedMeasured,
    PlacementObserved,
    Confirmed,
    SelectionConflict,
    Composing,
    FocusedEdit,
    FocusedDocument,
    Unsupported,
}

impl Evidence {
    pub(super) fn identified(self) -> bool {
        matches!(
            self,
            Self::FocusedEdit
                | Self::FocusedDocument
                | Self::CaretEdit
                | Self::VirtualEdit
                | Self::MissingPosition
                | Self::AmbiguousProxy
                | Self::NativeEdit
                | Self::NoReceipt
                | Self::ReadOnly
                | Self::SelectionConflict
                | Self::Composing
        )
    }
}

// Only an explicitly unsupported cached property permits a direct
// availability query. COM failures and malformed flags never imply absence.
fn checked_value(
    strict: Option<Option<bool>>,
    query: impl FnOnce() -> Option<bool>,
) -> Option<bool> {
    match strict? {
        Some(value) => Some(value),
        None => query(),
    }
}

#[test]
fn native_edit_cannot_substitute_a_writable_range_for_an_unknown_value_provider() {
    for value in [false, true] {
        assert_eq!(
            checked_value(Some(Some(value)), || panic!("cached")),
            Some(value)
        );
        assert_eq!(
            checked_value(Some(None), || direct_pattern(0, value)),
            Some(value)
        );
    }
    assert_eq!(checked_value(None, || panic!("property failed")), None);
    for hr in [-1, 1] {
        for ptr in [false, true] {
            assert_eq!(checked_value(Some(None), || direct_pattern(hr, ptr)), None);
        }
    }
    assert!(!can_witness(Some(false), Some(true), None));
    assert!(!can_witness(Some(false), Some(true), Some(true)));
}

// A text range alone may be a terminal surface, even without console
// process mapping. Never promote it to an ordinary input on ReadOnly=false.
fn needs_prompt(mapped: bool, kind: Evidence, text_edit: bool) -> bool {
    mapped || (kind == Evidence::FocusedDocument && !text_edit)
}
#[test]
fn text_only_documents_require_explicit_prompt_confirmation() {
    for mapped in [false, true] {
        assert!(needs_prompt(mapped, Evidence::FocusedDocument, false));
    }
    assert!(!needs_prompt(false, Evidence::FocusedDocument, true));
    assert!(!needs_prompt(false, Evidence::FocusedEdit, false));
    assert!(!needs_prompt(false, Evidence::FocusedEdit, true));
}
fn can_witness(value: Option<bool>, text: Option<bool>, range_readonly: Option<bool>) -> bool {
    text == Some(true)
        && match value {
            // The caller checked CurrentIsReadOnly on the live Value provider.
            Some(true) => true,
            Some(false) => range_readonly == Some(false),
            None => false,
        }
}

#[test]
fn text_only_edit_requires_explicit_writable_range() {
    assert!(can_witness(Some(false), Some(true), Some(false)));
    for missing in [None, Some(true)] {
        assert!(!can_witness(Some(false), Some(true), missing));
    }
    assert!(!can_witness(None, Some(true), Some(false)));
    assert!(!can_witness(None, Some(true), None));
    for missing in [None, Some(false)] {
        assert!(!can_witness(Some(true), missing, Some(false)));
        assert!(!can_witness(Some(false), missing, Some(false)));
    }
}

const PROPERTIES: &[UIA_PROPERTY_ID] = &[
    UIA_ControlTypePropertyId,
    UIA_ProcessIdPropertyId,
    UIA_NativeWindowHandlePropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsKeyboardFocusablePropertyId,
    UIA_IsEnabledPropertyId,
    UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_IsTextPatternAvailablePropertyId,
    UIA_IsTextPattern2AvailablePropertyId,
    UIA_IsTextEditPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId,
];

fn boolean(value: &windows::Win32::System::Variant::VARIANT) -> Option<bool> {
    // SAFETY: read only the discriminant before converting a verified VT_BOOL.
    if unsafe { value.Anonymous.Anonymous.vt } != windows::Win32::System::Variant::VT_BOOL {
        return None;
    }
    bool::try_from(value).ok()
}

#[cfg(test)]
mod own_provider;
// Some classic controls omit the cached availability property. Only a
// successful direct query distinguishes an unsupported pattern from an error.
fn text_edit_available(leaf: &IUIAutomationElement, cached: Option<bool>) -> Option<bool> {
    available(leaf, UIA_TextEditPatternId, cached)
}
fn available(
    leaf: &IUIAutomationElement,
    id: UIA_PATTERN_ID,
    cached: Option<bool>,
) -> Option<bool> {
    if cached.is_some() {
        return cached;
    }
    // SAFETY: retain the COM result only long enough to inspect its presence.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        let hr = (leaf.vtable().GetCurrentPattern)(leaf.as_raw(), id, &mut ptr);
        if !ptr.is_null() {
            drop(windows::core::IUnknown::from_raw(ptr));
        }
        direct_pattern(hr.0, !ptr.is_null())
    }
}
fn direct_pattern(hr: i32, present: bool) -> Option<bool> {
    (hr == 0).then_some(present)
}

#[test]
fn only_s_ok_null_confirms_a_missing_pattern() {
    assert_eq!(direct_pattern(0, false), Some(false));
    assert_eq!(direct_pattern(0, true), Some(true));
    for result in [1, 0x80004005u32 as i32] {
        for returned in [false, true] {
            assert_eq!(direct_pattern(result, returned), None)
        }
    }
}

enum Check {
    Bind(Option<Arc<std::sync::atomic::AtomicU8>>),
    Recheck(Arc<()>),
    Submit(
        Target,
        super::windows::Origin,
        String,
        super::delivery::Attempt,
    ),
    Receipt(Target, String),
}

// This stays on the MTA. A window handle or a fresh provider with a
// similar accessibility tree cannot supply the original document witness.
struct Host(
    usize,
    IUIAutomationElement,
    Option<console::Cell>,
    UIA_CONTROLTYPE_ID,
    bool, // native RichEdit50W contract
);

struct Witness {
    host: Host,
    status: Option<status::Status>,
    token: Weak<()>,
    leaf: IUIAutomationElement,
    pattern: Option<IUIAutomationTextPattern>,
    caret: Option<Caret>,
    extent: Option<extent::Extent>,
    position: Option<[i32; 4]>,
}

// Optional physical corroboration for renderers exposing an accessibility
// proxy. Geometry may veto, but can never establish a selection by itself.
fn physical_caret(source: &ShortcutSource) -> Option<[i32; 4]> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{CHILDID_SELF, OBJID_CARET},
    };
    let hwnd = HWND(source.focused_handle()? as _);
    let mut raw = std::ptr::null_mut();
    let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
    // SAFETY: request only the focused window's system caret object. Take
    // ownership of its COM reference on this apartment, and read no text.
    unsafe {
        AccessibleObjectFromWindow(hwnd, OBJID_CARET.0 as u32, &IAccessible::IID, &mut raw).ok()?;
        if raw.is_null() {
            return None;
        }
        let caret = IAccessible::from_raw(raw);
        caret
            .accLocation(
                &mut x,
                &mut y,
                &mut w,
                &mut h,
                &(CHILDID_SELF as i32).into(),
            )
            .ok()?;
    }
    (w > 0 && h > 0).then_some([x, y, w, h])
}

// The provider owns its character units. Avoid walking the terminal's
// scrollback or requiring a particular document start or coordinate system.
struct Caret {
    range: IUIAutomationTextRange,
    at_start: bool,
}

// Some virtual input proxies always expose a collapsed selection at their
// start, even while the actual insertion point moves within the editor.
fn same_position(
    required: bool,
    captured: Option<[i32; 4]>,
    live: impl FnOnce() -> Option<[i32; 4]>,
) -> bool {
    match captured {
        Some(original) => live() == Some(original),
        None => !required,
    }
}

#[test]
fn proxy_at_start_cannot_hide_a_real_caret_move_or_disappearance() {
    let origin = Some([42, 13, 1, 20]);
    assert!(same_position(true, origin, || origin));
    assert!(!same_position(true, origin, || Some([36, 13, 1, 20])));
    assert!(!same_position(true, origin, || None));
    assert!(!same_position(true, None, || origin));
    assert!(same_position(false, None, || panic!("text-only provider")));
    assert!(!same_position(false, origin, || None));
}

// Chromium can return a tree selection even for a different text provider.
// CompareEndpoints returns an ordering, not a character count.
fn contains_caret(selection: i32, from_start: i32, from_end: i32) -> bool {
    selection == 0 && from_start >= 0 && from_end <= 0
}

#[test]
fn selection_must_be_collapsed_inside_the_focused_provider() {
    for (start, end) in [(0, 0), (0, -8), (5, 0), (1, -1)] {
        assert!(contains_caret(0, start, end));
        assert!(!contains_caret(-1, start, end));
    }
    assert!(!contains_caret(0, -1, -2));
    assert!(!contains_caret(0, 2, 1));
}

impl Caret {
    fn read(pattern: &IUIAutomationTextPattern) -> Option<Self> {
        let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
        // SAFETY: only clone one actual collapsed selection. Do not call Select.
        unsafe {
            let ranges = pattern.GetSelection().ok()?;
            if ranges.Length().ok()? != 1 {
                return None;
            }
            let range = ranges.GetElement(0).ok()?.Clone().ok()?;
            let bounds = pattern.DocumentRange().ok()?;
            let from_start = range.CompareEndpoints(start, &bounds, start).ok()?;
            contains_caret(
                range.CompareEndpoints(start, &range, end).ok()?,
                from_start,
                range.CompareEndpoints(end, &bounds, end).ok()?,
            )
            .then_some(Self {
                range,
                at_start: from_start == 0,
            })
        }
    }

    fn matches(&self, pattern: &IUIAutomationTextPattern) -> bool {
        let Some(point) = Self::read(pattern) else {
            return false;
        };
        // SAFETY: compare the original, still collapsed caret on this provider.
        self.at_start == point.at_start
            && [TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End]
                .into_iter()
                .all(|side| unsafe {
                    self.range.CompareEndpoints(side, &point.range, side) == Ok(0)
                })
    }

    fn delta(
        &self,
        pattern: &IUIAutomationTextPattern,
        tracking: Option<extent::Extent>,
        expected: &str,
        mark: &impl Fn(u8),
    ) -> Option<(Self, IUIAutomationTextRange, Option<extent::Extent>)> {
        mark(if tracking.is_some() { 95 } else { 94 });
        let after = Self::read(pattern)?;
        mark(96);
        let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
        // SAFETY: bound a private clone by the original and returned caret.
        // Never select, move the actual caret or retrieve surrounding text.
        unsafe {
            match self
                .range
                .CompareEndpoints(start, &after.range, start)
                .ok()?
            {
                0 => {
                    mark(if tracking.is_some() { 99 } else { 98 });
                    let span = tracking?.span(self, &after, pattern, expected, mark)?;
                    return Some((after, span, tracking));
                }
                n if n > 0 => {
                    mark(97);
                    return None;
                }
                _ => {}
            }
            mark(109);
            let span = self.range.Clone().ok()?;
            span.MoveEndpointByRange(end, &after.range, start).ok()?;
            if span.CompareEndpoints(start, &self.range, start).ok()? != 0
                || span.CompareEndpoints(end, &after.range, start).ok()? != 0
            {
                return None;
            }
            Some((after, span, None))
        }
    }
}

impl Witness {
    fn same(
        &self,
        client: &IUIAutomation,
        token: &Arc<()>,
        leaf: &IUIAutomationElement,
        host: &Host,
    ) -> bool {
        self.token.ptr_eq(&Arc::downgrade(token))
            && self.host.4 == host.4
            && self.host.3 == host.3
            && self.host.0 == host.0
            // SAFETY: both proxies are kept on this MTA.
            && unsafe {
                client.CompareElements(&self.host.1, &host.1).is_ok_and(|v| v.as_bool())
                    && client.CompareElements(&self.leaf, leaf).is_ok_and(|v| v.as_bool())
            }
    }

    // Receipt-only path for an edit proxy whose UIA point stays at zero.
    // Never infer successful delivery from a status label or a caret alone.
    fn placement(
        &self,
        client: &IUIAutomation,
        source: &ShortcutSource,
        target: &Target,
        expected: &str,
        current: impl Fn() -> bool,
    ) -> Option<()> {
        let status = self.status.as_ref()?;
        let before = self.position?;
        let caret = self.caret.as_ref()?;
        if !caret.at_start
            || self.host.2.is_some()
            || expected.len() > super::windows::MAX_RECEIPT_BYTES
        {
            return None;
        }
        let columns = status::columns(expected)?;
        // Let the host consume the batch before inspecting its deferred
        // status and system caret. No input, focus request or deadline reset.
        let sample_at = Instant::now() + FIRST_SAMPLE;
        target.stage(6);
        loop {
            if !current() {
                return None;
            }
            let left = sample_at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(8)));
        }
        let mut first = None;
        while current() {
            let step = if first.is_none() { 10 } else { 30 };
            target.stage(step);
            let mut observed = None;
            let mut indicator = None;
            if observe(
                client,
                source,
                &current,
                &mut observed,
                &|_| {},
                &mut indicator,
                true,
            )? != Evidence::VirtualEdit
            {
                return None;
            }
            target.stage(step + 1);
            let (leaf, host) = observed?;
            if !self.same(client, &target.token, &leaf, &host) || host.2.is_some() {
                return None;
            }
            target.stage(step + 2);
            if !caret.matches(self.pattern.as_ref()?) {
                return None;
            }
            target.stage(step + 3);
            let point = physical_caret(source)?;
            target.stage(step + 4);
            // SAFETY: compare the live foreground leaf after the metadata reads.
            if !current()
                || !unsafe { client.CompareElements(&self.leaf, &client.GetFocusedElement().ok()?) }
                    .ok()?
                    .as_bool()
            {
                return None;
            }
            target.stage(step + 5);
            let indicator = indicator?;
            target.stage(step + 6);
            let advanced =
                status.advanced(client, &indicator, columns, || target.stage(step + 7))?;
            target.stage(step + 8);
            if status::sample(before, &mut first, point, advanced)? {
                target.stage(50);
                return current().then_some(());
            }
            target.stage(if first.is_some() {
                20
            } else if advanced {
                21
            } else {
                22
            });
            std::thread::sleep(Duration::from_millis(12));
        }
        None
    }

    fn confirms(
        &self,
        client: &IUIAutomation,
        expected: &str,
        source: &ShortcutSource,
        target: &Target,
        current: impl Fn() -> bool,
    ) -> Option<()> {
        if expected.is_empty() || expected.len() > super::windows::MAX_RECEIPT_BYTES || !current() {
            return None;
        }
        let caret = self.caret.as_ref()?;
        let pattern = self.pattern.as_ref()?;
        // SAFETY: compare element identity only on the original apartment.
        let focused = || {
            current()
                && unsafe {
                    client
                        .GetFocusedElement()
                        .and_then(|live| client.CompareElements(&self.leaf, &live))
                        .is_ok_and(|v| v.as_bool())
                }
        };
        let high = std::cell::Cell::new(0u8);
        let mark = |v: u8| {
            if self.host.2.is_none()
                && target.provider_source().is_some()
                && target.receipt_stage.is_some()
                && v > high.get()
            {
                high.set(v);
                target.stage(v);
            }
        };
        while current() {
            if let Some((after, span, tracked)) = caret.delta(pattern, self.extent, expected, &mark)
            {
                mark(110);
                if !current() {
                    return None;
                }
                let exact = if let Some(before) = self.host.2
                    && let Some(units) = console::plain_units(expected)
                {
                    // Only an explicitly confirmed prompt has a pinned cell.
                    // FindText can return a one-past endpoint even on a bounded range.
                    match console::echo(
                        source.original_window().0,
                        before,
                        (&caret.range, &after.range),
                        &span,
                        units,
                        expected,
                        || after.matches(pattern) && focused() && current(),
                    ) {
                        Some(false) => return None,
                        Some(true) => true,
                        None => false,
                    }
                } else {
                    // SAFETY: search only the clone between the two actual carets.
                    mark(111);
                    unsafe {
                        span.FindText(&windows::core::BSTR::from(expected), false, false)
                            .is_ok_and(|found| {
                                [TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End]
                                    .into_iter()
                                    .all(|side| {
                                        mark(if side == TextPatternRangeEndpoint_Start {
                                            112
                                        } else {
                                            113
                                        });
                                        found.CompareEndpoints(side, &span, side) == Ok(0)
                                    })
                            })
                    }
                };
                if exact {
                    mark(114);
                    if let Some(before) = self.host.2 {
                        let cell = console::visible(
                            source.original_window().0,
                            &after.range,
                            before.unknown,
                        )?;
                        if !console::same_line(Some(before), Some(cell)) || !after.matches(pattern)
                        {
                            return None;
                        }
                    }
                    if let Some(before) = tracked {
                        mark(115);
                        let final_point = Caret::read(pattern)?;
                        mark(116);
                        before
                            .advance(extent::Extent::measure(&final_point, pattern)?, expected)?;
                        mark(117);
                        if !after.matches(pattern) {
                            return None;
                        }
                    }
                    mark(118);
                    return (focused() && current()).then(|| mark(119));
                }
            }
            std::thread::sleep(Duration::from_millis(6));
        }
        None
    }
}

// A virtual receiver requires a present provider and explicit selection.
fn eligible<P, W>(
    pattern: Option<P>,
    bind: impl FnOnce(P) -> W,
    prove: impl FnOnce(&W) -> bool,
) -> Option<W> {
    pattern.map(bind).filter(prove)
}

#[test]
fn missing_or_conflicting_receipt_witness_never_enables_insertion() {
    let bind = |range: (usize, usize)| range;
    let prove = |&(first, last): &(usize, usize)| first == last;
    assert!(eligible(None, bind, |_| panic!("no provider to query")).is_none());
    assert!(eligible(Some((0, 1)), bind, prove).is_none());
    assert!(eligible(Some((0, 0)), bind, prove).is_some());
}

struct Request {
    check: Check,
    until: Instant,
    identity: ShortcutSource,
    reply: oneshot::Sender<(Evidence, Option<Target>)>,
}

static BUSY: AtomicBool = AtomicBool::new(false);
static SENDER: OnceLock<Option<SyncSender<Request>>> = OnceLock::new();

// Initialize the COM client off the UI thread once a hotkey exists. The
// worker sleeps without inspecting any element until a real invocation.
pub(super) fn warm_client() {
    let _ = SENDER.get_or_init(start);
}

fn start() -> Option<SyncSender<Request>> {
    let (send, receive) = sync_channel::<Request>(1);
    std::thread::Builder::new()
        .name("blitz-observer".into())
        .spawn(move || {
            // SAFETY: all automation objects live and are dropped on this MTA.
            let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            let client: Option<IUIAutomation> = if initialized {
                unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.ok()
            } else {
                None
            };
            if let Some(c) = client
                .as_ref()
                .and_then(|c| c.cast::<IUIAutomation2>().ok())
            {
                unsafe {
                    let _ = c.SetConnectionTimeout(80);
                    let _ = c.SetTransactionTimeout(80);
                }
            }
            let mut witness: Option<Witness> = None;
            loop {
                let req = match receive.recv_timeout(Duration::from_secs(1)) {
                    Ok(r) => r,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if witness
                            .as_ref()
                            .is_some_and(|w| w.token.strong_count() == 0)
                        {
                            witness = None;
                        }
                        continue;
                    }
                    Err(_) => break,
                };
                let mut leaf = None;
                let mut status = None;
                let current = || {
                    !req.reply.is_closed()
                        && Instant::now() < req.until
                        && match &req.check {
                            Check::Receipt(t, _) if t.provider_source().is_some() => {
                                req.identity.same_receiver()
                            }
                            _ => req.identity.is_current(),
                        }
                };
                let phase = |value| {
                    if let Check::Bind(Some(phase)) = &req.check {
                        phase.store(value, Ordering::Relaxed);
                    }
                };
                // Never let preparing a packet (including the draft title
                // query) separate a fresh provider observation from dispatch.
                let prepared = match &req.check {
                    Check::Submit(t, origin, text, attempt) if current() && attempt.live() => {
                        t.prepare_unicode(*origin, text)
                    }
                    _ => None,
                };
                // A bound empty proxy requires two complete samples including
                // the selection indicator. Do not spend the first round trip
                // collecting a third sample without that indicator.
                let mut evidence = if !current()
                    || !req.identity.ordinary_peer()
                    || (matches!(&req.check, Check::Submit(..)) && prepared.is_none())
                {
                    Evidence::Protected
                } else if let Check::Receipt(t, text) = &req.check
                    && witness.as_ref().is_some_and(|w| w.status.is_some())
                {
                    t.stage(5);
                    match (client.as_ref(), witness.take()) {
                        (Some(c), Some(w))
                            if t.provider_source().is_some()
                                && !t.console()
                                && w.placement(c, &req.identity, t, text, || {
                                    current() && t.has_focus()
                                })
                                .is_some() =>
                        {
                            Evidence::PlacementObserved
                        }
                        _ => Evidence::NoReceipt,
                    }
                } else {
                    client
                        .as_ref()
                        .and_then(|c| {
                            observe(
                                c,
                                &req.identity,
                                &current,
                                &mut leaf,
                                &phase,
                                &mut status,
                                matches!(req.check, Check::Bind(_) | Check::Submit(..)),
                            )
                        })
                        .unwrap_or(Evidence::Unavailable)
                };
                let mut native = None;
                if current()
                    && matches!(
                        evidence,
                        Evidence::NativeEdit | Evidence::CaretEdit | Evidence::VirtualEdit
                    )
                    && let (Some(c), Some((leaf, host))) = (&client, leaf)
                {
                    match &req.check {
                        Check::Bind(_) => {
                            phase(if host.2.is_some_and(|cell| cell.unknown.contains(&true)) {
                                27
                            } else {
                                5
                            });
                            witness = None;
                            if evidence == Evidence::NativeEdit {
                                // Never fall through to system keyboard input on
                                // a refused Standard Edit (selection, capacity...).
                                if let Some(t) = req.identity.target(req.until)
                                    && t.rich_receipt() == host.4
                                    && current()
                                {
                                    witness = Some(Witness {
                                        host,
                                        token: Arc::downgrade(&t.token),
                                        // SAFETY: hold the original provider for a bounded
                                        // receipt if it exists; never query Value for text.
                                        pattern: unsafe {
                                            leaf.GetCurrentPatternAs(UIA_TextPatternId).ok()
                                        },
                                        leaf,
                                        caret: None,
                                        extent: None,
                                        position: None,
                                        status: None,
                                    });
                                    if let Some(w) = &mut witness {
                                        w.caret = w.pattern.as_ref().and_then(Caret::read);
                                    }
                                    if witness.as_ref().is_some_and(|w| {
                                        w.host.3 != UIA_DocumentControlTypeId || w.caret.is_some()
                                    }) {
                                        native = Some(t);
                                    } else {
                                        witness = None;
                                        evidence = Evidence::NoReceipt;
                                    }
                                } else {
                                    evidence = Evidence::NoReceipt;
                                }
                            } else if let Some(t) = Target::at_caret(
                                &req.identity,
                                host.2.is_some(),
                                evidence == Evidence::CaretEdit
                                    && host.3 == UIA_EditControlTypeId
                                    && host.0 == req.identity.original_window().0,
                            ) {
                                // SAFETY: same guarded focused leaf, metadata only.
                                let pattern = unsafe {
                                    leaf.GetCurrentPatternAs::<IUIAutomationTextPattern>(
                                        UIA_TextPatternId,
                                    )
                                    .ok()
                                };
                                witness = eligible(
                                    pattern,
                                    |pattern| Witness {
                                        host,
                                        status,
                                        token: Arc::downgrade(&t.token),
                                        leaf,
                                        position: physical_caret(&req.identity),
                                        caret: Caret::read(&pattern),
                                        extent: None,
                                        pattern: Some(pattern),
                                    },
                                    |w| current() && w.caret.is_some(),
                                );
                                if evidence == Evidence::VirtualEdit
                                    && witness.as_ref().is_some_and(|w| {
                                        w.position.is_none()
                                            && w.caret.as_ref().is_some_and(|p| p.at_start)
                                    })
                                {
                                    witness = None;
                                    evidence = Evidence::MissingPosition;
                                } else if witness.is_some() {
                                    native = Some(t);
                                } else {
                                    evidence = Evidence::NoReceipt;
                                }
                            }
                        }
                        Check::Recheck(token) => {
                            if let Some(w) = &witness
                                && w.same(c, token, &leaf, &host)
                                && current()
                            {
                                if evidence == Evidence::NativeEdit
                                    && w.pattern.as_ref().is_none_or(|p| {
                                        w.caret.as_ref().is_some_and(|a| a.matches(p))
                                    })
                                    && current()
                                {
                                    native = req.identity.target(req.until);
                                }
                            }
                        }
                        Check::Submit(t, _, text, attempt) => {
                            if let (Some(w), Some(batch)) = (&mut witness, prepared)
                                && w.same(c, &t.token, &leaf, &host)
                                && w.host.2 == host.2
                                && match (&w.status, &status) {
                                    (None, None) => true,
                                    (Some(a), Some(b)) => a.same(c, b),
                                    _ => false,
                                }
                                && current()
                            {
                                if evidence == Evidence::CaretEdit {
                                    t.stage(61);
                                }
                                // Optional receipt metadata only. Capture before the existing
                                // final position, selection, focus, deadline and one-shot gates.
                                if evidence == Evidence::CaretEdit
                                    && host.3 == UIA_EditControlTypeId
                                    && host.2.is_none()
                                    && w.status.is_none()
                                    && host.0 == req.identity.original_window().0
                                    && req.identity.focused_handle() == Some(host.0)
                                    && text.len() <= super::windows::MAX_RECEIPT_BYTES
                                {
                                    w.extent = w.caret.as_ref().zip(w.pattern.as_ref()).and_then(
                                        |(point, pattern)| extent::Extent::measure(point, pattern),
                                    );
                                }
                                // SAFETY: compare only element identity immediately before dispatch.
                                let focused = || unsafe {
                                    c.GetFocusedElement()
                                        .and_then(|live| c.CompareElements(&w.leaf, &live))
                                        .is_ok_and(|same| same.as_bool())
                                };
                                if !same_position(
                                    evidence == Evidence::VirtualEdit
                                        && w.caret.as_ref().is_some_and(|p| p.at_start),
                                    w.position,
                                    || physical_caret(&req.identity),
                                ) {
                                    if evidence == Evidence::CaretEdit {
                                        t.stage(62);
                                    }
                                    super::trace("submit", "physical_caret_changed");
                                } else if !w.caret.as_ref().is_some_and(|point| {
                                    w.pattern.as_ref().is_some_and(|p| point.matches(p))
                                }) {
                                    if evidence == Evidence::CaretEdit {
                                        t.stage(63);
                                    }
                                    super::trace("submit", "selection_changed");
                                } else if batch.dispatch(attempt, req.until, || {
                                    current() && focused() && current()
                                }) {
                                    evidence = completed_batch(
                                        evidence,
                                        w.status.as_ref().map(|s| s.zero_area),
                                        status.as_ref().map(|s| s.zero_area),
                                        w.extent.is_some(),
                                    );
                                } else if evidence == Evidence::CaretEdit {
                                    t.stage(64);
                                }
                            } else {
                                if evidence == Evidence::CaretEdit {
                                    t.stage(65);
                                }
                                super::trace("submit", "leaf_changed");
                            }
                        }
                        Check::Receipt(t, text) => {
                            if let Some(original) = witness.take()
                                && original.same(c, &t.token, &leaf, &host)
                                && t.console() == original.host.2.is_some()
                                && console::receipt_start(original.host.2, host.2)
                                && current()
                            {
                                let native = t.provider_source().is_none();
                                let delta = !native
                                    || (evidence == Evidence::NativeEdit
                                        && t.native_delta(text, req.until));
                                if native && delta && original.pattern.is_none() {
                                    super::trace("receipt", "native_delta_only");
                                }
                                // The Windows message carried CRLF. RichEdit's Text range
                                // exposes a single CR per paragraph, even in an empty field.
                                let expected = receipt_needle(text, t.rich_receipt());
                                if evidence == Evidence::CaretEdit {
                                    t.stage(if original.extent.is_some() { 67 } else { 66 });
                                }
                                if delta
                                    && original
                                        .confirms(c, &expected, &req.identity, t, || {
                                            current() && t.has_focus()
                                        })
                                        .is_some()
                                {
                                    evidence = Evidence::Confirmed;
                                }
                            }
                        }
                    }
                }
                // Reading the selection, attributes and caret can itself span
                // a change between virtual inputs sharing the same HWND.
                if matches!(&req.check, Check::Bind(_)) && native.is_some() {
                    // SAFETY: both elements belong to this observer apartment.
                    let same = current()
                        && client
                            .as_ref()
                            .zip(witness.as_ref())
                            .is_some_and(|(c, w)| unsafe {
                                c.GetFocusedElement()
                                    .and_then(|live| c.CompareElements(&w.leaf, &live))
                                    .is_ok_and(|matched| matched.as_bool())
                            })
                        && current();
                    if !same {
                        native = None;
                        witness = None;
                        evidence = Evidence::Unrelated;
                    }
                }
                if cfg!(debug_assertions)
                    && std::env::var_os("TEXZI_TRACE_BLITZ").as_deref()
                        == Some(std::ffi::OsStr::new("1"))
                {
                    let stage = match req.check {
                        Check::Bind(_) => "bind",
                        Check::Recheck(_) => "recheck",
                        Check::Submit(..) => "submit",
                        Check::Receipt(..) => "receipt",
                    };
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "blitz stage={stage} evidence={evidence:?} physical={}",
                        witness.as_ref().is_some_and(|w| w.position.is_some())
                    );
                }
                BUSY.store(false, Ordering::Release);
                let _ = req.reply.send((evidence, native));
            }
            drop(witness);
            drop(client);
            if initialized {
                unsafe { CoUninitialize() }
            }
        })
        .ok()?;
    Some(send)
}

type Pending = Result<oneshot::Receiver<(Evidence, Option<Target>)>, Evidence>;
pub(super) struct Preflight {
    pending: Pending,
    phase: Option<Arc<std::sync::atomic::AtomicU8>>,
}
// Enqueue at the hotkey, before display lookup and the engine hop. No COM
// calls or waits here. A dropped notice closes its own single-use reply.
pub(super) fn begin_preflight(identity: &ShortcutSource, until: Instant) -> Preflight {
    // Per-request, metadata-only diagnostics. A late worker cannot overwrite a
    // subsequent invocation. Never expose a handle, process, text or position.
    let phase = (std::env::var_os("TEXZI_TRACE_BLITZ").as_deref()
        == Some(std::ffi::OsStr::new("1")))
    .then(|| Arc::new(std::sync::atomic::AtomicU8::new(0)));
    Preflight {
        pending: enqueue(Check::Bind(phase.clone()), identity, until),
        phase,
    }
}
pub(super) async fn preflight(
    preflight: Preflight,
    until: Instant,
    started: Instant,
) -> (Evidence, Option<Target>, Option<String>) {
    let Preflight { pending, phase } = preflight;
    let (evidence, mut target) = finish(pending, until).await;
    if matches!(evidence, Evidence::VirtualEdit | Evidence::CaretEdit)
        && let Some(t) = &mut target
    {
        t.receipt_stage = phase.clone();
    }
    let report = phase.map(|stage| {
        let ms = started.elapsed().as_millis().min(9999);
        let step = stage.load(Ordering::Relaxed);
        let permit = u8::from(target.is_some());
        format!("B2/{step}/{evidence:?}/{permit}/{ms}")
    });
    if evidence == Evidence::CaretEdit
        && let Some(t) = &target
    {
        // Report only categorical failures in the existing opt-in synthetic trace.
        t.stage(60);
    }
    (evidence, target, report)
}
pub(super) async fn recheck(
    identity: &ShortcutSource,
    until: Instant,
    token: Arc<()>,
) -> Option<Target> {
    request(Check::Recheck(token), identity, until).await.1
}
pub(super) async fn submit(
    target: Target,
    origin: super::windows::Origin,
    text: String,
    attempt: super::delivery::Attempt,
    until: Instant,
) -> Result<(), super::windows::InsertError> {
    use super::windows::InsertError;
    let fresh = target
        .submission_source()
        .ok_or(InsertError::NotDelivered)?;
    target.stage(1);
    let (result, _) = request(
        Check::Submit(target.clone(), origin, text.clone(), attempt.clone()),
        &fresh,
        until,
    )
    .await;
    if result == Evidence::Timeout
        && let Some(stage) = &target.receipt_stage
    {
        stage.fetch_or(128, Ordering::Relaxed);
    }
    let delta = match result {
        Evidence::SubmittedProxy => ObservedDelta::Proxy(text),
        Evidence::SubmittedMeasured => ObservedDelta::Measured(text),
        Evidence::Submitted => ObservedDelta::Text(text),
        _ if attempt.cancel() => return Err(InsertError::NotDelivered),
        _ => return Err(InsertError::Unconfirmed),
    };
    target.confirm_delta(delta).await
}

// Called only on a full send. A measured text receipt still requires
// exact content; it never enters the placement-only proxy path.
fn completed_batch(
    kind: Evidence,
    bound: Option<bool>,
    submitted: Option<bool>,
    measured: bool,
) -> Evidence {
    match (kind, bound, submitted) {
        (Evidence::VirtualEdit, Some(true), Some(true)) => Evidence::SubmittedProxy,
        (Evidence::CaretEdit, None, None) if measured => Evidence::SubmittedMeasured,
        (_, None, None) => Evidence::Submitted,
        _ => Evidence::NoReceipt,
    }
}

#[test]
fn extended_observation_requires_a_measured_edit_or_both_proxy_witnesses() {
    use Evidence::*;
    assert_eq!(
        completed_batch(VirtualEdit, Some(true), Some(true), false),
        SubmittedProxy
    );
    assert_eq!(
        completed_batch(CaretEdit, None, None, true),
        SubmittedMeasured
    );
    for kind in [VirtualEdit, NativeEdit] {
        assert_eq!(completed_batch(kind, None, None, true), Submitted);
    }
    for kind in [VirtualEdit, CaretEdit, NativeEdit] {
        assert_eq!(completed_batch(kind, None, None, false), Submitted);
        for (a, b) in [
            (Some(false), Some(true)),
            (Some(true), Some(false)),
            (None, Some(true)),
            (Some(true), None),
        ] {
            assert_eq!(completed_batch(kind, a, b, true), NoReceipt);
        }
    }
    assert_eq!(
        completed_batch(CaretEdit, Some(true), Some(true), true),
        NoReceipt
    );
}

fn receipt_window(delta: ObservedDelta) -> (String, Duration) {
    match delta {
        ObservedDelta::Proxy(text) | ObservedDelta::Measured(text) => (text, EXTENDED_RECEIPT),
        ObservedDelta::Text(text) => (text, BUDGET),
    }
}

pub(super) async fn receipt(
    identity: &ShortcutSource,
    target: Target,
    delta: ObservedDelta,
) -> Evidence {
    let (expected, budget) = receipt_window(delta);
    let stage = target.receipt_stage.clone();
    let answer = request(
        Check::Receipt(target, expected),
        identity,
        Instant::now() + budget,
    )
    .await
    .0;
    if answer == Evidence::Timeout
        && let Some(stage) = stage
    {
        stage.fetch_or(128, Ordering::Relaxed);
    }
    answer
}
async fn request(
    check: Check,
    identity: &ShortcutSource,
    until: Instant,
) -> (Evidence, Option<Target>) {
    finish(enqueue(check, identity, until), until).await
}
fn enqueue(check: Check, identity: &ShortcutSource, until: Instant) -> Pending {
    if Instant::now() >= until {
        return Err(Evidence::Timeout);
    }
    let Some(queue) = SENDER.get_or_init(start) else {
        return Err(Evidence::Unavailable);
    };
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(Evidence::Busy);
    }
    let (reply, receive) = oneshot::channel();
    if queue
        .try_send(Request {
            check,
            identity: identity.clone(),
            until,
            reply,
        })
        .is_err()
    {
        BUSY.store(false, Ordering::Release);
        return Err(Evidence::Unavailable);
    }
    Ok(receive)
}
#[test]
fn only_complete_measured_or_proxy_receipts_can_outlast_the_first_120ms_observation() {
    use std::task::{Context, Poll, Waker};
    for (kind, elapsed, reply, expected) in [
        (
            ObservedDelta::Text("你好".into()),
            150,
            Evidence::Confirmed,
            Evidence::Timeout,
        ),
        (
            ObservedDelta::Proxy("你好".into()),
            150,
            Evidence::PlacementObserved,
            Evidence::PlacementObserved,
        ),
        (
            ObservedDelta::Measured("你好".into()),
            250,
            Evidence::Confirmed,
            Evidence::Confirmed,
        ),
        (
            ObservedDelta::Measured("你好".into()),
            250,
            Evidence::NoReceipt,
            Evidence::NoReceipt,
        ),
        (
            ObservedDelta::Measured("你好".into()),
            801,
            Evidence::Confirmed,
            Evidence::Timeout,
        ),
    ] {
        let (text, budget) = receipt_window(kind);
        assert_eq!(text, "你好");
        assert!(budget <= Duration::from_millis(800));
        let (tx, rx) = oneshot::channel();
        assert!(tx.send((reply, None)).is_ok());
        let start = Instant::now();
        let elapsed = Duration::from_millis(elapsed);
        let mut reply = std::pin::pin!(finish(Ok(rx), start - elapsed + budget));
        let Poll::Ready((outcome, None)) =
            std::future::Future::poll(reply.as_mut(), &mut Context::from_waker(Waker::noop()))
        else {
            panic!("expected a bounded reply")
        };
        assert_eq!(outcome, expected);
    }
    assert_eq!(BUDGET, Duration::from_millis(120));
}

#[test]
fn queued_preflight_preserves_deadline_and_cancels_abandoned_notices() {
    use std::task::{Context, Poll, Waker};
    for expired in [false, true] {
        let (tx, rx) = oneshot::channel();
        assert!(tx.send((Evidence::Protected, None)).is_ok());
        let until = Instant::now()
            + if expired {
                Duration::ZERO
            } else {
                Duration::from_secs(1)
            };
        let mut reply = std::pin::pin!(finish(Ok(rx), until));
        let Poll::Ready((status, None)) =
            std::future::Future::poll(reply.as_mut(), &mut Context::from_waker(Waker::noop()))
        else {
            panic!("expected one bounded reply")
        };
        assert_eq!(
            status,
            if expired {
                Evidence::Timeout
            } else {
                Evidence::Protected
            }
        );
    }
    let (tx, rx) = oneshot::channel();
    drop(Preflight {
        pending: Ok(rx),
        phase: None,
    });
    assert!(tx.is_closed());
}

async fn finish(pending: Pending, until: Instant) -> (Evidence, Option<Target>) {
    let mut receive = match pending {
        Ok(r) => r,
        Err(e) => return (e, None),
    };
    while Instant::now() < until {
        match receive.try_recv() {
            Ok(answer) if Instant::now() < until => return answer,
            Err(oneshot::error::TryRecvError::Empty) => {
                nsh_core::element::timer(Duration::from_millis(4)).await
            }
            _ => break,
        }
    }
    (Evidence::Timeout, None)
}

#[allow(non_upper_case_globals)] // Windows SDK control type IDs in patterns
fn observe(
    client: &IUIAutomation,
    source: &ShortcutSource,
    current: &impl Fn() -> bool,
    original: &mut Option<(IUIAutomationElement, Host)>,
    phase: &impl Fn(u8),
    status: &mut Option<status::Status>,
    before_input: bool,
) -> Option<Evidence> {
    // SAFETY: requests are scoped to one element. No COM object leaves the worker.
    unsafe {
        let cache = client.CreateCacheRequest().ok()?;
        cache.SetTreeScope(TreeScope_Element).ok()?;
        cache.SetTreeFilter(&client.RawViewCondition().ok()?).ok()?;
        for &property in PROPERTIES {
            cache.AddProperty(property).ok()?;
        }
        if !current() {
            return None;
        }
        phase(1);
        let leaf = client.GetFocusedElementBuildCache(&cache).ok()?;
        let strict = |node: &IUIAutomationElement, property| {
            let value = node.GetCachedPropertyValueEx(property, true).ok()?;
            Some((!client.CheckNotSupported(&value).ok()?.as_bool()).then_some(value))
        };
        let field = |node: &IUIAutomationElement, id| strict(node, id).flatten();
        let bit = |id| match strict(&leaf, id)? {
            Some(v) => boolean(&v).map(Some),
            None => Some(None),
        };
        let flag = |id| bit(id).flatten();
        let mapped = source.console_pair();
        // The system 50W provider can omit Offscreen. Never treat that
        // as false for other controls, or accept an unsupported Password.
        let offscreen = bit(UIA_IsOffscreenPropertyId)?;
        // Keep every previously supported explicit-false provider on its
        // established single-line path. Only the measured system proxy has
        // this missing-property profile and a real native child/caret.
        let rich = offscreen.is_none() && mapped.is_none() && source.rich_field();
        if rich
            && (bit(UIA_IsPasswordPropertyId)? != Some(false)
                || leaf.CurrentIsPassword().ok()?.as_bool()
                || leaf.CurrentIsOffscreen().ok()?.as_bool())
        {
            return Some(Evidence::Protected);
        }
        let Some(unknown) = console::safety(
            mapped.is_some() || rich,
            [bit(UIA_IsPasswordPropertyId), Some(offscreen)],
        ) else {
            return Some(Evidence::Protected);
        };
        if flag(UIA_IsEnabledPropertyId) != Some(true)
            || flag(UIA_HasKeyboardFocusPropertyId) != Some(true)
        {
            return Some(Evidence::Protected);
        }
        let ty = UIA_CONTROLTYPE_ID(i32::try_from(&field(&leaf, UIA_ControlTypePropertyId)?).ok()?);
        let kind = match ty {
            UIA_EditControlTypeId | UIA_GroupControlTypeId => Evidence::FocusedEdit,
            UIA_DocumentControlTypeId | UIA_CustomControlTypeId | UIA_TextControlTypeId => {
                Evidence::FocusedDocument
            }
            _ => return Some(Evidence::Unsupported),
        };
        let native =
            |node: &IUIAutomationElement| match strict(node, UIA_NativeWindowHandlePropertyId)? {
                Some(value) => i32::try_from(&value).ok().map(|v| v as u32 as usize),
                None => node.CurrentNativeWindowHandle().ok().map(|h| h.0 as usize),
            };
        let pid = |node: &IUIAutomationElement| {
            i32::try_from(&field(node, UIA_ProcessIdPropertyId)?)
                .ok()
                .map(|v| v as u32)
        };
        phase(2);
        // Ask UIA for the nearest native host, not just any matching root.
        // An intervening sibling/overlay must veto even within the same PID.
        // A renderer can nest the focus well below the old 32-parent limit.
        let process = pid(&leaf)?;
        let standard = source.standard_edit();
        let mut leaf_handle = native(&leaf)?;
        let initial_handle = leaf_handle;
        if standard || rich {
            // Classic proxies may cache a missing/zero handle. Only the
            // actual focused Edit may supply a replacement identity.
            let expected = source.focused_handle()?;
            let live = leaf.CurrentNativeWindowHandle().ok()?.0 as usize;
            let own = client
                .ElementFromHandle(windows::Win32::Foundation::HWND(expected as _))
                .ok()?;
            if !native_identity(
                expected,
                leaf_handle,
                live,
                client.CompareElements(&own, &leaf).ok()?.as_bool(),
            ) {
                phase(41);
                return Some(Evidence::Unrelated);
            }
            leaf_handle = live;
        }
        let (handle, host) = if let Some((hwnd, owner, provider)) = source.console_pair() {
            phase(25);
            // A classic terminal exposes one focused screen document in
            // the linked provider, not in the mapped HWND owner. Never
            // accept an arbitrary same-window process or another native child.
            if process != provider
                || ty != UIA_DocumentControlTypeId
                || leaf_handle != 0
                || !leaf.CurrentNativeWindowHandle().ok()?.0.is_null()
            {
                return Some(Evidence::Unrelated);
            }
            let root = client
                .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd as _))
                .ok()?;
            // Current values can veto, but cannot replace unsupported evidence.
            if leaf.CurrentIsPassword().ok()?.as_bool() || leaf.CurrentIsOffscreen().ok()?.as_bool()
            {
                return Some(Evidence::Protected);
            }
            console::only_document(client, &root, &leaf)?;
            let walker = client.RawViewWalker().ok()?;
            let mut node = leaf.clone();
            let mut left = 12;
            loop {
                if !current() || left == 0 {
                    return None;
                }
                left -= 1;
                let who = pid(&node)?;
                let h = native(&node)?;
                let at_root = client.CompareElements(&node, &root).ok()?.as_bool();
                if !console_node(owner, provider, hwnd, who, h, at_root) {
                    return Some(Evidence::Unrelated);
                }
                if at_root {
                    break (hwnd, node);
                }
                node = walker.GetParentElementBuildCache(&node, &cache).ok()?;
            }
        } else if leaf_handle != 0 {
            let h = leaf_handle;
            if !source.owns(h, process) {
                phase(21);
                return Some(Evidence::Unrelated);
            }
            (h, leaf.clone())
        } else {
            // Chromium exposes a non-control accessibility host below the
            // focused root. Ask for the closest nonzero native ancestor in
            // one trip. A matched property condition alone proves nothing.
            let zero = client
                .CreatePropertyCondition(
                    UIA_NativeWindowHandlePropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(0i32),
                )
                .ok()?;
            let walker = client
                .CreateTreeWalker(&client.CreateNotCondition(&zero).ok()?)
                .ok()?;
            let cache = client.CreateCacheRequest().ok()?;
            cache.SetTreeScope(TreeScope_Element).ok()?;
            cache.SetTreeFilter(&client.RawViewCondition().ok()?).ok()?;
            cache.AddProperty(UIA_NativeWindowHandlePropertyId).ok()?;
            cache.AddProperty(UIA_ProcessIdPropertyId).ok()?;
            if !current() {
                return None;
            }
            let node = walker.NormalizeElementBuildCache(&leaf, &cache).ok()?;
            let h = native(&node)?;
            if h == 0 {
                phase(22);
                return Some(Evidence::Unrelated);
            }
            if pid(&node)? != process {
                phase(23);
                return Some(Evidence::Unrelated);
            }
            if !source.owns(h, process) && !source.renderer_host(h, process) {
                phase(24);
                return Some(Evidence::Unrelated);
            }
            (h, node)
        };
        if !current() {
            return None;
        }
        phase(3);
        let value_available = Some(checked_value(
            bit(UIA_IsValuePatternAvailablePropertyId),
            || available(&leaf, UIA_ValuePatternId, None),
        )?);
        let text_available = Some(available(
            &leaf,
            UIA_TextPatternId,
            bit(UIA_IsTextPatternAvailablePropertyId)?,
        )?);
        let text_edit = text_edit_available(&leaf, bit(UIA_IsTextEditPatternAvailablePropertyId)?)?;
        if ty == UIA_GroupControlTypeId {
            // A contenteditable host may expose Group. Require actual editing
            // patterns and a writable, owned selection; Group alone says nothing.
            if !editable_group(
                leaf_handle,
                source.renderer_host(handle, process),
                flag(UIA_IsKeyboardFocusablePropertyId),
                text_available,
                flag(UIA_IsTextEditPatternAvailablePropertyId),
                value_available?,
                available(
                    &leaf,
                    UIA_TextPattern2Id,
                    bit(UIA_IsTextPattern2AvailablePropertyId)?,
                )?,
            ) {
                return Some(Evidence::Unsupported);
            }
        }
        if mapped.is_some()
            && (value_available?
                || available(
                    &leaf,
                    UIA_TextPattern2Id,
                    bit(UIA_IsTextPattern2AvailablePropertyId)?,
                )?
                || text_edit
                || text_available != Some(true))
        {
            return Some(Evidence::Unsupported);
        }
        if value_available == Some(true) {
            let value: IUIAutomationValuePattern =
                leaf.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
            if value.CurrentIsReadOnly().ok()?.as_bool() {
                return Some(Evidence::ReadOnly);
            }
        } else if text_available != Some(true) {
            return Some(Evidence::Unsupported);
        }
        if !current()
            || !client
                .CompareElements(&leaf, &client.GetFocusedElementBuildCache(&cache).ok()?)
                .ok()?
                .as_bool()
        {
            return None;
        }
        phase(4);
        // A missing/unsupported property value is not an explicit false.

        if text_edit {
            if !current() {
                return None;
            }
            let edit: IUIAutomationTextEditPattern =
                leaf.GetCurrentPatternAs(UIA_TextEditPatternId).ok()?;
            // GetActiveComposition returns S_OK + null for no composition.
            // Preserve that distinction from errors at the COM boundary.
            let mut ptr = std::ptr::null_mut();
            let hr = (edit.vtable().GetActiveComposition)(edit.as_raw(), &mut ptr);
            if !ptr.is_null() {
                drop(IUIAutomationTextRange::from_raw(ptr));
                return Some(Evidence::Composing);
            }
            if hr.0 != 0 {
                return None;
            }
        }
        if rich
            && (!rich_profile(
                ty,
                initial_handle,
                flag(UIA_IsKeyboardFocusablePropertyId),
                text_available,
                flag(UIA_IsTextPattern2AvailablePropertyId),
                value_available,
                text_edit,
            ) || leaf.CurrentControlType().ok()? != ty
                || !single_surface(client, source)?
                || !current())
        {
            return Some(Evidence::Unsupported);
        }
        // CUIAutomation8 can expose a multiline Win32 Edit as Document.
        // Both native contracts require the exact focused child. Virtual
        // documents and prompts must stay on their own delivery paths.
        let native_document = (standard || rich) && ty == UIA_DocumentControlTypeId;
        let native_edit = if standard || rich {
            let accepted_kind = if rich
                || native_document
                    && initial_handle != 0
                    && leaf.CurrentControlType().ok()? == ty
                    && standard_document_patterns(
                        flag(UIA_IsKeyboardFocusablePropertyId),
                        text_available,
                        flag(UIA_IsTextPattern2AvailablePropertyId),
                        value_available,
                        text_edit,
                    ) {
                Evidence::FocusedEdit
            } else {
                kind
            };
            let role = match ty {
                UIA_DocumentControlTypeId => 42,
                UIA_CustomControlTypeId => 43,
                UIA_TextControlTypeId => 44,
                _ => 45,
            };
            let pid_again = pid(&leaf)?;
            if let Some(reason) = standard_mismatch(
                accepted_kind,
                role,
                source.focused_handle(),
                leaf_handle,
                process,
                pid_again,
                source.exact_leaf(leaf_handle, pid_again),
            ) {
                phase(reason);
                return Some(Evidence::Unrelated);
            }
            true
        } else {
            false
        };
        // A virtual editor is eligible only through its own retained selection.
        // The native ancestor above establishes ownership, never editability.
        if text_available == Some(true) {
            // UIA never grants an insertion by itself. Reject contradictory
            // provider state even for the native adapter. Only compare
            // endpoints; never read input content or names.
            let (pattern, range) = {
                let pattern: IUIAutomationTextPattern =
                    leaf.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
                let ranges = pattern.GetSelection().ok()?;
                if ranges.Length().ok()? != 1 || !current() {
                    return Some(Evidence::SelectionConflict);
                }
                let range = ranges.GetElement(0).ok()?;
                let start = TextPatternRangeEndpoint_Start;
                let end = TextPatternRangeEndpoint_End;
                if range.CompareEndpoints(start, &range, end).ok()? != 0 {
                    return Some(Evidence::SelectionConflict);
                }
                let read_only = if native_document || value_available != Some(true) {
                    range
                        .GetAttributeValue(UIA_IsReadOnlyAttributeId)
                        .ok()
                        .and_then(|v| boolean(&v))
                } else {
                    None
                };
                if (native_document && read_only != Some(false))
                    || !can_witness(value_available, text_available, read_only)
                {
                    return Some(if read_only == Some(true) {
                        Evidence::ReadOnly
                    } else {
                        kind
                    });
                }
                if flag(UIA_IsTextPattern2AvailablePropertyId) == Some(true) {
                    let p: IUIAutomationTextPattern2 =
                        leaf.GetCurrentPatternAs(UIA_TextPattern2Id).ok()?;
                    let mut active = Default::default();
                    let caret = p.GetCaretRange(&mut active).ok()?;
                    if !active.as_bool()
                        || range.CompareEndpoints(start, &caret, start).ok()? != 0
                        || range.CompareEndpoints(end, &caret, end).ok()? != 0
                    {
                        return Some(Evidence::SelectionConflict);
                    }
                }
                (pattern, range)
            };
            let cell = if !native_edit && needs_prompt(mapped.is_some(), kind, text_edit) {
                if mapped.is_none()
                    && (flag(UIA_IsKeyboardFocusablePropertyId) != Some(true)
                        || value_available != Some(false))
                {
                    return Some(Evidence::Unsupported);
                }
                let hwnd = source.original_window().0;
                phase(26);
                Some(console::visible(hwnd, &range, unknown)?)
            } else {
                None
            };
            let virtual_edit = text_edit
                && leaf_handle == 0
                && flag(UIA_IsTextPattern2AvailablePropertyId) != Some(true);
            if before_input && virtual_edit && kind == Evidence::FocusedEdit {
                phase(6);
                if !current() {
                    return None;
                }
                let start = TextPatternRangeEndpoint_Start;
                let at_start = range
                    .CompareEndpoints(start, &pattern.DocumentRange().ok()?, start)
                    .ok()?
                    == 0;
                let Some(guard) = status::guard(client, &host, &leaf, process as i32, at_start)
                else {
                    return Some(Evidence::AmbiguousProxy);
                };
                *status = guard;
            }
            *original = Some((leaf, Host(handle, host, cell, ty, rich)));
            current().then_some(if native_edit {
                Evidence::NativeEdit
            } else if virtual_edit {
                Evidence::VirtualEdit
            } else {
                Evidence::CaretEdit
            })
        } else if native_edit && value_available == Some(true) {
            *original = Some((leaf, Host(handle, host, None, ty, false)));
            current().then_some(Evidence::NativeEdit)
        } else {
            Some(kind)
        }
    }
}

fn receipt_needle(text: &str, rich: bool) -> std::borrow::Cow<'_, str> {
    if rich && text.contains("\r\n") {
        std::borrow::Cow::Owned(text.replace("\r\n", "\r"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[test]
fn only_a_pinned_rich_field_uses_logical_paragraph_marks() {
    let message = "## 标题\r\n\r\n  - 列表😀";
    assert_eq!(receipt_needle(message, true), "## 标题\r\r  - 列表😀");
    assert_eq!(receipt_needle(message, false), message);
    assert_eq!(receipt_needle("单行", true), "单行");
}

fn rich_profile(
    ty: UIA_CONTROLTYPE_ID,
    hwnd: usize,
    focusable: Option<bool>,
    text: Option<bool>,
    text2: Option<bool>,
    value: Option<bool>,
    editing: bool,
) -> bool {
    ty == UIA_DocumentControlTypeId
        && hwnd != 0
        && editing
        && [focusable, text, text2, value] == [Some(true); 4]
}

// No page identity is available on the single-field adapter. Reject tab
// hosts, including an equal-size page using the same HWND. Never read titles.
fn single_surface(client: &IUIAutomation, source: &ShortcutSource) -> Option<bool> {
    // SAFETY: query only control types under the original, pinned foreground root.
    unsafe {
        let root = client
            .ElementFromHandle(windows::Win32::Foundation::HWND(
                source.original_window().0 as _,
            ))
            .ok()?;
        let control = |ty: UIA_CONTROLTYPE_ID| {
            client
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &ty.0.into())
                .ok()
        };
        let tabs = client
            .CreateOrCondition(
                &control(UIA_TabControlTypeId)?,
                &control(UIA_TabItemControlTypeId)?,
            )
            .ok()?;
        Some(
            root.FindAll(TreeScope_Descendants, &tabs)
                .ok()?
                .Length()
                .ok()?
                == 0,
        )
    }
}

#[test]
fn rich_document_requires_the_full_native_50w_profile() {
    let yes = Some(true);
    let doc = UIA_DocumentControlTypeId;
    assert!(rich_profile(doc, 1, yes, yes, yes, yes, true));
    assert!(!rich_profile(
        UIA_EditControlTypeId,
        1,
        yes,
        yes,
        yes,
        yes,
        true
    ));
    assert!(!rich_profile(doc, 0, yes, yes, yes, yes, true));
    assert!(!rich_profile(doc, 1, yes, yes, yes, yes, false));
    for no in [None, Some(false)] {
        assert!(!rich_profile(doc, 1, no, yes, yes, yes, true));
        assert!(!rich_profile(doc, 1, yes, no, yes, yes, true));
        assert!(!rich_profile(doc, 1, yes, yes, no, yes, true));
        assert!(!rich_profile(doc, 1, yes, yes, yes, no, true));
    }
}

fn standard_document_patterns(
    focusable: Option<bool>,
    text: Option<bool>,
    text2: Option<bool>,
    value: Option<bool>,
    text_edit: bool,
) -> bool {
    [focusable, text, text2, value] == [Some(true); 4] && !text_edit
}
#[test]
fn classic_multiline_document_requires_the_full_uia8_profile() {
    let yes = Some(true);
    assert!(standard_document_patterns(yes, yes, yes, yes, false));
    assert!(!standard_document_patterns(yes, yes, yes, yes, true));
    for missing in [None, Some(false)] {
        assert!(!standard_document_patterns(missing, yes, yes, yes, false));
        assert!(!standard_document_patterns(yes, missing, yes, yes, false));
        assert!(!standard_document_patterns(yes, yes, missing, yes, false));
        assert!(!standard_document_patterns(yes, yes, yes, missing, false));
    }
}
// Report only a classification. Never emit provider IDs or handles.
fn standard_mismatch(
    kind: Evidence,
    role: u8,
    expected: Option<usize>,
    leaf: usize,
    first_pid: u32,
    current_pid: u32,
    exact: bool,
) -> Option<u8> {
    if expected.is_none() {
        Some(46)
    } else if leaf == 0 || expected != Some(leaf) {
        Some(47)
    } else if first_pid != current_pid {
        Some(48)
    } else if !exact {
        Some(49)
    } else if kind != Evidence::FocusedEdit {
        Some(role)
    } else {
        None
    }
}

#[test]
fn standard_rejection_separates_role_handle_and_pid_without_relaxing_identity() {
    let edit = Evidence::FocusedEdit;
    let doc = Evidence::FocusedDocument;
    assert_eq!(standard_mismatch(edit, 45, Some(3), 3, 8, 8, true), None);
    assert_eq!(standard_mismatch(doc, 42, Some(3), 3, 8, 8, true), Some(42));
    assert_eq!(standard_mismatch(edit, 45, None, 3, 8, 8, false), Some(46));
    assert_eq!(
        standard_mismatch(edit, 45, Some(3), 4, 8, 8, false),
        Some(47)
    );
    assert_eq!(
        standard_mismatch(edit, 45, Some(3), 3, 8, 9, false),
        Some(48)
    );
    assert_eq!(
        standard_mismatch(edit, 45, Some(3), 3, 8, 8, false),
        Some(49)
    );
}
fn native_identity(expected: usize, cached: usize, live: usize, same: bool) -> bool {
    expected != 0 && live == expected && (cached == 0 || cached == live) && same
}
fn console_node(
    owner: u32,
    provider: u32,
    root: usize,
    who: u32,
    hwnd: usize,
    at_root: bool,
) -> bool {
    (who == owner || who == provider)
        && if at_root {
            root != 0 && hwnd == root
        } else {
            hwnd == 0
        }
}

#[test]
fn a_zero_edit_cache_requires_the_live_original_hwnd_and_element() {
    assert!(native_identity(2, 0, 2, true));
    assert!(native_identity(2, 2, 2, true));
    for (cached, live, same) in [
        (0, 0, true),
        (1, 2, true),
        (0, 1, true),
        (0, 2, false),
        (2, 2, false),
    ] {
        assert!(!native_identity(2, cached, live, same));
    }
}
#[test]
fn console_ancestry_rejects_unrelated_providers_or_inner_native_windows() {
    assert!(console_node(12, 16, 100, 16, 0, false));
    assert!(!console_node(12, 16, 100, 16, 0, true));
    assert!(console_node(12, 16, 100, 12, 100, true));
    assert!(console_node(12, 16, 100, 16, 100, true));
    assert!(!console_node(12, 16, 100, 20, 0, false));
    assert!(!console_node(12, 16, 100, 16, 101, false));
    assert!(!console_node(12, 16, 100, 16, 101, true));
    assert!(!console_node(12, 16, 100, 16, 100, false));
}

fn editable_group(
    leaf: usize,
    renderer: bool,
    focusable: Option<bool>,
    text: Option<bool>,
    edit: Option<bool>,
    value: bool,
    text2: bool,
) -> bool {
    leaf == 0
        && renderer
        && focusable == Some(true)
        && text == Some(true)
        && edit == Some(true)
        && !value
        && !text2
}
#[test]
fn group_requires_focused_editable_renderer_evidence_51537994653() {
    let yes = Some(true);
    assert!(editable_group(0, true, yes, yes, yes, false, false));
    for no in [Some(false), None] {
        assert!(!editable_group(0, true, no, yes, yes, false, false));
        assert!(!editable_group(0, true, yes, no, yes, false, false));
        assert!(!editable_group(0, true, yes, yes, no, false, false));
    }
    assert!(!editable_group(0, false, yes, yes, yes, false, false));
    assert!(!editable_group(1, true, yes, yes, yes, false, false));
    assert!(!editable_group(0, true, yes, yes, yes, true, false));
    assert!(!editable_group(0, true, yes, yes, yes, false, true));
}
