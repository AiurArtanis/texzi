//! UI Automation fragments for the active, drawn recovery confirmation.

use std::rc::Rc;

use nsh_core::NodeId;
use windows::{
    Win32::{
        Foundation::HWND,
        System::{Com::SAFEARRAY, Variant::VARIANT},
        UI::{Accessibility::*, Input::KeyboardAndMouse::GetFocus, WindowsAndMessaging::IsChild},
    },
    core::{IUnknown, IUnknownImpl, Result, implement},
};

use super::{
    Root, Var, client_origin, none, not_available, not_enabled, runtime_array, scale_in,
    surface_of, window,
};
use crate::{
    surface::Surface,
    system::{RecoveredDraftChoice, RecoveryAccessibility, recovery_accessibility},
    view::NshView,
};

pub(super) fn owns_keyboard(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: read-only queries on the UI thread that owns the dialog.
    unsafe {
        let focused = GetFocus();
        focused == hwnd || (!focused.is_invalid() && IsChild(hwnd, focused).as_bool())
    }
}

pub(super) fn client_size(root: &NshView) -> (f32, f32) {
    let size = root.state().frame.size;
    (size.width.0, size.height.0)
}

/// Holds only instance identity. A provider kept by a UIA client cannot
/// retain the dialog, its backdrop, or a capability to answer it later.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IInvokeProvider
)]
pub(super) struct Node {
    key: u64,
    window: NodeId,
    serial: u64,
    button: Option<usize>,
}

impl Node {
    pub(super) fn new(key: u64, window: NodeId, serial: u64, button: Option<usize>) -> Self {
        Self {
            key,
            window,
            serial,
            button,
        }
    }
}

impl Node_Impl {
    fn resolve(&self) -> Result<(Rc<Surface>, RecoveryAccessibility)> {
        let surface = surface_of(self.key)?;
        if self.window != nsh_core::ROOT_ID
            && crate::app_window::presentation(&surface, self.window, false).is_none()
        {
            return Err(not_available());
        }
        let dialog = recovery_accessibility(&surface, self.window)
            .filter(|dialog| {
                dialog.serial() == self.serial
                    && self.button.is_none_or(|i| i < dialog.labels().len())
            })
            .ok_or_else(not_available)?;
        Ok((surface, dialog))
    }

    fn node(&self, button: Option<usize>) -> Node {
        Node::new(self.key, self.window, self.serial, button)
    }

    fn root(&self) -> Root {
        Root {
            key: self.key,
            window: self.window,
        }
    }
}

