//! Explicit per-user ownership of the Explorer DisabledHotkeys B entry.

use super::{
    HKCU, KEY_QUERY_VALUE, Key, REG_SZ, RegOpenKeyExW, RegQueryValueExW, RegSetKeyValueW, missing,
    wide_z,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, c_void},
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const DISABLED: &str = "DisabledHotkeys";
const OWNERSHIP: &str = r"Software\Texzi\WinBOverride";
const BACKUP: &str = "OriginalAndApplied";
const REG_EXPAND_SZ: u32 = 2;
const KEY_SET_VALUE: u32 = 0x0002;
const B: u16 = b'B' as u16;
// Earlier Explorer versions ignore the list when the expanded value is too long.
const MAX_EFFECTIVE_KEYS: usize = 22;
const READ_UNITS: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    Existing,
    Managed,
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Value {
    kind: u32,
    units: Vec<u16>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Ownership {
    before: Option<Value>,
    applied: Value,
    // Old true/false records mean managed/interrupted. Explicit null retires
    // both actions and fails closed in older readers expecting a bool.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    confirmed: Option<bool>,
}

impl Value {
    fn validate(&self) -> io::Result<()> {
        if matches!(self.kind, REG_SZ | REG_EXPAND_SZ) && !self.units.contains(&0) {
            return Ok(());
        }
        Err(io::Error::other("Windows 注册表值的类型或内容无法安全修改"))
    }

    fn append_b(before: Option<&Self>) -> io::Result<Self> {
        if let Some(before) = before {
            before.validate()?;
        }
        let mut value = before.cloned().unwrap_or_else(|| Value {
            kind: REG_SZ,
            units: Vec::new(),
        });
        value.units.push(B);
        Ok(value)
    }
}

fn plan_enable(
    before: Option<&Value>,
    expand: impl Fn(&Value) -> io::Result<Vec<u16>>,
) -> io::Result<Option<Value>> {
    let mut effective = match before {
        Some(before) => {
            before.validate()?;
            expand(before)?
        }
        None => Vec::new(),
    };
    if has_b(&effective) {
        return Ok(None);
    }
    if effective.len() >= MAX_EFFECTIVE_KEYS {
        return Err(io::Error::other(
            "Windows 的现有快捷键列表过长，追加可能影响其它快捷键",
        ));
    }
    let applied = Value::append_b(before)?;
    effective.push(B);
    if expand(&applied)? != effective {
        return Err(io::Error::other(
            "追加 B 会改变现有 Windows 快捷键的解析结果",
        ));
    }
    Ok(Some(applied))
}

fn has_b(units: &[u16]) -> bool {
    units.iter().any(|&unit| unit == B || unit == b'b' as u16)
}

impl Ownership {
    fn status(&self, current: Option<&Value>) -> io::Result<Option<Status>> {
        if self.applied != Value::append_b(self.before.as_ref())? {
            return Err(io::Error::other("Texzi 的 Win+B 恢复记录无效"));
        }
        let Some(confirmed) = self.confirmed else {
            return Ok(None);
        };
        if current == Some(&self.applied) {
            return Ok(Some(if confirmed {
                Status::Managed
            } else {
                Status::Interrupted
            }));
        }
        if current == self.before.as_ref() {
            return Ok(None);
        }
        Err(io::Error::other(
            "Windows 快捷键设置已由其它程序更改，现有值已保留",
        ))
    }

    fn enable(
        mut self,
        mut save: impl FnMut(&Self) -> io::Result<()>,
        apply: impl FnOnce(Option<&Value>, Option<&Value>) -> io::Result<()>,
    ) -> io::Result<()> {
        // Keep the recovery information before changing the shared Windows value.
        save(&self)?;
        apply(self.before.as_ref(), Some(&self.applied))?;
        self.confirmed = Some(true);
        save(&self)
    }

    fn restore(
        &self,
        current: Option<&Value>,
        expected: Status,
        persist: impl FnOnce(&Self) -> io::Result<()>,
        apply: impl FnOnce(Option<&Value>, Option<&Value>) -> io::Result<()>,
        clear: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let status = self.status(current)?;
        if self.confirmed.is_none() || status.is_some_and(|actual| actual != expected) {
            return Err(io::Error::other("Windows 快捷键恢复状态已变更，请重新读取"));
        }
        // Spend this authorization before touching the shared value. Even an
        // apply error can mean the write succeeded but readback failed.
        // Identical bytes later cannot prove that we still own the B.
        persist(&Self {
            confirmed: None,
            before: self.before.clone(),
            applied: self.applied.clone(),
        })?;
        if status.is_some() {
            apply(Some(&self.applied), self.before.as_ref())?;
        }
        clear()
    }
}

pub fn status() -> io::Result<Status> {
    let current = read(EXPLORER, DISABLED)?;
    if let Some(own) = ownership()?
        && let Some(status) = own.status(current.as_ref())?
    {
        return Ok(status);
    }
    match current {
        Some(current) if has_b(&expand(&current)?) => Ok(Status::Existing),
        _ => Ok(Status::Off),
    }
}

pub fn enable() -> io::Result<Status> {
    let _lock = ChangeLock::new()?;
    let before = read(EXPLORER, DISABLED)?;
    if let Some(own) = ownership()?
        && let Some(status) = own.status(before.as_ref())?
    {
        return Ok(status);
    }
    let Some(applied) = plan_enable(before.as_ref(), expand)? else {
        return Ok(Status::Existing);
    };
    let own = Ownership {
        before,
        applied,
        confirmed: Some(false),
    };
    own.enable(save_ownership, apply)?;
    Ok(Status::Managed)
}

pub fn restore() -> io::Result<Status> {
    restore_owned(Status::Managed)
}

pub fn restore_interrupted() -> io::Result<Status> {
    restore_owned(Status::Interrupted)
}

fn restore_owned(expected: Status) -> io::Result<Status> {
    let _lock = ChangeLock::new()?;
    let Some(own) = ownership()? else {
        return status();
    };
    let current = read(EXPLORER, DISABLED)?;
    own.restore(current.as_ref(), expected, save_ownership, apply, || {
        remove(OWNERSHIP, BACKUP)
    })?;
    status()
}

fn ownership() -> io::Result<Option<Ownership>> {
    let Some(value) = read(OWNERSHIP, BACKUP)? else {
        return Ok(None);
    };
    if value.kind != REG_SZ {
        return Err(io::Error::other("Texzi 的 Win+B 恢复记录类型无效"));
    }
    let text = String::from_utf16(&value.units)
        .map_err(|_| io::Error::other("Texzi 的 Win+B 恢复记录编码无效"))?;
    Ok(Some(serde_json::from_str(&text)?))
}

fn save_ownership(own: &Ownership) -> io::Result<()> {
    let encoded = serde_json::to_string(own)?;
    if encoded.encode_utf16().count() >= READ_UNITS {
        return Err(io::Error::other(
            "现有 Windows 快捷键值过长，无法保存恢复记录",
        ));
    }
    super::set_string(OWNERSHIP, Some(BACKUP), OsStr::new(&encoded))
}

fn apply(expected: Option<&Value>, desired: Option<&Value>) -> io::Result<()> {
    let path = wide_z(EXPLORER);
    let mut key = null_mut();
    // SAFETY: a writable handle to the existing subkey avoids creating a new Explorer key.
    let code = unsafe {
        RegOpenKeyExW(
            HKCU,
            path.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut key,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code));
    }
    let key = Key(key);
    if read_at(&key, DISABLED)?.as_ref() != expected {
        return Err(io::Error::other("Windows 快捷键设置已变更，未覆盖现有值"));
    }
    match desired {
        Some(value) => write(&key, DISABLED, value)?,
        None => {
            let name = wide_z(DISABLED);
            // SAFETY: the exact value is removed under the already-open Explorer subkey.
            let code = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
            if code != 0 && !missing(code) {
                return Err(io::Error::from_raw_os_error(code));
            }
        }
    }
    if read(EXPLORER, DISABLED)?.as_ref() != desired {
        return Err(io::Error::other("无法确认 Windows 快捷键设置的写入结果"));
    }
    Ok(())
}

