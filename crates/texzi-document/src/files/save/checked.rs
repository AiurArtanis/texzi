//! Post-commit identity check for a CLI replacement of a pinned file.
use super::FileSource;
use same_file::Handle;
use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ, FileDispositionInfo, FileRenameInfo,
    SetFileInformationByHandle,
};

#[derive(Clone, Debug)]
pub struct PostReplaceConflict {
    /// Bytes successfully published by ReplaceFileW, including a transient publication.
    pub bytes_written: usize,
    pub recovery_state: &'static str,
    pub recovery_path: Option<PathBuf>,
    message: String,
}

impl fmt::Display for PostReplaceConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for PostReplaceConflict {}

pub(super) struct Staged<'a> {
    identity: Handle,
    bytes: &'a [u8],
}

impl<'a> Staged<'a> {
    pub(super) fn pin(path: &Path, bytes: &'a [u8]) -> io::Result<Self> {
        // ReplaceFileW opens its incoming file exclusively for data access.
        // A metadata-only witness holds its identity across the rename.
        Ok(Self {
            identity: identity_at(path)?,
            bytes,
        })
    }

    pub(super) fn confirm(
        self,
        target: &Path,
        backup: &Path,
        previous: &FileSource,
    ) -> io::Result<()> {
        let written = self.bytes.len();
        let displaced = match delete_handle(backup, FILE_READ_ATTRIBUTES) {
            Ok(file) => file,
            Err(error) => {
                return Err(unconfirmed(
                    written,
                    backup,
                    format!("无法打开备份见证句柄：{error}"),
                ));
            }
        };
        match previous.matches_handle(&displaced) {
            Ok(true) => {
                if let Err(error) = mark_delete(&displaced) {
                    eprintln!("无法删除保存备份 {}: {error}", backup.display());
                }
                return Ok(());
            }
            Err(error) => {
                return Err(unconfirmed(
                    written,
                    backup,
                    format!("无法核对备份身份：{error}"),
                ));
            }
            Ok(false) => {}
        }
        let witness = displaced
            .try_clone()
            .and_then(Handle::from_file)
            .map_err(|e| unconfirmed(written, backup, format!("无法取得被置换文件的身份：{e}")))?;
        if !still_at(&witness, backup) {
            return Err(unconfirmed(written, backup, "无法定位被置换的文件".into()));
        }

        // Withdraw only this exact, still-unmodified publication. A new occupant
        // or a new edit inside that same file must stay at the requested path.
        let withdrawn = self.withdraw_if_unchanged(target);
        drop(self.identity);
        Err(restore_displaced(
            target, backup, &displaced, &witness, written, withdrawn,
        ))
    }

    fn withdraw_if_unchanged(&self, path: &Path) -> io::Result<bool> {
        let mut file = delete_handle(path, FILE_GENERIC_READ)?;
        if Handle::from_file(file.try_clone()?)? != self.identity
            || file.metadata()?.len() != self.bytes.len() as u64
        {
            return Ok(false);
        }
        let mut buffer = vec![0; crate::files::IMPORT_CHUNK];
        for expected in self.bytes.chunks(buffer.len()) {
            file.read_exact(&mut buffer[..expected.len()])?;
            if &buffer[..expected.len()] != expected {
                return Ok(false);
            }
        }
        mark_delete(&file)?;
        Ok(true)
    }
}

fn restore_displaced(
    target: &Path,
    backup: &Path,
    displaced: &File,
    witness: &Handle,
    written: usize,
    withdrawn: io::Result<bool>,
) -> io::Error {
    match rename_without_replacing(displaced, target) {
        Ok(()) if still_at(witness, target) => io::Error::other(PostReplaceConflict {
            bytes_written: written,
            recovery_state: "restored_to_target",
            recovery_path: Some(target.to_owned()),
            message: format!(
                "目标在原子替换时已换名。转换曾发布 {written} 字节，被置换的文件已恢复到 {}",
                path_label(target)
            ),
        }),
        Ok(()) => unconfirmed(
            written,
            target,
            "恢复请求已完成，无法确认恢复文件的位置".into(),
        ),
        Err(error) => {
            let state = match withdrawn {
                Ok(true) => "已撤回本次输出".to_owned(),
                Ok(false) => "已保留后来的目标内容".to_owned(),
                Err(e) => format!("未能确认或撤回本次输出：{e}"),
            };
            let detail = format!("目标在原子替换时已换名。{state}，无覆盖恢复未完成：{error}");
            if still_at(witness, backup) {
                io::Error::other(PostReplaceConflict {
                    bytes_written: written,
                    recovery_state: "preserved_backup",
                    recovery_path: Some(backup.to_owned()),
                    message: format!(
                        "{detail}。转换已发布 {written} 字节。恢复副本保留在 {}",
                        path_label(backup)
                    ),
                })
            } else {
                unconfirmed(written, backup, detail)
            }
        }
    }
}

fn path_label(path: &Path) -> String {
    path.to_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{:?}", path.as_os_str()))
}

fn unconfirmed(written: usize, last_path: &Path, detail: String) -> io::Error {
    io::Error::other(PostReplaceConflict {
        bytes_written: written,
        recovery_state: "location_unconfirmed",
        recovery_path: None,
        message: format!(
            "{detail}。转换已发布 {written} 字节。恢复位置未确认，最后检查的位置为 {}",
            path_label(last_path)
        ),
    })
}

fn identity_at(path: &Path) -> io::Result<Handle> {
    Handle::from_file(
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?,
    )
}

fn still_at(witness: &Handle, path: &Path) -> bool {
    identity_at(path).is_ok_and(|current| &current == witness)
}

fn rename_without_replacing(file: &File, target: &Path) -> io::Result<()> {
    let name: Vec<u16> = target.as_os_str().encode_wide().collect();
    let name_bytes = name.len() * size_of::<u16>();
    // Reserve an aligned header, the variable UTF-16 tail and a zero terminator.
    let size = size_of::<FILE_RENAME_INFO>() + name_bytes + size_of::<u16>();
    let size = u32::try_from(size).map_err(io::Error::other)?;
    let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the allocation is pointer-aligned and spans the full name and terminator.
    // RootDirectory and ReplaceIfExists stay zero. The held file supplies DELETE access.
    let result = unsafe {
        (*info).FileNameLength = name_bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, info.cast(), size)
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn delete_handle(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn mark_delete(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this live handle was opened for DELETE. The initialized struct
    // and its exact byte size remain valid throughout the synchronous call.
    let result = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
