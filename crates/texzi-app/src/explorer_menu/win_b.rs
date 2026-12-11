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
    confirmed: bool,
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
    fn restore(&self, current: Option<&Value>) -> io::Result<bool> {
        if self.applied != Value::append_b(self.before.as_ref())? {
            return Err(io::Error::other("Texzi 的 Win+B 恢复记录无效"));
        }
        if current == Some(&self.applied) {
            return if self.confirmed {
                Ok(true)
            } else {
                Err(io::Error::other(
                    "上次写入未能确认归属，现有 Windows 设置已保留",
                ))
            };
        }
        if current == self.before.as_ref() {
            return Ok(false);
        }
        Err(io::Error::other(
            "Windows 快捷键设置已由其它程序更改，现有值已保留",
        ))
    }
}

pub fn status() -> io::Result<Status> {
    let current = read(EXPLORER, DISABLED)?;
    if let Some(own) = ownership()?
        && own.restore(current.as_ref())?
    {
        return Ok(Status::Managed);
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
        && own.restore(before.as_ref())?
    {
        return Ok(Status::Managed);
    }
    let Some(applied) = plan_enable(before.as_ref(), expand)? else {
        return Ok(Status::Existing);
    };
    let mut own = Ownership {
        before,
        applied,
        confirmed: false,
    };
    // Keep the recovery information before changing the shared Windows value.
    save_ownership(&own)?;
    apply(own.before.as_ref(), Some(&own.applied))?;
    own.confirmed = true;
    save_ownership(&own)?;
    Ok(Status::Managed)
}

pub fn restore() -> io::Result<Status> {
    let _lock = ChangeLock::new()?;
    let Some(own) = ownership()? else {
        return status();
    };
    let current = read(EXPLORER, DISABLED)?;
    if own.restore(current.as_ref())? {
        apply(Some(&own.applied), own.before.as_ref())?;
    }
    remove(OWNERSHIP, BACKUP)?;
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

    fn value(kind: u32, text: &str) -> Value {
        Value {
            kind,
            units: text.encode_utf16().collect(),
        }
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
            let mut own = Ownership {
                before,
                applied,
                confirmed: false,
            };
            assert!(own.restore(Some(&own.applied)).is_err());
            assert!(!own.restore(own.before.as_ref()).unwrap());
            own.confirmed = true;
            assert!(own.restore(Some(&own.applied)).unwrap());
            assert!(!own.restore(own.before.as_ref()).unwrap());
            assert!(own.restore(Some(&value(REG_SZ, "BX"))).is_err());
        }
    }
}