fn read(path: &str, name: &str) -> io::Result<Option<Value>> {
    let Some(key) = Key::open(path)? else {
        return Ok(None);
    };
    read_at(&key, name)
}

fn read_at(key: &Key, name: &str) -> io::Result<Option<Value>> {
    let name = wide_z(name);
    let mut kind = 0;
    let mut data = [0u16; READ_UNITS];
    let mut size = size_of_val(&data) as u32;
    // SAFETY: the handle is live, name ends in NUL, and size is buffer capacity.
    let code = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            null_mut(),
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if missing(code) {
        return Ok(None);
    }
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code));
    }
    if size < 2 || size % 2 != 0 || size as usize > size_of_val(&data) {
        return Err(io::Error::other("Windows 注册表字符串的长度无效"));
    }
    let units = data[..size as usize / 2]
        .strip_suffix(&[0])
        .ok_or_else(|| io::Error::other("Windows 注册表字符串缺少结束符"))?;
    let value = Value {
        kind,
        units: units.to_vec(),
    };
    value.validate()?;
    Ok(Some(value))
}

fn write(key: &Key, name: &str, value: &Value) -> io::Result<()> {
    value.validate()?;
    let name = wide_z(name);
    let data = value
        .units
        .iter()
        .copied()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: the name is terminated and the buffer includes the string terminator.
    let code = unsafe {
        RegSetKeyValueW(
            key.0,
            null(),
            name.as_ptr(),
            value.kind,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

fn remove(path: &str, name: &str) -> io::Result<()> {
    let (path, name) = (wide_z(path), wide_z(name));
    // SAFETY: this removes only the named value from an exact HKCU subkey.
    let code = unsafe { RegDeleteKeyValueW(HKCU, path.as_ptr(), name.as_ptr()) };
    if code == 0 || missing(code) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

fn expand(value: &Value) -> io::Result<Vec<u16>> {
    value.validate()?;
    if value.kind == REG_SZ {
        return Ok(value.units.clone());
    }
    let input = value
        .units
        .iter()
        .copied()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut output = [0u16; READ_UNITS];
    // SAFETY: the source terminates in NUL and the destination is writable.
    let used = unsafe {
        ExpandEnvironmentStringsW(input.as_ptr(), output.as_mut_ptr(), output.len() as u32)
    };
    if used == 0 {
        return Err(io::Error::last_os_error());
    }
    if used as usize > output.len() {
        return Err(io::Error::other("展开的 Windows 快捷键值过长"));
    }
    Ok(output[..used as usize - 1].to_vec())
}

struct ChangeLock(OwnedHandle);

impl ChangeLock {
    fn new() -> io::Result<Self> {
        let name = wide_z(r"Local\Texzi.WinBOverride");
        // SAFETY: the name is NUL-terminated and the returned handle is owned.
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.cast()) };
        let outcome = unsafe { WaitForSingleObject(handle.as_raw_handle().cast(), 0) };
        if outcome != WAIT_OBJECT_0 && outcome != WAIT_ABANDONED {
            return Err(io::Error::other(
                "另一 Texzi 实例正在更新 Windows 快捷键设置，请稍后重试",
            ));
        }
        Ok(Self(handle))
    }
}

impl Drop for ChangeLock {
    fn drop(&mut self) {
        // SAFETY: the same settings call acquired the mutex; the owned handle then closes.
        unsafe { ReleaseMutex(self.0.as_raw_handle().cast()) };
    }
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegDeleteKeyValueW(root: *mut c_void, path: *const u16, name: *const u16) -> i32;
    fn RegDeleteValueW(key: *mut c_void, name: *const u16) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ExpandEnvironmentStringsW(source: *const u16, dest: *mut u16, size: u32) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn value(kind: u32, text: &str) -> Value {
        Value {
            kind,
            units: text.encode_utf16().collect(),
        }
    }

    fn refuse_write(_: Option<&Value>, _: Option<&Value>) -> io::Result<()> {
        panic!("unexpected Windows value write")
    }

    #[test]
    fn appends_only_uppercase_b_and_preserves_existing_string_types() {
        let plain = |value: &Value| Ok(value.units.clone());
        let original = value(REG_SZ, "Vfp");
        assert_eq!(
            plan_enable(Some(&original), plain).unwrap(),
            Some(value(REG_SZ, "VfpB"))
        );
        assert_eq!(plan_enable(None, plain).unwrap(), Some(value(REG_SZ, "B")));
        assert!(
            plan_enable(Some(&value(REG_SZ, "VB")), plain)
                .unwrap()
                .is_none()
        );
        assert!(
            plan_enable(Some(&value(REG_SZ, "Vb")), plain)
                .unwrap()
                .is_none()
        );
        let original = value(REG_EXPAND_SZ, "%KEYS%T");
        let mock = |value: &Value| {
            Ok(String::from_utf16_lossy(&value.units)
                .replace("%KEYS%", "EV")
                .encode_utf16()
                .collect())
        };
        assert_eq!(
            plan_enable(Some(&original), mock).unwrap(),
            Some(value(REG_EXPAND_SZ, "%KEYS%TB"))
        );
    }

    #[test]
    fn refuses_invalid_or_overlong_settings_and_never_owns_a_user_added_b() {
        let plain = |value: &Value| Ok(value.units.clone());
        assert!(plan_enable(Some(&value(4, "V")), plain).is_err());
        assert!(
            plan_enable(
                Some(&Value {
                    kind: REG_SZ,
                    units: vec![84, 0, 69]
                }),
                plain
            )
            .is_err()
        );
        assert!(plan_enable(Some(&value(REG_SZ, &"V".repeat(MAX_EFFECTIVE_KEYS))), plain).is_err());
        let user = value(REG_EXPAND_SZ, "%VARS%");
        let already_expanded = |_: &Value| Ok(vec![B]);
        assert!(
            plan_enable(Some(&user), already_expanded)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn restore_only_reverses_the_exact_owned_append() {
        for before in [
            None,
            Some(value(REG_EXPAND_SZ, "%VARS%T")),
            Some(value(REG_SZ, "CV")),
        ] {
            let applied = Value::append_b(before.as_ref()).unwrap();
            let own = Ownership {
                before,
                applied,
                confirmed: Some(true),
            };
            assert_eq!(
                own.status(Some(&own.applied)).unwrap(),
                Some(Status::Managed)
            );
            own.restore(
                Some(&own.applied),
                Status::Managed,
                |_| Ok(()),
                |expected, restored| {
                    assert_eq!(expected, Some(&own.applied));
                    assert_eq!(restored, own.before.as_ref());
                    Ok(())
                },
                || Ok(()),
            )
            .unwrap();
            assert!(
                own.restore(
                    own.before.as_ref(),
                    Status::Managed,
                    |_| Ok(()),
                    refuse_write,
                    || Ok(())
                )
                .is_ok()
            );
            assert!(
                own.restore(
                    Some(&own.applied),
                    Status::Interrupted,
                    |_| Ok(()),
                    refuse_write,
                    || Ok(())
                )
                .is_err()
            );
            assert!(
                own.restore(
                    Some(&value(REG_SZ, "BX")),
                    Status::Managed,
                    |_| Ok(()),
                    refuse_write,
                    || Ok(())
                )
                .is_err()
            );
        }
    }

    #[test]
    fn failed_confirmation_leaves_an_explicit_interrupted_restore() {
        for before in [None, Some(value(REG_SZ, "CV"))] {
            let applied = Value::append_b(before.as_ref()).unwrap();
            let mut current = before.clone();
            let mut journal = None;
            let step = Cell::new(0);
            let result = Ownership {
                before: before.clone(),
                applied: applied.clone(),
                confirmed: Some(false),
            }
            .enable(
                |own| {
                    if own.confirmed == Some(true) {
                        assert_eq!(step.replace(3), 2);
                        return Err(io::Error::other("simulated failure saving confirmation"));
                    }
                    assert_eq!(step.replace(1), 0);
                    journal = Some(serde_json::to_string(own).unwrap());
                    Ok(())
                },
                |expected, desired| {
                    assert_eq!(step.replace(2), 1);
                    assert_eq!(current.as_ref(), expected);
                    current = desired.cloned();
                    Ok(())
                },
            );
            assert!(result.is_err());
            assert_eq!(step.get(), 3);
            assert_eq!(current.as_ref(), Some(&applied));

            let reopened: Ownership = serde_json::from_str(&journal.unwrap()).unwrap();
            assert_eq!(
                reopened.status(current.as_ref()).unwrap(),
                Some(Status::Interrupted)
            );
            assert!(
                reopened
                    .restore(
                        current.as_ref(),
                        Status::Managed,
                        |_| Ok(()),
                        refuse_write,
                        || Ok(())
                    )
                    .is_err()
            );
            let observed = current.clone();
            reopened
                .restore(
                    observed.as_ref(),
                    Status::Interrupted,
                    |_| Ok(()),
                    |expected, desired| {
                        assert_eq!(current.as_ref(), expected);
                        current = desired.cloned();
                        Ok(())
                    },
                    || Ok(()),
                )
                .unwrap();
            assert_eq!(current, before);
            assert_eq!(reopened.status(current.as_ref()).unwrap(), None);
            assert!(
                reopened
                    .restore(
                        current.as_ref(),
                        Status::Interrupted,
                        |_| Ok(()),
                        refuse_write,
                        || Ok(())
                    )
                    .is_ok()
            );
        }
    }

    #[test]
    fn interrupted_restore_preserves_different_values_and_rejects_invalid_records() {
        let mut pending = Ownership {
            before: Some(value(REG_SZ, "CV")),
            applied: value(REG_SZ, "CVB"),
            confirmed: Some(false),
        };
        for current in [
            None,
            Some(value(REG_SZ, "CVb")),
            Some(value(REG_EXPAND_SZ, "CVB")),
        ] {
            assert!(pending.status(current.as_ref()).is_err());
            assert!(
                pending
                    .restore(
                        current.as_ref(),
                        Status::Interrupted,
                        |_| Ok(()),
                        refuse_write,
                        || Ok(())
                    )
                    .is_err()
            );
        }
        pending.applied = value(REG_SZ, "XB");
        assert!(pending.status(Some(&pending.applied)).is_err());
        assert!(
            pending
                .restore(
                    Some(&pending.applied),
                    Status::Interrupted,
                    |_| Ok(()),
                    refuse_write,
                    || Ok(())
                )
                .is_err()
        );
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Cut {
        Persist,
        Clear,
        None,
    }

    fn exercise_cleanup(already_restored: bool, cut: Cut) {
        use std::cell::RefCell;

        for before in [Some(value(REG_SZ, "CV")), None] {
            let applied = Value::append_b(before.as_ref()).unwrap();
            let own = Ownership {
                before: before.clone(),
                applied: applied.clone(),
                confirmed: Some(true),
            };
            let initial = serde_json::to_string(&own).unwrap();
            let journal = RefCell::new(Some(initial.clone()));
            let snapshot = if already_restored {
                before.clone()
            } else {
                Some(applied.clone())
            };
            let mut current = snapshot.clone();
            let writes = Cell::new(0);
            let clears = Cell::new(0);
            let revoked_at_cut = Cell::new(false);
            let reload = || {
                let bytes = journal.borrow();
                serde_json::from_str::<Ownership>(bytes.as_deref().expect("missing journal"))
                    .unwrap()
            };
            let result = own.restore(
                snapshot.as_ref(),
                Status::Managed,
                |next| {
                    if cut == Cut::Persist {
                        return Err(io::Error::other("persist failed"));
                    }
                    *journal.borrow_mut() = Some(serde_json::to_string(next).unwrap());
                    Ok(())
                },
                |expected, desired| {
                    writes.set(writes.get() + 1);
                    assert!(!already_restored, "Explorer already had its original value");
                    assert_eq!(current.as_ref(), expected);
                    assert_eq!(expected, Some(&applied));
                    assert_eq!(desired, before.as_ref());
                    revoked_at_cut.set(reload().confirmed.is_none());
                    current = desired.cloned();
                    Ok(())
                },
                || {
                    clears.set(clears.get() + 1);
                    assert_eq!(reload().confirmed, None);
                    if already_restored {
                        revoked_at_cut.set(true);
                    }
                    if cut == Cut::Clear {
                        return Err(io::Error::other("clear failed"));
                    }
                    *journal.borrow_mut() = None;
                    Ok(())
                },
            );

            if cut == Cut::Persist {
                assert_eq!(writes.get(), 0, "failed journal write must block Explorer");
                assert_eq!(clears.get(), 0);
                assert_eq!(current, snapshot);
                assert_eq!(journal.borrow().as_deref(), Some(initial.as_str()));
                assert_eq!(result.unwrap_err().to_string(), "persist failed");
                continue;
            }
            assert_eq!(writes.get(), if already_restored { 0 } else { 1 });
            assert_eq!(current, before);
            assert_eq!(clears.get(), 1);
            if cut == Cut::None {
                result.unwrap();
                assert!(journal.borrow().is_none());
                continue;
            }
            assert_eq!(result.unwrap_err().to_string(), "clear failed");
            let reopened = reload();
            assert_eq!(reopened.status(current.as_ref()).unwrap(), None);
            current = Some(applied.clone()); // Recreated by a different writer after recovery.
            assert_eq!(reopened.status(current.as_ref()).unwrap(), None);
            assert!(
                reopened
                    .restore(
                        current.as_ref(),
                        Status::Managed,
                        |_| Ok(()),
                        refuse_write,
                        || Ok(())
                    )
                    .is_err()
            );
            assert_eq!(current, Some(applied));
            assert!(revoked_at_cut.get(), "intent must precede the first effect");
        }
    }

    #[test]
    fn interrupted_action_cannot_remove_a_recreated_b_after_cleanup_failed() {
        let mut overwritten = Vec::new();
        for already_restored in [true, false] {
            for before in [Some(value(REG_SZ, "CV")), None] {
                let applied = Value::append_b(before.as_ref()).unwrap();
                let old =
                    serde_json::json!({"before": before, "applied": applied, "confirmed": true});
                let own: Ownership = serde_json::from_value(old).unwrap();
                let mut journal = String::new();
                let mut current = if already_restored {
                    before.clone()
                } else {
                    Some(applied.clone())
                };
                let snapshot = current.clone();
                let result = own.restore(
                    snapshot.as_ref(),
                    Status::Managed,
                    |record| {
                        journal = serde_json::to_string(record)?;
                        Ok(())
                    },
                    |expected, desired| {
                        assert_eq!(current.as_ref(), expected);
                        current = desired.cloned();
                        Ok(())
                    },
                    || Err(io::Error::other("clear failed")),
                );
                assert_eq!(result.unwrap_err().to_string(), "clear failed");
                assert_eq!(current, before);
                let stale: Ownership = serde_json::from_str(&journal).unwrap();
                current = Some(applied.clone());
                let snapshot = current.clone();
                let status = stale.status(snapshot.as_ref()).unwrap();
                let action = stale.restore(
                    snapshot.as_ref(),
                    Status::Interrupted,
                    |_| Ok(()),
                    |expected, desired| {
                        assert_eq!(current.as_ref(), expected);
                        current = desired.cloned();
                        overwritten.push((already_restored, before.clone(), status));
                        Ok(())
                    },
                    || Ok(()),
                );
                if current == snapshot {
                    assert_eq!(status, None);
                    assert!(action.is_err());
                }
            }
        }
        assert!(
            overwritten.is_empty(),
            "external B overwritten: {overwritten:?}"
        );
    }

    #[test]
    fn cleanup_only_is_not_legacy_recovery_and_allows_a_fresh_enable() {
        #[derive(Deserialize)]
        struct Legacy {
            confirmed: bool,
        }
        for confirmed in [true, false] {
            let before = value(REG_SZ, "CV");
            let applied = value(REG_SZ, "CVB");
            let mut old =
                serde_json::json!({"before": before, "applied": applied, "confirmed": confirmed});
            let record: Ownership = serde_json::from_value(old.clone()).unwrap();
            assert_eq!(
                serde_json::from_value::<Legacy>(old.clone())
                    .unwrap()
                    .confirmed,
                confirmed
            );
            old.as_object_mut().unwrap().remove("confirmed");
            assert!(serde_json::from_value::<Ownership>(old).is_err());
            let action = if confirmed {
                Status::Managed
            } else {
                Status::Interrupted
            };
            assert_eq!(record.status(Some(&applied)).unwrap(), Some(action));
            let mut journal = String::new();
            record
                .restore(
                    Some(&before),
                    action,
                    |next| {
                        journal = serde_json::to_string(next)?;
                        Ok(())
                    },
                    refuse_write,
                    || Err(io::Error::other("clear failed")),
                )
                .unwrap_err();
            assert!(serde_json::from_str::<Legacy>(&journal).is_err());
            let retired: Ownership = serde_json::from_str(&journal).unwrap();
            for external in [
                applied.clone(),
                value(REG_EXPAND_SZ, "otherB"),
                value(REG_SZ, "VX"),
            ] {
                assert_eq!(retired.status(Some(&external)).unwrap(), None);
                for stale in [Status::Managed, Status::Interrupted] {
                    assert!(
                        retired
                            .restore(
                                Some(&external),
                                stale,
                                |_| panic!(),
                                refuse_write,
                                || panic!()
                            )
                            .is_err()
                    );
                }
                let planned = plan_enable(Some(&external), |v| Ok(v.units.clone())).unwrap();
                if has_b(&external.units) {
                    assert!(planned.is_none());
                } else {
                    let fresh = Ownership {
                        before: Some(external.clone()),
                        applied: planned.unwrap(),
                        confirmed: Some(false),
                    };
                    fresh
                        .enable(
                            |next| {
                                journal = serde_json::to_string(next)?;
                                Ok(())
                            },
                            |source, dest| {
                                assert_eq!(source, Some(&external));
                                assert_eq!(dest, Some(&value(REG_SZ, "VXB")));
                                Ok(())
                            },
                        )
                        .unwrap();
                    let active: Ownership = serde_json::from_str(&journal).unwrap();
                    assert_eq!(
                        active.status(Some(&value(REG_SZ, "VXB"))).unwrap(),
                        Some(Status::Managed)
                    );
                }
            }
        }
    }

    #[test]
    fn failed_final_seal_cannot_authorize_another_restore_after_restart() {
        let mut overwritten = Vec::new();
        for before in [Some(value(REG_SZ, "CV")), None] {
            let applied = Value::append_b(before.as_ref()).unwrap();
            let mut journal = serde_json::json!({
                "before": before, "applied": applied, "confirmed": true
            });
            let owner: Ownership = serde_json::from_value(journal.clone()).unwrap();
            let mut current = Some(applied.clone());
            let wrote = Cell::new(false);
            let attempts = Cell::new(0);
            let err = owner
                .restore(
                    Some(&applied),
                    Status::Managed,
                    |next| {
                        attempts.set(attempts.get() + 1);
                        // Lose all durable updates after the shared write,
                        // including the former final seal and cleanup.
                        if wrote.get() {
                            return Err(io::Error::other("journal unavailable"));
                        }
                        journal = serde_json::to_value(next)?;
                        Ok(())
                    },
                    |expected, desired| {
                        assert_eq!(attempts.get(), 1);
                        assert_eq!(current.as_ref(), expected);
                        assert_eq!(desired, before.as_ref());
                        current = desired.cloned();
                        assert!(!wrote.replace(true));
                        Ok(())
                    },
                    || Err(io::Error::other("journal unavailable")),
                )
                .unwrap_err();
            assert_eq!(err.to_string(), "journal unavailable");
            assert_eq!(attempts.get(), 1);
            assert!(wrote.get());
            assert_eq!(current, before);

            // Another writer independently recreated the same bytes.
            current = Some(applied.clone());
            let reopened: Ownership = serde_json::from_value(journal).unwrap();
            let status = reopened.status(current.as_ref()).unwrap();
            let mut writes = 0;
            let retry = reopened.restore(
                Some(&applied),
                Status::Interrupted,
                |_| Ok(()),
                |expected, desired| {
                    assert_eq!(current.as_ref(), expected);
                    writes += 1;
                    current = desired.cloned();
                    Ok(())
                },
                || Ok(()),
            );
            eprintln!("before={before:?} status={status:?} writes={writes} after={current:?}");
            if writes != 0 {
                overwritten.push(before);
            } else {
                assert!(retry.is_err());
                assert_eq!(status, None);
                assert_eq!(current, Some(applied));
            }
        }
        assert!(
            overwritten.is_empty(),
            "external B overwritten: {overwritten:?}"
        );
    }

    #[test]
    fn failed_restore_never_rearms_a_possibly_spent_authorization() {
        for (confirmed, action) in [(true, Status::Managed), (false, Status::Interrupted)] {
            let own = Ownership {
                before: None,
                applied: value(REG_SZ, "B"),
                confirmed: Some(confirmed),
            };
            // A journal error must stop even an explicitly requested recovery.
            let err = own
                .restore(
                    Some(&own.applied),
                    action,
                    |_| Err(io::Error::other("persist failed")),
                    refuse_write,
                    || panic!("keep prior record"),
                )
                .unwrap_err();
            assert_eq!(err.to_string(), "persist failed");

            for written in [false, true] {
                let mut journal = String::new();
                let mut current = Some(own.applied.clone());
                let err = own
                    .restore(
                        Some(&own.applied),
                        action,
                        |next| {
                            journal = serde_json::to_string(next)?;
                            Ok(())
                        },
                        |expected, desired| {
                            assert_eq!(current.as_ref(), expected);
                            if written {
                                current = desired.cloned();
                                Err(io::Error::other("readback failed"))
                            } else {
                                Err(io::Error::other("write failed"))
                            }
                        },
                        || panic!("must not clear on apply error"),
                    )
                    .unwrap_err();
                assert_eq!(
                    err.to_string(),
                    if written {
                        "readback failed"
                    } else {
                        "write failed"
                    }
                );
                assert_eq!(current, (!written).then(|| own.applied.clone()));
                let retired: Ownership = serde_json::from_str(&journal).unwrap();
                assert_eq!(retired.confirmed, None);
                assert_eq!(retired.status(Some(&own.applied)).unwrap(), None);
                for stale in [Status::Managed, Status::Interrupted] {
                    assert!(
                        retired
                            .restore(
                                Some(&own.applied),
                                stale,
                                |_| panic!(),
                                refuse_write,
                                || panic!()
                            )
                            .is_err()
                    );
                }
            }
        }
    }

    #[test]
    fn restored_then_clear_failed_does_not_reclaim_external_b() {
        exercise_cleanup(false, Cut::Clear);
    }

    #[test]
    fn already_restored_then_clear_failed_does_not_reclaim_external_b() {
        exercise_cleanup(true, Cut::Clear);
    }

    #[test]
    fn failed_restore_intent_does_not_write_explorer_or_clear_backup() {
        exercise_cleanup(false, Cut::Persist);
        exercise_cleanup(true, Cut::Persist);
    }

    #[test]
    fn successful_restore_reinstates_the_original_and_clears_backup() {
        exercise_cleanup(false, Cut::None);
        exercise_cleanup(true, Cut::None);
    }
}
