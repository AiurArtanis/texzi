//! Per-user registration of the two Explorer folder verbs.

pub mod win_b;

use serde::Serialize;
use std::{
    ffi::{OsStr, OsString, c_void},
    fmt, fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};

const CLASSES: &str = r"Software\Classes";
const VERBS: [&str; 2] = [
    r"Directory\shell\Texzi",
    r"Directory\Background\shell\Texzi",
];
const GUI_EXE: &str = "texzi-app.exe";
const LABEL: &str = "在 Texzi 中打开";
const ICON: &str = "Icon";
const ICON_INDEX: &str = ",0";
const VISIBILITY_FLAGS: [&str; 3] = ["ProgrammaticAccessOnly", "Extended", "LegacyDisable"];
// Appending the dot keeps the closing quote separate from the root's backslash.
const WORKSPACE_ARGUMENTS: &str = r#" "--workspace" "%V\.""#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuState {
    NotInstalled,
    Healthy,
    Partial,
    PathMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuEntryState {
    Missing,
    Invalid,
    Healthy,
    PathMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuEntry {
    pub state: MenuEntryState,
    pub registered_exe: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub invalid_values: Vec<MenuValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MenuValue {
    pub key: String,
    pub name: Option<&'static str>,
}

impl MenuValue {
    fn new(key: &str, name: Option<&'static str>) -> Self {
        Self {
            key: format!(r"HKCU\{key}"),
            name,
        }
    }

    fn error(&self, operation: &'static str, error: io::Error) -> MenuError {
        MenuError::new(operation, self.to_string(), error)
    }
}

impl fmt::Display for MenuValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} · {}", self.key, self.name.unwrap_or("(默认)"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuStatus {
    pub state: MenuState,
    pub healthy: bool,
    pub expected_exe: String,
    pub folder: MenuEntry,
    pub background: MenuEntry,
}

#[derive(Debug)]
pub struct MenuError {
    operation: &'static str,
    target: String,
    source: io::Error,
}

impl MenuError {
    fn new(operation: &'static str, target: impl Into<String>, source: io::Error) -> Self {
        Self {
            operation,
            target: target.into(),
            source,
        }
    }
}

impl fmt::Display for MenuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}（{}）：{}", self.operation, self.target, self.source)
    }
}

impl std::error::Error for MenuError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

pub fn status() -> Result<MenuStatus, MenuError> {
    let expected = ExpectedExe::current()?;
    Registry { classes: CLASSES }.status(&expected)
}

pub fn install() -> Result<MenuStatus, MenuError> {
    let expected = ExpectedExe::current()?;
    let result = Registry { classes: CLASSES }.install(&expected);
    notify_explorer();
    result
}

pub fn uninstall() -> Result<MenuStatus, MenuError> {
    let expected = ExpectedExe::current()?;
    let result = Registry { classes: CLASSES }.uninstall(&expected);
    notify_explorer();
    result
}

struct ExpectedExe {
    path: PathBuf,
    is_file: bool,
}

impl ExpectedExe {
    fn current() -> Result<Self, MenuError> {
        let program = std::env::current_exe()
            .map_err(|error| MenuError::new("无法定位右键入口的程序", GUI_EXE, error))?;
        let directory = program.parent().ok_or_else(|| {
            MenuError::new(
                "无法定位右键入口的程序",
                display_path(&program),
                io::Error::other("找不到程序所在文件夹"),
            )
        })?;
        Self::in_directory(directory)
    }

    fn in_directory(directory: &Path) -> Result<Self, MenuError> {
        let path = directory.join(GUI_EXE);
        let locate_error =
            |error| MenuError::new("无法定位右键入口的程序", display_path(&path), error);
        match fs::metadata(&path) {
            Ok(metadata) => Ok(Self {
                path: path.canonicalize().map_err(locate_error)?,
                is_file: metadata.is_file(),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self {
                path: directory
                    .canonicalize()
                    .map_err(locate_error)?
                    .join(GUI_EXE),
                is_file: false,
            }),
            Err(error) => Err(locate_error(error)),
        }
    }

    fn shell_path(&self) -> Result<PathBuf, MenuError> {
        let path_error =
            |error| MenuError::new("无法启用右键入口", display_path(&self.path), error);
        let path = ordinary_shell_path(&self.path).ok_or_else(|| {
            path_error(io::Error::new(
                io::ErrorKind::InvalidInput,
                "程序路径无法安全转换为资源管理器可执行的普通盘符或 UNC 路径",
            ))
        })?;
        if path.canonicalize().map_err(path_error)? != self.path {
            return Err(path_error(io::Error::new(
                io::ErrorKind::InvalidInput,
                "资源管理器路径未指向同一程序",
            )));
        }
        Ok(path)
    }

    fn matches(&self, path: &Path) -> bool {
        path == self.path.as_path()
            || path
                .canonicalize()
                .is_ok_and(|resolved| resolved == self.path)
            // The ordinary spelling from our installer stays identifiable if the EXE is removed.
            || (!self.is_file && ordinary_shell_path(&self.path).as_deref() == Some(path))
    }
}

fn path_prefix(path: &Path) -> Option<Prefix<'_>> {
    match path.components().next() {
        Some(Component::Prefix(prefix)) if path.is_absolute() => Some(prefix.kind()),
        _ => None,
    }
}

fn is_ordinary_shell_exe(path: &Path) -> bool {
    matches!(path_prefix(path), Some(Prefix::Disk(_) | Prefix::UNC(..)))
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(GUI_EXE))
        // Rust file APIs can open an extended name that the shell would reinterpret.
        && !path.components().any(|component| match component {
            Component::Normal(name) => matches!(name.as_encoded_bytes().last(), Some(b'.' | b' ')),
            Component::CurDir | Component::ParentDir => true,
            _ => false,
        })
}

