//! A single bounded, observation-only COM apartment. Nothing here activates
//! a window, requests a value/name, or issues an editing command.
use super::windows::{ShortcutSource, Target};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Evidence {
    Busy,
    Timeout,
    Unavailable,
    Protected,
    Unrelated,
    ReadOnly,
    NativeEdit,
    NoReceipt,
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
                | Self::NativeEdit
                | Self::NoReceipt
                | Self::ReadOnly
                | Self::SelectionConflict
                | Self::Composing
        )
    }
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
    if cached.is_some() {
        return cached;
    }
    // SAFETY: retain the COM result only long enough to inspect its presence.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        let hr = (leaf.vtable().GetCurrentPattern)(leaf.as_raw(), UIA_TextEditPatternId, &mut ptr);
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
    Bind,
    Recheck(Arc<()>),
    Receipt(Target, String),
}

// This stays on the MTA. A window handle or a fresh provider with a
// similar accessibility tree cannot supply the original document witness.
struct Witness {
    token: Weak<()>,
    leaf: IUIAutomationElement,
    pattern: IUIAutomationTextPattern,
}

impl Witness {
    fn empty(&self, client: &IUIAutomation) -> bool {
        // SAFETY: only opaque ranges and ownership are compared on this MTA.
        unsafe {
            let Ok(document) = self.pattern.DocumentRange() else {
                return false;
            };
            document
                .GetEnclosingElement()
                .and_then(|owner| client.CompareElements(&self.leaf, &owner))
                .is_ok_and(|same| same.as_bool())
                && document.CompareEndpoints(
                    TextPatternRangeEndpoint_Start,
                    &document,
                    TextPatternRangeEndpoint_End,
                ) == Ok(0)
        }
    }
    fn same(&self, client: &IUIAutomation, token: &Arc<()>, leaf: &IUIAutomationElement) -> bool {
        self.token.ptr_eq(&Arc::downgrade(token)) &&
        // SAFETY: both proxies are kept on this MTA.
        unsafe {client.CompareElements(&self.leaf,leaf).is_ok_and(|v|v.as_bool())}
    }

    fn confirms(
        &self,
        client: &IUIAutomation,
        expected: &str,
        current: impl Fn() -> bool,
    ) -> Option<()> {
        if expected.is_empty() || expected.len() > super::windows::MAX_RECEIPT_BYTES || !current() {
            return None;
        }
        // SAFETY: query only the retained pattern of the *original* empty
        // inbox Edit. No provider found after dispatch gets the draft. Never
        // fetch its text. Compare the case-sensitive match with BOTH ends.
        unsafe {
            let document = self.pattern.DocumentRange().ok()?;
            if !client
                .CompareElements(&self.leaf, &document.GetEnclosingElement().ok()?)
                .ok()?
                .as_bool()
                || !current()
            {
                return None;
            }
            let needle = windows::core::BSTR::from(expected);
            let found = document.FindText(&needle, false, false).ok()?;
            for end in [TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End] {
                if document.CompareEndpoints(end, &found, end).ok()? != 0 {
                    return None;
                }
            }
            current().then_some(())
        }
    }
}

// Construct a witness only for a present provider with a proved empty
// range in the original field. There is no length-only fallback.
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
                let current = || {
                    !req.reply.is_closed()
                        && Instant::now() < req.until
                        && req.identity.is_current()
                };
                let mut evidence = if current() && req.identity.ordinary_peer() {
                    client
                        .as_ref()
                        .and_then(|c| observe(c, &req.identity, &current, &mut leaf))
                        .unwrap_or(Evidence::Unavailable)
                } else {
                    Evidence::Protected
                };
                let mut native = None;
                if current()
                    && evidence == Evidence::NativeEdit
                    && let (Some(c), Some(leaf)) = (&client, leaf)
                {
                    match &req.check {
                        Check::Bind => {
                            witness = None;
                            if let Some(t) = req.identity.target(req.until) {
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
                                        token: Arc::downgrade(&t.token),
                                        leaf,
                                        pattern,
                                    },
                                    |w| current() && w.empty(c) && current(),
                                );
                                if witness.is_some() {
                                    native = Some(t);
                                } else {
                                    evidence = Evidence::NoReceipt;
                                }
                            }
                        }
                        Check::Recheck(token) => {
                            if witness
                                .as_ref()
                                .is_some_and(|w| w.same(c, token, &leaf) && current() && w.empty(c))
                                && current()
                            {
                                native = req.identity.target(req.until);
                            }
                        }
                        Check::Receipt(t, text) => {
                            if let Some(original) = witness.take()
                                && original.same(c, &t.token, &leaf)
                                && original
                                    .confirms(c, text, || current() && t.has_focus())
                                    .is_some()
                            {
                                evidence = Evidence::Confirmed;
                            }
                        }
                    }
                }
                let _ = req.reply.send((evidence, native));
                BUSY.store(false, Ordering::Release);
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

