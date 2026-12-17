//! A single bounded, observation-only COM apartment. Nothing here activates
//! a window, requests a value/name, or issues an editing command.
use super::windows::{ShortcutSource, Target};
use std::{
    sync::{
        OnceLock,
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
    FocusedEdit,
    FocusedDocument,
    Unsupported,
}

struct Request {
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
            for req in receive {
                let current = || {
                    !req.reply.is_closed()
                        && Instant::now() < req.until
                        && req.identity.is_current()
                };
                let evidence = if current() && req.identity.ordinary_peer() {
                    client
                        .as_ref()
                        .and_then(|c| observe(c, &req.identity, &current))
                        .unwrap_or(Evidence::Unavailable)
                } else {
                    Evidence::Protected
                };
                let native = if current() && evidence == Evidence::NativeEdit {
                    req.identity.target(req.until)
                } else {
                    None
                };
                let _ = req.reply.send((evidence, native));
                BUSY.store(false, Ordering::Release);
            }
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
) -> Option<Evidence> {
    // SAFETY: requests are scoped to one element. No COM object leaves the worker.
    unsafe {
        let cache = client.CreateCacheRequest().ok()?;
        cache.SetTreeScope(TreeScope_Element).ok()?;
        for property in [
            UIA_ControlTypePropertyId,
            UIA_ProcessIdPropertyId,
            UIA_NativeWindowHandlePropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsPasswordPropertyId,
            UIA_IsTextPatternAvailablePropertyId,
            UIA_IsValuePatternAvailablePropertyId,
        ] {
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
        let flag = |id| bool::try_from(&field(&leaf, id)?).ok();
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
        if flag(UIA_IsValuePatternAvailablePropertyId) == Some(true) {
            let value: IUIAutomationValuePattern =
                leaf.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
            if value.CurrentIsReadOnly().ok()?.as_bool() {
                return Some(Evidence::ReadOnly);
            }
        } else if flag(UIA_IsTextPatternAvailablePropertyId) != Some(true) {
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
            && flag(UIA_IsValuePatternAvailablePropertyId) == Some(true)
        {
            Some(Evidence::NativeEdit)
        } else {
            Some(kind)
        }
    }
}
