//! Windows file writes for the editor.
mod checked;
use super::paged::FileSource;
pub use checked::PostReplaceConflict;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx,
        MOVEFILE_WRITE_THROUGH, MoveFileExW, ReOpenFile, ReplaceFileW,
    },
};

/// The Windows volume and 128-bit file ID of a specific on-disk version.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SaveFileIdentity {
    pub volume: u64,
    pub file: [u8; 16],
}

impl SaveFileIdentity {
    pub fn of(file: &File) -> io::Result<Self> {
        let mut identity = FILE_ID_INFO::default();
        // SAFETY: the file owns this handle and the output has the exact FileIdInfo size.
        let read = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                std::ptr::from_mut(&mut identity).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        let file = identity.FileId.Identifier;
        if file == [0; 16] {
            return Err(io::Error::other("无法核对保存文件的标识。"));
        }
        Ok(Self {
            volume: identity.VolumeSerialNumber,
            file,
        })
    }
}

#[derive(Clone, Copy)]
enum Previous<'a> {
    Source(&'a FileSource),
    Exact(SaveFileIdentity),
}

impl Previous<'_> {
    fn matches(self, file: &File) -> io::Result<bool> {
        match self {
            Self::Source(source) => source.matches_handle(file),
            Self::Exact(expected) => {
                SaveFileIdentity::of(file).map(|identity| identity == expected)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Commit<'a> {
    Create,
    Replace,
    ReplacePinned {
        previous: Previous<'a>,
        canonical_target: Option<&'a Path>,
    },
}

/// The existing original behind two proven Windows spellings of one path.
pub struct OriginalSaveAlias {
    canonical: PathBuf,
    previous: FileSource,
}

/// A pinned existing destination for a confirmed overwrite or a guarded save.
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
        self.write_confirmed(selected, bytes, false, Previous::Source(&self.previous))
            .map(|_| ())
    }

    /// Perform the confirmed overwrite and optionally identify the published file.
    pub fn write_with_identity(
        &self,
        selected: &Path,
        bytes: &[u8],
    ) -> io::Result<Option<SaveFileIdentity>> {
        self.write_confirmed(selected, bytes, true, Previous::Source(&self.previous))
    }

    /// Replace a confirmed shared destination that belongs to another document.
    pub fn write_distinct_with_identity(
        &self,
        selected: &Path,
        bytes: &[u8],
        original: Option<SaveFileIdentity>,
    ) -> io::Result<SaveFileIdentity> {
        let identity = self.previous.save_identity()?;
        if original == Some(identity) {
            return Err(io::Error::other("覆盖目标仍是原文件。已保留草稿。"));
        }
        self.write_confirmed(selected, bytes, false, Previous::Exact(identity))?
            .ok_or_else(|| io::Error::other("无法确认保存后的共享文件标识。"))
    }

    fn write_confirmed(
        &self,
        selected: &Path,
        bytes: &[u8],
        report_identity: bool,
        previous: Previous<'_>,
    ) -> io::Result<Option<SaveFileIdentity>> {
        let commit = Commit::ReplacePinned {
            previous,
            canonical_target: Some(&self.canonical),
        };
        write_validated_with(
            &self.canonical,
            bytes,
            commit,
            |target| {
                self.verify(selected)?;
                self.verify(target)
            },
            report_identity,
            replace_with_backup,
        )
    }

    /// Replace the pinned file only if its identity and bytes match the edit baseline.
    /// A successful result identifies the staged file that was actually published.
    pub fn write_expected(
        &self,
        selected: &Path,
        bytes: &[u8],
        expected_identity: SaveFileIdentity,
        expected_bytes: &[u8],
    ) -> io::Result<SaveFileIdentity> {
        self.write_expected_with(
            selected,
            bytes,
            expected_identity,
            expected_bytes,
            replace_with_backup,
        )
    }

    fn write_expected_with(
        &self,
        selected: &Path,
        bytes: &[u8],
        expected_identity: SaveFileIdentity,
        expected_bytes: &[u8],
        replace: impl FnOnce(&Path, &Path) -> io::Result<PathBuf>,
    ) -> io::Result<SaveFileIdentity> {
        // The same pinned handle supplies both the full Windows ID and old bytes.
        if self.previous.save_identity()? != expected_identity
            || self.canonical.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT
                != 0
            || checked::exact_identity_at(&self.canonical)? != expected_identity
        {
            return Err(saved_file_replaced());
        }
        if self.previous.len != expected_bytes.len() as u64
            || !contents_match(&self.previous, expected_bytes)?
        {
            return Err(saved_file_modified());
        }
        let commit = Commit::ReplacePinned {
            previous: Previous::Exact(expected_identity),
            canonical_target: Some(&self.canonical),
        };
        write_validated_with(
            &self.canonical,
            bytes,
            commit,
            |target| {
                self.verify(selected)?;
                self.verify(target)?;
                if checked::exact_identity_at(target)? != expected_identity {
                    return Err(saved_file_replaced());
                }
                Ok(())
            },
            false,
            replace,
        )?
        .ok_or_else(|| io::Error::other("缺少本次保存的文件标识。"))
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
    write_regular(path, bytes, expected, false).map(|_| ())
}

/// The ordinary save with an optional receipt from its own staging file.
pub fn write_with_identity(
    path: &Path,
    bytes: &[u8],
    expected: Option<&[u8]>,
) -> io::Result<Option<SaveFileIdentity>> {
    write_regular(path, bytes, expected, true)
}

fn write_regular(
    path: &Path,
    bytes: &[u8],
    expected: Option<&[u8]>,
    report_identity: bool,
) -> io::Result<Option<SaveFileIdentity>> {
    let commit = if expected.is_some() {
        Commit::Replace
    } else {
        Commit::Create
    };
    write_validated_with(
        path,
        bytes,
        commit,
        |target| {
            if let Some(expected) = expected
                && fs::read(target)? != expected
            {
                return Err(saved_file_modified());
            }
            Ok(())
        },
        report_identity,
        replace_with_backup,
    )
}

/// Replace only the original file pinned when the picker returned this spelling.
pub fn write_original_alias(
    path: &Path,
    bytes: &[u8],
    expected: &[u8],
    alias: &OriginalSaveAlias,
) -> io::Result<()> {
    write_original_alias_inner(path, bytes, expected, alias, false).map(|_| ())
}

/// Replace the pinned original and optionally identify the published file.
pub fn write_original_alias_with_identity(
    path: &Path,
    bytes: &[u8],
    expected: &[u8],
    alias: &OriginalSaveAlias,
) -> io::Result<Option<SaveFileIdentity>> {
    write_original_alias_inner(path, bytes, expected, alias, true)
}

fn write_original_alias_inner(
    path: &Path,
    bytes: &[u8],
    expected: &[u8],
    alias: &OriginalSaveAlias,
    report_identity: bool,
) -> io::Result<Option<SaveFileIdentity>> {
    let commit = Commit::ReplacePinned {
        previous: Previous::Source(&alias.previous),
        canonical_target: Some(&alias.canonical),
    };
    write_validated_with(
        path,
        bytes,
        commit,
        |target| {
            // Read the pinned file, so a transient pathname occupant cannot pass
            // the original-byte check on behalf of another file.
            if alias.previous.len != expected.len() as u64
                || !contents_match(&alias.previous, expected)?
            {
                return Err(saved_file_modified());
            }
            alias.verify(path)?;
            alias.verify(target)
        },
        report_identity,
        replace_with_backup,
    )
}

/// CLI transforms pin the input and any pre-existing output before scanning.
/// Recheck both paths after flushing the temporary file, immediately before commit.
/// An initially missing destination always uses the no-overwrite move.
///
/// Returns the identity of the file written here, taken from its own handle
/// before publication and confirmed after it. The path may name another file
/// by the time the caller looks. None if the volume reports no identity.
pub fn write_from(
    target: &Path,
    bytes: &[u8],
    previous_target: Option<&FileSource>,
    source_path: &Path,
    source: &FileSource,
    original: &[u8],
) -> io::Result<Option<SaveFileIdentity>> {
    let commit = previous_target.map_or(Commit::Create, |previous| Commit::ReplacePinned {
        previous: Previous::Source(previous),
        canonical_target: None,
    });
    write_validated_with(
        target,
        bytes,
        commit,
        |target| {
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
        },
        true,
        replace_with_backup,
    )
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

fn saved_file_modified() -> io::Error {
    io::Error::other("磁盘文件已被修改，请另存为以保留两份内容。")
}

fn saved_file_replaced() -> io::Error {
    io::Error::other("磁盘文件已被替换，请另存为以保留两份内容。")
}

fn written_file_identity(file: &File) -> Option<SaveFileIdentity> {
    SaveFileIdentity::of(file)
        .or_else(|_| {
            // SAFETY: file owns a live handle. Reopen this object with metadata
            // access, even if the original handle is write-only.
            let attributes = unsafe {
                ReOpenFile(
                    file.as_raw_handle(),
                    FILE_READ_ATTRIBUTES,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    0,
                )
            };
            if attributes == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the successful call returned a new owned file handle.
            SaveFileIdentity::of(&unsafe { File::from_raw_handle(attributes) })
        })
        .ok()
}

fn write_validated_with(
    path: &Path,
    bytes: &[u8],
    commit: Commit<'_>,
    validate: impl FnOnce(&Path) -> io::Result<()>,
    report_identity: bool,
    replace: impl FnOnce(&Path, &Path) -> io::Result<PathBuf>,
) -> io::Result<Option<SaveFileIdentity>> {
    publish_with(
        path,
        checked::Contents::Bytes(bytes),
        commit,
        validate,
        report_identity,
        |file| file.write_all(bytes),
        |_| Ok(()),
        replace,
    )
}

/// Write a bounded-memory output from a pinned source. As with ordinary checked
/// writes, a pathname race is checked against the actual displaced file.
pub fn write_page_stream(
    path: &Path,
    previous: Option<&FileSource>,
    len: u64,
    emit: &dyn Fn(&mut dyn Write) -> io::Result<()>,
    before_publish: impl FnOnce(SaveFileIdentity) -> io::Result<()>,
) -> io::Result<SaveFileIdentity> {
    let identity = previous.map(FileSource::save_identity).transpose()?;
    let canonical = match previous {
        Some(source) => {
            source.verify_path(path)?;
            if path.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(saved_file_replaced());
            }
            Some(path.canonicalize()?)
        }
        None => None,
    };
    let commit = identity.map_or(Commit::Create, |identity| Commit::ReplacePinned {
        previous: Previous::Exact(identity),
        canonical_target: canonical.as_deref(),
    });
    publish_with(
        canonical.as_deref().unwrap_or(path),
        checked::Contents::Stream { len, emit },
        commit,
        |target| {
            if let Some(source) = previous {
                source.verify_path(path)?;
                source.verify_path(target)?;
                if target.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    || checked::exact_identity_at(target)? != identity.unwrap()
                {
                    return Err(saved_file_replaced());
                }
            }
            Ok(())
        },
        true,
        |file| {
            emit(file)?;
            if file.metadata()?.len() != len {
                return Err(io::Error::other("分页保存长度与计算结果不符"));
            }
            Ok(())
        },
        |identity| before_publish(identity.ok_or_else(saved_file_replaced)?),
        replace_with_backup,
    )?
    .ok_or_else(saved_file_replaced)
}

fn publish_with(
    path: &Path,
    contents: checked::Contents<'_>,
    commit: Commit<'_>,
    validate: impl FnOnce(&Path) -> io::Result<()>,
    report_identity: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    before_publish: impl FnOnce(Option<SaveFileIdentity>) -> io::Result<()>,
    replace: impl FnOnce(&Path, &Path) -> io::Result<PathBuf>,
) -> io::Result<Option<SaveFileIdentity>> {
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
    write(&mut file).and_then(|()| file.sync_all())?;
    // Optional receipts identify the file we actually wrote. Publication
    // continues if the filesystem cannot supply this identity.
    let written_identity = report_identity
        .then(|| written_file_identity(&file))
        .flatten();
    drop(file);
    if !matches!(commit, Commit::Create) && fs::metadata(&target)?.permissions().readonly() {
        return Err(io::Error::from_raw_os_error(5));
    }
    let checked = match commit {
        Commit::ReplacePinned { previous, .. } => {
            let exact = matches!(previous, Previous::Exact(_));
            Some((checked::Staged::pin(&temp.path, contents, exact)?, previous))
        }
        _ => None,
    };
    before_publish(written_identity)?;
    validate(&target)?;
    if matches!(commit, Commit::Create) {
        move_file(&temp.path, &target)?;
        temp.cleanup = false;
        return Ok(written_identity);
    }
    let backup = replace(&target, &temp.path)?;
    if let Some((staged, previous)) = checked {
        // The kernel consumed this name. Recovery can take time; an unrelated
        // file subsequently created here must not be unlinked by the drop guard.
        temp.cleanup = false;
        return Ok(staged
            .confirm(&target, &backup, previous)?
            .or(written_identity));
    }
    if let Err(error) = fs::remove_file(&backup) {
        eprintln!("无法删除保存备份 {}: {error}", backup.display());
    }
    Ok(written_identity)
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
