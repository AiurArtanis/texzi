use super::save::SaveFileIdentity;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const ROOT: &str = "shared-saves-v1";
const MARKER_VERSION: &[u8] = b"TEXZI_SHARED_SAVE_V1\0";
const MAX_PATH_UNITS: usize = 32_767;
const LOCK_WAIT: Duration = Duration::from_millis(250);

pub(super) fn ordinary(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, reason)
}

pub(super) fn canonical_target(path: &Path) -> io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    if !canonical.is_absolute() {
        return Err(invalid("无法核对共享文件的规范位置。"));
    }
    Ok(canonical)
}

pub(super) fn checked_directory(path: &Path) -> io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !ordinary(&metadata) {
        return Err(invalid("共享保存目录不是普通目录。"));
    }
    path.canonicalize()
}

pub(super) fn profile_directory(
    parent: &Path,
    leaf: &str,
    create: bool,
) -> io::Result<Option<PathBuf>> {
    // Both callers pass a canonical parent and one fixed ASCII child.
    // Never create first and only then discover a nested or absolute path.
    if !parent.is_absolute() || Path::new(leaf).file_name() != Some(std::ffi::OsStr::new(leaf)) {
        return Err(invalid("共享保存目录不在当前用户配置中。"));
    }
    let path = parent.join(leaf);
    if create {
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let exact = match checked_directory(&path) {
        Ok(exact) => exact,
        Err(error) if !create && error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if exact.as_os_str() != path.as_os_str() {
        // Windows may return the stored spelling (e.g. Texzi). A spelling
        // match alone cannot identify a directory on a case-sensitive volume.
        if exact.parent().map(Path::as_os_str) != Some(parent.as_os_str())
            || !exact
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(std::ffi::OsStr::new(leaf)))
        {
            return Err(invalid("共享保存目录不在当前用户配置中。"));
        }
        let requested = super::shared_draft::pin_directory(&path)?;
        let resolved = super::shared_draft::pin_directory(&exact)?;
        if SaveFileIdentity::of(&requested)? != SaveFileIdentity::of(&resolved)? {
            return Err(invalid("共享保存目录不在当前用户配置中。"));
        }
    }
    Ok(Some(exact))
}

pub(super) fn profile() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_PROFILE.with(|profile| profile.borrow().clone());

    #[cfg(not(test))]
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_PROFILE: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

struct Slot {
    directory: PathBuf,
    key: String,
    record: Vec<u8>,
}

impl Slot {
    fn locate(profile: &Path, canonical: &Path, create: bool) -> io::Result<Option<Self>> {
        if !profile.is_absolute() || !canonical.is_absolute() {
            return Err(invalid("共享保存要求绝对的规范路径。"));
        }
        if !create && let Err(error) = fs::symlink_metadata(profile.join("texzi").join(ROOT)) {
            if error.kind() == ErrorKind::NotFound {
                return Ok(None);
            }
            return Err(error);
        }
        let profile = checked_directory(profile)?;
        let Some(texzi) = profile_directory(&profile, "texzi", create)? else {
            return Ok(None);
        };
        let Some(directory) = profile_directory(&texzi, ROOT, create)? else {
            return Ok(None);
        };
        let path_units = canonical.as_os_str().encode_wide();
        let mut record = MARKER_VERSION.to_vec();
        record.extend(path_units.flat_map(u16::to_le_bytes));
        if record.len() > MARKER_VERSION.len() + 2 * MAX_PATH_UNITS {
            return Err(invalid("共享文件路径超出支持长度。"));
        }

        let key = format!("{:x}", Sha256::digest(&record));
        Ok(Some(Self {
            directory,
            key,
            record,
        }))
    }

    fn path(&self, extension: &str) -> PathBuf {
        self.directory.join(format!("{}.{extension}", self.key))
    }

    fn active(&self) -> io::Result<bool> {
        let file = match File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path("active"))
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let meta = file.metadata()?;
        if !meta.is_file() || !ordinary(&meta) || meta.len() != self.record.len() as u64 {
            return Err(invalid("共享保存标记无效，已保留草稿。请另存为。"));
        }
        let mut record = Vec::with_capacity(self.record.len());
        file.take(meta.len() + 1).read_to_end(&mut record)?;
        if record != self.record {
            return Err(invalid(
                "共享保存标记与文件路径不符，已保留草稿。请另存为。",
            ));
        }
        Ok(true)
    }

    fn lock(&self, create: bool) -> io::Result<Option<File>> {
        let file = match File::options()
            .read(true)
            .write(true)
            .create(create)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path("lock"))
        {
            Ok(file) => file,
            Err(error) if !create && error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() || !ordinary(&metadata) || metadata.len() != 0 {
            return Err(invalid("共享保存锁无效，已保留草稿。请另存为。"));
        }
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        ErrorKind::WouldBlock,
                        "另一窗口正在保存同一文件，请稍后重试。",
                    ));
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    fn publish(&self) -> io::Result<()> {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let staging = self.path(&format!("{}.{}.pending", std::process::id(), suffix));
        let mut writer = File::options()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&staging)?;
        let written = writer
            .write_all(&self.record)
            .and_then(|()| writer.sync_all());
        drop(writer);

        let result = written.and_then(|()| {
            let from: Vec<u16> = staging.as_os_str().encode_wide().chain([0]).collect();
            let to: Vec<u16> = self
                .path("active")
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect();
            // SAFETY: both encodings are NUL-terminated paths and live across the call.
            // Same-directory publication permits neither replacement nor copying.
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
        if result.is_err() {
            let _ = fs::remove_file(staging);
        }
        result
    }
}

