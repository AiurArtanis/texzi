//! Windows file operations. The clipboard contains a pinned identity, never a
//! pathname parsed from editor text. Moves never fall back to copy + delete.
use super::*;
use file_location::{FileIdentity, Volume};
use std::{
    fs::{self, File},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileRenameInfo, SetFileInformationByHandle,
};

fn invalid() -> io::Error {
    io::Error::other(crate::i18n::text("files.changed"))
}
pub(super) fn valid(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(*p).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}
fn handle(path: &Path, dir: bool, access: u32, share: u32) -> io::Result<File> {
    file_location::asks_the_disk();
    let f = File::options()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = f.metadata()?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || meta.is_dir() != dir {
        return Err(invalid());
    }
    Ok(f)
}
const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub folder: bool,
    id: FileIdentity,
    // Shared-delete witness prevents an id being recycled while an inline
    // prompt or pending menu still names this object.
    _witness: Option<Arc<File>>,
}
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.folder == other.folder && self.path == other.path
    }
}
impl Eq for Entry {}
impl Entry {
    pub fn capture(path: &Path, folder: bool) -> io::Result<Self> {
        Self::capture_in(&Look::unlimited(), path, folder)
    }
    pub fn capture_in(look: &Look, path: &Path, folder: bool) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(invalid());
        }
        look.enter(path)?;
        let f = handle(
            path,
            folder,
            FILE_READ_ATTRIBUTES,
            SHARE | FILE_SHARE_DELETE,
        )?;
        look.go()?;
        let canonical = path.canonicalize()?;
        if !save_status::same_path(&canonical, path)
            && !display_path(&canonical).eq_ignore_ascii_case(&display_path(path))
        {
            return Err(invalid());
        }
        look.go()?;
        Ok(Self {
            path: canonical,
            folder,
            id: FileIdentity::of(&f)?,
            _witness: Some(Arc::new(f)),
        })
    }
    pub fn volume(&self) -> Volume {
        self.id.volume()
    }
    /// Keep the object's name and identity but not its handle. A clipboard entry
    /// can outlive every tab, and an open child blocks a rename of its folders.
    /// Every use still compares the identity through hold.
    pub fn unpinned(self) -> Self {
        Self {
            _witness: None,
            ..self
        }
    }
    fn hold(&self, access: u32) -> io::Result<File> {
        let f = handle(&self.path, self.folder, access, SHARE)?;
        if FileIdentity::of(&f)? != self.id || self.path.canonicalize()? != self.path {
            return Err(invalid());
        }
        Ok(f)
    }
    pub fn matches(&self, path: &Path) -> bool {
        self.matches_in(&Look::unlimited(), path)
    }
    pub fn matches_in(&self, look: &Look, path: &Path) -> bool {
        Self::capture_in(look, path, self.folder)
            .as_ref()
            .is_ok_and(|e| e == self)
    }
    pub fn check_tree(&self) -> io::Result<()> {
        self.check_descendants(0)
    }
    fn check_descendants(&self, depth: usize) -> io::Result<()> {
        if depth > 128 {
            return Err(invalid());
        }
        let _pin = self.hold(FILE_READ_ATTRIBUTES)?;
        if self.folder {
            for item in fs::read_dir(&self.path)? {
                let item = item?;
                Self::capture(&item.path(), item.file_type()?.is_dir())?
                    .check_descendants(depth + 1)?;
            }
        }
        Ok(())
    }
    pub fn ensure_destination(&self, parent: &Entry) -> io::Result<()> {
        if !parent.folder || within(&Look::unlimited(), &parent.path, self).is_some() {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn create_directory(&self, name: &str) -> io::Result<()> {
        if !self.folder || !valid(name) {
            return Err(invalid());
        }
        let _parent = self.hold(FILE_READ_ATTRIBUTES)?;
        fs::create_dir(self.path.join(name))
    }
    pub fn transfer(&self, parent: &Entry, name: &str, moving: bool) -> io::Result<PathBuf> {
        self.ensure_destination(parent)?;
        if !valid(name) {
            return Err(invalid());
        }
        let _parent = parent.hold(FILE_READ_ATTRIBUTES)?;
        let target = parent.path.join(name);
        // FileRenameInfo accepts a rename onto the same entry as a no-op,
        // even with ReplaceIfExists=false. Reject it (and existing aliases)
        // explicitly; the final operation still enforces exclusive creation.
        match fs::symlink_metadata(&target) {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.check_tree()?;
        if moving {
            let file = self.hold(DELETE | FILE_READ_ATTRIBUTES)?;
            rename_exclusive(&file, &target)?;
        } else {
            self.copy_to(&target, 0)?;
        }
        Ok(target)
    }
    fn copy_to(&self, target: &Path, depth: usize) -> io::Result<()> {
        if depth > 128 {
            return Err(invalid());
        }
        if self.folder {
            let _source = self.hold(FILE_READ_ATTRIBUTES)?;
            fs::create_dir(target)?;
            let _dest = handle(target, true, FILE_READ_ATTRIBUTES, SHARE)?;
            for child in fs::read_dir(&self.path)? {
                let child = child?;
                Self::capture(&child.path(), child.file_type()?.is_dir())?
                    .copy_to(&target.join(child.file_name()), depth + 1)?;
            }
        } else {
            let mut src = self.hold(0x80000000)?;
            let mut out = File::options()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(target)?;
            io::copy(&mut src, &mut out)?;
            out.sync_all()?;
        }
        Ok(())
    }
}
fn rename_exclusive(file: &File, target: &Path) -> io::Result<()> {
    let name: Vec<_> = target.as_os_str().encode_wide().collect();
    let size = size_of::<FILE_RENAME_INFO>() + name.len() * 2;
    let mut info = vec![0u64; size.div_ceil(8)];
    let ptr = info.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: zeroed, aligned storage includes room for the trailing UTF-16
    // name. RootDirectory stays null and ReplaceIfExists stays false.
    let ok = unsafe {
        (*ptr).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            std::ptr::addr_of_mut!((*ptr).FileName).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            ptr.cast(),
            size as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfer_retains_source_on_conflict_and_rejects_replacement_and_descendants() {
        let root = std::env::temp_dir().join(format!(
            "texzi-transfer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        // Open the workspace at its canonical root, as the tree does. The
        // host's TEMP can have DOS aliases or redirected parents outside it.
        // Keep child paths untouched so Entry checks them before resolution.
        let raw = root;
        let root = raw.canonicalize().unwrap();
        let equivalent = save_status::same_path(&root, &raw)
            || display_path(&root).eq_ignore_ascii_case(&display_path(&raw));
        let tilde = raw.as_os_str().as_encoded_bytes().contains(&b'~');
        let reparse_parent = raw
            .ancestors()
            .skip(1)
            .try_fold(false, |found, p| {
                fs::symlink_metadata(p)
                    .map(|m| found || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
            })
            .ok();
        // Emit classifications even on a passing CI run, never the host path.
        use std::io::Write as _;
        let _ = writeln!(
            io::stderr().lock(),
            "transfer root: equivalent={equivalent} tilde={tilde} reparse_parent={reparse_parent:?} raw_capture={}",
            Entry::capture(&raw, true).is_ok()
        );
        let old = root.join("original");
        let child = old.join("child");
        fs::create_dir_all(&child).unwrap();
        fs::write(old.join("draft.md"), b"untouched").unwrap();
        let src = Entry::capture(&old, true).unwrap();
        let base = Entry::capture(&root, true).unwrap();
        for moving in [true, false] {
            assert!(
                src.transfer(&Entry::capture(&child, true).unwrap(), "sub", moving)
                    .is_err()
            );
            assert!(src.transfer(&base, "original", moving).is_err());
        }
        let other = root.join("neighbor");
        fs::create_dir(&other).unwrap();
        fs::create_dir(other.join("original")).unwrap();
        assert!(!src.matches(&other.join("original")));
        assert!(within(&Look::unlimited(), &other.join("original/child"), &src).is_none());
        for moving in [true, false] {
            assert!(
                src.transfer(&Entry::capture(&other, true).unwrap(), "original", moving)
                    .is_err()
            );
            assert_eq!(fs::read(old.join("draft.md")).unwrap(), b"untouched");
            assert_eq!(fs::read_dir(other.join("original")).unwrap().count(), 0);
        }
        let copy = src.transfer(&base, "copy", false).unwrap();
        assert!(copy.join("child").is_dir());
        assert!(src.transfer(&base, "copy", true).is_err());
        let moved = src.transfer(&base, "moved", true).unwrap();
        fs::create_dir(&old).unwrap();
        assert!(src.transfer(&base, "wrong", true).is_err());
        assert_eq!(fs::read(moved.join("draft.md")).unwrap(), b"untouched");
        assert_eq!(fs::read(copy.join("draft.md")).unwrap(), b"untouched");
        for bad in ["", "..", "../escape", "x:y", "AUX.txt", "COM1", "x."] {
            assert!(base.create_directory(bad).is_err())
        }
        let selected = Entry::capture(&moved.join("draft.md"), false).unwrap();
        let occupied = Entry::capture(&copy, true).unwrap();
        for moving in [true, false] {
            assert!(selected.transfer(&occupied, "draft.md", moving).is_err());
            assert_eq!(fs::read(copy.join("draft.md")).unwrap(), b"untouched");
        }
        let leaf = selected.transfer(&occupied, "new.md", false).unwrap();
        assert_eq!(fs::read(leaf).unwrap(), b"untouched");
        let alias = PathBuf::from(display_path(&moved).to_ascii_uppercase());
        let current = Entry::capture(&moved, true).unwrap();
        if alias.try_exists().unwrap_or(false) {
            assert_eq!(
                within(&Look::unlimited(), &alias.join("draft.md"), &current),
                Some(PathBuf::from("draft.md"))
            );
        }
        assert!(
            within(
                &Look::unlimited(),
                &moved.with_file_name("moved-more").join("draft.md"),
                &current
            )
            .is_none()
        );
        let pinned = file_location::FileLocation::pin(&selected.path).unwrap();
        fs::rename(&selected.path, moved.join("original.md")).unwrap();
        fs::write(&selected.path, b"replacement").unwrap();
        assert!(!pinned.still_identifies(&selected.path));
        assert!(!selected.matches(&selected.path));
        assert!(selected.transfer(&base, "forbidden", true).is_err());
        assert_eq!(fs::read(&selected.path).unwrap(), b"replacement");
        drop((src, base, selected, occupied, current, pinned));
        fs::remove_dir_all(root).unwrap();
    }
}
