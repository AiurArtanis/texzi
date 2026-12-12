//! The UI Automation providers: [`Root`] for the window's content (the
//! fragment root, hosted by the window's own provider) and [`Element`] for
//! each exposed view, with the control patterns.
//!
//! Providers are made whenever UI Automation asks for one and hold only
//! the surface's key and the node id: each call finds the surface and the
//! view again ([`target`]), and answers `UIA_E_ELEMENTNOTAVAILABLE` when
//! either is gone or the view is no longer exposed. Two providers of one
//! node are the same element to UIA (same runtime id).
//!
//! The providers are server-side and use COM threading: calls from other
//! processes are marshalled to the window's (main) thread, which owns the
//! surfaces ([`Surface::by_key`] is per thread, so a call that arrived
//! elsewhere would find no surface rather than touch one).

// UIA's constants (`UIA_NamePropertyId`, ...) are matched as patterns.
#![allow(non_upper_case_globals)]

mod recovery;

use std::{mem::ManuallyDrop, rc::Rc};

use nsh_core::{AccessibilityCurrent, Checked, Command, NodeId, Points, ROOT_ID, ViewKind};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, VARIANT_FALSE, VARIANT_TRUE, WPARAM},
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_I4, VT_R8, VariantClear},
        },
        UI::Accessibility::*,
    },
    core::{BOOL, BSTR, Error, HRESULT, IUnknown, IUnknownImpl, PCWSTR, Result, implement},
};

use super::{Control, Exposed, Part, menu_radio_selection, part, selection_item_selected, toggled};
use crate::{
    geom::Mat4,
    surface::Surface,
    system::{recovery_accessibility, recovery_blocks_background},
    view::NshView,
};

// --- VARIANTs --------------------------------------------------------------

/// A VARIANT this module made; cleared when dropped (event values), or
/// handed over to UIA with [`Var::into_raw`] (property values).
struct Var(VARIANT);

impl Var {
    fn empty() -> Var {
        Var(VARIANT::default())
    }

    fn i32(v: i32) -> Var {
        let mut var = VARIANT::default();
        // SAFETY: setting the type and the member it names of an empty
        // VARIANT.
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = v;
        }
        Var(var)
    }

    fn f64(v: f64) -> Var {
        let mut var = VARIANT::default();
        // SAFETY: as in `Var::i32`.
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_R8;
            inner.Anonymous.dblVal = v;
        }
        Var(var)
    }

    fn bool(v: bool) -> Var {
        let mut var = VARIANT::default();
        // SAFETY: as in `Var::i32`.
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BOOL;
            inner.Anonymous.boolVal = if v { VARIANT_TRUE } else { VARIANT_FALSE };
        }
        Var(var)
    }

    fn str(v: &str) -> Var {
        let mut var = VARIANT::default();
        // SAFETY: as in `Var::i32`; the VARIANT owns the string from now
        // on (`VariantClear` frees it).
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(v));
        }
        Var(var)
    }

    fn opt_str(v: Option<&str>) -> Var {
        v.map_or_else(Var::empty, Var::str)
    }

    /// Hands the value over (UIA frees it).
    fn into_raw(self) -> VARIANT {
        let this = ManuallyDrop::new(self);
        // SAFETY: `this` is never used or dropped again.
        unsafe { std::ptr::read(&this.0) }
    }
}

impl Drop for Var {
    fn drop(&mut self) {
        // SAFETY: a VARIANT this module initialized.
        let _ = unsafe { VariantClear(&mut self.0) };
    }
}

fn not_available() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn not_enabled() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTENABLED as i32))
}

fn not_supported() -> Error {
    Error::from_hresult(HRESULT(UIA_E_NOTSUPPORTED as i32))
}

/// A null result (COM's "no such element" for out parameters).
fn none<T>() -> Result<T> {
    Err(Error::empty())
}

// --- Finding views ---------------------------------------------------------

/// The surface and the exposed view a provider stands for.
struct Target {
    surface: Rc<Surface>,
    view: NshView,
}

impl Target {
    fn is_keyboard_sink(&self) -> bool {
        self.surface.uia_keyboard_sink_id.get().is_some_and(|id| {
            let view = self.view.state();
            view.kind == ViewKind::Input && view.props.test_id.as_deref() == Some(id)
        })
    }

    fn require_document_value(&self) -> Result<()> {
        if self.is_keyboard_sink() {
            // The input's native value is only the keyboard and IME buffer.
            // A previously acquired interface must not edit that buffer either.
            Err(not_supported())
        } else {
            Ok(())
        }
    }
}

fn surface_of(key: u64) -> Result<Rc<Surface>> {
    Surface::by_key(key).ok_or_else(not_available)
}

fn target(key: u64, id: NodeId) -> Result<Target> {
    let surface = surface_of(key)?;
    let view = surface
        .mounter
        .try_borrow()
        .ok()
        .and_then(|m| m.views.get(id))
        .ok_or_else(not_available)?;
    if recovery_blocks_background(&surface, window_of(&surface, &view)) {
        return Err(not_available());
    }
    match super::exposed(&view) {
        Ok(Some(e)) if e == view => Ok(Target { surface, view }),
        _ => Err(not_available()),
    }
}

fn control_of(view: &NshView) -> Option<Control> {
    match view.try_state().map(|s| part(&s)) {
        Some(Part::Element(c)) => Some(c),
        _ => None,
    }
}

fn element(key: u64, view: &NshView) -> IRawElementProviderFragment {
    Element { key, id: view.id() }.into()
}

fn simple(key: u64, view: Option<&NshView>) -> IRawElementProviderSimple {
    match view {
        Some(v) => Element { key, id: v.id() }.into(),
        None => Root {
            key,
            window: ROOT_ID,
        }
        .into(),
    }
}

// --- Windows ---------------------------------------------------------------

/// The root view and native window of window `window` (`ROOT_ID`: the main
/// one; else a window of the app's own, by its dialog root).
fn window(surface: &Surface, window: NodeId) -> Option<(NshView, HWND)> {
    if window == ROOT_ID {
        return Some((surface.root.clone(), surface.hwnd()));
    }
    Some((
        crate::app_window::root_view(surface, window)?,
        crate::app_window::hwnd_of(surface, window)?,
    ))
}

/// The window `view` shows in: each window exposes its own tree.
fn window_of(surface: &Surface, view: &NshView) -> NodeId {
    crate::app_window::window_of(surface, view)
}

/// Pixels per point in window `window`: a window of the app's own has the
/// scale of the monitor it is on.
fn scale_in(surface: &Surface, window: NodeId, hwnd: HWND) -> f32 {
    if window == ROOT_ID {
        surface.scale()
    } else {
        crate::window::dpi(hwnd) as f32 / 96.0
    }
}

fn runtime_id(id: NodeId) -> [i32; 2] {
    [UiaAppendRuntimeId as i32, id as i32]
}

fn runtime_array(id: &[i32]) -> Result<*mut SAFEARRAY> {
    // SAFETY: a new VT_I4 array, filled here and owned by the caller.
    unsafe {
        let array = SafeArrayCreateVector(VT_I4, 0, id.len() as u32);
        if array.is_null() {
            return Err(Error::from_hresult(
                windows::Win32::Foundation::E_OUTOFMEMORY,
            ));
        }
        for (i, value) in id.iter().enumerate() {
            let index = i as i32;
            if let Err(error) = SafeArrayPutElement(array, &index, (value as *const i32).cast()) {
                let _ = SafeArrayDestroy(array);
                return Err(error);
            }
        }
        Ok(array)
    }
}

// --- Geometry --------------------------------------------------------------

/// Where `child` goes in `parent`'s coordinates.
fn local(parent: &NshView, child: &NshView) -> Option<Mat4> {
    let p = parent.try_state()?;
    let s = child.try_state()?;
    Some(p.child_matrix(&s))
}

/// A rectangle (x, y, width, height).
type Area = (f32, f32, f32, f32);

fn intersect(a: Area, b: Area) -> Area {
    let x = a.0.max(b.0);
    let y = a.1.max(b.1);
    let r = (a.0 + a.2).min(b.0 + b.2);
    let bottom = (a.1 + a.3).min(b.1 + b.3);
    (x, y, (r - x).max(0.0), (bottom - y).max(0.0))
}

