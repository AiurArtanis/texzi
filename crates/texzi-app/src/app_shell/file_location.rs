//! Observe the location of an already-open Windows file through its own handle.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, ErrorKind},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex, OnceLock},
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_CANT_RESOLVE_FILENAME, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
        ERROR_NOT_SUPPORTED, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, ExtendedFileIdType, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_128,
        FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_ID_INFO, FILE_NAME_NORMALIZED,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
        FileIdType, GetFileInformationByHandle, GetFileInformationByHandleEx,
        GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, OpenFileById, VOLUME_NAME_DOS,
    },
};

use super::{file_release, save_status::same_path};
use texzi_document::files::{paged::FileSource, save::SaveFileIdentity};

const MAX_PATH_UNITS: usize = 32_768;

#[cfg(test)]
thread_local! {
    /// Files and folders that this module and the file commands opened on this
    /// thread. A test that plays the UI thread expects none.
    pub(super) static OPENED_HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Marks a step that can wait for the device.
pub(super) fn asks_the_disk() {
    #[cfg(test)]
    OPENED_HERE.set(OPENED_HERE.get() + 1);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) enum FileIdentity {
    Wide { volume: u64, file: [u8; 16] },
    Legacy { volume: u32, file: u64 },
}

/// The volume part of an identity. Comparing two of them needs no disk. A file
/// system reports one kind of identity, so different kinds are different volumes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Volume {
    Wide(u64),
    Legacy(u32),
}

impl FileIdentity {
    pub(super) fn volume(self) -> Volume {
        match self {
            Self::Wide { volume, .. } => Volume::Wide(volume),
            Self::Legacy { volume, .. } => Volume::Legacy(volume),
        }
    }

    pub(super) fn read(path: &Path) -> io::Result<Self> {
        Self::of(&open_shared(path)?)
    }

    pub(super) fn of(file: &File) -> io::Result<Self> {
        Self::with_legacy(Self::wide(file), || Self::legacy(file))
    }

    fn with_legacy(
        wide: io::Result<Self>,
        legacy: impl FnOnce() -> io::Result<Self>,
    ) -> io::Result<Self> {
        match wide {
            Err(error)
                if error.raw_os_error().is_some_and(|code| {
                    matches!(
                        code as u32,
                        ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED
                    )
                }) =>
            {
                legacy()
            }
            result => result,
        }
    }

    fn wide(file: &File) -> io::Result<Self> {
        let mut identity = FILE_ID_INFO::default();
        // SAFETY: the open file owns the handle, and the output is valid for
        // the exact FileIdInfo structure Windows writes during this call.
        let read = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                std::ptr::from_mut(&mut identity).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        let file = identity.FileId.Identifier;
        if file == [0; 16] {
            return Err(Self::unavailable());
        }
        Ok(Self::Wide {
            volume: identity.VolumeSerialNumber,
            file,
        })
    }

    fn legacy(file: &File) -> io::Result<Self> {
        let mut filesystem = [0u16; 32];
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // Both calls inspect the same open handle. ReFS requires the wide ID.
        let volume_known = unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            )
        };
        if volume_known == 0 {
            return Err(io::Error::last_os_error());
        }
        let end = filesystem
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(filesystem.len());
        let name = String::from_utf16_lossy(&filesystem[..end]);
        if !matches!(
            name.to_ascii_uppercase().as_str(),
            "NTFS" | "FAT" | "FAT32" | "EXFAT"
        ) {
            return Err(Self::unavailable());
        }
        // SAFETY: the open file owns the handle and info is a live out-parameter.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Self::legacy_index(
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        )
    }

    fn legacy_index(volume: u32, high: u32, low: u32) -> io::Result<Self> {
        let file = u64::from(high) << 32 | u64::from(low);
        if file == 0 {
            return Err(Self::unavailable());
        }
        Ok(Self::Legacy { volume, file })
    }

    fn unavailable() -> io::Error {
        io::Error::new(
            ErrorKind::Unsupported,
            crate::i18n::text("location.thisFileHasNoVerifiableWindowsIdentity"),
        )
    }
}

