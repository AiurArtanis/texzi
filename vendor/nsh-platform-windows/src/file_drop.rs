//! OLE local-file destinations, using the owning window's retained hit-test tree.
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    rc::{Rc, Weak},
};

use nsh_core::{EventKind, EventPayload, NodeId, ROOT_ID};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL, RECT},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget,
                IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::{
            Input::KeyboardAndMouse::IsWindowEnabled,
            Shell::{DragQueryFileW, HDROP},
            WindowsAndMessaging::{GetClientRect, IsWindowVisible},
        },
    },
    core::{Ref, Result, implement},
};

use crate::{app_window, input, surface::Surface, view::NshView};

#[derive(Default)]
pub(crate) struct State {
    enabled: RefCell<BTreeSet<NodeId>>,
    windows: RefCell<BTreeMap<NodeId, Registration>>,
}

struct Registration {
    hwnd: HWND,
    drag: Rc<Drag>,
    #[cfg(test)]
    receiver: IDropTarget,
}

#[derive(Default)]
struct Drag {
    registered: Cell<bool>,
    target: RefCell<Option<NshView>>,
    offered: Cell<bool>,
    uris: RefCell<Vec<String>>,
}

impl Drag {
    fn clear(&self, surface: &Surface) {
        self.offered.set(false);
        self.uris.borrow_mut().clear();
        set_target(surface, self, None);
    }
}

pub(crate) fn events_changed(surface: &Rc<Surface>, view: &NshView) {
    if view.state().events.contains(EventKind::FileDrop) {
        surface.file_drop.enabled.borrow_mut().insert(view.id());
    } else {
        deleted(surface, view.id());
    }
}

pub(crate) fn deleted(surface: &Surface, id: NodeId) {
    if !surface.file_drop.enabled.borrow_mut().remove(&id) {
        return;
    }
    let targets: Vec<_> = surface
        .file_drop
        .windows
        .borrow()
        .values()
        .filter(|entry| {
            entry
                .drag
                .target
                .borrow()
                .as_ref()
                .is_some_and(|v| v.id() == id)
        })
        .map(|entry| entry.drag.clone())
        .collect();
    for drag in targets {
        set_target(surface, &drag, None);
    }
}

/// Resolve after the mount batch reparented the views into their native trees.
pub(crate) fn sync(surface: &Rc<Surface>) {
    let desired: BTreeMap<_, _> = surface
        .file_drop
        .enabled
        .borrow()
        .iter()
        .filter_map(|&id| {
            let view = surface.view(id).filter(NshView::attached)?;
            let owner = app_window::window_of(surface, &view);
            Some((owner, target_hwnd(surface, owner)?))
        })
        .collect();
    let stale: Vec<_> = surface
        .file_drop
        .windows
        .borrow()
        .iter()
        .filter_map(|(&id, entry)| (desired.get(&id) != Some(&entry.hwnd)).then_some(id))
        .collect();
    for id in stale {
        window_closing(surface, id);
    }
    for (owner, hwnd) in desired {
        if surface.file_drop.windows.borrow().contains_key(&owner) {
            continue;
        }
        let drag = Rc::new(Drag::default());
        let receiver: IDropTarget = Destination {
            surface: Rc::downgrade(surface),
            owner,
            hwnd,
            drag: drag.clone(),
        }
        .into();
        // SAFETY: the window and this OLE destination belong to this UI thread.
        match unsafe { RegisterDragDrop(hwnd, &receiver) } {
            Ok(()) => {
                drag.registered.set(true);
                surface.file_drop.windows.borrow_mut().insert(
                    owner,
                    Registration {
                        hwnd,
                        drag,
                        #[cfg(test)]
                        receiver,
                    },
                );
            }
            Err(error) => log::warn!("Could not register file drop destination: {error}"),
        }
    }
}

fn target_hwnd(surface: &Surface, owner: NodeId) -> Option<HWND> {
    if owner == ROOT_ID {
        let hwnd = surface.hwnd();
        (!hwnd.is_invalid()).then_some(hwnd)
    } else {
        app_window::drop_hwnd(surface, owner)
    }
}

pub(crate) fn window_closing(surface: &Surface, owner: NodeId) {
    let entry = surface.file_drop.windows.borrow_mut().remove(&owner);
    if let Some(entry) = entry {
        revoke(surface, entry);
    }
}

pub(crate) fn reset(surface: &Surface) {
    surface.file_drop.enabled.borrow_mut().clear();
    let registrations = std::mem::take(&mut *surface.file_drop.windows.borrow_mut());
    for entry in registrations.into_values() {
        revoke(surface, entry);
    }
}