pub(super) fn active(profile: Option<&Path>, canonical: &Path) -> io::Result<bool> {
    let Some(profile) = profile else {
        return Ok(false);
    };
    match Slot::locate(profile, canonical, false)? {
        Some(slot) => slot.active(),
        None => Ok(false),
    }
}

pub(super) struct SaveLock {
    active: bool,
    _file: File,
    slot: Slot,
}

impl SaveLock {
    pub(super) fn active(&self) -> bool {
        self.active
    }

    pub(super) fn publish(&self) -> io::Result<()> {
        if !self.active {
            self.slot.publish()?;
        }
        Ok(())
    }
}

pub(super) fn lock_for_save(profile: &Path, canonical: &Path) -> io::Result<SaveLock> {
    let slot =
        Slot::locate(profile, canonical, true)?.ok_or_else(|| invalid("无法建立共享保存目录。"))?;
    // Ordinary replacements and activation both serialize on this lock. The
    // marker is only a decision about which validation to use once it is held.
    let file = match slot.lock(false)? {
        Some(file) => file,
        None => slot
            .lock(!slot.active()?)?
            .ok_or_else(|| invalid("共享保存标记缺少对应的锁。"))?,
    };
    let active = slot.active()?;
    Ok(SaveLock {
        active,
        _file: file,
        slot,
    })
}

pub(super) fn activate(
    profile: Option<&Path>,
    canonical: &Path,
    identity: SaveFileIdentity,
    baseline: &[u8],
) -> io::Result<()> {
    let profile = profile.ok_or_else(|| invalid("无法定位当前用户配置，尚未启用共享保存。"))?;
    let slot =
        Slot::locate(profile, canonical, true)?.ok_or_else(|| invalid("无法建立共享保存目录。"))?;
    let _lock = slot
        .lock(true)?
        .ok_or_else(|| invalid("无法建立共享保存锁。"))?;
    if canonical_target(canonical)?.as_os_str() != canonical.as_os_str() {
        return Err(invalid("共享保存要求使用文件的原规范位置。"));
    }
    let mut original = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(canonical)?;
    let meta = original.metadata()?;
    if !meta.is_file()
        || !ordinary(&meta)
        || meta.len() != baseline.len() as u64
        || SaveFileIdentity::of(&original)? != identity
    {
        return Err(invalid("共享文件的身份或内容已经改变。已保留草稿。"));
    }
    let mut buffer = [0; 16 * 1024];
    for part in baseline.chunks(buffer.len()) {
        let chunk = &mut buffer[..part.len()];
        original.read_exact(chunk)?;
        if chunk != part {
            return Err(invalid("共享文件的身份或内容已经改变。已保留草稿。"));
        }
    }
    if !slot.active()? {
        slot.publish()?;
    }
    Ok(())
}