pub(super) struct FileLocation {
    // NTFS refuses to rename any folder above an open file, even one opened
    // with every sharing mode. Only an open tab may keep this handle.
    open: Mutex<Option<File>>,
    identity: FileIdentity,
    opened_as: PathBuf,
    opened_at: PathBuf,
    // A displaced handle cannot prove a rename, even if the replacement
    // is later deleted. Reload/save installs a fresh pin.
    displaced: std::sync::atomic::AtomicBool,
    sole_name: Arc<OnceLock<bool>>,
}

impl FileLocation {
    pub(super) fn same_directory_entry(&self, other: &Self) -> bool {
        self.identity == other.identity && same_path(&self.opened_at, &other.opened_at)
    }

    pub(super) fn identity(&self) -> FileIdentity {
        self.identity
    }

    /// Whether this holds the file that a text was read from or saved to. A name
    /// can change hands between that and the pin, so the name proves nothing.
    pub(super) fn is(&self, saved: SaveFileIdentity) -> bool {
        self.identity
            == FileIdentity::Wide {
                volume: saved.volume,
                file: saved.file,
            }
    }

    /// Whether another file has taken the name of this one.
    pub(super) fn is_displaced(&self) -> bool {
        self.displaced.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn still_identifies(&self, path: &Path) -> bool {
        !self.displaced.load(std::sync::atomic::Ordering::Relaxed)
            && FileIdentity::read(path).ok() == Some(self.identity)
    }

    pub(super) fn pin(path: &Path) -> io::Result<Self> {
        Self::from_open(open_shared(path)?, path)
    }

    /// Open `path` once, check that it is the very version `source` reads, and
    /// keep that handle as the pin. Ok(None) means that it is, but the volume
    /// has no identity to follow it by.
    pub(super) fn pin_source(source: &FileSource, path: &Path) -> io::Result<Option<Self>> {
        let open = open_shared(path)?;
        source.verify_file(&open)?;
        Ok(Self::from_open(open, path).ok())
    }

    /// Keep this very handle as the pin of `path`.
    fn from_open(open: File, path: &Path) -> io::Result<Self> {
        let identity = FileIdentity::of(&open)?;
        let opened_at = final_path(&open)?;
        Ok(Self {
            open: Mutex::new(Some(open)),
            identity,
            opened_as: path.to_owned(),
            opened_at,
            displaced: std::sync::atomic::AtomicBool::new(false),
            sole_name: Arc::default(),
        })
    }

    /// What can recognize the file again without holding its folder. This does
    /// no I/O: [`Self::close`] fills in the link count when it runs.
    /// `generation` tells Texzi's later writes from the earlier ones.
    pub(super) fn remember(&self, path: &Path, generation: u64) -> ClosedLocation {
        ClosedLocation {
            path: path.to_owned(),
            generation,
            identity: self.identity,
            sole_name: self.sole_name.clone(),
        }
    }

    /// Close the handle, even while a background check shares this pin. Such a
    /// check may be asking the device for a name, so call this on a worker.
    pub(super) fn close(&self) {
        let open = self
            .open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(file) = open {
            let _ = self.sole_name.set(
                !self.displaced.load(std::sync::atomic::Ordering::Relaxed)
                    && link_count(&file).is_ok_and(|names| names == 1),
            );
        }
    }

    /// A reader of the pinned object itself, not of whatever its name shows.
    pub(super) fn source(&self) -> io::Result<FileSource> {
        let open = self
            .open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        FileSource::from_file(open.as_ref().ok_or(ErrorKind::NotConnected)?.try_clone()?)
    }

    fn current_path(&self) -> io::Result<PathBuf> {
        let open = self
            .open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        final_path(open.as_ref().ok_or(ErrorKind::NotConnected)?)
    }

    pub(super) fn moved_path(&self, from: &Path) -> io::Result<Option<PathBuf>> {
        use std::sync::atomic::Ordering;
        if self.displaced.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let candidate = self.current_path()?;
        if same_path(&candidate, from)
            || candidate == self.opened_at && same_path(from, &self.opened_as)
        {
            return Ok(None);
        }

        // ReplaceFileW may move this handle to a backup. A different
        // file at the original name belongs to the open tab, not the backup.
        // Only a confirmed vacancy or a spelling change permits following.
        match open_shared(from) {
            Ok(current) => {
                if FileIdentity::of(&current).inspect_err(|_| {
                    self.displaced.store(true, Ordering::Relaxed);
                })? != self.identity
                {
                    self.displaced.store(true, Ordering::Relaxed);
                    return Ok(None);
                }
                if final_path(&current)? != candidate {
                    return Ok(None);
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // A dangling link still owns the directory entry.
                match std::fs::symlink_metadata(from) {
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    occupied => {
                        self.displaced.store(true, Ordering::Relaxed);
                        return occupied.map(|_| None);
                    }
                }
            }
            Err(error) => {
                // A locked replacement can disappear before the next poll.
                // Its disappearance cannot authorize following a backup.
                self.displaced.store(true, Ordering::Relaxed);
                return Err(error);
            }
        }

        let reopened = match open_shared(&candidate) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        // A rename or replacement may race the first name query. Reopen the
        // candidate and compare both live handles again before adopting it.
        if FileIdentity::of(&reopened)? != self.identity
            || final_path(&reopened)? != candidate
            || self.current_path()? != candidate
        {
            return Ok(None);
        }
        Ok(Some(candidate))
    }
}

/// Why a check opened nothing more.
#[derive(Debug)]
pub(super) enum Refused {
    /// The way leads into a folder this window is moving. Ask again later.
    Occupied,
    /// Nobody waits for the answer any more.
    Stopped,
    /// Nothing tells where the way leads. Trying again would not help.
    Unresolved(io::Error),
}

/// Find where the links on the way to `path` lead, and tell `held` about each
/// place before anything there is opened. Windows would follow them silently,
/// into a folder that nobody knows this check is using.
///
/// Only a place that `held` covers and that has no further link is returned.
pub(super) fn approach(
    path: &Path,
    held: &file_release::Held,
    go: &dyn Fn() -> bool,
) -> Result<PathBuf, Refused> {
    let mut path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    // Windows gives up after 63 links as well.
    for _ in 0..=63 {
        if !held.settle(&path) {
            return Err(Refused::Occupied);
        }
        if let Some(root) = unnamed_root(&path) {
            if !go() {
                return Err(Refused::Stopped);
            }
            // The folders of this volume can have a drive letter as well, and
            // the two names do not compare. So cover the whole volume.
            let volume = volume_at(&root).map_err(Refused::Unresolved)?;
            if !held.follow(volume) {
                return Err(Refused::Occupied);
            }
        }
        let Some(next) = first_link(&path, go)? else {
            return Ok(path);
        };
        path = next;
    }
    // The next place is not covered, and its own links are unknown.
    Err(Refused::Unresolved(io::Error::from_raw_os_error(
        ERROR_CANT_RESOLVE_FILENAME as i32,
    )))
}

/// The root of a path that names its volume by an ID, as a volume mounted in a
/// folder does.
fn unnamed_root(path: &Path) -> Option<PathBuf> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    matches!(prefix.kind(), Prefix::Verbatim(_)).then(|| {
        let mut root = prefix.as_os_str().to_owned();
        root.push(r"\");
        root.into()
    })
}

/// The volume of a root. No folder move can be in the way of a root.
fn volume_at(root: &Path) -> io::Result<Volume> {
    let root = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?;
    Ok(FileIdentity::of(&root)?.volume())
}

/// `path` with its first link replaced by the target. The link itself is read,
/// never followed.
fn first_link(path: &Path, go: &dyn Fn() -> bool) -> Result<Option<PathBuf>, Refused> {
    let mut at = PathBuf::new();
    let mut rest = path.components();
    while let Some(part) = rest.next() {
        at.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        if !go() {
            return Err(Refused::Stopped);
        }
        match std::fs::symlink_metadata(&at) {
            Ok(entry) if entry.file_type().is_symlink() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            // This may be a link, so nobody knows what opening it would open.
            Err(error) => return Err(Refused::Unresolved(error)),
        }
        if !go() {
            return Err(Refused::Stopped);
        }
        let target = std::fs::read_link(&at).map_err(Refused::Unresolved)?;
        let mut next = at.parent().unwrap_or(&at).join(target);
        next.extend(rest);
        return Ok(Some(std::path::absolute(&next).unwrap_or(next)));
    }
    Ok(None)
}

/// The file a closed tab showed, recorded without a handle.
#[derive(Clone)]
pub(super) struct ClosedLocation {
    pub(super) path: PathBuf,
    /// The last replacement Texzi had published when the tab closed.
    pub(super) generation: u64,
    identity: FileIdentity,
    // An ID alone cannot tell which of several hard links the tab had open.
    // Unset until the release has finished, which counts as unknown.
    sole_name: Arc<OnceLock<bool>>,
}

impl ClosedLocation {
    pub(super) fn identity(&self) -> FileIdentity {
        self.identity
    }

    /// Pin the same file again, following a rename of the file or of any folder
    /// above it. The returned pin is the handle whose identity was checked, so
    /// no other file can take the name in between. None means the file was
    /// replaced, deleted or recycled, or that nothing proves it is the same.
    ///
    /// Any step can wait for the device. `go` is asked in between, so a check
    /// that was given up on opens nothing more, and `held` learns where the
    /// handles are before they open. It refuses folders that are being moved.
    pub(super) fn reopen(
        &self,
        held: &file_release::Held,
        go: &dyn Fn() -> bool,
    ) -> Result<Option<(PathBuf, FileLocation)>, Refused> {
        let next = || if go() { Ok(()) } else { Err(Refused::Stopped) };
        let at = approach(&self.path, held, go)?;
        next()?;
        match open_shared(&at) {
            Ok(file) => {
                let Ok(pin) = FileLocation::from_open(file, &self.path) else {
                    return Ok(None);
                };
                // A mapped or substituted drive shows its folder only now.
                if !held.settle(&pin.opened_at) {
                    return Err(Refused::Occupied);
                }
                return Ok((pin.identity == self.identity).then(|| (self.path.clone(), pin)));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Ok(None),
        }
        if self.sole_name.get() != Some(&true) {
            return Ok(None);
        }
        next()?;
        // A dangling link still owns the old name.
        if std::fs::symlink_metadata(&self.path).is_ok() {
            return Ok(None);
        }
        next()?;
        // From here to the answer the file can be in any folder of its volume.
        if !held.follow(self.identity.volume()) {
            return Err(Refused::Occupied);
        }
        let found = self
            .open_by_id(&at, go)?
            .and_then(|file| final_path(&file).ok());
        // That handle is closed. The next one opens under a known name.
        let Some(path) = found else {
            return Ok(None);
        };
        if !held.settle(&path) {
            return Err(Refused::Occupied);
        }
        let recycled = path.components().any(|part| {
            matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case("$Recycle.Bin"))
        });
        if recycled {
            return Ok(None);
        }
        next()?;
        let Ok(file) = open_shared(&path) else {
            return Ok(None);
        };
        if !link_count(&file).is_ok_and(|names| names == 1) {
            return Ok(None);
        }
        next()?;
        let Ok(pin) = FileLocation::from_open(file, &path) else {
            return Ok(None);
        };
        Ok((pin.identity == self.identity && pin.opened_at == path).then_some((path, pin)))
    }

    /// Open the file wherever it is on its volume. `near` is where its old path
    /// led. None means that Windows did not find it.
    fn open_by_id(&self, near: &Path, go: &dyn Fn() -> bool) -> Result<Option<File>, Refused> {
        let FileIdentity::Wide { file, .. } = self.identity else {
            return Ok(None);
        };
        // Any directory on the volume serves as its hint. The caller compares
        // the volume in the full identity before trusting the result.
        let mut hint = None;
        for folder in near.ancestors().skip(1) {
            // A dead share lets every one of these wait for its own timeout.
            if !go() {
                return Err(Refused::Stopped);
            }
            hint = File::options()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(folder)
                .ok();
            if hint.is_some() {
                break;
            }
        }
        let Some(hint) = hint else {
            return Ok(None);
        };
        let (low, high) = file.split_at(8);
        let (kind, id) = if high == [0; 8] {
            let id = i64::from_le_bytes(low.try_into().expect("eight bytes"));
            (FileIdType, FILE_ID_DESCRIPTOR_0 { FileId: id })
        } else {
            let id = FILE_ID_128 { Identifier: file };
            (
                ExtendedFileIdType,
                FILE_ID_DESCRIPTOR_0 { ExtendedFileId: id },
            )
        };
        let descriptor = FILE_ID_DESCRIPTOR {
            dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: kind,
            Anonymous: id,
        };
        if !go() {
            return Err(Refused::Stopped);
        }
        // SAFETY: hint and descriptor live across the call. A valid result is a
        // new handle owned only by the returned File.
        unsafe {
            let handle = OpenFileById(
                hint.as_raw_handle(),
                &descriptor,
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                0,
            );
            Ok((handle != INVALID_HANDLE_VALUE).then(|| File::from_raw_handle(handle)))
        }
    }
}

/// One open file: a reader of it and, where Windows can identify it, its pin.
/// Both are the same object, whatever the path names a moment later.
pub(super) struct Target {
    pub(super) file: FileSource,
    pub(super) pin: Option<FileLocation>,
}

impl Target {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        Self::open_as(path, path)
    }

    /// Open what is at `at`, for a tab that calls it `path`.
    pub(super) fn open_as(at: &Path, path: &Path) -> io::Result<Self> {
        asks_the_disk();
        let open = File::open(at)?;
        let file = FileSource::from_file(open.try_clone()?)?;
        let pin = FileLocation::from_open(open, path).ok();
        Ok(Self { file, pin })
    }

    /// Tell `held` which folder Windows really opened. False if that one is
    /// being moved: drop this then.
    pub(super) fn settle(&self, held: &file_release::Held) -> bool {
        self.pin
            .as_ref()
            .is_none_or(|pin| held.settle(&pin.opened_at))
    }
}

fn link_count(file: &File) -> io::Result<u32> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the open file owns the handle and info is a live out-parameter.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks)
}