/// The view's bounds in root points, and whether any of it shows (inside
/// the window and the views that clip it).
fn placement(view: &NshView) -> Option<(Area, bool)> {
    let mut chain = vec![view.clone()];
    while let Some(p) = chain.last().and_then(NshView::parent_view) {
        chain.push(p);
    }
    chain.reverse();
    let root = chain.first()?;
    let (w, h) = {
        let s = root.try_state()?;
        (s.frame.size.width.0, s.frame.size.height.0)
    };
    let mut clip = (0.0, 0.0, w, h);
    let mut m = Mat4::new();
    for pair in chain.windows(2) {
        m = Mat4::mul(&local(&pair[0], &pair[1])?, &m);
        let s = pair[1].try_state()?;
        if pair[1] != *view && s.clips() {
            let b = m.bounds(0.0, 0.0, s.frame.size.width.0, s.frame.size.height.0)?;
            clip = intersect(clip, b);
        }
    }
    let s = view.try_state()?;
    let bounds = m.bounds(0.0, 0.0, s.frame.size.width.0, s.frame.size.height.0)?;
    let shown = intersect(bounds, clip);
    Some((bounds, shown.2 > 0.0 && shown.3 > 0.0 && s.opacity() > 0.0))
}

/// The client area's origin on the screen (pixels).
fn client_origin(hwnd: HWND) -> (f64, f64) {
    let mut p = POINT::default();
    // SAFETY: a point to fill; a stale window handle fails harmlessly.
    let _ = unsafe { ClientToScreen(hwnd, &mut p) };
    (p.x as f64, p.y as f64)
}

/// The deepest view under `(x, y)` (root points), topmost first.
fn hit(view: &NshView, m: &Mat4, x: f32, y: f32) -> Option<NshView> {
    let (w, h, clips) = {
        let s = view.try_state()?;
        if s.concealed || s.style.hidden || s.props.accessibility.hidden {
            return None;
        }
        (s.frame.size.width.0, s.frame.size.height.0, s.clips())
    };
    let inside = m
        .unproject(x, y)
        .is_some_and(|(lx, ly)| lx >= 0.0 && ly >= 0.0 && lx < w && ly < h);
    if clips && !inside {
        return None;
    }
    for child in view.child_views().iter().rev() {
        let Some(l) = local(view, child) else {
            continue;
        };
        if let Some(found) = hit(child, &Mat4::mul(&l, m), x, y) {
            return Some(found);
        }
    }
    inside.then(|| view.clone())
}

// --- Events ----------------------------------------------------------------

/// Views came or went: the tree under the root is read again.
pub(super) fn structure_changed(surface: &Rc<Surface>) {
    let mut windows = vec![ROOT_ID];
    windows.extend(crate::app_window::ids(surface));
    for window in windows {
        structure_changed_in(surface, window);
    }
}

fn structure_changed_in(surface: &Surface, window: NodeId) {
    let root: IRawElementProviderSimple = Root {
        key: surface.key(),
        window,
    }
    .into();
    let mut id = runtime_id(window);
    // SAFETY: the runtime id outlives the call.
    let _ = unsafe {
        UiaRaiseStructureChangedEvent(
            &root,
            StructureChangeType_ChildrenInvalidated,
            id.as_mut_ptr(),
            id.len() as i32,
        )
    };
}

pub(super) fn recovery_changed(surface: &Surface, window_id: NodeId) {
    if window(surface, window_id).is_some() {
        structure_changed_in(surface, window_id);
        recovery_focus_changed(surface, window_id);
    }
}

pub(super) fn recovery_focus_changed(surface: &Surface, window_id: NodeId) {
    let Some((_, hwnd)) = window(surface, window_id) else {
        return;
    };
    if !recovery::owns_keyboard(hwnd) {
        return;
    }
    let provider: Option<IRawElementProviderSimple> =
        if let Some(dialog) = recovery_accessibility(surface, window_id) {
            dialog.focus().map(|index| {
                recovery::Node::new(surface.key(), window_id, dialog.serial(), Some(index)).into()
            })
        } else if recovery_blocks_background(surface, window_id) {
            None
        } else {
            window_focused_view(surface, window_id)
                .as_ref()
                .map(|view| simple(surface.key(), Some(view)))
        };
    if let Some(provider) = provider {
        // SAFETY: plain call; all native modal state borrows have ended.
        let _ = unsafe { UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId) };
    }
}

fn property_changed(provider: &IRawElementProviderSimple, id: UIA_PROPERTY_ID, old: Var, new: Var) {
    // SAFETY: the values live through the call.
    let _ = unsafe { UiaRaiseAutomationPropertyChangedEvent(provider, id, &old.0, &new.0) };
}

pub(super) fn accelerator_key_changed(
    surface: &Rc<Surface>,
    view: &NshView,
    old: Option<&str>,
    new: Option<&str>,
) {
    if target(surface.key(), view.id()).is_err() {
        return;
    }
    let provider = simple(surface.key(), Some(view));
    property_changed(
        &provider,
        UIA_AcceleratorKeyPropertyId,
        Var::opt_str(old),
        Var::opt_str(new),
    );
}

fn toggle_state(c: Option<Checked>) -> ToggleState {
    match c {
        Some(Checked::True) => ToggleState_On,
        Some(Checked::Mixed) => ToggleState_Indeterminate,
        _ => ToggleState_Off,
    }
}

fn expand_state(e: Option<bool>) -> ExpandCollapseState {
    match e {
        Some(true) => ExpandCollapseState_Expanded,
        Some(false) => ExpandCollapseState_Collapsed,
        None => ExpandCollapseState_LeafNode,
    }
}

/// The element `view` exposes other states than before.
pub(super) fn changed(surface: &Rc<Surface>, view: &NshView, old: &Exposed, new: &Exposed) {
    let p = simple(surface.key(), Some(view));
    if old.name != new.name {
        // A grouping element without a label is named by its content.
        let name = super::name_of(view);
        property_changed(
            &p,
            UIA_NamePropertyId,
            Var::opt_str(old.name.as_deref()),
            Var::opt_str(name.as_deref()),
        );
    }
    if old.help != new.help {
        property_changed(
            &p,
            UIA_HelpTextPropertyId,
            Var::opt_str(old.help.as_deref()),
            Var::opt_str(new.help.as_deref()),
        );
    }
    if old.description != new.description {
        property_changed(
            &p,
            UIA_FullDescriptionPropertyId,
            Var::opt_str(old.description.as_deref()),
            Var::opt_str(new.description.as_deref()),
        );
    }
    if old.enabled != new.enabled {
        property_changed(
            &p,
            UIA_IsEnabledPropertyId,
            Var::bool(old.enabled),
            Var::bool(new.enabled),
        );
    }
    if old.checked != new.checked {
        property_changed(
            &p,
            UIA_ToggleToggleStatePropertyId,
            Var::i32(toggle_state(old.checked).0),
            Var::i32(toggle_state(new.checked).0),
        );
    }
    if old.expanded != new.expanded {
        property_changed(
            &p,
            UIA_ExpandCollapseExpandCollapseStatePropertyId,
            Var::i32(expand_state(old.expanded).0),
            Var::i32(expand_state(new.expanded).0),
        );
    }
    if old.selected != new.selected {
        property_changed(
            &p,
            UIA_SelectionItemIsSelectedPropertyId,
            Var::bool(old.selected),
            Var::bool(new.selected),
        );
        if new.selected {
            // SAFETY: plain call.
            let _ =
                unsafe { UiaRaiseAutomationEvent(&p, UIA_SelectionItem_ElementSelectedEventId) };
        }
    }
    if old.busy != new.busy {
        property_changed(
            &p,
            UIA_ItemStatusPropertyId,
            Var::str(if old.busy { "busy" } else { "" }),
            Var::str(if new.busy { "busy" } else { "" }),
        );
    }
    if old.invalid != new.invalid {
        property_changed(
            &p,
            UIA_IsDataValidForFormPropertyId,
            Var::bool(!old.invalid),
            Var::bool(!new.invalid),
        );
    }
    if old.now != new.now
        && let Some(now) = new.now
    {
        property_changed(
            &p,
            UIA_RangeValueValuePropertyId,
            old.now.map_or_else(Var::empty, |v| Var::f64(v as f64)),
            Var::f64(now as f64),
        );
    }
}