fn ordinary_shell_path(path: &Path) -> Option<PathBuf> {
    let path = match path_prefix(path)? {
        Prefix::Disk(_) | Prefix::UNC(..) => path.to_owned(),
        prefix @ (Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)) => {
            let wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
            let shell = if matches!(prefix, Prefix::VerbatimDisk(_)) {
                OsString::from_wide(&wide[4..]) // Remove the four units in `\\?\`.
            } else {
                // Replace `\\?\UNC\` with the leading `\\` of an ordinary UNC path.
                let mut shell = OsString::from(r"\\");
                shell.push(OsString::from_wide(&wide[8..]));
                shell
            };
            PathBuf::from(shell)
        }
        _ => return None,
    };
    is_ordinary_shell_exe(&path).then_some(path)
}

fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
}

fn quoted_exe(path: &Path, suffix: &str) -> OsString {
    let mut value = OsString::from("\"");
    value.push(path.as_os_str());
    value.push("\"");
    value.push(suffix);
    value
}

fn registered_exe(value: &OsStr, suffix: &str) -> Option<PathBuf> {
    let code_units = value.encode_wide().collect::<Vec<_>>();
    let suffix = suffix.encode_utf16().collect::<Vec<_>>();
    let quote = u16::from(b'"');
    let path = code_units
        .strip_prefix(&[quote])?
        .strip_suffix(suffix.as_slice())?
        .strip_suffix(&[quote])?;
    if path.contains(&quote) {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(path));
    (path.is_absolute() && path.file_name()?.eq_ignore_ascii_case(GUI_EXE)).then_some(path)
}

type FlagValue = (u32, Vec<u8>);

#[derive(Debug, PartialEq, Eq)]
struct Verb {
    title: Option<OsString>,
    icon: Option<OsString>,
    command: Option<OsString>,
    flags: [Option<FlagValue>; VISIBILITY_FLAGS.len()],
    counts: (u32, u32),
}

impl Verb {
    fn read(key: &str, repair: Option<&ExpectedExe>) -> io::Result<Option<Self>> {
        let Some(root) = Key::open(key)? else {
            return Ok(None);
        };
        let command_key = Key::open(&format!(r"{key}\command"))?;
        let command = if let Some(child) = command_key {
            let command = child.string(None)?;
            if command.is_none() && child.has_value("")? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "无法识别已有命令的类型或内容",
                ));
            }
            command
        } else {
            None
        };
        let flags = if repair.is_some_and(|expected| {
            command
                .as_deref()
                .and_then(|c| registered_exe(c, WORKSPACE_ARGUMENTS))
                .is_some_and(|p| is_ordinary_shell_exe(&p) && expected.matches(&p))
        }) {
            [
                root.raw(VISIBILITY_FLAGS[0])?,
                root.raw(VISIBILITY_FLAGS[1])?,
                root.raw(VISIBILITY_FLAGS[2])?,
            ]
        } else {
            [None, None, None]
        };
        Ok(Some(Self {
            title: root.string(None)?,
            icon: root.string(Some(ICON))?,
            command,
            flags,
            counts: verb_counts(&root, key)?,
        }))
    }

    fn signed(&self, path: &Path) -> bool {
        self.title.as_deref() == Some(OsStr::new(LABEL))
            && self.icon.as_ref() == Some(&quoted_exe(path, ICON_INDEX))
    }

    fn executable(&self) -> Option<PathBuf> {
        registered_exe(self.command.as_deref()?, WORKSPACE_ARGUMENTS)
    }

    fn allows_batch(&self, expected: &ExpectedExe, install: Option<&Path>) -> bool {
        if let Some(path) = self.executable() {
            if is_ordinary_shell_exe(&path) {
                return install.is_some() || expected.matches(&path) || self.signed(&path);
            }
            return path == expected.path && ordinary_shell_path(&path).is_some();
        }
        // Only repair our exact interrupted install or the known old %V spelling.
        let Some(path) = install else {
            // A commandless remainder is never removed. It need not block
            // uninstalling the other verb after an interrupted operation.
            return self.command.is_none();
        };
        match &self.command {
            None => self.counts == (0, 0) || (self.counts == (0, 2) && self.signed(path)),
            Some(value) => {
                self.signed(path) && value == &quoted_exe(&expected.path, r#" "--workspace" "%V""#)
            }
        }
    }
}

// A successful removal leaves the containers in place. Deleting a key
// after observing it empty could also delete newly added external values.
fn verb_counts(root: &Key, key: &str) -> io::Result<(u32, u32)> {
    let (subkeys, values) = root.counts()?;
    if subkeys == 1
        && let Some(child) = Key::open(&format!(r"{key}\command"))?
        && child.counts()? == (0, 0)
    {
        return Ok((0, values));
    }
    Ok((subkeys, values))
}

struct Registry<'a> {
    classes: &'a str,
}