fn open_shared(path: &Path) -> io::Result<File> {
    asks_the_disk();
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            crate::i18n::text("location.theOriginalPathIsNotRegularFile"),
        ));
    }
    Ok(file)
}

fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut name = vec![0u16; 512];
    for _ in 0..2 {
        // SAFETY: both arguments remain live throughout the call and the
        // buffer exposes exactly name.len() writable UTF-16 units.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                name.as_mut_ptr(),
                name.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if count == 0 {
            return Err(io::Error::last_os_error());
        }
        if count < name.len() {
            let path = PathBuf::from(OsString::from_wide(&name[..count]));
            if path.is_absolute() {
                return Ok(path);
            }
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                crate::i18n::text("location.windowsReturnedAnInvalidFilePath"),
            ));
        }
        if count > MAX_PATH_UNITS {
            break;
        }
        // Windows reports the required capacity including the terminator.
        name.resize(count, 0);
    }
    Err(io::Error::new(
        ErrorKind::InvalidData,
        crate::i18n::text("location.thePathIsChangingOrQueryLimit"),
    ))
}

#[cfg(test)]
fn fixture_directory(label: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("texzi-{label}-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    directory
}

#[cfg(test)]
#[path = "file_location/shell_tests.rs"]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    #[test]
    fn exclusive_replacement_cannot_turn_a_backup_into_a_later_rename() {
        let root = fixture_directory("locked-replace");
        let original = root.join("original.md");
        let incoming = root.join("incoming.md");
        let backup = root.join("backup.md");
        fs::write(&original, b"baseline").unwrap();
        fs::write(&incoming, b"external").unwrap();
        let pin = FileLocation::pin(&original).unwrap();
        super::super::save_overlap_tests::replace_with_backup(&original, &incoming, &backup);
        let lock = File::options()
            .read(true)
            .share_mode(0)
            .open(&original)
            .unwrap();
        assert_eq!(
            pin.moved_path(&original).unwrap_err().raw_os_error(),
            Some(32)
        );
        drop(lock);
        fs::remove_file(&original).unwrap();
        assert_eq!(pin.moved_path(&original).unwrap(), None);
        assert_eq!(fs::read(&backup).unwrap(), b"baseline");
        drop(pin);
        fs::remove_file(backup).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_closed_location_lets_folders_move_and_still_finds_the_file() {
        let root = fixture_directory("closed-location");
        let folder = root.join("原目录");
        fs::create_dir(&folder).unwrap();
        let original = folder.join("稿 件.md");
        fs::write(&original, b"body").unwrap();
        let moved = root.join("新目录");
        let pin = FileLocation::pin(&original).unwrap();
        assert!(fs::rename(&folder, &moved).is_err());
        let closed = pin.remember(&original, 0);
        pin.close();
        let releases = file_release::Releases::default();
        let resolve = || {
            let held = releases.check(&original).unwrap();
            let found = closed.reopen(&held, &|| true).unwrap();
            found.map(|(path, _)| path)
        };
        assert_eq!(resolve(), Some(original.clone()));
        fs::rename(&folder, &moved).unwrap();
        assert_eq!(
            pin.moved_path(&original).unwrap_err().kind(),
            ErrorKind::NotConnected
        );
        let expected = moved.join("稿 件.md").canonicalize().unwrap();
        assert_eq!(resolve(), Some(expected.clone()));

        // A new file under the old name is not the one that was closed.
        fs::create_dir(&folder).unwrap();
        fs::write(&original, b"other").unwrap();
        assert_eq!(resolve(), None);
        fs::remove_file(&original).unwrap();
        assert_eq!(resolve(), Some(expected.clone()));

        // With a second name the ID cannot say which entry was closed.
        fs::hard_link(&expected, folder.join("另一名.md")).unwrap();
        assert_eq!(resolve(), None);
        fs::remove_file(folder.join("另一名.md")).unwrap();
        fs::remove_file(&expected).unwrap();
        assert_eq!(resolve(), None);
        assert!(!original.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_check_opens_nothing_more_once_it_is_stopped() {
        let root = fixture_directory("stopped-check");
        let folder = root.join("甲").join("乙").join("丙");
        fs::create_dir_all(&folder).unwrap();
        let original = folder.join("一.md");
        fs::write(&original, b"body").unwrap();
        let pin = FileLocation::pin(&original).unwrap();
        let closed = pin.remember(&original, 0);
        pin.close();
        // The file is elsewhere and its old folders are gone, so the search
        // tries one ancestor after another.
        let moved = root.join("一.md");
        fs::rename(&original, &moved).unwrap();
        fs::remove_dir_all(root.join("甲")).unwrap();
        let releases = file_release::Releases::default();
        let steps = |allowed: usize| {
            let held = releases.check(&original).unwrap();
            let asked = std::cell::Cell::new(0);
            let found = closed.reopen(&held, &|| {
                asked.set(asked.get() + 1);
                asked.get() <= allowed
            });
            (asked.get(), found)
        };
        let (total, found) = steps(usize::MAX);
        assert_eq!(found.unwrap().unwrap().0, moved.canonicalize().unwrap());
        assert!(total > 6, "every ancestor is asked about: {total}");
        for allowed in 0..total {
            let (asked, found) = steps(allowed);
            assert!(matches!(found, Err(Refused::Stopped)), "after {allowed}");
            assert_eq!(asked, allowed + 1, "the first refusal ends the check");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_into_a_moving_folder_is_not_followed() {
        let root = fixture_directory("moving-link").canonicalize().unwrap();
        let target = root.join("目标");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("一.md"), b"body").unwrap();
        let link = root.join("旧目录");
        let plain = |path: &Path| PathBuf::from(super::super::display_path(path));
        // A junction, as creating a symbolic link needs a privilege.
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([plain(&link), plain(&target)])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let releases = file_release::Releases::default();
        let volume = {
            let pin = FileLocation::pin(&target.join("一.md")).unwrap();
            pin.identity().volume()
        };
        let path = link.join("一.md");
        let now = std::time::Duration::ZERO;
        let held = releases.check(&path).unwrap();
        let moving = releases.claim(&target, volume, now).unwrap();
        assert!(matches!(
            approach(&path, &held, &|| true),
            Err(Refused::Occupied)
        ));
        drop(moving);
        let found = approach(&path, &held, &|| true).unwrap();
        assert!(same_path(&found, &target.join("一.md")), "{found:?}");
        // The ticket covers the real folder before anything there opens.
        assert!(releases.claim(&target, volume, now).is_none());
        drop(held);
        fs::remove_dir(link).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    fn plain(path: &Path) -> PathBuf {
        super::super::display_path(path).into()
    }

    /// Junctions, as creating a symbolic link needs a privilege.
    fn junctions(folder: &Path, links: impl Iterator<Item = (String, String)>) {
        use std::os::windows::process::CommandExt;
        let all: Vec<_> = links
            .map(|(link, target)| format!("mklink /J {link} \"{target}\""))
            .collect();
        let made = std::process::Command::new("cmd")
            .current_dir(plain(folder))
            .raw_arg(format!("/C \"{}\"", all.join("&&")))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[test]
    fn a_way_with_too_many_links_is_refused_and_not_returned() {
        let root = fixture_directory("endless-links").canonicalize().unwrap();
        fs::create_dir(root.join("l64")).unwrap();
        fs::write(root.join("l64").join("一.md"), b"body").unwrap();
        // l0 leads to l64 over 64 links, and a and b lead to each other.
        junctions(
            &root,
            (0..64)
                .map(|n| (format!("l{n}"), format!("l{}", n + 1)))
                .chain([("a".into(), "b".into()), ("b".into(), "a".into())]),
        );
        let releases = file_release::Releases::default();
        let held = releases.check(&root).unwrap();
        let end = |first: &str| approach(&root.join(first).join("一.md"), &held, &|| true);
        let found = end("l1").unwrap();
        assert!(same_path(&found, &root.join("l64").join("一.md")));
        for first in ["l0", "a"] {
            let found = end(first);
            assert!(matches!(found, Err(Refused::Unresolved(_))), "{found:?}");
        }
        drop(held);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_that_cannot_be_read_is_not_followed() {
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        const LX_SYMLINK: u32 = 0xA000_001D;
        let root = fixture_directory("foreign-link").canonicalize().unwrap();
        let link = root.join("外来链接");
        fs::write(&link, b"").unwrap();
        // The header of the tag and its data: a version, then the target.
        let target = b"\x02\0\0\0/tmp";
        let mut link_data = LX_SYMLINK.to_le_bytes().to_vec();
        link_data.extend((target.len() as u32).to_le_bytes());
        link_data.extend(target);
        let file = File::options()
            .write(true)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&link)
            .unwrap();
        let mut returned = 0;
        // SAFETY: the file and the buffer live across this synchronous call.
        let set = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                link_data.as_ptr().cast(),
                link_data.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(set, 0, "{}", io::Error::last_os_error());
        drop(file);
        assert!(fs::read_link(&link).is_err());
        let releases = file_release::Releases::default();
        let held = releases.check(&link).unwrap();
        let found = approach(&link, &held, &|| true);
        assert!(matches!(found, Err(Refused::Unresolved(_))), "{found:?}");
        drop(held);
        fs::remove_file(link).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_volume_mounted_in_a_folder_is_covered_as_a_whole() {
        let root = fixture_directory("mounted").canonicalize().unwrap();
        let target = root.join("稿件");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("一.md"), b"body").unwrap();
        let mut parts = plain(&target)
            .components()
            .map(|part| part.as_os_str().to_owned())
            .collect::<Vec<_>>()
            .into_iter();
        let drive = parts.next().unwrap();
        let below: PathBuf = parts.skip(1).collect();
        let asked = std::process::Command::new("mountvol")
            .arg(&drive)
            .arg("/L")
            .output()
            .unwrap();
        let volume = String::from_utf8_lossy(&asked.stdout).trim().to_owned();
        assert!(volume.starts_with(r"\\?\Volume{"), "{asked:?}");
        // Only into this fixture: a failed test must not leave a way to the
        // whole drive behind.
        let named = format!("{volume}{}", below.display());
        junctions(&root, [("mount".into(), named)].into_iter());
        let path = root.join("mount").join("一.md");
        let at = {
            let pin = FileLocation::pin(&target.join("一.md")).unwrap();
            pin.identity().volume()
        };
        let releases = file_release::Releases::default();
        let now = std::time::Duration::ZERO;
        let held = releases.check(&path).unwrap();
        let moving = releases.claim(&target, at, now).unwrap();
        // The two names of the folder have nothing in common.
        let found = approach(&path, &held, &|| true);
        assert!(matches!(found, Err(Refused::Occupied)), "{found:?}");
        drop(moving);
        let found = approach(&path, &held, &|| true).unwrap();
        assert_eq!(fs::read(&found).unwrap(), b"body");
        assert!(releases.claim(&target, at, now).is_none());
        drop(held);
        fs::remove_dir(root.join("mount")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsupported_wide_ids_fall_back_only_to_distinct_nonzero_legacy_ids() {
        let wide = FileIdentity::Wide {
            volume: 7,
            file: 256u128.to_le_bytes(),
        };
        let not_supported = || io::Error::from_raw_os_error(ERROR_INVALID_PARAMETER as i32);
        let legacy = FileIdentity::with_legacy(Err(not_supported()), || {
            FileIdentity::legacy_index(7, 0, 256)
        })
        .unwrap();
        assert_ne!(wide, legacy);
        assert_ne!(legacy, FileIdentity::legacy_index(7, 1, 256).unwrap());
        assert_ne!(legacy, FileIdentity::legacy_index(8, 0, 256).unwrap());
        assert!(FileIdentity::legacy_index(7, 0, 0).is_err());
        assert!(
            FileIdentity::with_legacy(Err(not_supported()), || {
                Err(FileIdentity::unavailable())
            })
            .is_err()
        );
        assert_eq!(
            FileIdentity::with_legacy(Ok(wide), || panic!("supported ID was replaced")).unwrap(),
            wide
        );
        for error in [
            io::Error::from(ErrorKind::PermissionDenied),
            FileIdentity::unavailable(),
        ] {
            assert!(
                FileIdentity::with_legacy(Err(error), || panic!("uncertain ID was reused"))
                    .is_err()
            );
        }
    }

    #[test]
    fn alternate_spellings_share_one_entry_but_hard_links_have_independent_save_targets() {
        let root = fixture_directory("硬链接");
        let first_path = root.join("原稿.md");
        let other_path = root.join("硬链接.md");
        let first_bytes = b"author\r\nbytes";
        fs::write(&first_path, first_bytes).unwrap();
        fs::hard_link(&first_path, &other_path).unwrap();
        let first = FileLocation::pin(&first_path).unwrap();
        let alias = FileLocation::pin(&first_path.canonicalize().unwrap()).unwrap();
        let other = FileLocation::pin(&other_path).unwrap();
        assert!(first.same_directory_entry(&alias));
        assert_eq!(first.identity, other.identity);
        assert!(!first.same_directory_entry(&other));
        assert_eq!(first.moved_path(&first_path).unwrap(), None);

        texzi_document::files::save::write(&first_path, b"first edit\r\n", Some(first_bytes))
            .unwrap();
        assert_eq!(fs::read(&first_path).unwrap(), b"first edit\r\n");
        assert_eq!(fs::read(&other_path).unwrap(), first_bytes);
        texzi_document::files::save::write(&other_path, b"other edit\n", Some(first_bytes))
            .unwrap();
        assert_eq!(fs::read(&other_path).unwrap(), b"other edit\n");
        assert_eq!(fs::read(&first_path).unwrap(), b"first edit\r\n");
        drop((first, alias, other));
        fs::remove_file(first_path).unwrap();
        fs::remove_file(other_path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn unicode_rename_follows_only_when_original_name_is_vacant() {
        let epoch = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("texzi-文件观察-{}-{epoch}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let original = root.join("原稿 空格.md");
        let moved = root.join("改名 后.md");
        fs::write(&original, "原稿字节").unwrap();
        let opened = FileLocation::pin(&original).unwrap();
        assert_eq!(opened.moved_path(&original).unwrap(), None);
        assert_eq!(
            opened
                .moved_path(&original.canonicalize().unwrap())
                .unwrap(),
            None
        );

        fs::rename(&original, &moved).unwrap();
        fs::write(&original, "另外一个文件").unwrap();
        assert_eq!(opened.moved_path(&original).unwrap(), None);
        assert_eq!(fs::read(&original).unwrap(), "另外一个文件".as_bytes());
        fs::remove_file(&original).unwrap();
        assert_eq!(opened.moved_path(&original).unwrap(), None);
        fs::rename(&moved, &original).unwrap();
        let opened = FileLocation::pin(&original).unwrap();
        fs::rename(&original, &moved).unwrap();
        let resolved = opened.moved_path(&original).unwrap().unwrap();
        assert_eq!(resolved, moved.canonicalize().unwrap());
        assert_eq!(fs::read(&resolved).unwrap(), "原稿字节".as_bytes());
        assert_eq!(opened.moved_path(&resolved).unwrap(), None);
        fs::rename(&moved, &original).unwrap();
        assert_eq!(
            opened.moved_path(&resolved).unwrap(),
            Some(original.canonicalize().unwrap())
        );
        assert_eq!(opened.moved_path(&original).unwrap(), None);
        drop(opened);
        fs::remove_file(original).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