/// ARIA's `aria-current` and `aria-invalid` as browsers expose them
/// (`AriaProperties`: `name=value` pairs split by `;`); `None` without
/// either.
fn aria_properties(s: &nsh_core::AccessibilityState) -> Option<String> {
    let current = s.current.map(|current| match current {
        AccessibilityCurrent::True => "current=true",
        AccessibilityCurrent::Page => "current=page",
        AccessibilityCurrent::Step => "current=step",
        AccessibilityCurrent::Location => "current=location",
        AccessibilityCurrent::Date => "current=date",
        AccessibilityCurrent::Time => "current=time",
    });
    let parts: Vec<&str> = current
        .into_iter()
        .chain(s.invalid.then_some("invalid=true"))
        .collect();
    (!parts.is_empty()).then(|| parts.join(";"))
}

/// The name of `view` (an element that groups its content) changed with
/// its content.
pub(super) fn name_changed(surface: &Rc<Surface>, view: &NshView) {
    let p = simple(surface.key(), Some(view));
    let name = super::name_of(view);
    property_changed(
        &p,
        UIA_NamePropertyId,
        Var::empty(),
        Var::opt_str(name.as_deref()),
    );
}

/// Has `text` read (a live region's change, an announcement).
pub(super) fn notify(surface: &Rc<Surface>, view: Option<&NshView>, text: &str, assertive: bool) {
    let p = simple(surface.key(), view);
    let processing = if assertive {
        NotificationProcessing_ImportantMostRecent
    } else {
        NotificationProcessing_MostRecent
    };
    let activity = BSTR::from(if view.is_some() {
        "nsh.live"
    } else {
        "nsh.announce"
    });
    // SAFETY: the strings live through the call.
    let _ = unsafe {
        UiaRaiseNotificationEvent(
            &p,
            NotificationKind_Other,
            processing,
            &BSTR::from(text),
            &activity,
        )
    };
}

/// The focus moved to `view`.
pub(super) fn focus_changed(surface: &Rc<Surface>, view: &NshView) {
    if recovery_blocks_background(surface, window_of(surface, view)) {
        return;
    }
    let p = simple(surface.key(), Some(view));
    // SAFETY: plain call.
    let _ = unsafe { UiaRaiseAutomationEvent(&p, UIA_AutomationFocusChangedEventId) };
}

/// `WM_GETOBJECT`: answers UI Automation's request with the root provider
/// of window `window`.
pub(super) fn get_object(
    surface: &Rc<Surface>,
    window: NodeId,
    hwnd: HWND,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if lparam.0 as i32 != UiaRootObjectId {
        return None;
    }
    let root: IRawElementProviderSimple = Root {
        key: surface.key(),
        window,
    }
    .into();
    // SAFETY: the window's own message, answered with a live provider.
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wparam, lparam, &root) })
}

// --- The root --------------------------------------------------------------

/// A window's content: the fragment root.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Root {
    key: u64,
    /// The window (`ROOT_ID`: the main one).
    window: NodeId,
}

impl Root_Impl {
    /// The surface, and the window's root view and native window.
    fn window(&self) -> Result<(Rc<Surface>, NshView, HWND)> {
        let surface = surface_of(self.key)?;
        let (root, hwnd) = window(&surface, self.window).ok_or_else(not_available)?;
        Ok((surface, root, hwnd))
    }

    fn this(&self) -> IRawElementProviderFragment {
        Root {
            key: self.key,
            window: self.window,
        }
        .into()
    }
}

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }

    fn GetPatternProvider(&self, _pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        none()
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        self.window()?;
        Ok(match property {
            UIA_FrameworkIdPropertyId | UIA_ProviderDescriptionPropertyId => Var::str("nsh"),
            _ => Var::empty(),
        }
        .into_raw())
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        let (_, _, hwnd) = self.window()?;
        // SAFETY: the window's live handle.
        unsafe { UiaHostProviderFromHwnd(hwnd) }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let (surface, root, _) = self.window()?;
        let pick = match direction {
            NavigateDirection_FirstChild => <[NshView]>::first,
            NavigateDirection_LastChild => <[NshView]>::last,
            _ => return none(),
        };
        if let Some(dialog) = recovery_accessibility(&surface, self.window) {
            return Ok(recovery::Node::new(self.key, self.window, dialog.serial(), None).into());
        }
        if recovery_blocks_background(&surface, self.window) {
            return none();
        }
        let kids = super::element_children(&root, true);
        match pick(&kids) {
            Some(v) => Ok(element(self.key, v)),
            None => none(),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        // The window's provider gives the root its runtime id.
        Ok(std::ptr::null_mut())
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        // The window's provider gives the root its bounds.
        Ok(UiaRect::default())
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root {
            key: self.key,
            window: self.window,
        }
        .into())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let (surface, root, hwnd) = self.window()?;
        let mut p = POINT {
            x: x as i32,
            y: y as i32,
        };
        // SAFETY: a point to convert.
        let _ = unsafe { ScreenToClient(hwnd, &mut p) };
        let scale = scale_in(&surface, self.window, hwnd).max(0.01);
        let (px, py) = (p.x as f32 / scale, p.y as f32 / scale);
        if let Some(dialog) = recovery_accessibility(&surface, self.window) {
            return Ok(
                match dialog.at_point(recovery::client_size(&root), px, py) {
                    Some(button) => {
                        recovery::Node::new(self.key, self.window, dialog.serial(), button).into()
                    }
                    None => self.this(),
                },
            );
        }
        if recovery_blocks_background(&surface, self.window) {
            return Ok(self.this());
        }
        let found =
            hit(&root, &Mat4::new(), px, py).and_then(|v| super::exposed(&v).ok().flatten());
        Ok(match found {
            Some(v) => element(self.key, &v),
            None => self.this(),
        })
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let (surface, _, hwnd) = self.window()?;
        if let Some(dialog) = recovery_accessibility(&surface, self.window) {
            return match dialog.focus().filter(|_| recovery::owns_keyboard(hwnd)) {
                Some(button) => {
                    Ok(
                        recovery::Node::new(self.key, self.window, dialog.serial(), Some(button))
                            .into(),
                    )
                }
                None => none(),
            };
        }
        if recovery_blocks_background(&surface, self.window) {
            return none();
        }
        match window_focused_view(&surface, self.window) {
            Some(v) => Ok(element(self.key, &v)),
            None => none(),
        }
    }
}

fn window_focused_view(surface: &Surface, window: NodeId) -> Option<NshView> {
    // Each window keeps its own keyboard focus; a field's is shared.
    crate::keyboard::focused_in(surface, window)
        .or_else(|| super::focused(surface))
        .filter(|v| window_of(surface, v) == window)
}

// --- Elements --------------------------------------------------------------

/// One exposed view.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderSimple2,
    IRawElementProviderFragment,
    IInvokeProvider,
    IValueProvider,
    IRangeValueProvider,
    IToggleProvider,
    IExpandCollapseProvider,
    ISelectionItemProvider,
    IScrollProvider
)]
struct Element {
    key: u64,
    id: NodeId,
}

impl Element_Impl {
    fn target(&self) -> Result<Target> {
        target(self.key, self.id)
    }

    /// The view and its control type, refusing changes to disabled
    /// elements.
    fn enabled(&self) -> Result<Target> {
        let t = self.target()?;
        if t.view.state().props.accessibility.state.disabled {
            return Err(not_enabled());
        }
        Ok(t)
    }

    fn range(&self) -> Result<(Target, (f64, f64, f64))> {
        let t = self.target()?;
        let range = {
            let s = t.view.state();
            match part(&s) {
                Part::Element(c) => super::range_of(&s.props.accessibility, c),
                _ => None,
            }
        };
        let range = range.ok_or_else(not_supported)?;
        Ok((t, range))
    }

    fn scroll_metrics(&self) -> Result<Scroll> {
        let t = self.target()?;
        let s = t.view.state();
        let sc = s.scroll.as_ref().ok_or_else(not_supported)?;
        let viewport = (s.frame.size.width.0, s.frame.size.height.0);
        let max = sc.max(s.frame.size);
        let inset = sc.behavior.content_inset;
        Ok(Scroll {
            offset: (sc.x.0, sc.y.0),
            max: (max.x.0, max.y.0),
            viewport,
            extent: (
                sc.content.width.0 + inset.left.0 + inset.right.0,
                sc.content.height.0 + inset.top.0 + inset.bottom.0,
            ),
        })
    }

