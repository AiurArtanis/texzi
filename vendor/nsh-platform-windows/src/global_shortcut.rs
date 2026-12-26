//! Global shortcuts (`DesktopCommand::RegisterGlobalShortcut`, `nsh/desktop`'s
//! `GlobalShortcut`): `RegisterHotKey` on the app's top-level window.
//!
//! - Windows takes a hot key from one app at a time: one another app holds,
//!   or the system keeps (Win+L, Ctrl+Alt+Delete), is refused, and the app
//!   hears `registered: false`.
//! - `MOD_NOREPEAT`: holding the keys down presses once, as a menu
//!   shortcut does.
//! - The hot key's id is this module's (0 to `0xBFFF`, what an app may use),
//!   mapped to the app's; a press arrives as `WM_HOTKEY` on the window that
//!   registered it ([`pressed`]) and is reported as the root's `Menu` event.
//! - A window's hot keys go with it ([`destroyed`]).

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use nsh_core::{
    EventKind, EventPayload, PayloadValue, ROOT_ID,
    desktop::{Key, Shortcut},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
            RegisterHotKey, UnregisterHotKey, VkKeyScanW,
        },
        WindowsAndMessaging::{GA_ROOT, GetAncestor, GetMessageTime},
    },
};

use crate::surface::Surface;

/// The largest hot key id an application may register.
const MAX_ID: i32 = 0xBFFF;

/// A hot key registered.
struct HotKey {
    delivery: Delivery,
    registration: NativeShortcutRegistration,
    /// The surface its presses go to.
    surface: Weak<Surface>,
}

impl HotKey {
    fn matches_message(&self, hwnd: HWND, wparam: WPARAM) -> bool {
        self.registration.hwnd == hwnd.0 as usize && self.registration.id as usize == wparam.0
    }
}

#[derive(Clone)]
enum Delivery {
    Menu(u32),
    Native(Rc<NativeDelivery>),
}

/// The lifetime of one native shortcut owner, visible on both UI and engine threads.
#[derive(Default)]
pub struct NativeShortcutOwner(
    AtomicBool,
    std::sync::Mutex<Option<std::sync::Weak<dyn Fn() -> bool + Send + Sync>>>,
);

impl NativeShortcutOwner {
    /// Arm only the next first presentation. The engine retains the guard
    /// for one bound opening and drops it on close or revocation.
    pub fn arm_first_draft(&self, guard: &Arc<dyn Fn() -> bool + Send + Sync>) {
        if let Ok(mut slot) = self.1.lock() {
            *slot = Some(Arc::downgrade(guard));
        }
    }

    fn take_first(&self) -> Option<Arc<dyn Fn() -> bool + Send + Sync>> {
        let guard = self.1.lock().ok()?.take()?.upgrade()?;
        self.is_active().then_some(guard)
    }

    pub fn is_active(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }

    pub fn revoke(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Identity of a native registration. The exact value accompanies each delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeShortcutRegistration {
    hwnd: usize,
    id: i32,
    vk: u16,
    modifiers: u16,
}

pub(crate) fn first_draft_guard(
    surface: &Rc<Surface>,
) -> Option<Arc<dyn Fn() -> bool + Send + Sync>> {
    HOT_KEYS.with(|h| {
        let keys = h.try_borrow().ok()?;
        let mut candidates = keys.iter().filter_map(|key| {
            let Delivery::Native(delivery) = &key.delivery else {
                return None;
            };
            Rc::ptr_eq(&key.surface.upgrade()?, surface).then_some(())?;
            delivery.owner.take_first()
        });
        let guard = candidates.next()?;
        candidates.next().is_none().then_some(guard)
    })
}

impl NativeShortcutRegistration {
    /// The exact Win32 key and modifier mask that passed WM_HOTKEY validation.
    pub fn registered_chord(self) -> (u16, u16) {
        (self.vk, self.modifiers)
    }

    /// Synchronous focus for an existing internal draft only. A dispatched
    /// request consumes the hotkey irrespective of the OS return value.
    pub fn recall_visible_draft(self, current: impl Fn() -> bool) -> bool {
        self.draft_surface()
            .is_some_and(|surface| crate::app_window::recall_draft(&surface, current))
    }

    fn draft_surface(self) -> Option<Rc<Surface>> {
        HOT_KEYS.with(|h| {
            h.try_borrow()
                .ok()?
                .iter()
                .find(|k| k.registration == self)?
                .surface
                .upgrade()
        })
    }
    pub fn settle_draft(self, entry: &crate::DraftEntry, last_source: std::time::Instant) {
        if let Some(surface) = self.draft_surface() {
            crate::app_window::draft_entry::settle(&surface, entry, last_source)
        } else {
            entry.cancel()
        }
    }
    pub fn await_draft_entry(
        self,
        previous: (usize, u32),
        until: std::time::Instant,
        original: impl Fn() -> bool + 'static,
        trace: Option<Arc<[std::sync::atomic::AtomicU8; 2]>>,
    ) -> Option<crate::DraftEntry> {
        let surface = self.draft_surface()?;
        crate::app_window::draft_entry::arm(&surface, previous, until, Box::new(original), trace)
    }
    /// UI thread only. Metadata for the existing opt-in draft diagnostics.
    pub fn draft_show_stage(self) -> Option<u8> {
        crate::app_window::draft_show_stage(self.draft_surface()?.as_ref())
    }

    /// UI thread only. Returns (explicit focus reached platform, foreground,
    /// draft input active, OS activation result) for the sole visible draft.
    pub fn draft_focus_snapshot(
        self,
    ) -> Option<(bool, bool, bool, Option<bool>, Option<[bool; 3]>)> {
        let surface = HOT_KEYS.with(|h| {
            h.try_borrow()
                .ok()?
                .iter()
                .find(|k| k.registration == self)?
                .surface
                .upgrade()
        })?;
        crate::app_window::draft_focus_snapshot(&surface)
    }

    /// Called from WM_HOTKEY before enqueuing a cross-thread activation.
    pub fn foreground_input(self) -> Option<Option<nsh_core::NodeId>> {
        let surface = HOT_KEYS.with(|h| {
            h.borrow()
                .iter()
                .find(|k| k.registration == self)?
                .surface
                .upgrade()
        })?;
        let (main, hwnd) = crate::app_window::workbench(&surface)?;
        if crate::window::foreground() != hwnd {
            return None;
        }
        Some(
            crate::text_input::focused(&surface)
                .filter(|v| v.attached() && crate::app_window::window_of(&surface, v) == main)
                .map(|v| v.id()),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeShortcutError {
    Unavailable,
    Windows(i32),
}

struct NativeDelivery {
    owner: Arc<NativeShortcutOwner>,
    on_press: Box<dyn Fn(NativeShortcutRegistration)>,
    last_message_time: Cell<Option<i32>>,
}

impl NativeDelivery {
    fn pressed(
        &self,
        registration: NativeShortcutRegistration,
        chord: LPARAM,
        message_time: i32,
        before_dispatch: impl FnOnce(),
    ) {
        let chord = chord.0 as u32;
        if !self.owner.is_active()
            || chord as u16 & !(MOD_NOREPEAT.0 as u16) != registration.modifiers
            || (chord >> 16) as u16 != registration.vk
            || self.last_message_time.replace(Some(message_time)) == Some(message_time)
        {
            return;
        }
        before_dispatch();
        (self.on_press)(registration);
    }
}

thread_local! {
    static HOT_KEYS: RefCell<Vec<HotKey>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<i32> = const { Cell::new(1) };
}

/// Registers `shortcut` as the app's `id` on `surface`'s window and reports
/// whether Windows took it.
pub(crate) fn register(surface: &Rc<Surface>, id: u32, shortcut: &Shortcut) {
    // An id the app registers again replaces its earlier hot key.
    unregister(surface, id);
    let registered = match virtual_key(shortcut.key) {
        Some(vk) => add(surface, Delivery::Menu(id), modifiers(shortcut), vk).is_ok(),
        None => {
            log::warn!("global shortcut: Windows has no key for {:?}", shortcut.key);
            false
        }
    };
    answer(surface, id, registered);
}

/// Registers on the calling engine window, using the ordinary Windows hot-key
/// registry. Call from a main-thread task; the callback runs in WM_HOTKEY.
pub fn register_native_shortcut(
    owner: Arc<NativeShortcutOwner>,
    shortcut: &Shortcut,
    on_press: impl Fn(NativeShortcutRegistration) + 'static,
) -> Result<NativeShortcutRegistration, NativeShortcutError> {
    if !owner.is_active()
        || HOT_KEYS.with(|keys| {
            keys.borrow().iter().any(|key| {
            matches!(&key.delivery, Delivery::Native(native) if Arc::ptr_eq(&native.owner, &owner))
        })
        })
    {
        return Err(NativeShortcutError::Unavailable);
    }
    let surface = crate::surface::task_surface().ok_or(NativeShortcutError::Unavailable)?;
    let vk = virtual_key(shortcut.key).ok_or(NativeShortcutError::Unavailable)?;
    let native = Rc::new(NativeDelivery {
        owner: owner.clone(),
        on_press: Box::new(on_press),
        last_message_time: Cell::new(None),
    });
    let registration = add(&surface, Delivery::Native(native), modifiers(shortcut), vk)?;
    if !owner.is_active() {
        unregister_native_shortcut(&owner);
        return Err(NativeShortcutError::Unavailable);
    }
    Ok(registration)
}

/// Releases only this owner, even if the same chord has a new owner.
/// Run on the registering UI thread; `NativeShortcutOwner::revoke` is thread-safe.
pub fn unregister_native_shortcut(owner: &Arc<NativeShortcutOwner>) {
    owner.revoke();
    remove(
        |key| matches!(&key.delivery, Delivery::Native(native) if Arc::ptr_eq(&native.owner, owner)),
    );
}

/// Tells the app whether its shortcut `id` is registered.
pub(crate) fn answer(surface: &Surface, id: u32, registered: bool) {
    surface.event(
        ROOT_ID,
        EventKind::Menu,
        EventPayload::Map(vec![
            ("id", PayloadValue::Number(f64::from(id))),
            ("registered", PayloadValue::Bool(registered)),
        ]),
    );
}

fn add(
    surface: &Rc<Surface>,
    delivery: Delivery,
    modifiers: HOT_KEY_MODIFIERS,
    vk: u16,
) -> Result<NativeShortcutRegistration, NativeShortcutError> {
    // SAFETY: a plain call.
    let hwnd = unsafe { GetAncestor(surface.hwnd(), GA_ROOT) };
    if hwnd.is_invalid() {
        return Err(NativeShortcutError::Unavailable);
    }
    let Some(hot_key) = next_id() else {
        log::warn!("global shortcut: no hot key id left");
        return Err(NativeShortcutError::Unavailable);
    };
    // SAFETY: a window of this thread.
    if let Err(err) = unsafe { RegisterHotKey(Some(hwnd), hot_key, modifiers, u32::from(vk)) } {
        log::info!("global shortcut: refused: {err}");
        return Err(NativeShortcutError::Windows(err.code().0));
    }
    let registration = NativeShortcutRegistration {
        hwnd: hwnd.0 as usize,
        id: hot_key,
        vk,
        modifiers: (modifiers.0 & !MOD_NOREPEAT.0) as u16,
    };
    HOT_KEYS.with(|h| {
        h.borrow_mut().push(HotKey {
            delivery,
            registration,
            surface: Rc::downgrade(surface),
        })
    });
    Ok(registration)
}

/// An id no hot key has: ids are not reused while the app has a hot key with
/// one, so a press that was queued before an unregister cannot reach
/// another shortcut.
fn next_id() -> Option<i32> {
    let used = |candidate: i32| {
        HOT_KEYS.with(|h| h.borrow().iter().any(|k| k.registration.id == candidate))
    };
    for _ in 0..MAX_ID {
        let candidate = NEXT.get();
        NEXT.set(if candidate >= MAX_ID {
            1
        } else {
            candidate + 1
        });
        if !used(candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Gives back the hot key of the app's `id`.
pub(crate) fn unregister(surface: &Surface, id: u32) {
    remove(|key| {
        matches!(&key.delivery, Delivery::Menu(menu) if *menu == id)
            && std::ptr::eq(key.surface.as_ptr(), surface)
    });
}

/// `WM_HOTKEY` on `hwnd`: reports the press to the app.
pub(crate) fn pressed(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let found = HOT_KEYS.with(|h| {
        h.borrow()
            .iter()
            .find(|k| k.matches_message(hwnd, wparam))
            .map(|k| (k.delivery.clone(), k.surface.clone(), k.registration))
    });
    let Some((delivery, surface, registration)) = found else {
        return;
    };
    let Some(surface) = surface.upgrade() else {
        return;
    };
    match delivery {
        Delivery::Menu(id) => surface.event(
            ROOT_ID,
            EventKind::Menu,
            EventPayload::Map(vec![("id", PayloadValue::Number(f64::from(id)))]),
        ),
        // SAFETY: read the message clock of this UI thread's current dispatch.
        Delivery::Native(native) => {
            native.pressed(registration, lparam, unsafe { GetMessageTime() }, || {
                surface.chrome.context_area.take();
            });
        }
    }
}

/// `hwnd` is being destroyed: its hot keys go.
pub(crate) fn destroyed(hwnd: HWND) {
    remove(|key| key.registration.hwnd == hwnd.0 as usize);
}

pub(crate) fn stop_native(surface: &Surface) {
    release(take_native_for(surface));
}

fn take_native_for(surface: &Surface) -> Vec<HotKey> {
    take_matching(|key| {
        matches!(&key.delivery, Delivery::Native(_)) && std::ptr::eq(key.surface.as_ptr(), surface)
    })
}

fn remove(matches: impl Fn(&HotKey) -> bool) {
    release(take_matching(matches));
}

fn take_matching(matches: impl Fn(&HotKey) -> bool) -> Vec<HotKey> {
    HOT_KEYS.with(|h| {
        let mut keys = h.borrow_mut();
        let (removed, kept) = std::mem::take(&mut *keys).into_iter().partition(matches);
        *keys = kept;
        removed
    })
}

fn release(keys: Vec<HotKey>) {
    release_with(keys, |registration| {
        // SAFETY: a hot key this thread registered on a window of its own.
        let _ =
            unsafe { UnregisterHotKey(Some(HWND(registration.hwnd as *mut _)), registration.id) };
    });
}

fn release_with(keys: Vec<HotKey>, mut unregister: impl FnMut(NativeShortcutRegistration)) {
    for key in keys {
        if let Delivery::Native(native) = &key.delivery {
            native.owner.revoke();
        }
        unregister(key.registration);
    }
}

fn modifiers(shortcut: &Shortcut) -> HOT_KEY_MODIFIERS {
    let mut m = MOD_NOREPEAT;
    if shortcut.ctrl {
        m |= MOD_CONTROL;
    }
    if shortcut.alt {
        m |= MOD_ALT;
    }
    if shortcut.shift {
        m |= MOD_SHIFT;
    }
    if shortcut.meta {
        m |= MOD_WIN;
    }
    m
}

/// The virtual key of `key`. Letters and digits have fixed keys; other
/// characters are looked up in the keyboard layout, so `;` is the key that
/// types it there, then on the US layout, as menu shortcuts read keys.
fn virtual_key(key: Key) -> Option<u16> {
    if let Key::Char(c) = key {
        let upper = c.to_ascii_uppercase();
        if upper.is_ascii_alphanumeric() {
            return Some(upper as u16);
        }
        let mut units = [0u16; 2];
        if c.encode_utf16(&mut units).len() == 1 {
            // SAFETY: a plain call. The low byte is the key, the high one the
            // shift state that types the character; -1 when no key does.
            let scan = unsafe { VkKeyScanW(units[0]) };
            if scan != -1 && (scan >> 8) & 0xFF == 0 {
                return Some((scan & 0xFF) as u16);
            }
        }
    }
    (1..=0xFEu16).find(|&vk| crate::chrome::shortcut_key(vk) == Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_virtual_keys() {
        assert_eq!(virtual_key(Key::Char('k')), Some(0x4B));
        assert_eq!(virtual_key(Key::Char('7')), Some(0x37));
        assert_eq!(virtual_key(Key::Space), Some(0x20));
        assert_eq!(virtual_key(Key::F(5)), Some(0x74));
        assert_eq!(virtual_key(Key::Enter), Some(0x0D));
    }

    #[test]
    fn modifiers_never_repeat() {
        let shortcut = Shortcut {
            ctrl: true,
            alt: true,
            ..Shortcut::key(Key::Char('k'))
        };
        assert_eq!(modifiers(&shortcut), MOD_NOREPEAT | MOD_CONTROL | MOD_ALT);
    }

    #[test]
    fn native_hot_key_binds_window_id_chord_and_delivers_once() {
        let hwnd = HWND(0x100usize as *mut _);
        let registration = NativeShortcutRegistration {
            hwnd: hwnd.0 as usize,
            id: 11,
            vk: 0x42,
            modifiers: MOD_WIN.0 as u16,
        };
        let owner = Arc::new(NativeShortcutOwner::default());
        let sent = Rc::new(RefCell::new(Vec::new()));
        let output = sent.clone();
        let delivery = Rc::new(NativeDelivery {
            owner: owner.clone(),
            on_press: Box::new(move |value| output.borrow_mut().push(value)),
            last_message_time: Cell::new(None),
        });
        let key = HotKey {
            delivery: Delivery::Native(delivery.clone()),
            registration,
            surface: Weak::new(),
        };
        assert!(key.matches_message(hwnd, WPARAM(11)));
        assert!(!key.matches_message(HWND(0x101usize as *mut _), WPARAM(11)));
        assert!(!key.matches_message(hwnd, WPARAM(12)));
        let chord = |vk: u16, modifiers: HOT_KEY_MODIFIERS| {
            LPARAM(((u32::from(vk) << 16) | modifiers.0) as isize)
        };
        delivery.pressed(registration, chord(0x43, MOD_WIN), 1, || {
            panic!("wrong key")
        });
        delivery.pressed(registration, chord(0x42, MOD_CONTROL), 1, || {
            panic!("wrong modifiers")
        });
        delivery.pressed(registration, chord(0x42, MOD_WIN), 1, || {});
        delivery.pressed(registration, chord(0x42, MOD_WIN), 1, || {
            panic!("duplicate dispatch")
        });
        owner.revoke();
        delivery.pressed(registration, chord(0x42, MOD_WIN), 2, || panic!("revoked"));
        assert_eq!(*sent.borrow(), [registration]);
    }

    #[test]
    fn stopping_a_surface_releases_only_its_native_hot_keys_before_restart() {
        let surface = Surface::new(Default::default());
        let other = Surface::new(Default::default());
        let owner = Arc::new(NativeShortcutOwner::default());
        let other_owner = Arc::new(NativeShortcutOwner::default());
        let native = |owner| {
            Delivery::Native(Rc::new(NativeDelivery {
                owner,
                on_press: Box::new(|_| panic!("no native input in this test")),
                last_message_time: Cell::new(None),
            }))
        };
        let insert = |surface: &Rc<Surface>, delivery| {
            let registration = NativeShortcutRegistration {
                hwnd: 0x100,
                id: next_id().unwrap(),
                vk: 0x42,
                modifiers: MOD_WIN.0 as u16,
            };
            HOT_KEYS.with(|keys| {
                keys.borrow_mut().push(HotKey {
                    delivery,
                    registration,
                    surface: Rc::downgrade(surface),
                })
            });
            registration
        };
        let old = insert(&surface, native(owner.clone()));
        let ordinary = insert(&surface, Delivery::Menu(7));
        let unrelated = insert(&other, native(other_owner.clone()));

        let mut released = Vec::new();
        release_with(take_native_for(&surface), |key| released.push(key));
        assert_eq!(released, [old]);
        assert!(!owner.is_active());
        assert!(other_owner.is_active());
        let successor = insert(&surface, native(Arc::new(NativeShortcutOwner::default())));
        assert_eq!(successor.hwnd, old.hwnd);
        assert_ne!(successor.id, old.id);
        let remaining = take_matching(|_| true);
        assert_eq!(
            remaining
                .iter()
                .map(|key| key.registration)
                .collect::<Vec<_>>(),
            [ordinary, unrelated, successor]
        );
        assert!(matches!(&remaining[0].delivery, Delivery::Menu(7)));
    }
}

#[cfg(test)]
mod first_focus_tests {
    use super::*;
    #[test]
    fn one_opening_cannot_survive_its_guard_or_registration() {
        let owner = NativeShortcutOwner::default();
        let check: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| true);
        owner.arm_first_draft(&check);
        assert!(owner.take_first().unwrap()());
        assert!(owner.take_first().is_none());
        owner.arm_first_draft(&check);
        drop(check);
        assert!(owner.take_first().is_none());
        let next: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| false);
        owner.arm_first_draft(&next);
        owner.revoke();
        assert!(owner.take_first().is_none());
    }
}
