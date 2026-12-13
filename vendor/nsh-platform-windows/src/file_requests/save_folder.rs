//! Initial folder for the workbench document Save dialog only.
use super::{CoTaskMemFree, IShellItem, SIGDN_FILESYSPATH, item};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, HANDLE},
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FileIdInfo,
            GetFileInformationByHandleEx,
        },
    },
    core::{Error, Result},
};

fn ordinary(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    match prefix.kind() {
        Prefix::VerbatimDisk(_) => {
            wide.drain(..4);
        }
        Prefix::VerbatimUNC(_, _) => {
            wide.drain(2..8);
        }
        _ => return None,
    }
    Some(OsString::from_wide(&wide).into())
}

fn invalid() -> Error {
    Error::new(E_INVALIDARG, "无法确认另存为的起始文件夹。")
}

fn directory(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    if !file.metadata()?.is_dir() {
        return Err(invalid());
    }
    Ok(file)
}

fn identity(file: &File) -> Result<FILE_ID_INFO> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: file owns the handle and the output matches FileIdInfo.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            std::ptr::from_mut(&mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )?
    };
    if id.FileId.Identifier == [0; 16] {
        return Err(invalid());
    }
    Ok(id)
}

fn checked_item(expected: &File, folder: IShellItem) -> Result<IShellItem> {
    // SAFETY: copy the full UTF-16 name before freeing the Shell allocation.
    let path = unsafe {
        let name = folder.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        path
    };
    if identity(expected)? != identity(&directory(&path)?) {
        return Err(invalid());
    }
    Ok(folder)
}

pub(super) fn resolve(path: &Path) -> Result<IShellItem> {
    match item(path) {
        Ok(folder) => Ok(folder),
        Err(original) => {
            let Some(alias) = ordinary(path) else {
                return Err(original);
            };
            let expected = directory(path)?;
            checked_item(&expected, item(&alias)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_requests::with_com;

    #[test]
    fn save_folder_uses_only_disk_and_unc_verbatim_aliases() {
        assert_eq!(
            ordinary(Path::new(r"\\?\UNC\host\share\目录")),
            Some(PathBuf::from(r"\\host\share\目录"))
        );
        assert_eq!(ordinary(Path::new(r"\\?\D:\")), Some(PathBuf::from(r"D:\")));
        let mut raw = r"\\?\D:\测试\".encode_utf16().collect::<Vec<_>>();
        raw.push(0xd800);
        let alias = ordinary(Path::new(&OsString::from_wide(&raw))).unwrap();
        assert_eq!(
            alias.as_os_str().encode_wide().collect::<Vec<_>>(),
            raw[4..]
        );
        for path in [
            r"D:\普通",
            r"\\host\share",
            r"\\.\C:\other",
            r"\\?\Volume{1234}\test",
            "relative",
        ] {
            assert_eq!(ordinary(Path::new(path)), None);
        }
    }

    #[test]
    fn save_folder_resolves_the_restored_parent_and_rejects_another_directory() {
        std::thread::spawn(|| {
            let root =
                std::env::temp_dir().join(format!("texzi-保存-目录-😃-{}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let result = with_com(|| -> Result<()> {
                let original = root.canonicalize().unwrap();
                let expected = directory(&original)?;
                let plain = ordinary(&original).unwrap();
                let direct = item(&original);
                eprintln!(
                    "initial folder direct HRESULT={:?}",
                    direct.as_ref().err().map(Error::code)
                );
                checked_item(&expected, item(&plain)?)?;
                checked_item(&expected, resolve(&original)?)?;
                checked_item(&expected, resolve(&plain)?)?;
                assert!(checked_item(&expected, item(plain.parent().unwrap())?).is_err());
                assert!(resolve(&original.join("absent")).is_err());
                Ok(())
            });
            std::fs::remove_dir(&root).unwrap();
            result.unwrap().unwrap();
        })
        .join()
        .unwrap();
    }
}