    fn scroll_to(&self, x: f32, y: f32) -> Result<()> {
        let t = self.target()?;
        let command = Command::ScrollTo {
            x: Points(x),
            y: Points(y),
            animated: false,
        };
        crate::scroll::command(&t.surface, &t.view, &command);
        Ok(())
    }
}

/// A scroll view's offset, largest offsets, viewport and content extent.
struct Scroll {
    offset: (f32, f32),
    max: (f32, f32),
    viewport: (f32, f32),
    extent: (f32, f32),
}

/// What a scroll by `amount` moves in a viewport of `size`.
fn scroll_step(amount: ScrollAmount, size: f32) -> f32 {
    match amount {
        ScrollAmount_LargeIncrement => size,
        ScrollAmount_LargeDecrement => -size,
        ScrollAmount_SmallIncrement => (size * 0.1).max(16.0),
        ScrollAmount_SmallDecrement => -(size * 0.1).max(16.0),
        _ => 0.0,
    }
}

fn percent(offset: f32, max: f32) -> f64 {
    if max <= 0.0 {
        UIA_ScrollPatternNoScroll
    } else {
        (offset / max * 100.0).clamp(0.0, 100.0) as f64
    }
}

impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let t = self.target()?;
        let supported = {
            let s = t.view.state();
            let a = &s.props.accessibility;
            let Part::Element(control) = part(&s) else {
                return none();
            };
            match pattern {
                UIA_InvokePatternId => {
                    let activate = a.actions.iter().any(|x| &*x.name == "activate");
                    (toggled(a).is_none()
                        && (activate || s.events.contains(nsh_core::EventKind::Press)))
                        || (a.role == nsh_core::AccessibilityRole::MenuItemRadio && activate)
                }
                UIA_TogglePatternId => toggled(a).is_some(),
                UIA_ExpandCollapsePatternId => a.state.expanded.is_some(),
                UIA_SelectionItemPatternId => {
                    menu_radio_selection(a).is_some()
                        || a.state.selected
                        || matches!(
                            control,
                            Control::TabItem
                                | Control::RadioButton
                                | Control::ListItem
                                | Control::TreeItem
                        )
                }
                UIA_RangeValuePatternId => super::range_of(a, control).is_some(),
                UIA_ValuePatternId => s.kind == ViewKind::Input && !t.is_keyboard_sink(),
                UIA_ScrollPatternId => s.scroll.is_some(),
                _ => false,
            }
        };
        if supported {
            Ok(self.to_object().to_interface())
        } else {
            none()
        }
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let t = self.target()?;
        let view = &t.view;
        let Some(control) = control_of(view) else {
            return Err(not_available());
        };
        let var = match property {
            UIA_ControlTypePropertyId => Var::i32(control_type(control).0),
            UIA_NamePropertyId => Var::opt_str(super::name_of(view).as_deref()),
            UIA_LocalizedControlTypePropertyId => {
                // A button with a pressed state is a toggle button, as
                // browsers name ARIA's `aria-pressed`.
                let toggle = control == Control::Button
                    && view.state().props.accessibility.state.pressed.is_some();
                Var::opt_str(if toggle {
                    Some("toggle button")
                } else {
                    control.localized()
                })
            }
            UIA_AutomationIdPropertyId => Var::opt_str(view.state().props.test_id.as_deref()),
            UIA_AcceleratorKeyPropertyId if control == Control::Button => {
                Var::opt_str(view.state().accelerator_key.as_deref())
            }
            UIA_HelpTextPropertyId => {
                let s = view.state();
                Var::opt_str(super::help_of(&s.props.accessibility, Some(control)).as_deref())
            }
            UIA_FullDescriptionPropertyId => {
                Var::opt_str(view.state().props.accessibility.description.as_deref())
            }
            UIA_IsEnabledPropertyId => Var::bool(!view.state().props.accessibility.state.disabled),
            UIA_SelectionItemIsSelectedPropertyId if control == Control::MenuItem => {
                menu_radio_selection(&view.state().props.accessibility)
                    .map_or_else(Var::empty, Var::bool)
            }
            UIA_IsKeyboardFocusablePropertyId => Var::bool(
                control.focusable() || view.state().events.contains(nsh_core::EventKind::Press),
            ),
            UIA_HasKeyboardFocusPropertyId => {
                let focused = crate::keyboard::focused_in(&t.surface, window_of(&t.surface, view))
                    .or_else(|| crate::text_input::focused(&t.surface));
                Var::bool(focused.is_some_and(|f| f == *view))
            }
            UIA_IsOffscreenPropertyId => {
                Var::bool(!placement(view).is_some_and(|(_, shown)| shown))
            }
            UIA_IsPasswordPropertyId => {
                Var::bool(crate::text_input::accessible_value(view).is_some_and(|v| v.password))
            }
            UIA_ItemStatusPropertyId if view.state().props.accessibility.state.busy => {
                Var::str("busy")
            }
            UIA_LiveSettingPropertyId => match view.state().props.accessibility.live_region {
                nsh_core::LiveRegion::None => Var::empty(),
                nsh_core::LiveRegion::Polite => Var::i32(Polite.0),
                nsh_core::LiveRegion::Assertive => Var::i32(Assertive.0),
            },
            UIA_HeadingLevelPropertyId if control == Control::Heading => {
                // `HeadingLevel1` to `HeadingLevel9`; level 1 without one.
                let level = view.state().props.accessibility.level.unwrap_or(1);
                Var::i32(HeadingLevel1.0 + level.clamp(1, 9) as i32 - 1)
            }
            UIA_LevelPropertyId if control == Control::TreeItem => {
                match view.state().props.accessibility.level {
                    Some(level) => Var::i32(level.min(i32::MAX as u32) as i32),
                    None => Var::empty(),
                }
            }
            UIA_LandmarkTypePropertyId => match control {
                Control::Navigation => Var::i32(UIA_NavigationLandmarkTypeId.0),
                Control::Region => Var::i32(UIA_CustomLandmarkTypeId.0),
                _ => Var::empty(),
            },
            UIA_LocalizedLandmarkTypePropertyId if control == Control::Region => Var::str("region"),
            // Narrator says "dialog" and the name as the focus enters one.
            UIA_IsDialogPropertyId => {
                Var::bool(matches!(control, Control::Dialog | Control::AlertDialog))
            }
            UIA_AriaPropertiesPropertyId => {
                Var::opt_str(aria_properties(&view.state().props.accessibility.state).as_deref())
            }
            // ARIA's `aria-invalid`, as browsers expose it; valid is UIA's
            // default.
            UIA_IsDataValidForFormPropertyId if view.state().props.accessibility.state.invalid => {
                Var::bool(false)
            }
            UIA_FrameworkIdPropertyId | UIA_ProviderDescriptionPropertyId => Var::str("nsh"),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => Var::bool(true),
            _ => Var::empty(),
        };
        Ok(var.into_raw())
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        none()
    }
}

impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let t = self.target()?;
        let view = &t.view;
        let found = match direction {
            NavigateDirection_Parent => {
                return Ok(match super::parent_element(view) {
                    Some(p) => element(self.key, &p),
                    None => Root {
                        key: self.key,
                        window: window_of(&t.surface, view),
                    }
                    .into(),
                });
            }
            NavigateDirection_FirstChild => super::element_children(view, false).first().cloned(),
            NavigateDirection_LastChild => super::element_children(view, false).last().cloned(),
            NavigateDirection_NextSibling | NavigateDirection_PreviousSibling => {
                let siblings = match super::parent_element(view) {
                    Some(p) => super::element_children(&p, false),
                    None => match window(&t.surface, window_of(&t.surface, view)) {
                        Some((root, _)) => super::element_children(&root, true),
                        None => Vec::new(),
                    },
                };
                siblings.iter().position(|v| v == view).and_then(|i| {
                    if direction == NavigateDirection_NextSibling {
                        siblings.get(i + 1).cloned()
                    } else {
                        i.checked_sub(1).and_then(|i| siblings.get(i).cloned())
                    }
                })
            }
            _ => None,
        };
        match found {
            Some(v) => Ok(element(self.key, &v)),
            None => none(),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        runtime_array(&runtime_id(self.id))
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let t = self.target()?;
        let Some(((x, y, w, h), _)) = placement(&t.view) else {
            return Ok(UiaRect::default());
        };
        let id = window_of(&t.surface, &t.view);
        let Some((_, hwnd)) = window(&t.surface, id) else {
            return Ok(UiaRect::default());
        };
        let scale = scale_in(&t.surface, id, hwnd) as f64;
        let (ox, oy) = client_origin(hwnd);
        Ok(UiaRect {
            left: ox + x as f64 * scale,
            top: oy + y as f64 * scale,
            width: w as f64 * scale,
            height: h as f64 * scale,
        })
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        let t = self.target()?;
        if t.view.kind() == ViewKind::Input {
            crate::text_input::focus(&t.view);
            super::focus_changed(&t.surface, &t.view);
        } else if !crate::keyboard::focus_control(&t.surface, &t.view) {
            // A stop of the keyboard takes the focus as Tab gives it; the
            // others keep UI Automation's focus alone.
            super::focus(&t.surface, &t.view);
        }
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        let t = self.target()?;
        Ok(Root {
            key: self.key,
            window: window_of(&t.surface, &t.view),
        }
        .into())
    }
}

// `ShowContextMenu`: what screen readers and other clients open an
// element's context menu with.
impl IRawElementProviderSimple2_Impl for Element_Impl {
    fn ShowContextMenu(&self) -> Result<()> {
        let t = self.enabled()?;
        if !crate::input::show_context_menu(&t.surface, &t.view) {
            return Err(not_supported());
        }
        Ok(())
    }
}

impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        let t = self.enabled()?;
        if !super::activate(&t.surface, &t.view) {
            return Err(not_supported());
        }
        let p = simple(self.key, Some(&t.view));
        // SAFETY: plain call.
        let _ = unsafe { UiaRaiseAutomationEvent(&p, UIA_Invoke_InvokedEventId) };
        Ok(())
    }
}

impl IValueProvider_Impl for Element_Impl {
    fn SetValue(&self, value: &PCWSTR) -> Result<()> {
        let t = self.enabled()?;
        t.require_document_value()?;
        // SAFETY: UIA passes a NUL-terminated string.
        let text = unsafe { value.to_string() }.map_err(|_| not_supported())?;
        if crate::text_input::set_accessible_value(&t.surface, &t.view, &text) {
            Ok(())
        } else {
            Err(not_enabled())
        }
    }

    fn Value(&self) -> Result<BSTR> {
        let t = self.target()?;
        t.require_document_value()?;
        let v = crate::text_input::accessible_value(&t.view).unwrap_or_default();
        Ok(BSTR::from(v.text))
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        let t = self.target()?;
        t.require_document_value()?;
        let v = crate::text_input::accessible_value(&t.view);
        Ok(v.is_none_or(|v| v.read_only).into())
    }
}

impl IRangeValueProvider_Impl for Element_Impl {
    fn SetValue(&self, value: f64) -> Result<()> {
        let (t, (_, _, now)) = self.range()?;
        if t.view.state().props.accessibility.state.disabled {
            return Err(not_enabled());
        }
        // Apps change their value in steps: one step toward the target.
        let name = if value > now {
            "increment"
        } else if value < now {
            "decrement"
        } else {
            return Ok(());
        };
        if super::action_or_press(&t.surface, &t.view, name, false) {
            Ok(())
        } else {
            Err(not_enabled())
        }
    }

    fn Value(&self) -> Result<f64> {
        Ok(self.range()?.1.2)
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        let (t, _) = self.range()?;
        let s = t.view.state();
        let adjustable = s
            .props
            .accessibility
            .actions
            .iter()
            .any(|a| &*a.name == "increment" || &*a.name == "decrement");
        Ok((!adjustable).into())
    }

    fn Maximum(&self) -> Result<f64> {
        Ok(self.range()?.1.1)
    }

    fn Minimum(&self) -> Result<f64> {
        Ok(self.range()?.1.0)
    }

    fn LargeChange(&self) -> Result<f64> {
        let (min, max, _) = self.range()?.1;
        Ok((max - min) / 5.0)
    }

    fn SmallChange(&self) -> Result<f64> {
        let (min, max, _) = self.range()?.1;
        Ok((max - min) / 20.0)
    }
}

impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        let t = self.enabled()?;
        if super::activate(&t.surface, &t.view) {
            Ok(())
        } else {
            Err(not_supported())
        }
    }

    fn ToggleState(&self) -> Result<ToggleState> {
        let t = self.target()?;
        Ok(toggle_state(toggled(&t.view.state().props.accessibility)))
    }
}

impl Element_Impl {
    /// Expands (or collapses) with the `expand` (`collapse`) action, else
    /// as a tap would.
    fn expand(&self, expand: bool) -> Result<()> {
        let t = self.enabled()?;
        let state = t.view.state().props.accessibility.state.expanded;
        if state == Some(expand) {
            return Ok(());
        }
        let name = if expand { "expand" } else { "collapse" };
        if super::action_or_press(&t.surface, &t.view, name, false)
            || super::activate(&t.surface, &t.view)
        {
            Ok(())
        } else {
            Err(not_supported())
        }
    }

    /// Selects (or deselects) as a tap would.
    fn select(&self, select: bool) -> Result<()> {
        let t = self.enabled()?;
        {
            let state = t.view.state();
            let accessibility = &state.props.accessibility;
            if selection_item_selected(accessibility) == select {
                return Ok(());
            }
            if !select && menu_radio_selection(accessibility).is_some() {
                // A radio menu choice can be replaced by another option.
                // Deselecting it must never execute the item's command.
                return Err(Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32)));
            }
        }
        if super::activate(&t.surface, &t.view) {
            Ok(())
        } else {
            Err(not_supported())
        }
    }
}

impl IExpandCollapseProvider_Impl for Element_Impl {
    fn Expand(&self) -> Result<()> {
        self.expand(true)
    }

    fn Collapse(&self) -> Result<()> {
        self.expand(false)
    }

    fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
        let t = self.target()?;
        Ok(expand_state(
            t.view.state().props.accessibility.state.expanded,
        ))
    }
}

impl ISelectionItemProvider_Impl for Element_Impl {
    fn Select(&self) -> Result<()> {
        self.select(true)
    }

    fn AddToSelection(&self) -> Result<()> {
        self.select(true)
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        self.select(false)
    }

    fn IsSelected(&self) -> Result<BOOL> {
        let t = self.target()?;
        Ok(selection_item_selected(&t.view.state().props.accessibility).into())
    }

    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        let t = self.target()?;
        let mut parents =
            std::iter::successors(super::parent_element(&t.view), super::parent_element);
        let parent = if menu_radio_selection(&t.view.state().props.accessibility).is_some() {
            // A scroll pane or group can sit between a menu and its choices.
            parents.find(|view| control_of(view) == Some(Control::Menu))
        } else {
            parents.next()
        };
        match parent {
            Some(p) => Ok(simple(self.key, Some(&p))),
            None => none(),
        }
    }
}

impl IScrollProvider_Impl for Element_Impl {
    fn Scroll(&self, horizontal: ScrollAmount, vertical: ScrollAmount) -> Result<()> {
        let m = self.scroll_metrics()?;
        let x = (m.offset.0 + scroll_step(horizontal, m.viewport.0)).clamp(0.0, m.max.0);
        let y = (m.offset.1 + scroll_step(vertical, m.viewport.1)).clamp(0.0, m.max.1);
        self.scroll_to(x, y)
    }

    fn SetScrollPercent(&self, horizontal: f64, vertical: f64) -> Result<()> {
        let m = self.scroll_metrics()?;
        let at = |p: f64, offset: f32, max: f32| {
            if p == UIA_ScrollPatternNoScroll {
                offset
            } else {
                (p.clamp(0.0, 100.0) as f32 / 100.0) * max
            }
        };
        self.scroll_to(
            at(horizontal, m.offset.0, m.max.0),
            at(vertical, m.offset.1, m.max.1),
        )
    }

    fn HorizontalScrollPercent(&self) -> Result<f64> {
        let m = self.scroll_metrics()?;
        Ok(percent(m.offset.0, m.max.0))
    }