impl IRawElementProviderSimple_Impl for Node_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        self.resolve()?;
        if self.button.is_some() && pattern == UIA_InvokePatternId {
            Ok(self.to_object().to_interface())
        } else {
            none()
        }
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let (surface, dialog) = self.resolve()?;
        let button = self.button;
        let property = match property {
            UIA_ControlTypePropertyId => Var::i32(if button.is_some() {
                UIA_ButtonControlTypeId.0
            } else {
                UIA_PaneControlTypeId.0
            }),
            UIA_IsDialogPropertyId => Var::bool(button.is_none()),
            UIA_NamePropertyId => Var::opt_str(match button {
                Some(i) => dialog.labels().get(i).map(String::as_str),
                None => dialog.title(),
            }),
            UIA_AutomationIdPropertyId if dialog.is_notice() => Var::str(if button.is_some() {
                "texzi.notice.ok"
            } else {
                "texzi.notice"
            }),
            UIA_AutomationIdPropertyId if dialog.is_save_conflict() => Var::opt_str(match button {
                None => Some("texzi.file.save-failure"),
                Some(0) => Some("texzi.file.save-failure.compare"),
                Some(1) => Some("texzi.file.save-failure.reload"),
                Some(2) => Some("texzi.file.save-failure.overwrite"),
                Some(3) => Some("texzi.file.save-failure.cancel"),
                _ => None,
            }),
            UIA_AutomationIdPropertyId if dialog.is_save_failure() => Var::opt_str(match button {
                None => Some("texzi.file.save-failure"),
                Some(0) => Some("texzi.file.save-failure.retry"),
                Some(1) => Some("texzi.file.save-failure.save-as"),
                Some(2) => Some("texzi.file.save-failure.cancel"),
                Some(3) => Some("texzi.file.save-failure.compare"),
                _ => None,
            }),
            UIA_AutomationIdPropertyId => Var::opt_str(match button {
                Some(i) => match dialog.choice(i) {
                    Some(RecoveredDraftChoice::Continue) if dialog.is_workspace_recycle() => {
                        Some("texzi.workspace.recycle.cancel")
                    }
                    Some(RecoveredDraftChoice::Continue) if dialog.is_file_overwrite() => {
                        Some("texzi.file.overwrite.cancel")
                    }
                    Some(RecoveredDraftChoice::Continue) => Some("texzi.recovery.continue"),
                    Some(RecoveredDraftChoice::Discard) => Some("texzi.recovery.discard"),
                    Some(RecoveredDraftChoice::SaveAs) => Some("texzi.recovery.save-as"),
                    Some(RecoveredDraftChoice::KeepDrafts) => Some("texzi.recovery.keep-drafts"),
                    Some(RecoveredDraftChoice::Recycle) => Some("texzi.workspace.recycle.confirm"),
                    Some(RecoveredDraftChoice::Overwrite) => Some("texzi.file.overwrite.confirm"),
                    None => None,
                },
                None if dialog.is_workspace_recycle() => Some("texzi.workspace.recycle"),
                None if dialog.is_file_overwrite() => Some("texzi.file.overwrite"),
                None => Some("texzi.recovery.confirm"),
            }),
            UIA_FullDescriptionPropertyId if button.is_none() => Var::opt_str(dialog.description()),
            UIA_LocalizedControlTypePropertyId if button.is_none() => Var::str("dialog"),
            UIA_IsKeyboardFocusablePropertyId => Var::bool(button.is_some()),
            UIA_HasKeyboardFocusPropertyId => Var::bool(
                button.is_some()
                    && button == dialog.focus()
                    && window(&surface, self.window).is_some_and(|(_, hwnd)| owns_keyboard(hwnd)),
            ),
            UIA_IsEnabledPropertyId => Var::bool(dialog.enabled()),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => Var::bool(true),
            UIA_FrameworkIdPropertyId | UIA_ProviderDescriptionPropertyId => Var::str("nsh"),
            _ => Var::empty(),
        };
        Ok(property.into_raw())
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        none()
    }
}

impl IRawElementProviderFragment_Impl for Node_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let (_, dialog) = self.resolve()?;
        let button = match (self.button, direction) {
            (None, NavigateDirection_Parent) => return Ok(self.root().into()),
            (Some(_), NavigateDirection_Parent) => return Ok(self.node(None).into()),
            (None, NavigateDirection_FirstChild) if !dialog.labels().is_empty() => Some(0),
            (None, NavigateDirection_LastChild) => dialog.labels().len().checked_sub(1),
            (Some(i), NavigateDirection_NextSibling) => {
                i.checked_add(1).filter(|&n| n < dialog.labels().len())
            }
            (Some(i), NavigateDirection_PreviousSibling) => i.checked_sub(1),
            _ => None,
        };
        button.map_or_else(none, |index| Ok(self.node(Some(index)).into()))
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        self.resolve()?;
        runtime_array(&[
            UiaAppendRuntimeId as i32,
            self.serial as i32,
            (self.serial >> 32) as i32,
            self.button.map_or(-1, |i| i as i32),
        ])
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let (surface, dialog) = self.resolve()?;
        let (root, hwnd) = window(&surface, self.window).ok_or_else(not_available)?;
        let bounds = dialog
            .bounds(client_size(&root), self.button)
            .ok_or_else(not_available)?;
        let scale = scale_in(&surface, self.window, hwnd) as f64;
        let (ox, oy) = client_origin(hwnd);
        Ok(UiaRect {
            left: ox + f64::from(bounds.origin.x.0) * scale,
            top: oy + f64::from(bounds.origin.y.0) * scale,
            width: f64::from(bounds.size.width.0) * scale,
            height: f64::from(bounds.size.height.0) * scale,
        })
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        let (_, dialog) = self.resolve()?;
        let index = self.button.ok_or_else(super::not_supported)?;
        dialog
            .focus_button(index)
            .then_some(())
            .ok_or_else(not_enabled)
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        self.resolve()?;
        Ok(self.root().into())
    }
}