impl Registry<'_> {
    fn key(&self, verb: &str) -> String {
        format!(r"{}\{verb}", self.classes)
    }

    fn status(&self, expected: &ExpectedExe) -> Result<MenuStatus, MenuError> {
        let folder = self.entry(VERBS[0], expected)?;
        let background = self.entry(VERBS[1], expected)?;
        let state = match (folder.state, background.state) {
            (MenuEntryState::Missing, MenuEntryState::Missing) => MenuState::NotInstalled,
            (MenuEntryState::Healthy, MenuEntryState::Healthy) => MenuState::Healthy,
            (MenuEntryState::PathMismatch, _) | (_, MenuEntryState::PathMismatch) => {
                MenuState::PathMismatch
            }
            _ => MenuState::Partial,
        };
        Ok(MenuStatus {
            state,
            healthy: state == MenuState::Healthy,
            expected_exe: display_path(&expected.path),
            folder,
            background,
        })
    }

    fn entry(&self, verb: &str, expected: &ExpectedExe) -> Result<MenuEntry, MenuError> {
        let key = self.key(verb);
        let verb_key = Key::open(&key)
            .map_err(|error| MenuError::new("无法读取右键入口", format!(r"HKCU\{key}"), error))?;
        let missing = || MenuEntry {
            state: MenuEntryState::Missing,
            registered_exe: None,
            invalid_values: Vec::new(),
        };
        let Some(verb_key) = verb_key else {
            return Ok(missing());
        };
        if verb_counts(&verb_key, &key)
            .map_err(|error| MenuValue::new(&key, None).error("无法读取右键入口", error))?
            == (0, 0)
        {
            return Ok(missing());
        }
        let command_key = format!(r"{key}\command");
        let command_value = MenuValue::new(&command_key, None);
        let command = read_string(&command_key, None)
            .map_err(|error| command_value.error("无法读取右键入口", error))?;
        let Some(path) = command
            .as_deref()
            .and_then(|value| registered_exe(value, WORKSPACE_ARGUMENTS))
        else {
            return Ok(MenuEntry {
                state: MenuEntryState::Invalid,
                registered_exe: None,
                invalid_values: vec![command_value],
            });
        };
        let mut entry = MenuEntry {
            state: MenuEntryState::PathMismatch,
            registered_exe: Some(display_path(&path)),
            invalid_values: Vec::new(),
        };
        if !expected.matches(&path) {
            return Ok(entry);
        }
        entry.state = MenuEntryState::Invalid;
        if !is_ordinary_shell_exe(&path) {
            entry.invalid_values.push(command_value);
            return Ok(entry);
        }
        if !expected.is_file {
            return Ok(entry);
        }

        let label_value = MenuValue::new(&key, None);
        let label = verb_key
            .string(None)
            .map_err(|error| label_value.error("无法读取右键入口", error))?;
        if label.as_deref() != Some(OsStr::new(LABEL)) {
            entry.invalid_values.push(label_value);
        }
        let icon_value = MenuValue::new(&key, Some(ICON));
        let icon = verb_key
            .string(Some(ICON))
            .map_err(|error| icon_value.error("无法读取右键入口", error))?;
        if !icon
            .as_deref()
            .and_then(|value| registered_exe(value, ICON_INDEX))
            .is_some_and(|path| is_ordinary_shell_exe(&path) && expected.matches(&path))
        {
            entry.invalid_values.push(icon_value);
        }
        // Explorer uses these verb flags by presence, including empty values.
        for name in VISIBILITY_FLAGS {
            let value = MenuValue::new(&key, Some(name));
            if verb_key
                .has_value(name)
                .map_err(|error| value.error("无法读取右键入口", error))?
            {
                entry.invalid_values.push(value);
            }
        }
        if entry.invalid_values.is_empty() {
            entry.state = MenuEntryState::Healthy;
        }
        Ok(entry)
    }

    fn install(&self, expected: &ExpectedExe) -> Result<MenuStatus, MenuError> {
        if !expected.is_file {
            return Err(MenuError::new(
                "无法启用右键入口",
                display_path(&expected.path),
                io::Error::new(io::ErrorKind::NotFound, "同包中没有 texzi-app.exe 文件"),
            ));
        }
        let shell_path = expected.shell_path()?;
        self.update(expected, Some(&shell_path))
    }

    fn uninstall(&self, expected: &ExpectedExe) -> Result<MenuStatus, MenuError> {
        self.update(expected, None)
    }

    fn update(
        &self,
        expected: &ExpectedExe,
        install: Option<&Path>,
    ) -> Result<MenuStatus, MenuError> {
        let keys = VERBS.map(|verb| self.key(verb));
        let read = |key: &str| {
            Verb::read(key, install.map(|_| expected))
                .map_err(|e| MenuValue::new(key, None).error("无法读取右键入口", e))
        };
        let initial = [read(&keys[0])?, read(&keys[1])?];
        let conflict = |key: &str| {
            MenuValue::new(key, None).error(
                "无法更改右键入口",
                io::Error::other("已有命令不属于 Texzi 或在操作期间发生变化"),
            )
        };
        for (key, entry) in keys.iter().zip(&initial) {
            if entry
                .as_ref()
                .is_some_and(|v| !v.allows_batch(expected, install))
            {
                return Err(conflict(key));
            }
        }

        // HKCU has no cross-key transaction here. Check both before writing,
        // then recheck each side just before its first change.
        for (key, entry) in keys.iter().zip(initial) {
            if read(key)? != entry {
                return Err(conflict(key));
            }
            let command_key = format!(r"{key}\command");
            let remove = |key: &str, name: Option<&'static str>| {
                delete_value(key, name.unwrap_or(""))
                    .map_err(|e| MenuValue::new(key, name).error("无法移除右键入口值", e))
            };
            if let Some(path) = install {
                let write = |key: &str, name, value: &OsStr| {
                    set_string(key, name, value)
                        .map_err(|e| MenuValue::new(key, name).error("无法写入右键入口", e))
                };
                let before = entry.as_ref();
                let command = quoted_exe(path, WORKSPACE_ARGUMENTS);
                let icon = quoted_exe(path, ICON_INDEX);
                if before.and_then(|v| v.command.as_ref()) != Some(&command) {
                    write(&command_key, None, &command)?;
                }
                if before.and_then(|v| v.title.as_deref()) != Some(OsStr::new(LABEL)) {
                    write(key, None, OsStr::new(LABEL))?;
                }
                if before.and_then(|v| v.icon.as_ref()) != Some(&icon) {
                    write(key, Some(ICON), &icon)?;
                }
                // The snapshot only contains flags for the already-current command.
                if let Some(previous) = before {
                    for (name, value) in VISIBILITY_FLAGS.into_iter().zip(&previous.flags) {
                        if let Some(original) = value {
                            let now = Key::open(key)
                                .and_then(|root| match root {
                                    Some(root) => root.raw(name),
                                    None => Ok(None),
                                })
                                .map_err(|e| {
                                    MenuValue::new(key, Some(name)).error("无法读取右键入口", e)
                                })?;
                            if now.as_ref() != Some(original) {
                                return Err(conflict(key));
                            }
                            remove(key, Some(name))?;
                        }
                    }
                }
            } else if let Some(verb) = entry {
                if verb.command.is_none() {
                    continue;
                }
                let path = verb.executable().ok_or_else(|| conflict(key))?;
                remove(&command_key, None)?;
                for (name, previous, value) in [
                    (Some(ICON), verb.icon, quoted_exe(&path, ICON_INDEX)),
                    (None, verb.title, OsString::from(LABEL)),
                ] {
                    if previous.as_ref() != Some(&value) {
                        continue;
                    }
                    if read_string(key, name)
                        .map_err(|e| MenuValue::new(key, name).error("无法读取右键入口", e))?
                        .as_ref()
                        != Some(&value)
                    {
                        return Err(conflict(key));
                    }
                    remove(key, name)?;
                }
            }
        }
        self.status(expected)
    }
}