    fn VerticalScrollPercent(&self) -> Result<f64> {
        let m = self.scroll_metrics()?;
        Ok(percent(m.offset.1, m.max.1))
    }

    fn HorizontalViewSize(&self) -> Result<f64> {
        let m = self.scroll_metrics()?;
        Ok(view_size(m.viewport.0, m.extent.0))
    }

    fn VerticalViewSize(&self) -> Result<f64> {
        let m = self.scroll_metrics()?;
        Ok(view_size(m.viewport.1, m.extent.1))
    }

    fn HorizontallyScrollable(&self) -> Result<BOOL> {
        Ok((self.scroll_metrics()?.max.0 > 0.0).into())
    }

    fn VerticallyScrollable(&self) -> Result<BOOL> {
        Ok((self.scroll_metrics()?.max.1 > 0.0).into())
    }
}

/// The part of the content the viewport shows, in percent.
fn view_size(viewport: f32, extent: f32) -> f64 {
    if extent <= 0.0 {
        100.0
    } else {
        (viewport / extent * 100.0).min(100.0) as f64
    }
}

/// The UIA control type of `c`.
fn control_type(c: Control) -> UIA_CONTROLTYPE_ID {
    match c {
        Control::Button | Control::Switch => UIA_ButtonControlTypeId,
        Control::Hyperlink => UIA_HyperlinkControlTypeId,
        Control::Edit | Control::SearchBox => UIA_EditControlTypeId,
        Control::Image => UIA_ImageControlTypeId,
        Control::Text | Control::Heading | Control::Timer => UIA_TextControlTypeId,
        Control::Slider => UIA_SliderControlTypeId,
        Control::Status => UIA_StatusBarControlTypeId,
        Control::Alert
        | Control::RadioGroup
        | Control::Grid
        | Control::Group
        | Control::Region
        | Control::Navigation => UIA_GroupControlTypeId,
        Control::Tree => UIA_TreeControlTypeId,
        Control::TreeItem => UIA_TreeItemControlTypeId,
        Control::CheckBox => UIA_CheckBoxControlTypeId,
        Control::ComboBox => UIA_ComboBoxControlTypeId,
        Control::Menu => UIA_MenuControlTypeId,
        Control::MenuBar => UIA_MenuBarControlTypeId,
        Control::MenuItem => UIA_MenuItemControlTypeId,
        Control::ProgressBar => UIA_ProgressBarControlTypeId,
        Control::RadioButton => UIA_RadioButtonControlTypeId,
        Control::ScrollBar => UIA_ScrollBarControlTypeId,
        Control::Spinner => UIA_SpinnerControlTypeId,
        Control::TabItem => UIA_TabItemControlTypeId,
        Control::TabList => UIA_TabControlTypeId,
        Control::ToolBar => UIA_ToolBarControlTypeId,
        Control::List => UIA_ListControlTypeId,
        Control::ListItem => UIA_ListItemControlTypeId,
        Control::Pane | Control::Dialog | Control::AlertDialog | Control::TabPanel => {
            UIA_PaneControlTypeId
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        Accessibility, AccessibilityActionDef, AccessibilityRole, AccessibilityState, EventKind,
        EventPayload, MountItem, PayloadValue, ViewProps,
    };
    use windows::core::Interface;

    fn mount_control(
        surface: &Rc<Surface>,
        id: NodeId,
        parent: NodeId,
        kind: ViewKind,
        accessibility: Accessibility,
    ) -> NshView {
        let mut mounter = surface.mounter.borrow_mut();
        for item in [
            MountItem::Create { id, kind },
            MountItem::Insert {
                parent,
                child: id,
                before: None,
            },
            MountItem::ViewProps {
                id,
                props: Box::new(ViewProps {
                    accessibility,
                    ..Default::default()
                }),
            },
        ] {
            mounter.apply(surface, &item);
        }
        mounter.views.get(id).unwrap()
    }

    fn assert_activate_event(surface: &Surface, expected: NodeId) {
        let events = surface.take_events();
        assert!(matches!(
            events.as_slice(),
            [(node, EventKind::AccessibilityAction, EventPayload::Map(args))]
                if *node == expected
                    && matches!(args.as_slice(),
                        [("actionName", PayloadValue::Str(action))] if action == "activate")
        ));
    }

    thread_local! {
        static ACCELERATOR_REQUEST: std::cell::RefCell<Option<(NodeId, Option<std::sync::Arc<str>>)>> =
            const { std::cell::RefCell::new(None) };
        static ACCELERATOR_RESULT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }

    #[nsh_core::element::component]
    fn AcceleratorTaskFixture() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;
        view().on_press(|_: &()| {
            let (id, value) = ACCELERATOR_REQUEST.take().expect("registration request");
            spawn(async move {
                let result =
                    run_on_main_thread(move || super::super::set_node_accelerator_key(id, value))
                        .await
                        .expect("live engine task");
                ACCELERATOR_RESULT.set(Some(result));
            });
        })
    }

    #[test]
    fn accelerator_key_uses_its_live_surface_and_com_property() {
        use nsh_core::{ApproxTextEngine, Core, Size, element::Root, prelude::px};

        let surface = Surface::new(Default::default());
        let other = Surface::new(Default::default());
        let make = |surface: &Rc<Surface>, id, parent| {
            mount_control(
                surface,
                id,
                parent,
                ViewKind::View,
                Accessibility {
                    role: AccessibilityRole::Button,
                    label: Some("Cut text".into()),
                    hint: Some("Choose text first".into()),
                    ..Default::default()
                },
            )
        };
        let button = make(&surface, 2, ROOT_ID);
        let decoy = make(&other, button.id(), ROOT_ID);
        let provider = simple(surface.key(), Some(&button));
        let other_provider = simple(other.key(), Some(&decoy));
        let read = |raw: &IRawElementProviderSimple, property| -> Option<String> {
            // SAFETY: the fixture keeps its surface and provider on this thread.
            let value = Var(unsafe { raw.GetPropertyValue(property) }.expect("COM property"));
            // SAFETY: Var owns the value, and its discriminant identifies the member.
            unsafe {
                let inner = &*value.0.Anonymous.Anonymous;
                match inner.vt {
                    VT_BSTR => Some(inner.Anonymous.bstrVal.to_string()),
                    windows::Win32::System::Variant::VT_EMPTY => None,
                    other => panic!("text property returned variant {}", other.0),
                }
            }
        };
        let mut core = Core::new(ApproxTextEngine, Size::new(px(60.0), px(30.0)));
        core.mount_root(&Root::new::<AcceleratorTaskFixture>(|| ()));
        let trigger = core
            .commit()
            .expect("trigger mounted")
            .items
            .into_iter()
            .find_map(|item| match item {
                MountItem::Create { id, .. } if core.listens(id, EventKind::Press) => Some(id),
                _ => None,
            })
            .expect("trigger node");

        let mut register = |id, value: Option<&str>, target: &Rc<Surface>| {
            ACCELERATOR_REQUEST.set(Some((id, value.map(std::sync::Arc::from))));
            assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
            core.run_component_tasks();
            let _ = core.commit();
            let mut tasks = core.take_main_thread_tasks().into_iter();
            target.run_engine_task(tasks.next().expect("engine-to-UI task"));
            assert!(tasks.next().is_none());
            core.run_component_tasks();
            ACCELERATOR_RESULT.take().expect("task completed")
        };

        assert_eq!(read(&provider, UIA_AcceleratorKeyPropertyId), None);
        assert!(!super::super::set_node_accelerator_key(
            button.id(),
            Some("Alt+X".into())
        ));
        for key in [Some("Ctrl+X"), Some("Shift+Delete"), None, Some("Ctrl+X")] {
            assert!(register(button.id(), key, &surface));
            assert_eq!(
                read(&provider, UIA_AcceleratorKeyPropertyId).as_deref(),
                key
            );
            assert_eq!(
                read(&provider, UIA_NamePropertyId).as_deref(),
                Some("Cut text")
            );
            assert_eq!(
                read(&provider, UIA_HelpTextPropertyId).as_deref(),
                Some("Choose text first")
            );
            assert_eq!(read(&provider, UIA_AccessKeyPropertyId), None);
            assert_eq!(read(&other_provider, UIA_AcceleratorKeyPropertyId), None);
        }

        surface
            .mounter
            .borrow_mut()
            .apply(&surface, &MountItem::Delete { id: button.id() });
        assert!(!register(button.id(), Some("Alt+X"), &surface));
        // SAFETY: this provider previously belonged to the fixture's deleted control.
        assert_eq!(
            unsafe { provider.GetPropertyValue(UIA_AcceleratorKeyPropertyId) }
                .err()
                .expect("a deleted button has no property provider")
                .code(),
            HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32),
        );
        let next = make(&surface, 3, ROOT_ID);
        let new_provider = simple(surface.key(), Some(&next));
        assert_eq!(read(&new_provider, UIA_AcceleratorKeyPropertyId), None);
        assert!(register(next.id(), Some("Ctrl+X"), &surface));
        assert_eq!(
            read(&new_provider, UIA_AcceleratorKeyPropertyId).as_deref(),
            Some("Ctrl+X")
        );
        assert_eq!(read(&other_provider, UIA_AcceleratorKeyPropertyId), None);

        for role in [AccessibilityRole::Link, AccessibilityRole::Button] {
            surface.mounter.borrow_mut().apply(
                &surface,
                &MountItem::ViewProps {
                    id: next.id(),
                    props: Box::new(ViewProps {
                        accessibility: Accessibility {
                            role,
                            label: Some("Reused control".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                },
            );
            assert_eq!(read(&new_provider, UIA_AcceleratorKeyPropertyId), None);
        }
        assert!(register(next.id(), Some("Ctrl+Z"), &surface));
        assert_eq!(
            read(&new_provider, UIA_AcceleratorKeyPropertyId).as_deref(),
            Some("Ctrl+Z")
        );

        let hidden = mount_control(
            &surface,
            4,
            ROOT_ID,
            ViewKind::View,
            Accessibility {
                hidden: true,
                ..Default::default()
            },
        );
        let child = make(&surface, 5, hidden.id());
        let hidden_provider = simple(surface.key(), Some(&child));
        assert!(register(child.id(), Some("Ctrl+A"), &surface));
        // SAFETY: the provider is held by this fixture but its ancestor is hidden.
        assert!(unsafe { hidden_provider.GetPropertyValue(UIA_AcceleratorKeyPropertyId) }.is_err());
        surface.mounter.borrow_mut().apply(
            &surface,
            &MountItem::ViewProps {
                id: hidden.id(),
                props: Box::new(ViewProps::default()),
            },
        );
        assert_eq!(
            read(&hidden_provider, UIA_AcceleratorKeyPropertyId).as_deref(),
            Some("Ctrl+A"),
            "revealing the ancestor requires no new layout or registration",
        );
        surface
            .mounter
            .borrow_mut()
            .apply(&surface, &MountItem::Remove { id: child.id() });
        assert!(!register(child.id(), Some("Alt+A"), &surface));
    }

    #[test]
    fn keyboard_sink_has_no_value_pattern_and_remains_an_edit() {
        const SINK_ID: &str = "fixture.document.keyboard-input";
        let surface = Surface::new(Default::default());
        let mount_input = |id, test_id: &str| {
            let view = mount_control(
                &surface,
                id,
                ROOT_ID,
                ViewKind::Input,
                Accessibility {
                    label: Some("Markdown editor".into()),
                    ..Default::default()
                },
            );
            view.state_mut().props.test_id = Some(test_id.into());
            simple(surface.key(), Some(&view))
        };
        let sink = mount_input(2, SINK_ID);
        let ordinary = mount_input(3, "fixture.ordinary_input");

        // SAFETY: both providers belong to this in-process, windowless fixture.
        unsafe {
            let value = sink
                .GetPatternProvider(UIA_ValuePatternId)
                .unwrap()
                .cast::<IValueProvider>()
                .unwrap();
            surface.uia_keyboard_sink_id.set(Some(SINK_ID));
            surface.record_events();

            assert!(sink.GetPatternProvider(UIA_ValuePatternId).is_err());
            assert!(ordinary.GetPatternProvider(UIA_ValuePatternId).is_ok());
            assert_eq!(
                value
                    .SetValue(windows::core::w!("first\n  second"))
                    .unwrap_err()
                    .code(),
                HRESULT(UIA_E_NOTSUPPORTED as i32)
            );
            assert_eq!(
                value.Value().unwrap_err().code(),
                HRESULT(UIA_E_NOTSUPPORTED as i32)
            );
            assert_eq!(
                value.IsReadOnly().unwrap_err().code(),
                HRESULT(UIA_E_NOTSUPPORTED as i32)
            );
            let kind = Var(sink.GetPropertyValue(UIA_ControlTypePropertyId).unwrap());
            let kind = &*kind.0.Anonymous.Anonymous;
            assert_eq!(kind.vt, VT_I4);
            assert_eq!(kind.Anonymous.lVal, UIA_EditControlTypeId.0);
            let name = Var(sink.GetPropertyValue(UIA_NamePropertyId).unwrap());
            let name = &*name.0.Anonymous.Anonymous;
            assert_eq!(name.vt, VT_BSTR);
            assert_eq!(name.Anonymous.bstrVal.to_string(), "Markdown editor");
        }
        assert!(surface.take_events().is_empty());
    }

    #[test]
    fn named_dialog_provider_exposes_live_error_without_grouping() {
        use std::sync::Arc;

        let surface = Surface::new(Default::default());
        let properties = |accessible| Accessibility {
            role: AccessibilityRole::Dialog,
            label: Some("转到行与列".into()),
            accessible,
            ..Default::default()
        };
        let dialog = mount_control(&surface, 2, ROOT_ID, ViewKind::View, properties(Some(true)));
        mount_control(
            &surface,
            4,
            dialog.id(),
            ViewKind::Input,
            Accessibility {
                label: Some("目标行号或行:列".into()),
                ..Default::default()
            },
        );
        mount_control(
            &surface,
            6,
            dialog.id(),
            ViewKind::View,
            Accessibility {
                role: AccessibilityRole::Button,
                label: Some("转到指定行列".into()),
                ..Default::default()
            },
        );
        let error = mount_control(
            &surface,
            8,
            dialog.id(),
            ViewKind::Text,
            Accessibility {
                live_region: nsh_core::LiveRegion::Polite,
                ..Default::default()
            },
        );
        crate::text::set(
            &error,
            &Arc::new(nsh_core::AttributedText {
                text: "行号超出文档".into(),
                ..Default::default()
            }),
            &nsh_core::TextLayout(Arc::new(())),
            Default::default(),
        );

        let name = |provider: &IRawElementProviderSimple| {
            // SAFETY: the test reads the name from an in-process provider.
            unsafe {
                let value = Var(provider.GetPropertyValue(UIA_NamePropertyId).unwrap());
                let value = &*value.0.Anonymous.Anonymous;
                assert_eq!(value.vt, VT_BSTR);
                value.Anonymous.bstrVal.to_string()
            }
        };
        let provider = element(surface.key(), &dialog);
        let error_provider = simple(surface.key(), Some(&error));
        for grouping in [Some(true), None] {
            surface.mounter.borrow_mut().apply(
                &surface,
                &MountItem::ViewProps {
                    id: dialog.id(),
                    props: Box::new(ViewProps {
                        accessibility: properties(grouping),
                        ..Default::default()
                    }),
                },
            );
            // SAFETY: all fragments and properties belong to the windowless test surface.
            unsafe {
                let dialog_simple = provider.cast::<IRawElementProviderSimple>().unwrap();
                assert_eq!(name(&dialog_simple), "转到行与列");
                let is_dialog = Var(dialog_simple
                    .GetPropertyValue(UIA_IsDialogPropertyId)
                    .unwrap());
                let is_dialog = &*is_dialog.0.Anonymous.Anonymous;
                assert_eq!(is_dialog.vt, VT_BOOL);
                assert_eq!(is_dialog.Anonymous.boolVal, VARIANT_TRUE);
                let first = provider.Navigate(NavigateDirection_FirstChild).unwrap();
                let second = first.Navigate(NavigateDirection_NextSibling).unwrap();
                assert_eq!(name(&first.cast().unwrap()), "目标行号或行:列");
                assert_eq!(name(&second.cast().unwrap()), "转到指定行列");
                if grouping.is_some() {
                    assert!(second.Navigate(NavigateDirection_NextSibling).is_err());
                    assert!(error_provider.GetPropertyValue(UIA_NamePropertyId).is_err());
                } else {
                    let error_fragment = second.Navigate(NavigateDirection_NextSibling).unwrap();
                    let error_simple = error_fragment.cast::<IRawElementProviderSimple>().unwrap();
                    assert_eq!(name(&error_simple), "行号超出文档");
                    let live = Var(error_simple
                        .GetPropertyValue(UIA_LiveSettingPropertyId)
                        .unwrap());
                    let live = &*live.0.Anonymous.Anonymous;
                    assert_eq!(live.vt, VT_I4);
                    assert_eq!(live.Anonymous.lVal, Polite.0);
                }
            }
        }
    }

    #[test]
    fn radio_menu_providers_expose_both_choices_and_keep_invoke_separate() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let menu = mount_control(
            &surface,
            2,
            ROOT_ID,
            ViewKind::View,
            Accessibility {
                role: AccessibilityRole::Menu,
                ..Default::default()
            },
        );
        let scroll = mount_control(
            &surface,
            3,
            menu.id(),
            ViewKind::Scroll,
            Accessibility::default(),
        );
        let first = mount_control(
            &surface,
            4,
            scroll.id(),
            ViewKind::View,
            radio(Checked::True),
        );
        let second = mount_control(
            &surface,
            5,
            scroll.id(),
            ViewKind::View,
            radio(Checked::False),
        );
        let checkbox = mount_control(
            &surface,
            6,
            scroll.id(),
            ViewKind::View,
            Accessibility {
                role: AccessibilityRole::MenuItemCheckbox,
                ..radio(Checked::True)
            },
        );

        let provider = |view: &NshView| simple(surface.key(), Some(view));
        // SAFETY: every COM interface belongs to this in-process, windowless fixture.
        unsafe {
            assert!(
                provider(&checkbox)
                    .GetPatternProvider(UIA_SelectionItemPatternId)
                    .is_err()
            );
            let radios = [&first, &second].map(|row| {
                let raw = provider(row);
                let selection = raw
                    .GetPatternProvider(UIA_SelectionItemPatternId)
                    .unwrap()
                    .cast::<ISelectionItemProvider>()
                    .unwrap();
                let invoke = raw
                    .GetPatternProvider(UIA_InvokePatternId)
                    .unwrap()
                    .cast::<IInvokeProvider>()
                    .unwrap();
                let toggle = raw
                    .GetPatternProvider(UIA_TogglePatternId)
                    .unwrap()
                    .cast::<IToggleProvider>()
                    .unwrap();
                let container = selection.SelectionContainer().unwrap();
                let container_type = Var(container
                    .GetPropertyValue(UIA_ControlTypePropertyId)
                    .unwrap());
                let inner = &*container_type.0.Anonymous.Anonymous;
                assert_eq!(inner.vt, VT_I4);
                assert_eq!(inner.Anonymous.lVal, UIA_MenuControlTypeId.0);
                (raw, selection, invoke, toggle)
            });
            for (i, row) in [&first, &second].into_iter().enumerate() {
                assert_radio_selection(&radios[i].0, &radios[i].1, &radios[i].3, i == 0);
                super::super::update(&surface, row);
                assert_eq!(row.state().access.spec.as_ref().unwrap().selected, i == 0);
            }
            radios[0].1.Select().unwrap();
            radios[1].1.RemoveFromSelection().unwrap();
            assert_eq!(
                radios[0].1.RemoveFromSelection().unwrap_err().code(),
                HRESULT(UIA_E_INVALIDOPERATION as i32)
            );
            assert!(surface.take_events().is_empty());

            radios[0].2.Invoke().unwrap();
            assert_activate_event(&surface, first.id());
            radios[1].1.Select().unwrap();
            assert_activate_event(&surface, second.id());

            first.state_mut().props.accessibility.state.selected = true;
            first.state_mut().props.accessibility.state.checked = Some(Checked::False);
            second.state_mut().props.accessibility.state.checked = Some(Checked::True);
            for (i, row) in [&first, &second].into_iter().enumerate() {
                assert_radio_selection(&radios[i].0, &radios[i].1, &radios[i].3, i == 1);
                super::super::update(&surface, row);
                assert_eq!(row.state().access.spec.as_ref().unwrap().selected, i == 1);
            }
            radios[1].1.AddToSelection().unwrap();
            assert!(surface.take_events().is_empty());
        }
    }

    fn radio(checked: Checked) -> Accessibility {
        Accessibility {
            role: AccessibilityRole::MenuItemRadio,
            state: AccessibilityState {
                checked: Some(checked),
                ..Default::default()
            },
            actions: vec![AccessibilityActionDef {
                name: "activate".into(),
                label: None,
            }],
            ..Default::default()
        }
    }

    fn assert_radio_selection(
        raw: &IRawElementProviderSimple,
        selection: &ISelectionItemProvider,
        toggle: &IToggleProvider,
        selected: bool,
    ) {
        // SAFETY: the test retains the real in-process provider throughout the reads.
        unsafe {
            assert_eq!(selection.IsSelected().unwrap(), BOOL::from(selected));
            assert_eq!(
                toggle.ToggleState().unwrap(),
                toggle_state(Some(if selected {
                    Checked::True
                } else {
                    Checked::False
                }))
            );
            let value = Var(raw
                .GetPropertyValue(UIA_SelectionItemIsSelectedPropertyId)
                .unwrap());
            let inner = &*value.0.Anonymous.Anonymous;
            assert_eq!(inner.vt, VT_BOOL);
            assert_eq!(
                inner.Anonymous.boolVal,
                if selected {
                    VARIANT_TRUE
                } else {
                    VARIANT_FALSE
                }
            );
        }
    }

    #[test]
    fn aria_properties_name_current_and_invalid() {
        use nsh_core::AccessibilityState;
        assert_eq!(aria_properties(&AccessibilityState::default()), None);
        let page = AccessibilityState {
            current: Some(AccessibilityCurrent::Page),
            ..Default::default()
        };
        assert_eq!(aria_properties(&page).as_deref(), Some("current=page"));
        let invalid = AccessibilityState {
            invalid: true,
            ..Default::default()
        };
        assert_eq!(aria_properties(&invalid).as_deref(), Some("invalid=true"));
        let both = AccessibilityState {
            invalid: true,
            ..page
        };
        assert_eq!(
            aria_properties(&both).as_deref(),
            Some("current=page;invalid=true")
        );
    }

    #[test]
    fn control_types() {
        assert_eq!(control_type(Control::Switch), UIA_ButtonControlTypeId);
        assert_eq!(control_type(Control::Heading), UIA_TextControlTypeId);
        assert_eq!(control_type(Control::TabList), UIA_TabControlTypeId);
        assert_eq!(control_type(Control::Pane), UIA_PaneControlTypeId);
        assert_eq!(control_type(Control::ListItem), UIA_ListItemControlTypeId);
        assert_eq!(control_type(Control::Dialog), UIA_PaneControlTypeId);
        assert_eq!(control_type(Control::AlertDialog), UIA_PaneControlTypeId);
        assert_eq!(control_type(Control::TabPanel), UIA_PaneControlTypeId);
    }

    #[test]
    fn scrolling() {
        assert_eq!(scroll_step(ScrollAmount_LargeIncrement, 400.0), 400.0);
        assert_eq!(scroll_step(ScrollAmount_SmallDecrement, 400.0), -40.0);
        assert_eq!(scroll_step(ScrollAmount_SmallIncrement, 50.0), 16.0);
        assert_eq!(scroll_step(ScrollAmount_NoAmount, 400.0), 0.0);
        assert_eq!(percent(50.0, 200.0), 25.0);
        assert_eq!(percent(0.0, 0.0), UIA_ScrollPatternNoScroll);
        assert_eq!(view_size(100.0, 400.0), 25.0);
        assert_eq!(view_size(100.0, 0.0), 100.0);
    }

    #[test]
    fn areas() {
        assert_eq!(
            intersect((0.0, 0.0, 100.0, 100.0), (50.0, 80.0, 100.0, 100.0)),
            (50.0, 80.0, 50.0, 20.0)
        );
        assert_eq!(
            intersect((0.0, 0.0, 10.0, 10.0), (20.0, 0.0, 5.0, 5.0)).2,
            0.0
        );
    }
}