impl IInvokeProvider_Impl for Node_Impl {
    fn Invoke(&self) -> Result<()> {
        let (_, dialog) = self.resolve()?;
        let index = self.button.ok_or_else(super::not_supported)?;
        if !dialog.invoke(index) {
            return Err(not_enabled());
        }
        let provider: IRawElementProviderSimple = self.node(Some(index)).into();
        // SAFETY: the provider lives through the event call.
        let _ = unsafe { UiaRaiseAutomationEvent(&provider, UIA_Invoke_InvokedEventId) };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::uia::{Element, Var};
    use crate::system::{
        RecoveredDraftDetails, show_overwrite_for_access_test, show_recovery_for_access_test,
        show_recycle_for_access_test,
    };
    use nsh_core::{EventKind, MountItem, ROOT_ID, ViewKind};
    use nsh_engine::Environment;
    use windows::{
        Win32::System::Variant::VT_BSTR,
        core::{Interface, w},
    };

    fn body(surface: &Rc<Surface>) -> IRawElementProviderSimple {
        for item in [
            MountItem::Create {
                id: 4,
                kind: ViewKind::Input,
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
        ] {
            surface.mounter.borrow_mut().apply(surface, &item);
        }
        let view = surface.view(4).expect("background input");
        let mut state = view.state_mut();
        state.props.accessibility.label = Some("Background input".into());
        state.events.set(EventKind::Press, true);
        drop(state);
        Element {
            key: surface.key(),
            id: 4,
        }
        .into()
    }

    fn property(provider: &IRawElementProviderSimple, id: UIA_PROPERTY_ID) -> String {
        // SAFETY: the test holds the real server-side provider throughout.
        let value = Var(unsafe { provider.GetPropertyValue(id) }.expect("text property"));
        // SAFETY: the discriminant proves this is the BSTR member; Var owns it.
        unsafe {
            let inner = &*value.0.Anonymous.Anonymous;
            assert_eq!(inner.vt, VT_BSTR);
            inner.Anonymous.bstrVal.to_string()
        }
    }

    fn child(
        provider: &IRawElementProviderFragment,
        direction: NavigateDirection,
    ) -> IRawElementProviderFragment {
        // SAFETY: the test holds both sides of the in-process provider call.
        unsafe { provider.Navigate(direction) }.expect("provider child")
    }

    fn name(fragment: &IRawElementProviderFragment) -> String {
        let provider = fragment.cast::<IRawElementProviderSimple>().unwrap();
        property(&provider, UIA_NamePropertyId)
    }

    #[test]
    fn ordinary_acknowledgement_shields_the_window_until_the_core_answer() {
        use crate::system::{show_dialog, uia_blocks_background, window_closing};
        use nsh_core::{Dialog, DialogButton, DialogButtonStyle, EventPayload, PayloadValue};
        let env = Environment {
            reduce_motion: true,
            ..Environment::default()
        };
        let surface = Surface::new(env);
        surface.record_events();
        let neighbor = Surface::new(env);
        let behind = body(&surface);
        let other = body(&neighbor);
        let root: IRawElementProviderFragment = Root {
            key: surface.key(),
            window: ROOT_ID,
        }
        .into();
        let alert = Dialog {
            id: 57,
            title: Some("文件操作失败".into()),
            message: Some("同名文件已存在".into()),
            buttons: vec![DialogButton {
                text: "知道了".into(),
                style: DialogButtonStyle::Default,
            }],
            cancelable: true,
            sheet: false,
            input: None,
        };
        for closing in [false, true] {
            show_dialog(&surface, ROOT_ID, &alert);
            let card = child(&root, NavigateDirection_FirstChild);
            assert_eq!(name(&card), "文件操作失败");
            assert_eq!(
                property(&card.cast().unwrap(), UIA_FullDescriptionPropertyId),
                "同名文件已存在"
            );
            let ok = child(&card, NavigateDirection_FirstChild);
            assert_eq!(name(&ok), "知道了");
            assert_eq!(
                property(&ok.cast().unwrap(), UIA_AutomationIdPropertyId),
                "texzi.notice.ok"
            );
            let invoke = ok.cast::<IInvokeProvider>().unwrap();
            assert_eq!(property(&other, UIA_NamePropertyId), "Background input");
            // SAFETY: only providers belonging to our two in-memory surfaces.
            unsafe {
                assert!(behind.GetPropertyValue(UIA_NamePropertyId).is_err());
                if closing {
                    window_closing(&surface, ROOT_ID);
                } else {
                    invoke.Invoke().unwrap();
                }
                assert!(invoke.Invoke().is_err());
            }
            assert!(uia_blocks_background(&surface, ROOT_ID));
            surface.ui_thread().dispatch_pending_calls();
            let events = surface.take_events();
            let mut replies = events
                .iter()
                .filter_map(|(node, kind, payload)| match payload {
                    EventPayload::Map(fields) if *node == ROOT_ID && *kind == EventKind::Dialog => {
                        Some(fields)
                    }
                    _ => None,
                });
            let fields = replies.next().unwrap();
            assert!(replies.next().is_none());
            assert!(
                matches!(fields.as_slice(), [("id", PayloadValue::Number(57.0)), ("index", PayloadValue::Number(n))] if *n == if closing { -1.0 } else { 0.0 })
            );
            assert_eq!(property(&behind, UIA_NamePropertyId), "Background input");
        }
    }

    #[test]
    fn workspace_recycle_p3_exposes_the_path_and_invokable_safe_action() {
        let surface = Surface::new(Environment {
            reduce_motion: true,
            ..Environment::default()
        });
        let root: IRawElementProviderFragment = Root {
            key: surface.key(),
            window: ROOT_ID,
        }
        .into();
        let folder = "语法样例 Workspace";
        let path = r"C:\Synthetic test\语法样例 Workspace";
        let mut reply = show_recycle_for_access_test(&surface, folder, path);
        let pane = child(&root, NavigateDirection_FirstChild);
        assert_eq!(name(&pane), "将文件夹移入回收站？");
        let description = property(&pane.cast().unwrap(), UIA_FullDescriptionPropertyId);
        assert_eq!(
            description.lines().collect::<Vec<_>>(),
            [
                folder,
                path,
                "此操作会同时关闭当前工作区。你可从系统回收站恢复此文件夹及其内容。",
            ]
        );
        let cancel = child(&pane, NavigateDirection_FirstChild);
        let recycle = child(&cancel, NavigateDirection_NextSibling);
        assert_eq!(name(&cancel), "Cancel");
        assert_eq!(
            property(&recycle.cast().unwrap(), UIA_AutomationIdPropertyId),
            "texzi.workspace.recycle.confirm"
        );
        assert_eq!(
            recovery_accessibility(&surface, ROOT_ID).unwrap().focus(),
            Some(0)
        );
        // SAFETY: this is the test surface's actual in-process UIA provider.
        unsafe { cancel.cast::<IInvokeProvider>().unwrap().Invoke() }.unwrap();
        surface.ui_thread().dispatch_pending_calls();
        assert_eq!(reply.try_recv().unwrap(), RecoveredDraftChoice::Continue);
        assert!(recovery_accessibility(&surface, ROOT_ID).is_none());
    }

    #[test]
    fn save_failure_buttons_are_window_scoped_and_expire_even_on_retry() {
        use crate::system::{show_failure_for_access_test, uia_blocks_background, window_closing};
        let surface = Surface::new(Environment {
            reduce_motion: true,
            ..Environment::default()
        });
        let other = Surface::new(Environment::default());
        let background = body(&surface);
        let neighbor = body(&other);
        let root: IRawElementProviderFragment = Root {
            key: surface.key(),
            window: ROOT_ID,
        }
        .into();

        // Same card and button text on the ordinary Core route: no opt-in.
        drop(show_failure_for_access_test(&surface, false));
        assert_eq!(
            name(&child(&root, NavigateDirection_FirstChild)),
            "Background input"
        );
        window_closing(&surface, ROOT_ID);
        surface.ui_thread().dispatch_pending_calls();

        let mut stale: Option<IInvokeProvider> = None;
        for (index, action) in ["retry", "save-as", "cancel"].into_iter().enumerate() {
            let mut answer = show_failure_for_access_test(&surface, true);
            let dialog = recovery_accessibility(&surface, ROOT_ID).unwrap();
            assert_eq!(dialog.focus(), Some(1));
            assert!(!crate::system::recovery_blocks_background(
                &surface, ROOT_ID
            ));
            assert!(!uia_blocks_background(&surface, 99));
            assert_eq!(property(&neighbor, UIA_NamePropertyId), "Background input");
            let card = child(&root, NavigateDirection_FirstChild);
            assert_eq!(name(&card), "保存失败");
            let provider: IRawElementProviderSimple = card.cast().unwrap();
            // SAFETY: inspect the returned VARIANT after checking its type.
            unsafe {
                let flag = Var(provider.GetPropertyValue(UIA_IsDialogPropertyId).unwrap());
                let inner = &*flag.0.Anonymous.Anonymous;
                assert_eq!(inner.vt, windows::Win32::System::Variant::VT_BOOL);
                assert_eq!(
                    inner.Anonymous.boolVal,
                    windows::Win32::Foundation::VARIANT_TRUE
                );
            }
            assert_eq!(
                property(&provider, UIA_FullDescriptionPropertyId),
                "文件已更改。\n保存未完成，编辑内容仍在。"
            );
            let retry = child(&card, NavigateDirection_FirstChild);
            let save_as = child(&retry, NavigateDirection_NextSibling);
            let cancel = child(&save_as, NavigateDirection_NextSibling);
            assert_eq!(
                [name(&retry), name(&save_as), name(&cancel)],
                ["重试", "另存为", "取消"]
            );
            let clicked = [&retry, &save_as, &cancel][index];
            assert_eq!(
                property(&clicked.cast().unwrap(), UIA_AutomationIdPropertyId),
                format!("texzi.file.save-failure.{action}")
            );
            let invoke = clicked.cast::<IInvokeProvider>().unwrap();
            // SAFETY: these are our own in-process providers with live COM references.
            unsafe {
                assert!(background.GetPropertyValue(UIA_NamePropertyId).is_err());
                if let Some(old) = stale.take() {
                    assert_eq!(
                        old.Invoke().unwrap_err().code().0,
                        UIA_E_ELEMENTNOTAVAILABLE as i32
                    );
                }
                for (key, window) in [(other.key(), ROOT_ID), (surface.key(), 99)] {
                    let wrong: IRawElementProviderSimple =
                        Node::new(key, window, dialog.serial(), Some(0)).into();
                    assert!(wrong.GetPropertyValue(UIA_NamePropertyId).is_err());
                }
                invoke.Invoke().unwrap();
                assert!(invoke.Invoke().is_err());
            }
            assert!(uia_blocks_background(&surface, ROOT_ID));
            surface.ui_thread().dispatch_pending_calls();
            assert_eq!(answer.try_recv().unwrap(), action);
            assert_eq!(
                property(&background, UIA_NamePropertyId),
                "Background input"
            );
            stale = Some(invoke);
        }
        let mut abandoned = show_failure_for_access_test(&surface, true);
        let card = child(&root, NavigateDirection_FirstChild);
        window_closing(&surface, ROOT_ID);
        assert!(abandoned.try_recv().is_err());
        // SAFETY: the held provider must reject access to the retired card.
        assert!(
            unsafe {
                card.cast::<IRawElementProviderSimple>()
                    .unwrap()
                    .GetPropertyValue(UIA_NamePropertyId)
            }
            .is_err()
        );
    }

    #[test]
    fn file_overwrite_focuses_cancel_and_requires_the_named_overwrite_action() {
        let surface = Surface::new(Environment {
            reduce_motion: true,
            ..Environment::default()
        });
        let root: IRawElementProviderFragment = Root {
            key: surface.key(),
            window: ROOT_ID,
        }
        .into();
        let path = r"C:\Synthetic files\已存在的副本.md";
        for (approve, expected) in [
            (false, RecoveredDraftChoice::Continue),
            (true, RecoveredDraftChoice::Overwrite),
        ] {
            let mut reply = show_overwrite_for_access_test(&surface, path);
            let pane = child(&root, NavigateDirection_FirstChild);
            assert_eq!(name(&pane), "覆盖已有文件？");
            assert_eq!(
                property(&pane.cast().unwrap(), UIA_FullDescriptionPropertyId),
                format!("{path}\n保存将替换此文件的内容。"),
            );
            assert_eq!(
                recovery_accessibility(&surface, ROOT_ID).unwrap().focus(),
                Some(0),
            );
            let cancel = child(&pane, NavigateDirection_FirstChild);
            let overwrite = child(&cancel, NavigateDirection_NextSibling);
            assert_eq!([name(&cancel), name(&overwrite)], ["取消覆盖", "覆盖文件"]);
            let clicked = if approve { overwrite } else { cancel };
            // SAFETY: this invokes the test surface's own UIA provider.
            unsafe { clicked.cast::<IInvokeProvider>().unwrap().Invoke() }.unwrap();
            surface.ui_thread().dispatch_pending_calls();
            assert_eq!(reply.try_recv().unwrap(), expected);
            assert!(recovery_accessibility(&surface, ROOT_ID).is_none());
        }
    }

    #[test]
    fn overwrite_keyboard_enters_cancel_until_the_user_selects_overwrite() {
        use crate::{input::KeyEvent, system::key};
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_TAB};

        let surface = Surface::new(Environment {
            reduce_motion: true,
            ..Environment::default()
        });
        let path = r"C:\Synthetic files\a.md";
        let key_down = |vk| {
            assert!(key(
                &surface,
                &KeyEvent {
                    vk,
                    down: true,
                    repeat: false,
                    modifiers: Default::default(),
                    scan: 0,
                    extended: false,
                    sys: false,
                    translated: false,
                },
            ));
        };

        let mut cancelled = show_overwrite_for_access_test(&surface, path);
        key_down(VK_RETURN.0);
        surface.ui_thread().dispatch_pending_calls();
        assert_eq!(
            cancelled.try_recv().unwrap(),
            RecoveredDraftChoice::Continue
        );
        assert!(recovery_accessibility(&surface, ROOT_ID).is_none());

        let mut confirmed = show_overwrite_for_access_test(&surface, path);
        key_down(VK_TAB.0);
        let dialog = recovery_accessibility(&surface, ROOT_ID).unwrap();
        assert_eq!(
            dialog.focus().and_then(|index| dialog.choice(index)),
            Some(RecoveredDraftChoice::Overwrite)
        );
        assert!(confirmed.try_recv().is_err());
        key_down(VK_RETURN.0);
        surface.ui_thread().dispatch_pending_calls();
        assert_eq!(
            confirmed.try_recv().unwrap(),
            RecoveredDraftChoice::Overwrite
        );
    }

    #[test]
    fn recovery_providers_replace_only_the_current_tree_and_expire_on_answer() {
        let environment = Environment {
            reduce_motion: true,
            ..Environment::default()
        };
        // Neither Surface has a visible HWND. The fixture binds internally to
        // the test-only root so the actual provider methods can be called.
        let surface = Surface::new(environment);
        let other = Surface::new(environment);
        let background = body(&surface);
        let other_background = body(&other);
        let root: IRawElementProviderFragment = Root {
            key: surface.key(),
            window: ROOT_ID,
        }
        .into();
        assert_eq!(
            name(&child(&root, NavigateDirection_FirstChild)),
            "Background input"
        );

        let (serial, mut reply) = show_recovery_for_access_test(
            &surface,
            ROOT_ID,
            false,
            RecoveredDraftDetails::default(),
        );
        let pane = child(&root, NavigateDirection_FirstChild);
        assert_eq!(name(&pane), "Recovered draft");
        let keep = child(&pane, NavigateDirection_FirstChild);
        let discard = child(&keep, NavigateDirection_NextSibling);
        let save = child(&discard, NavigateDirection_NextSibling);
        assert_eq!(
            [name(&keep), name(&discard), name(&save)],
            ["Keep editing", "Discard", "Save As"]
        );
        assert_eq!(
            recovery_accessibility(&surface, ROOT_ID).unwrap().focus(),
            Some(0)
        );
        assert_eq!(
            property(&other_background, UIA_NamePropertyId),
            "Background input"
        );

        let wrong_window: IRawElementProviderSimple =
            Node::new(surface.key(), 99, serial, Some(0)).into();
        // SAFETY: each call is to a live provider object in this apartment.
        unsafe {
            assert_eq!(
                wrong_window
                    .GetPropertyValue(UIA_NamePropertyId)
                    .err()
                    .unwrap()
                    .code()
                    .0,
                UIA_E_ELEMENTNOTAVAILABLE as i32,
            );
            assert_eq!(
                background
                    .cast::<IInvokeProvider>()
                    .unwrap()
                    .Invoke()
                    .unwrap_err()
                    .code()
                    .0,
                UIA_E_ELEMENTNOTAVAILABLE as i32,
            );
            assert_eq!(
                background
                    .cast::<IValueProvider>()
                    .unwrap()
                    .SetValue(w!("blocked"))
                    .unwrap_err()
                    .code()
                    .0,
                UIA_E_ELEMENTNOTAVAILABLE as i32,
            );
            assert_eq!(
                background
                    .cast::<IRawElementProviderFragment>()
                    .unwrap()
                    .SetFocus()
                    .unwrap_err()
                    .code()
                    .0,
                UIA_E_ELEMENTNOTAVAILABLE as i32,
            );
            assert_eq!(
                background
                    .cast::<ISelectionItemProvider>()
                    .unwrap()
                    .Select()
                    .unwrap_err()
                    .code()
                    .0,
                UIA_E_ELEMENTNOTAVAILABLE as i32,
            );
            save.SetFocus().unwrap();
        }
        assert_eq!(
            recovery_accessibility(&surface, ROOT_ID).unwrap().focus(),
            Some(2)
        );

        // A reader may explicitly activate the safe action without moving
        // selection first. Use the same queued answer path as a click.
        let invoke = keep.cast::<IInvokeProvider>().unwrap();
        unsafe { invoke.Invoke() }.unwrap();
        assert_eq!(
            name(&child(&root, NavigateDirection_FirstChild)),
            "Recovered draft"
        );
        surface.ui_thread().dispatch_pending_calls();
        assert_eq!(reply.try_recv().unwrap(), RecoveredDraftChoice::Continue);
        assert_eq!(
            name(&child(&root, NavigateDirection_FirstChild)),
            "Background input"
        );

        let (new_serial, _reply) = show_recovery_for_access_test(
            &surface,
            ROOT_ID,
            true,
            RecoveredDraftDetails {
                badge: Some("Recovered in the last session".into()),
                document: Some("Notes.md".into()),
                summary: Some("Line 1: Existing draft text".into()),
                summary_stats: Some("1 line, 19 bytes".into()),
            },
        );
        assert_ne!(serial, new_serial);
        let current = child(&root, NavigateDirection_FirstChild);
        assert_eq!(
            name(&current),
            "Recovered in the last session\nRecovered draft"
        );
        assert_eq!(
            property(&current.cast().unwrap(), UIA_FullDescriptionPropertyId),
            "Notes.md\nA new file can keep this draft.\nLine 1: Existing draft text\n1 line, 19 bytes",
        );
        assert_eq!(
            recovery_accessibility(&surface, ROOT_ID).unwrap().focus(),
            Some(2)
        );
        assert_eq!(
            unsafe { invoke.Invoke() }.unwrap_err().code().0,
            UIA_E_ELEMENTNOTAVAILABLE as i32,
        );
        crate::system::clear(&surface);
    }
}
