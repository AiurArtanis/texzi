//! Windows file writes for the editor.
mod checked;
use super::paged::FileSource;
pub use checked::PostReplaceConflict;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::ERROR_UNABLE_TO_MOVE_REPLACEMENT_2,
    Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW, ReplaceFileW},
};

#[derive(Clone, Copy)]
enum Commit<'a> {
    Create,
    Replace,
    ReplacePinned {
        previous: &'a FileSource,
        canonical_target: Option<&'a Path>,
    },
}

/// The existing original behind two proven Windows spellings of one path.
pub struct OriginalSaveAlias {
    canonical: PathBuf,
    previous: FileSource,
}

/// The ordinary destination shown in an explicit Save As overwrite confirmation.
pub struct ExistingSaveTarget {
    canonical: PathBuf,
    previous: FileSource,
}

impl ExistingSaveTarget {
    pub fn pin(path: &Path) -> io::Result<Option<Self>> {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.file_type().is_file() {
            return Err(io::Error::other("只能覆盖普通文件。"));
        }
        let target = Self {
            canonical: path.canonicalize()?,
            previous: FileSource::open_for_writeback(path)?,
        };
        target.verify(path)?;
        Ok(Some(target))
    }

    fn verify(&self, path: &Path) -> io::Result<()> {
        if !path.symlink_metadata()?.file_type().is_file() || path.canonicalize()? != self.canonical
        {
            return Err(io::Error::other("保存目标已经改变，请重新选择并确认覆盖。"));
        }
        self.previous.verify_path(path)
    }

    pub fn write(&self, selected: &Path, bytes: &[u8]) -> io::Result<()> {
        let commit = Commit::ReplacePinned {
            previous: &self.previous,
            canonical_target: Some(&self.canonical),
        };
        write_validated(&self.canonical, bytes, commit, |target| {
            self.verify(selected)?;
            self.verify(target)
        })
    }
}

impl OriginalSaveAlias {
    pub fn pin(original: &Path, selected: &Path) -> io::Result<Self> {
        let canonical = original.canonicalize()?;
        let previous = FileSource::open_for_writeback(original)?;
        let alias = Self {
            canonical,
            previous,
        };
        alias.verify(original)?;
        alias.verify(selected)?;
        Ok(alias)
    }

    fn verify(&self, path: &Path) -> io::Result<()> {
        if path.canonicalize()? != self.canonical {
            return Err(alias_changed());
        }
        self.previous.verify_path(path)
    }
}

/// When replacing an open document, expected holds its last on-disk bytes.
pub fn write(path: &Path, bytes: &[u8], expected: Option<&[u8]>) -> io::Result<()> {
    let commit = if expected.is_some() {
        Commit::Replace
    } else {
        Commit::Create
    };
    write_validated(path, bytes, commit, |target| {
        if let Some(expected) = expected
            && fs::read(target)? != expected
        {
            return Err(io::Error::other(
                "磁盘文件已被修改，请另存为以保留两份内容。",
            ));
        }
        Ok(())
    })
}

/// Replace only the original file pinned when the picker returned this spelling.
pub fn write_original_alias(
    path: &Path,
    bytes: &[u8],
    expected: &[u8],
    alias: &OriginalSaveAlias,
) -> io::Result<()> {
    let commit = Commit::ReplacePinned {
        previous: &alias.previous,
        canonical_target: Some(&alias.canonical),
    };
    write_validated(path, bytes, commit, |target| {
        // Read the pinned file, so a transient pathname occupant cannot pass
        // the original-byte check on behalf of another file.
        if alias.previous.len != expected.len() as u64
            || !contents_match(&alias.previous, expected)?
        {
            return Err(io::Error::other(
                "磁盘文件已被修改，请另存为以保留两份内容。",
            ));
        }
        alias.verify(path)?;
        alias.verify(target)
    })
}