type Hkey = *mut c_void;
const HKCU: Hkey = 0x8000_0001u32 as i32 as isize as Hkey;
const KEY_QUERY_VALUE: u32 = 0x0001;
const REG_SZ: u32 = 1;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PATH_NOT_FOUND: i32 = 3;
const ERROR_MORE_DATA: i32 = 234;
// Explorer commands fit within Windows' 32,767-unit command-line limit.
const MAX_VALUE_BYTES: u32 = 32_767 * 2;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        root: Hkey,
        subkey: *const u16,
        options: u32,
        access: u32,
        result: *mut Hkey,
    ) -> i32;
    fn RegCloseKey(key: Hkey) -> i32;
    fn RegQueryValueExW(
        key: Hkey,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
    fn RegSetKeyValueW(
        root: Hkey,
        subkey: *const u16,
        name: *const u16,
        kind: u32,
        data: *const c_void,
        size: u32,
    ) -> i32;
    fn RegQueryInfoKeyW(
        key: Hkey,
        class: *mut u16,
        class_len: *mut u32,
        reserved: *mut u32,
        subkeys: *mut u32,
        max_key: *mut u32,
        max_class: *mut u32,
        values: *mut u32,
        max_name: *mut u32,
        max_data: *mut u32,
        security: *mut u32,
        last_write: *mut c_void,
    ) -> i32;
    #[cfg(test)]
    fn RegDeleteTreeW(root: Hkey, subkey: *const u16) -> i32;
    fn RegDeleteKeyValueW(root: Hkey, subkey: *const u16, name: *const u16) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHChangeNotify(event: i32, flags: u32, item1: *const c_void, item2: *const c_void);
}