pub(super) async fn preflight(
    identity: &ShortcutSource,
    until: Instant,
) -> (Evidence, Option<Target>) {
    request(Check::Bind, identity, until).await
}
pub(super) async fn recheck(
    identity: &ShortcutSource,
    until: Instant,
    token: Arc<()>,
) -> Option<Target> {
    request(Check::Recheck(token), identity, until).await.1
}
pub(super) async fn confirmed(identity: &ShortcutSource, target: Target, expected: String) -> bool {
    request(
        Check::Receipt(target, expected),
        identity,
        Instant::now() + BUDGET,
    )
    .await
    .0 == Evidence::Confirmed
}
async fn request(
    check: Check,
    identity: &ShortcutSource,
    until: Instant,
) -> (Evidence, Option<Target>) {
    if Instant::now() >= until {
        return (Evidence::Timeout, None);
    }
    let Some(queue) = SENDER.get_or_init(start) else {
        return (Evidence::Unavailable, None);
    };
    if BUSY.swap(true, Ordering::AcqRel) {
        return (Evidence::Busy, None);
    }
    let (reply, mut receive) = oneshot::channel();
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
        return (Evidence::Unavailable, None);
    }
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
    original: &mut Option<IUIAutomationElement>,
) -> Option<Evidence> {
    // SAFETY: requests are scoped to one element. No COM object leaves the worker.
    unsafe {
        let cache = client.CreateCacheRequest().ok()?;
        cache.SetTreeScope(TreeScope_Element).ok()?;
        for &property in PROPERTIES {
            cache.AddProperty(property).ok()?;
        }
        if !current() {
            return None;
        }
        let leaf = client.GetFocusedElementBuildCache(&cache).ok()?;
        let field = |node: &IUIAutomationElement, property| {
            let value = node.GetCachedPropertyValueEx(property, true).ok()?;
            (!client.CheckNotSupported(&value).ok()?.as_bool()).then_some(value)
        };
        let flag = |id| boolean(&field(&leaf, id)?);
        if flag(UIA_IsPasswordPropertyId) != Some(false)
            || flag(UIA_IsEnabledPropertyId) != Some(true)
            || flag(UIA_IsOffscreenPropertyId) != Some(false)
            || flag(UIA_HasKeyboardFocusPropertyId) != Some(true)
        {
            return Some(Evidence::Protected);
        }
        let ty = UIA_CONTROLTYPE_ID(i32::try_from(&field(&leaf, UIA_ControlTypePropertyId)?).ok()?);
        let kind = match ty {
            UIA_EditControlTypeId => Evidence::FocusedEdit,
            UIA_DocumentControlTypeId | UIA_CustomControlTypeId => Evidence::FocusedDocument,
            _ => return Some(Evidence::Unsupported),
        };
        let native = |node: &IUIAutomationElement| {
            i32::try_from(&field(node, UIA_NativeWindowHandlePropertyId)?)
                .ok()
                .map(|v| v as u32 as usize)
        };
        let pid = |node: &IUIAutomationElement| {
            i32::try_from(&field(node, UIA_ProcessIdPropertyId)?)
                .ok()
                .map(|v| v as u32)
        };
        let mut ancestor = leaf.clone();
        let walker = client.RawViewWalker().ok()?;
        let only_handle = client.CreateCacheRequest().ok()?;
        only_handle.SetTreeScope(TreeScope_Element).ok()?;
        only_handle
            .AddProperty(UIA_NativeWindowHandlePropertyId)
            .ok()?;
        only_handle.AddProperty(UIA_ProcessIdPropertyId).ok()?;
        for depth in 0..=12 {
            if !current() {
                return None;
            }
            let handle = native(&ancestor)?;
            if handle != 0 {
                if !source.owns(handle, pid(&ancestor)?) {
                    return Some(Evidence::Unrelated);
                }
                break;
            }
            if depth == 12 {
                return Some(Evidence::Unrelated);
            }
            ancestor = walker
                .GetParentElementBuildCache(&ancestor, &only_handle)
                .ok()?;
        }
        if !current() {
            return None;
        }
        let value_available = flag(UIA_IsValuePatternAvailablePropertyId);
        let text_available = flag(UIA_IsTextPatternAvailablePropertyId);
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
        // A virtual descendant may establish only L2. The native adapter also
        // requires the focused leaf itself to be the pinned Edit child.
        if !source.exact_leaf(native(&leaf)?, pid(&leaf)?) {
            return Some(Evidence::FocusedDocument);
        }
        if kind == Evidence::FocusedEdit
            && text_available == Some(true)
            && value_available.is_some()
        {
            // UIA never grants an insertion by itself. Reject contradictory
            // provider state even for the native adapter. Only compare
            // endpoints; never read content, enclosing ranges or names.
            {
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
                let read_only = if value_available == Some(false) {
                    range
                        .GetAttributeValue(UIA_IsReadOnlyAttributeId)
                        .ok()
                        .and_then(|v| boolean(&v))
                } else {
                    None
                };
                if !can_witness(value_available, text_available, read_only) {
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
            }
            // A missing/unsupported property value is not an explicit false.
            if text_edit_available(&leaf, flag(UIA_IsTextEditPatternAvailablePropertyId))? {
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
            *original = Some(leaf);
            current().then_some(Evidence::NativeEdit)
        } else {
            Some(kind)
        }
    }
}