fn revoke(surface: &Surface, entry: Registration) {
    entry.drag.registered.set(false);
    entry.drag.clear(surface);
    // SAFETY: the registration belongs to the HWND on this thread.
    if let Err(error) = unsafe { RevokeDragDrop(entry.hwnd) } {
        log::warn!("Could not revoke file drop destination: {error}");
    }
}

fn set_target(surface: &Surface, drag: &Drag, next: Option<NshView>) {
    let previous = {
        let mut current = drag.target.borrow_mut();
        if current.as_ref().map(NshView::id) == next.as_ref().map(NshView::id) {
            return;
        }
        std::mem::replace(&mut *current, next.clone())
    };
    if let Some(previous) = previous
        && previous.state().events.contains(EventKind::FileDragLeave)
    {
        surface.event(previous.id(), EventKind::FileDragLeave, EventPayload::None);
    }
    if let Some(next) = next
        && next.state().events.contains(EventKind::FileDragEnter)
    {
        surface.event(
            next.id(),
            EventKind::FileDragEnter,
            EventPayload::FileDrop(drag.uris.borrow().clone()),
        );
    }
}

fn hit(surface: &Surface, owner: NodeId, hwnd: HWND, point: &POINTL) -> Option<NshView> {
    let _root = if owner == ROOT_ID {
        None
    } else {
        Some(app_window::enter(surface, owner)?)
    };
    if crate::system::dialog_shown(surface)
        || crate::system::recovery_blocks_background(surface, owner)
    {
        return None;
    }
    let mut client = POINT {
        x: point.x,
        y: point.y,
    };
    let mut bounds = RECT::default();
    // SAFETY: the registration's HWND is still live; outputs are local.
    let inside = unsafe {
        IsWindowVisible(hwnd).as_bool()
            && IsWindowEnabled(hwnd).as_bool()
            && ScreenToClient(hwnd, &mut client).as_bool()
            && GetClientRect(hwnd, &mut bounds).is_ok()
            && client.x >= bounds.left
            && client.x < bounds.right
            && client.y >= bounds.top
            && client.y < bounds.bottom
    };
    if !inside {
        return None;
    }
    let scale = crate::window::dpi(hwnd) as f32 / 96.0;
    input::file_drop_target(surface, client.x as f32 / scale, client.y as f32 / scale)
        .filter(|view| app_window::window_of(surface, view) == owner)
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

fn files(data: &IDataObject) -> Vec<String> {
    // SAFETY: a typed CF_HDROP request; the returned medium is released below.
    let Ok(mut medium) = (unsafe { data.GetData(&format()) }) else {
        return Vec::new();
    };
    let mut uris = Vec::new();
    if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: HGLOBAL is the active union member for this medium. Shell
        // reads the HDROP handle directly; ownership stays with STGMEDIUM.
        let drop = HDROP(unsafe { medium.u.hGlobal }.0);
        let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
        for index in 0..count {
            // SAFETY: querying a file from the returned CF_HDROP list.
            let length = unsafe { DragQueryFileW(drop, index, None) };
            let Some(capacity) = length.checked_add(1) else {
                continue;
            };
            let mut name = vec![0; capacity as usize];
            // SAFETY: the buffer includes room for the trailing NUL.
            let copied = unsafe { DragQueryFileW(drop, index, Some(&mut name)) };
            if copied != length || copied == 0 {
                continue;
            }
            let path = PathBuf::from(OsString::from_wide(&name[..copied as usize]));
            if path.is_absolute()
                && let Ok(uri) = url::Url::from_file_path(path)
                && uri
                    .host_str()
                    .is_none_or(|host| host.is_empty() || host.eq_ignore_ascii_case("localhost"))
            {
                uris.push(uri.into());
            }
        }
    }
    // SAFETY: this medium was obtained from IDataObject::GetData and is
    // released exactly once; DragFinish would incorrectly free it twice.
    unsafe { ReleaseStgMedium(&mut medium) };
    uris
}

#[implement(IDropTarget)]
struct Destination {
    surface: Weak<Surface>,
    owner: NodeId,
    hwnd: HWND,
    drag: Rc<Drag>,
}

impl Destination {
    fn live_surface(&self) -> Option<Rc<Surface>> {
        if !self.drag.registered.get() {
            return None;
        }
        self.surface
            .upgrade()
            .filter(|surface| target_hwnd(surface, self.owner) == Some(self.hwnd))
    }