fn wide_z(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn missing(code: i32) -> bool {
    matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

struct Key(Hkey);

impl Key {
    fn open(path: &str) -> io::Result<Option<Self>> {
        let path = wide_z(path);
        let mut key = null_mut();
        // SAFETY: path is NUL-terminated and key is a valid out pointer.
        let code = unsafe { RegOpenKeyExW(HKCU, path.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) };
        match code {
            0 => Ok(Some(Self(key))),
            code if missing(code) => Ok(None),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    fn raw(&self, name: &str) -> io::Result<Option<FlagValue>> {
        let name = wide_z(name);
        let mut kind = 0;
        let mut size = MAX_VALUE_BYTES;
        let mut data = vec![0u8; size as usize];
        // SAFETY: the live key and terminated name outlive this call. The
        // size is in bytes; oversized values fail without authorizing a delete.
        let code = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null_mut(),
                &mut kind,
                data.as_mut_ptr(),
                &mut size,
            )
        };
        if missing(code) {
            return Ok(None);
        }
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        data.truncate(size as usize);
        Ok(Some((kind, data)))
    }

    fn counts(&self) -> io::Result<(u32, u32)> {
        let (mut children, mut values) = (0, 0);
        // SAFETY: query both counts on a live handle, omitting optional outputs.
        let code = unsafe {
            RegQueryInfoKeyW(
                self.0,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut children,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if code == 0 {
            Ok((children, values))
        } else {
            Err(io::Error::from_raw_os_error(code))
        }
    }

    fn has_value(&self, name: &str) -> io::Result<bool> {
        let name = wide_z(name);
        // SAFETY: the key and terminated name are live; no output is requested.
        let code = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        match code {
            0 => Ok(true),
            code if missing(code) => Ok(false),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    fn string(&self, name: Option<&str>) -> io::Result<Option<OsString>> {
        let name = name.map(wide_z);
        let name = name.as_ref().map_or(null(), |name| name.as_ptr());
        let mut kind = 0;
        let mut size = 0;
        // SAFETY: live key and valid out pointers. A null data pointer probes the length.
        let code =
            unsafe { RegQueryValueExW(self.0, name, null_mut(), &mut kind, null_mut(), &mut size) };
        if missing(code) {
            return Ok(None);
        }
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        for _ in 0..3 {
            if kind != REG_SZ || !(2..=MAX_VALUE_BYTES).contains(&size) || size % 2 != 0 {
                return Ok(None);
            }
            let mut data = vec![0u16; size as usize / 2];
            // SAFETY: data has size bytes and remains live through the call.
            let code = unsafe {
                RegQueryValueExW(
                    self.0,
                    name,
                    null_mut(),
                    &mut kind,
                    data.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            match code {
                ERROR_MORE_DATA => continue,
                code if missing(code) => return Ok(None),
                0 => {
                    if kind != REG_SZ || size % 2 != 0 {
                        return Ok(None);
                    }
                    data.truncate(size as usize / 2);
                    return Ok(data
                        .strip_suffix(&[0])
                        .filter(|units| !units.contains(&0))
                        .map(OsString::from_wide));
                }
                code => return Err(io::Error::from_raw_os_error(code)),
            }
        }
        Err(io::Error::from_raw_os_error(ERROR_MORE_DATA))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this is an owned key returned by RegOpenKeyExW.
        unsafe { RegCloseKey(self.0) };
    }
}

fn read_string(path: &str, name: Option<&str>) -> io::Result<Option<OsString>> {
    match Key::open(path)? {
        Some(key) => key.string(name),
        None => Ok(None),
    }
}

fn set_string(path: &str, name: Option<&str>, value: &OsStr) -> io::Result<()> {
    let path = wide_z(path);
    let name = name.map(wide_z);
    let name = name.as_ref().map_or(null(), |name| name.as_ptr());
    let data = value.encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let size = data.len().saturating_mul(2);
    if size > MAX_VALUE_BYTES as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "右键入口值超过 Windows 长度上限",
        ));
    }
    // SAFETY: path and optional name terminate in NUL, and size is data's byte length.
    let code = unsafe {
        RegSetKeyValueW(
            HKCU,
            path.as_ptr(),
            name,
            REG_SZ,
            data.as_ptr().cast(),
            size as u32,
        )
    };
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

#[cfg(test)]
fn delete_tree(path: &str) -> io::Result<()> {
    let path = wide_z(path);
    // SAFETY: path is a NUL-terminated subkey below HKCU.
    let code = unsafe { RegDeleteTreeW(HKCU, path.as_ptr()) };
    if code == 0 || missing(code) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

fn delete_value(path: &str, name: &str) -> io::Result<()> {
    let path = wide_z(path);
    let name = wide_z(name);
    // SAFETY: path is a terminated subkey below HKCU and name is a terminated value name.
    let code = unsafe { RegDeleteKeyValueW(HKCU, path.as_ptr(), name.as_ptr()) };
    if code == 0 || missing(code) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

/// Ask the Shell to refresh its associations without blocking the workbench.
/// This does not prove that an Explorer process has displayed the verb.
pub fn notify_explorer() {
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0;
    const SHCNF_FLUSHNOWAIT: u32 = 0x3000;
    // SAFETY: this event takes neither item pointer.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED,
            SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
            null(),
            null(),
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn foreign_and_ambiguous_verbs_do_not_authorize_changes() {
        let current = Path::new(r"D:\Texzi\texzi-app.exe");
        let expected = ExpectedExe {
            path: current.to_owned(),
            is_file: true,
        };
        let mut verb = Verb {
            title: Some(OsString::from(LABEL)),
            icon: Some(quoted_exe(current, ICON_INDEX)),
            command: None,
            counts: (0, 2),
            flags: [None, None, None],
        };
        assert!(verb.allows_batch(&expected, Some(current)));
        // The uninstaller leaves this commandless side untouched.
        assert!(verb.allows_batch(&expected, None));
        verb.title = None;
        verb.counts = (0, 1);
        assert!(!verb.allows_batch(&expected, Some(current)));
        assert!(verb.allows_batch(&expected, None));
        for command in [
            quoted_exe(Path::new(r"D:\Other\editor.exe"), WORKSPACE_ARGUMENTS),
            quoted_exe(current, r#" "--workspace" "%V\." --other"#),
            quoted_exe(Path::new(r"..\texzi-app.exe"), WORKSPACE_ARGUMENTS),
            quoted_exe(Path::new(r"D:\other.\texzi-app.exe"), WORKSPACE_ARGUMENTS),
        ] {
            verb.command = Some(command);
            assert!(!verb.allows_batch(&expected, Some(current)));
            assert!(!verb.allows_batch(&expected, None));
        }
        verb.command = Some(quoted_exe(current, WORKSPACE_ARGUMENTS));
        assert!(verb.allows_batch(&expected, None));
    }

    struct Scratch {
        key: String,
        directory: PathBuf,
    }

    impl Scratch {
        fn new() -> Self {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let id = format!("{}-{}", std::process::id(), now.as_nanos());
            let scratch = Self {
                key: format!(r"Software\TexziTest-{id}"),
                directory: std::env::temp_dir().join(format!("Texzi 菜单测试-{id}")),
            };
            fs::create_dir(&scratch.directory).unwrap();
            fs::write(scratch.directory.join(GUI_EXE), []).unwrap();
            scratch
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = delete_tree(&self.key);
            let _ = fs::remove_file(self.directory.join(GUI_EXE));
            let _ = fs::remove_dir(&self.directory);
        }
    }

    fn expected_registry_exe(canonical: &str) -> String {
        if let Some(network_path) = canonical.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{network_path}");
        }
        let drive_path = canonical.strip_prefix(r"\\?\").unwrap();
        assert_eq!(drive_path.as_bytes().get(1..3), Some(&b":\\"[..]));
        drive_path.to_owned()
    }

    fn remove_value(key: &str, name: Option<&str>) {
        let key = wide_z(key);
        let name = wide_z(name.unwrap_or(""));
        // SAFETY: the scratch key and value name are NUL-terminated.
        assert_eq!(
            unsafe { RegDeleteKeyValueW(HKCU, key.as_ptr(), name.as_ptr()) },
            0
        );
    }

    #[test]
    fn repairs_both_explorer_verbs_and_removes_only_owned_entries() {
        let scratch = Scratch::new();
        let classes = format!(r"{}\Classes", scratch.key);
        let registry = Registry { classes: &classes };
        let expected = ExpectedExe::in_directory(&scratch.directory).unwrap();
        let executable = expected_registry_exe(expected.path.to_str().unwrap());
        assert!(executable.contains("Texzi 菜单测试-"));
        let expected_icon = OsString::from(format!("\"{executable}\",0"));
        let expected_command = OsString::from(format!(r#""{executable}" "--workspace" "%V\.""#));
        let sibling = format!(r"{classes}\Directory\shell\Other");
        set_string(&sibling, None, OsStr::new("neighbor")).unwrap();

        assert_eq!(
            registry.status(&expected).unwrap().state,
            MenuState::NotInstalled
        );
        let installed = registry.install(&expected).unwrap();
        assert!(installed.healthy);
        assert_eq!(
            serde_json::to_value(&installed.folder).unwrap(),
            serde_json::json!({"state": "healthy", "registeredExe": executable})
        );
        for verb in VERBS {
            let key = registry.key(verb);
            assert_eq!(
                read_string(&key, None).unwrap(),
                Some(OsString::from(LABEL))
            );
            assert_eq!(
                read_string(&key, Some("Icon")).unwrap(),
                Some(expected_icon.clone())
            );
            assert_eq!(
                read_string(&format!(r"{key}\command"), None).unwrap(),
                Some(expected_command.clone())
            );
        }

        for (missing_index, verb) in VERBS.into_iter().enumerate() {
            delete_tree(&registry.key(verb)).unwrap();
            let partial = registry.status(&expected).unwrap();
            assert_eq!(partial.state, MenuState::Partial);
            assert_eq!(
                [partial.folder.state, partial.background.state][missing_index],
                MenuEntryState::Missing
            );
            assert!(registry.install(&expected).unwrap().healthy);
        }

        for (index, verb) in VERBS.into_iter().enumerate() {
            let key = registry.key(verb);
            let other = registry.key(VERBS[1 - index]);
            let different_exe = scratch.directory.join("另一 安装位置").join(GUI_EXE);
            let other_command = format!(r"{other}\command");
            for (name, damaged) in [
                (None, None),
                (None, Some(OsString::from("不同菜单标题"))),
                (Some(ICON), None),
                (
                    Some(ICON),
                    Some(quoted_exe(&expected.shell_path().unwrap(), ",2")),
                ),
                (Some(ICON), Some(quoted_exe(&different_exe, ICON_INDEX))),
                (Some(ICON), Some(quoted_exe(&expected.path, ICON_INDEX))),
            ] {
                if let Some(value) = damaged {
                    set_string(&key, name, &value).unwrap();
                } else {
                    remove_value(&key, name);
                }
                let status = registry.status(&expected).unwrap();
                assert_eq!(status.state, MenuState::Partial);
                assert!(!status.healthy);
                let entries = [status.folder, status.background];
                let invalid = &entries[index];
                assert_eq!(invalid.state, MenuEntryState::Invalid);
                assert_eq!(invalid.invalid_values, vec![MenuValue::new(&key, name)]);
                assert_eq!(
                    serde_json::to_value(invalid).unwrap()["invalidValues"],
                    serde_json::json!([{"key": format!(r"HKCU\{key}"), "name": name}])
                );
                assert_eq!(entries[1 - index].state, MenuEntryState::Healthy);
                assert!(registry.install(&expected).unwrap().healthy);
                assert_eq!(
                    read_string(&key, None).unwrap().as_deref(),
                    Some(OsStr::new(LABEL))
                );
                assert_eq!(
                    read_string(&key, Some(ICON)).unwrap(),
                    Some(expected_icon.clone())
                );
                assert_eq!(
                    read_string(&other, None).unwrap().as_deref(),
                    Some(OsStr::new(LABEL))
                );
                assert_eq!(
                    read_string(&other, Some(ICON)).unwrap(),
                    Some(expected_icon.clone())
                );
                assert_eq!(
                    read_string(&other_command, None).unwrap(),
                    Some(expected_command.clone())
                );
                assert_eq!(
                    read_string(&sibling, None).unwrap().as_deref(),
                    Some(OsStr::new("neighbor"))
                );
            }
        }

        let changed = format!(r"{}\command", registry.key(VERBS[1]));
        set_string(
            &changed,
            None,
            &quoted_exe(&expected.path, r#" "--workspace" "%V""#),
        )
        .unwrap();
        let invalid = registry.status(&expected).unwrap();
        assert_eq!(invalid.state, MenuState::Partial);
        assert_eq!(invalid.background.state, MenuEntryState::Invalid);
        assert_eq!(
            invalid.background.invalid_values,
            vec![MenuValue::new(&changed, None)]
        );

        let old = scratch.directory.join("旧 安装位置").join(GUI_EXE);
        let verb = registry.key(VERBS[1]);
        assert!(registry.install(&expected).unwrap().healthy);
        set_string(&verb, None, OsStr::new("同时损坏的菜单标题")).unwrap();
        set_string(&verb, Some(ICON), OsStr::new("同时损坏的图标")).unwrap();
        assert_eq!(
            registry
                .status(&expected)
                .unwrap()
                .background
                .invalid_values,
            vec![
                MenuValue::new(&verb, None),
                MenuValue::new(&verb, Some(ICON))
            ]
        );
        set_string(&changed, None, &quoted_exe(&old, WORKSPACE_ARGUMENTS)).unwrap();
        let outdated = registry.status(&expected).unwrap();
        assert_eq!(outdated.state, MenuState::PathMismatch);
        assert!(!outdated.healthy);
        assert_eq!(outdated.background.registered_exe, Some(display_path(&old)));
        assert!(
            serde_json::to_value(&outdated.background)
                .unwrap()
                .get("invalidValues")
                .is_none()
        );
        assert!(registry.install(&expected).unwrap().healthy);

        fs::remove_file(scratch.directory.join(GUI_EXE)).unwrap();
        let missing_exe = ExpectedExe::in_directory(&scratch.directory).unwrap();
        let missing = registry.status(&missing_exe).unwrap();
        assert_eq!(missing.state, MenuState::Partial);
        assert!(missing.folder.invalid_values.is_empty());
        assert!(registry.install(&missing_exe).is_err());
        for _ in 0..2 {
            assert_eq!(
                registry.uninstall(&missing_exe).unwrap().state,
                MenuState::NotInstalled
            );
        }
        assert_eq!(
            read_string(&sibling, None).unwrap(),
            Some(OsString::from("neighbor"))
        );
        let key = scratch.key.clone();
        let directory = scratch.directory.clone();
        drop(scratch);
        assert!(Key::open(&key).unwrap().is_none());
        assert!(!directory.exists());
    }

    #[test]
    fn detects_hidden_explorer_verbs_and_repairs_only_the_current_package() {
        let scratch = Scratch::new();
        let classes = format!(r"{}\Classes", scratch.key);
        let registry = Registry { classes: &classes };
        let expected = ExpectedExe::in_directory(&scratch.directory).unwrap();
        let [folder, background] = VERBS.map(|verb| registry.key(verb));
        let [hidden, extended, legacy] = VISIBILITY_FLAGS;
        let sibling = format!(r"{classes}\Directory\shell\Other");
        let empty = OsStr::new("");
        assert!(registry.install(&expected).unwrap().healthy);
        set_string(&folder, Some(hidden), empty).unwrap();
        set_string(&background, Some(extended), empty).unwrap();
        set_string(&folder, Some("OtherMetadata"), OsStr::new("owned neighbor")).unwrap();
        set_string(&sibling, Some(hidden), empty).unwrap();

        let status = registry.status(&expected).unwrap();
        assert_eq!(status.state, MenuState::Partial);
        assert!(!status.healthy);
        for (key, name, entry) in [
            (&folder, hidden, status.folder),
            (&background, extended, status.background),
        ] {
            assert_eq!(entry.state, MenuEntryState::Invalid);
            assert_eq!(entry.invalid_values, vec![MenuValue::new(key, Some(name))]);
            assert_eq!(
                read_string(key, Some(name)).unwrap().as_deref(),
                Some(empty)
            );
        }

        set_string(&folder, Some(legacy), empty).unwrap();
        assert_eq!(
            registry.status(&expected).unwrap().folder.invalid_values,
            vec![
                MenuValue::new(&folder, Some(hidden)),
                MenuValue::new(&folder, Some(legacy))
            ]
        );
        let other_package = scratch.directory.join("另一 安装位置").join(GUI_EXE);
        set_string(
            &format!(r"{background}\command"),
            None,
            &quoted_exe(&other_package, WORKSPACE_ARGUMENTS),
        )
        .unwrap();
        assert_eq!(
            registry.status(&expected).unwrap().state,
            MenuState::PathMismatch
        );

        let repaired = registry.install(&expected).unwrap();
        assert_eq!(repaired.state, MenuState::Partial);
        assert_eq!(repaired.folder.state, MenuEntryState::Healthy);
        assert_eq!(
            repaired.background.invalid_values,
            vec![MenuValue::new(&background, Some(extended))]
        );
        assert_eq!(read_string(&folder, Some(hidden)).unwrap(), None);
        assert_eq!(read_string(&folder, Some(legacy)).unwrap(), None);
        assert_eq!(
            read_string(&background, Some(extended)).unwrap().as_deref(),
            Some(empty)
        );

        assert!(registry.install(&expected).unwrap().healthy);
        assert_eq!(read_string(&background, Some(extended)).unwrap(), None);
        assert_eq!(
            read_string(&sibling, Some(hidden)).unwrap().as_deref(),
            Some(empty)
        );
        assert_eq!(
            read_string(&folder, Some("OtherMetadata"))
                .unwrap()
                .as_deref(),
            Some(OsStr::new("owned neighbor"))
        );
    }

    #[test]
    fn legacy_verbatim_commands_for_this_executable_need_repair() {
        let scratch = Scratch::new();
        let classes = format!(r"{}\Classes", scratch.key);
        let registry = Registry { classes: &classes };
        let expected = ExpectedExe::in_directory(&scratch.directory).unwrap();
        let canonical = expected.path.to_str().unwrap();
        let executable = expected_registry_exe(canonical);
        let legacy = OsString::from(format!(r#""{canonical}" "--workspace" "%V\.""#));
        let ordinary = OsString::from(format!(r#""{executable}" "--workspace" "%V\.""#));
        for verb in VERBS {
            let command_key = format!(r"{}\command", registry.key(verb));
            set_string(&command_key, None, &legacy).unwrap();
        }

        let status = registry.status(&expected).unwrap();
        assert_eq!(status.state, MenuState::Partial);
        assert!(!status.healthy);
        for entry in [status.folder, status.background] {
            assert_eq!(entry.state, MenuEntryState::Invalid);
            assert_eq!(entry.registered_exe.as_deref(), Some(executable.as_str()));
        }

        assert!(registry.install(&expected).unwrap().healthy);
        for verb in VERBS {
            let command_key = format!(r"{}\command", registry.key(verb));
            assert_eq!(
                read_string(&command_key, None).unwrap(),
                Some(ordinary.clone())
            );
            let key = registry.key(verb);
            assert_eq!(
                read_string(&key, Some("Icon")).unwrap(),
                Some(OsString::from(format!("\"{executable}\",0")))
            );
        }
    }

    #[test]
    fn shell_path_conversion_preserves_drive_unc_and_utf16() {
        for (canonical, ordinary) in [
            (r"\\?\D:\便携 包\texzi-app.exe", r"D:\便携 包\texzi-app.exe"),
            (
                r"\\?\UNC\server\share\便携 包\texzi-app.exe",
                r"\\server\share\便携 包\texzi-app.exe",
            ),
        ] {
            let canonical = Path::new(canonical);
            let ordinary = Path::new(ordinary);
            assert!(!is_ordinary_shell_exe(canonical));
            assert!(is_ordinary_shell_exe(ordinary));
            assert_eq!(
                ordinary_shell_path(canonical).unwrap().as_os_str(),
                ordinary.as_os_str()
            );
            assert_eq!(
                ordinary_shell_path(ordinary).unwrap().as_os_str(),
                ordinary.as_os_str()
            );
        }

        let append_name = |prefix: &str| {
            prefix
                .encode_utf16()
                .chain([0xd800])
                .chain(r"\texzi-app.exe".encode_utf16())
                .collect::<Vec<_>>()
        };
        let path_with_surrogate = PathBuf::from(OsString::from_wide(&append_name(r"\\?\D:\")));
        let converted = ordinary_shell_path(&path_with_surrogate).unwrap();
        assert_eq!(
            converted.as_os_str().encode_wide().collect::<Vec<_>>(),
            append_name(r"D:\")
        );

        for invalid in [
            r"D:texzi-app.exe",
            r"\texzi-app.exe",
            r"\\.\D:\texzi-app.exe",
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\texzi-app.exe",
            r"\\?\D:\alias.\texzi-app.exe",
        ] {
            assert_eq!(ordinary_shell_path(Path::new(invalid)), None, "{invalid}");
        }
    }

    #[test]
    fn missing_shell_target_at_install_leaves_existing_registrations_untouched() {
        let scratch = Scratch::new();
        let classes = format!(r"{}\Classes", scratch.key);
        let registry = Registry { classes: &classes };
        let expected = ExpectedExe::in_directory(&scratch.directory).unwrap();
        let verb = registry.key(VERBS[0]);
        let command = format!(r"{verb}\command");
        set_string(&verb, None, OsStr::new("existing label")).unwrap();
        set_string(&verb, Some("Icon"), OsStr::new("existing icon")).unwrap();
        set_string(&command, None, OsStr::new("existing command")).unwrap();
        fs::remove_file(scratch.directory.join(GUI_EXE)).unwrap();

        let error = registry.install(&expected).unwrap_err();
        assert_eq!(error.source.kind(), io::ErrorKind::NotFound);
        for (key, name, value) in [
            (&verb, None, "existing label"),
            (&verb, Some("Icon"), "existing icon"),
            (&command, None, "existing command"),
        ] {
            assert_eq!(read_string(key, name).unwrap(), Some(OsString::from(value)));
        }
        assert!(Key::open(&registry.key(VERBS[1])).unwrap().is_none());
    }

    #[test]
    fn registry_install_preflight_reports_the_first_native_read_error() {
        let scratch = Scratch::new();
        let expected = ExpectedExe::in_directory(&scratch.directory).unwrap();
        // The native key path cannot fit in a Windows UNICODE_STRING (byte length is u16).
        let classes = format!(r"{}\{}", scratch.key, "x".repeat(32_768));
        let registry = Registry { classes: &classes };
        let native = Key::open(&registry.key(VERBS[0]))
            .err()
            .expect("the first verb path exceeds the native length limit")
            .raw_os_error()
            .expect("RegOpenKeyExW error code");
        let error = registry.install(&expected).unwrap_err();
        assert_eq!(error.operation, "无法读取右键入口");
        assert_eq!(
            error.target,
            format!(r"HKCU\{} · (默认)", registry.key(VERBS[0]))
        );
        assert_eq!(error.source.raw_os_error(), Some(native));
        let icon = MenuValue::new(&format!(r"{}\{}", scratch.key, VERBS[1]), Some(ICON));
        let error = icon.error("无法读取右键入口", io::Error::from_raw_os_error(5));
        assert_eq!(
            error.target,
            format!(r"HKCU\{}\{} · Icon", scratch.key, VERBS[1])
        );
        assert_eq!(error.source.raw_os_error(), Some(5));
    }

    #[test]
    fn workspace_template_keeps_root_and_spaced_unicode_path_as_one_argument() {
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn CommandLineToArgvW(command: *const u16, count: *mut i32) -> *mut *mut u16;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LocalFree(address: *mut c_void) -> *mut c_void;
        }

        let executable = Path::new(r"D:\便携 包\texzi-app.exe");
        let template = quoted_exe(executable, WORKSPACE_ARGUMENTS);
        for selected in [r"D:\", r"D:\中文 空格", r"\\host\share"] {
            let expanded = template.to_str().unwrap().replace("%V", selected);
            let line = wide_z(&expanded);
            let mut count = 0;
            // SAFETY: line is NUL-terminated and count is a valid out pointer.
            let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut count) };
            assert!(!argv.is_null());
            // SAFETY: CommandLineToArgvW returns count NUL-terminated UTF-16 strings.
            let actual = unsafe {
                let strings = std::slice::from_raw_parts(argv, count as usize);
                let actual = strings
                    .iter()
                    .map(|&ptr| {
                        let len = (0..).find(|&offset| *ptr.add(offset) == 0).unwrap();
                        OsString::from_wide(std::slice::from_raw_parts(ptr, len))
                    })
                    .collect::<Vec<_>>();
                LocalFree(argv.cast());
                actual
            };
            assert_eq!(
                actual,
                [
                    executable.as_os_str().to_owned(),
                    OsString::from("--workspace"),
                    OsString::from(format!(r"{selected}\.")),
                ]
            );
        }
    }
}
