//! Validate ordinary local directory components on every read, then release the
//! file. An open picture would block a rename of the note's folder long after
//! its tab closed. The platform receives bounded bytes, never a path to reopen.
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
};
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
type Warm = Arc<Mutex<VecDeque<Arc<str>>>>;
pub(crate) struct Picture {
    parent: PathBuf,
    relative: PathBuf,
    shown: Mutex<Option<Weak<str>>>,
    warm: Warm,
    svg: bool,
    #[cfg(test)]
    reads: std::sync::atomic::AtomicUsize,
}
fn directory(path: &Path) -> Option<File> {
    let f = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let m = f.metadata().ok()?;
    (m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).then_some(f)
}
fn checked_file(parent: &Path, relative: &Path) -> Option<File> {
    // A DOS drive letter can also refer to a mapped network drive.
    let Some(Component::Prefix(prefix)) = parent.components().next() else {
        return None;
    };
    let (std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter)) = prefix.kind()
    else {
        return None;
    };
    let drive = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // SAFETY: drive is a valid, nul-terminated UTF-16 drive root.
    let kind = unsafe { GetDriveTypeW(drive.as_ptr()) };
    // Win32 DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_CDROM, DRIVE_RAMDISK.
    if !matches!(kind, 2 | 3 | 5 | 6) {
        return None;
    }
    // An ancestor remains pinned against rename during the remaining opens.
    let mut pins = Vec::new();
    let mut current = PathBuf::new();
    for c in parent.components() {
        current.push(c.as_os_str());
        if matches!(c, Component::Normal(_) | Component::RootDir) {
            pins.push(directory(&current)?);
        }
    }
    let mut components = relative.components().peekable();
    while let Some(c) = components.next() {
        match c {
            Component::CurDir => continue,
            Component::Normal(name) => current.push(name),
            _ => return None,
        }
        if components.peek().is_some() {
            pins.push(directory(&current)?);
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&current)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(1..=MAX_IMAGE_BYTES).contains(&meta.len())
    {
        return None;
    }
    Some(file)
}
impl Picture {
    pub(super) fn open(parent: &Path, relative: &Path, warm: Warm) -> Option<Self> {
        checked_file(parent, relative)?;
        Some(Self {
            parent: parent.to_owned(),
            relative: relative.to_owned(),
            shown: Mutex::new(None),
            warm,
            svg: super::picture_mime(relative) == Some("image/svg+xml"),
            #[cfg(test)]
            reads: Default::default(),
        })
    }
    pub(crate) fn load(&self) -> Option<Arc<str>> {
        let mut shown = self.shown.lock().ok()?;
        if let Some(source) = shown.as_ref().and_then(Weak::upgrade) {
            return Some(source);
        }
        #[cfg(test)]
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut bytes = Vec::new();
        checked_file(&self.parent, &self.relative)?
            .take(MAX_IMAGE_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return None;
        }
        let (mime, (w, h)) = if self.svg {
            if !nsh_core::svg::sniff(&bytes) {
                return None;
            }
            let size = nsh_core::svg::reported_size(nsh_core::svg::size(&bytes).ok()?);
            ("image/svg+xml", (size.width.0 as u32, size.height.0 as u32))
        } else {
            (
                nsh_core::platform::clipboard::image_mime(&bytes)?,
                nsh_core::platform::clipboard::image_size(&bytes)?,
            )
        };
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 32 * 1024 * 1024 {
            return None;
        }
        if !matches!(
            mime,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" | "image/svg+xml"
        ) {
            return None;
        }
        let source: Arc<str> = nsh_core::platform::clipboard::data_uri(mime, &bytes).into();
        *shown = Some(Arc::downgrade(&source));
        let mut warm = self.warm.lock().ok()?;
        warm.push_back(source.clone());
        if warm.len() > 4 {
            warm.pop_front();
        }
        Some(source)
    }
    #[cfg(test)]
    pub(crate) fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::Relaxed)
    }
}