    fn update(
        &self,
        surface: &Surface,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Option<NshView> {
        // SAFETY: OLE supplies an in/out effect pointer for this callback.
        let allowed = !effect.is_null() && unsafe { (*effect).0 & DROPEFFECT_COPY.0 != 0 };
        let next = if allowed && self.drag.registered.get() && self.drag.offered.get() {
            hit(surface, self.owner, self.hwnd, point)
        } else {
            None
        };
        set_effect(
            effect,
            if next.is_some() {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            },
        );
        set_target(surface, &self.drag, next.clone());
        next
    }
}

fn set_effect(effect: *mut DROPEFFECT, value: DROPEFFECT) {
    if !effect.is_null() {
        // SAFETY: OLE supplies an optional output slot, used synchronously.
        unsafe { *effect = value };
    }
}

impl IDropTarget_Impl for Destination_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if let Some(surface) = self.live_surface() {
            // SAFETY: QueryGetData checks availability without reading files.
            let offered = data
                .as_ref()
                .is_some_and(|data| unsafe { data.QueryGetData(&format()) }.is_ok());
            self.drag.offered.set(offered);
            // Eligibility stays with QueryGetData; the URLs are best effort, so
            // a source whose CF_HDROP fails to render at entry is still
            // accepted. CF_HDROP holds filenames only; keep them for target
            // changes during DragOver, which receives no IDataObject.
            *self.drag.uris.borrow_mut() = if offered {
                data.as_ref().map(files).unwrap_or_default()
            } else {
                Vec::new()
            };
            self.update(&surface, point, effect);
        } else {
            set_effect(effect, DROPEFFECT_NONE);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if let Some(surface) = self.live_surface() {
            self.update(&surface, point, effect);
        } else {
            set_effect(effect, DROPEFFECT_NONE);
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(surface) = self.live_surface() {
            self.drag.clear(&surface);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if let Some(surface) = self.live_surface() {
            let target = self.update(&surface, point, effect);
            // End this offer before calling the external data object or dispatching.
            self.drag.offered.set(false);
            let uris = if target.is_some() {
                data.as_ref().map(files).unwrap_or_default()
            } else {
                Vec::new()
            };
            // GetData may pump messages, which can remove or cover the target.
            if let Some(target) = target.filter(|target| {
                self.live_surface().is_some()
                    && hit(&surface, self.owner, self.hwnd, point).as_ref() == Some(target)
            }) && !uris.is_empty()
            {
                surface.event(
                    target.id(),
                    EventKind::FileDrop,
                    EventPayload::FileDrop(uris),
                );
            } else {
                set_effect(effect, DROPEFFECT_NONE);
            }
            self.drag.clear(&surface);
        } else {
            set_effect(effect, DROPEFFECT_NONE);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppView;
    use nsh_core::{
        Bounds, EventMask, MountItem, ViewKind,
        desktop::{DesktopCommand, OpenWindow, WindowCloseCause},
        geometry::{point, px, size},
    };
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Graphics::Gdi::ClientToScreen,
            System::Ole::{OleInitialize, OleUninitialize},
            UI::{
                Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
                WindowsAndMessaging::{DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow},
            },
        },
        core::PCWSTR,
    };

    struct Fixture {
        app: Rc<AppView>,
        file: PathBuf,
    }

    struct TestApartment;

    impl Drop for TestApartment {
        fn drop(&mut self) {
            // SAFETY: this guard outlives the fixture and all its COM values.
            unsafe { OleUninitialize() };
        }
    }

    struct TestGraphics;

    impl Drop for TestGraphics {
        fn drop(&mut self) {
            crate::decor::probe::release_test_resources();
            crate::gfx::lost();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.app.stop();
            // SAFETY: destroy the fixture's host on its test thread.
            let _ = unsafe { DestroyWindow(self.app.hwnd()) };
            let _ = std::fs::remove_file(&self.file);
        }
    }

    fn add_destination(surface: &Rc<Surface>, owner: NodeId, child: NodeId) {
        let mut events = EventMask::default();
        events.set(EventKind::FileDrop, true);
        let mut mount = surface.mounter.borrow_mut();
        for item in [
            MountItem::Create {
                id: child,
                kind: ViewKind::View,
            },
            // A destination can subscribe before it is attached to the window tree.
            MountItem::Events { id: child, events },
            MountItem::Insert {
                parent: owner,
                child,
                before: None,
            },
            MountItem::Frame {
                id: child,
                frame: Bounds::new(point(px(0.0), px(0.0)), size(px(200.0), px(150.0))),
            },
        ] {
            mount.apply(surface, &item);
        }
        mount.end_batch(surface);
    }

    fn add_window(surface: &Rc<Surface>, owner: NodeId, child: NodeId) -> (HWND, POINTL) {
        surface.mounter.borrow_mut().apply(
            surface,
            &MountItem::Create {
                id: owner,
                kind: ViewKind::Modal,
            },
        );
        let view = surface.view(owner).unwrap();
        app_window::command(
            surface,
            owner,
            Some(&view),
            &DesktopCommand::OpenWindow(Box::new(OpenWindow::default())),
        );
        let hwnd = app_window::hwnd_of(surface, owner).unwrap();
        add_destination(surface, owner, child);
        let mut p = POINT { x: 28, y: 38 };
        // SAFETY: show only the fixture's HWND and translate its own client point.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            assert!(ClientToScreen(hwnd, &mut p).as_bool());
        }
        (hwnd, POINTL { x: p.x, y: p.y })
    }

    #[test]
    fn ole_drop_matches_the_workbench_hwnd_and_does_not_replay() {
        // SAFETY: this worker creates and destroys all windows and OLE objects on one thread.
        unsafe { OleInitialize(None).unwrap() };
        let _ole = TestApartment;
        let _graphics = TestGraphics;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture = Fixture {
            app: AppView::new(None, Default::default()).unwrap(),
            file: std::env::temp_dir().join(format!(
                "texzi-drop-{}-{nonce} 测试 # %.bin",
                std::process::id()
            )),
        };
        std::fs::write(&fixture.file, b"A\0B").unwrap();
        let wide: Vec<_> = fixture.file.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: normal shell data object for the fixture, without using the clipboard.
        let data: IDataObject = unsafe {
            let item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).unwrap();
            item.BindToHandler(None, &BHID_DataObject).unwrap()
        };
        let expected = url::Url::from_file_path(&fixture.file).unwrap().to_string();
        assert_eq!(files(&data), [expected.clone()]);
        let surface = fixture.app.surface();
        let (hwnd_a, point_a) = add_window(surface, 11, 12);
        let (hwnd_b, point_b) = add_window(surface, 21, 22);
        let receiver = |id| surface.file_drop.windows.borrow()[&id].receiver.clone();
        assert_eq!(surface.file_drop.windows.borrow()[&11].hwnd, hwnd_a);
        assert_eq!(surface.file_drop.windows.borrow()[&21].hwnd, hwnd_b);
        assert!(!surface.file_drop.windows.borrow().contains_key(&ROOT_ID));
        assert_ne!(fixture.app.hwnd(), hwnd_a);
        assert_ne!(hwnd_a, hwnd_b);

        let a = receiver(11);
        let b = receiver(21);
        let enter = |receiver: &IDropTarget, point| {
            let mut effect = DROPEFFECT_COPY;
            // SAFETY: make a synchronous OLE call with a live data object and local output.
            unsafe { receiver.DragEnter(&data, MODIFIERKEYS_FLAGS(0), point, &mut effect) }
                .unwrap();
            effect
        };
        let drop_at = |receiver: &IDropTarget, point| {
            let mut effect = DROPEFFECT_COPY;
            // SAFETY: as in DragEnter, only the registered test receiver is addressed.
            unsafe { receiver.Drop(&data, MODIFIERKEYS_FLAGS(0), point, &mut effect) }.unwrap();
            effect
        };
        surface.record_events();
        assert_eq!(enter(&a, point_a), DROPEFFECT_COPY);
        assert_eq!(enter(&b, point_b), DROPEFFECT_COPY);
        // SAFETY: cancel only the first fixture receiver's offer.
        unsafe { a.DragLeave() }.unwrap();
        assert_eq!(drop_at(&a, point_a), DROPEFFECT_NONE);
        assert_eq!(drop_at(&b, point_b), DROPEFFECT_COPY);
        assert_eq!(drop_at(&b, point_b), DROPEFFECT_NONE);
        let drops: Vec<_> = surface
            .take_events()
            .into_iter()
            .filter_map(|(id, _, event)| {
                if let EventPayload::FileDrop(uris) = event {
                    Some((id, uris))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(drops, [(22, vec![expected])]);

        let mut mount = surface.mounter.borrow_mut();
        mount.apply(surface, &MountItem::Delete { id: 22 });
        mount.end_batch(surface);
        drop(mount);
        assert!(!surface.file_drop.windows.borrow().contains_key(&21));
        assert_eq!(enter(&b, point_b), DROPEFFECT_NONE);
        add_destination(surface, 21, 23);
        assert_eq!(surface.file_drop.windows.borrow()[&21].hwnd, hwnd_b);
        let remounted = receiver(21);
        assert_eq!(enter(&remounted, point_b), DROPEFFECT_COPY);
        app_window::closed(surface, 21, WindowCloseCause::ClosePress);
        assert_eq!(drop_at(&remounted, point_b), DROPEFFECT_NONE);
        assert!(!surface.file_drop.windows.borrow().contains_key(&21));
        assert_eq!(enter(&a, point_a), DROPEFFECT_COPY);
    }
}