/// CLI transforms pin the input and any pre-existing output before scanning.
/// Recheck both paths after flushing the temporary file, immediately before commit.
/// An initially missing destination always uses the no-overwrite move.
pub fn write_from(
    target: &Path,
    bytes: &[u8],
    previous_target: Option<&FileSource>,
    source_path: &Path,
    source: &FileSource,
    original: &[u8],
) -> io::Result<()> {
    let commit = previous_target.map_or(Commit::Create, |previous| Commit::ReplacePinned {
        previous,
        canonical_target: None,
    });
    write_validated(target, bytes, commit, |target| {
        source.verify_path(source_path)?;
        if source.len != original.len() as u64 {
            return Err(io::Error::other("输入文件字节数已变更"));
        }
        if !contents_match(source, original)? {
            return Err(io::Error::other("输入文件已被修改，请重新运行"));
        }
        source.verify_path(source_path)?;
        if let Some(previous) = previous_target {
            previous.verify_path(target)?;
        }
        Ok(())
    })
}

fn contents_match(source: &FileSource, expected: &[u8]) -> io::Result<bool> {
    let mut block = vec![0; super::IMPORT_CHUNK];
    for (i, expected) in expected.chunks(block.len()).enumerate() {
        let len = expected.len();
        source.read_at((i * block.len()) as u64, &mut block[..len])?;
        if &block[..len] != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

fn alias_changed() -> io::Error {
    io::Error::other("选择的路径已不再指向原文件，请重新选择保存位置。")
}

fn write_validated(
    path: &Path,
    bytes: &[u8],
    commit: Commit<'_>,
    validate: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "缺少文件名"))?;
    if name.encode_wide().any(|unit| unit == 0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "文件名含空字符",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "缺少目标目录"))?
        .canonicalize()?;
    let target = parent.join(name);
    if let Commit::ReplacePinned {
        canonical_target: Some(canonical),
        ..
    } = commit
        && target != canonical
    {
        return Err(alias_changed());
    }
    let (mut temp, mut file) = create_temp(&parent)?;
    let write = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    write?;
    if !matches!(commit, Commit::Create) && fs::metadata(&target)?.permissions().readonly() {
        return Err(io::Error::from_raw_os_error(5));
    }
    let checked = match commit {
        Commit::ReplacePinned { previous, .. } => {
            Some((checked::Staged::pin(&temp.path, bytes)?, previous))
        }
        _ => None,
    };
    validate(&target)?;
    if matches!(commit, Commit::Create) {
        return move_file(&temp.path, &target);
    }
    let backup = replace_with_backup(&target, &temp.path)?;
    if let Some((staged, previous)) = checked {
        // The kernel consumed this name. Recovery can take time; an unrelated
        // file subsequently created here must not be unlinked by the drop guard.
        temp.cleanup = false;
        return staged.confirm(&target, &backup, previous);
    }
    if let Err(error) = fs::remove_file(&backup) {
        eprintln!("无法删除保存备份 {}: {error}", backup.display());
    }
    Ok(())
}

fn create_temp(parent: &Path) -> io::Result<(TempPath, File)> {
    loop {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let nonce = u128::from_ne_bytes(random);
        let path = parent.join(format!(".texzi-{nonce:032x}.tmp"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                return Ok((
                    TempPath {
                        path,
                        cleanup: true,
                    },
                    file,
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

struct TempPath {
    path: PathBuf,
    cleanup: bool,
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    let from = wide(from);
    let to = wide(to);
    // SAFETY: Both paths are NUL-terminated and remain alive for the call.
    let result = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn replace_with_backup(target: &Path, temp: &Path) -> io::Result<PathBuf> {
    // ReplaceFileW can return 1177 after moving the original to the backup name.
    let mut backup_name = OsString::from(temp.as_os_str());
    backup_name.push(".bak");
    let backup = PathBuf::from(backup_name);
    if backup.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "临时备份名已被占用",
        ));
    }
    let target_wide = wide(target);
    let temp_wide = wide(temp);
    let backup_wide = wide(&backup);
    // SAFETY: All paths are NUL-terminated and the two reserved pointers are null.
    let result = unsafe {
        ReplaceFileW(
            target_wide.as_ptr(),
            temp_wide.as_ptr(),
            backup_wide.as_ptr(),
            0,
            null_mut(),
            null_mut(),
        )
    };
    if result != 0 {
        return Ok(backup);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_UNABLE_TO_MOVE_REPLACEMENT_2 as i32)
        && let Err(restore) = move_file(&backup, target)
    {
        return Err(io::Error::other(format!(
            "{error}\n恢复原路径失败：{restore}\n原文件保留在 {}",
            backup.display()
        )));
    }
    Err(error)
}
