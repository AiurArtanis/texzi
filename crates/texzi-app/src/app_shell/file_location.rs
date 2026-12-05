//! Observe the location of an already-open Windows file through its own handle.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, ErrorKind},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ID_INFO, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileIdInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};

use super::save_status::same_path;

const MAX_PATH_UNITS: usize = 32_768;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct FileIdentity {
    volume: u64,
    file: [u8; 16],
}

impl FileIdentity {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        Self::of(&open_shared(path)?)
    }

    fn of(file: &File) -> io::Result<Self> {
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
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                "此文件没有可验证的 Windows 身份",
            ));
        }
        Ok(Self {
            volume: identity.VolumeSerialNumber,
            file,
        })
    }
}

pub(super) struct FileLocation {
    open: File,
    identity: FileIdentity,
    opened_as: PathBuf,
    opened_at: PathBuf,
}

impl FileLocation {
    pub(super) fn same_file(&self, other: &Self) -> bool {
        self.identity == other.identity
    }

    pub(super) fn pin(path: &Path) -> io::Result<Self> {
        let open = open_shared(path)?;
        let identity = FileIdentity::of(&open)?;
        let opened_at = final_path(&open)?;
        Ok(Self {
            open,
            identity,
            opened_as: path.to_owned(),
            opened_at,
        })
    }

    pub(super) fn moved_path(&self, from: &Path) -> io::Result<Option<PathBuf>> {
        let candidate = final_path(&self.open)?;
        if same_path(&candidate, from)
            || candidate == self.opened_at && same_path(from, &self.opened_as)
        {
            return Ok(None);
        }

        // If the current spelling still names a distinct hard link to the same
        // file, keep it. Case-only renames return the new canonical spelling
        // from either handle and can still be observed.
        if let Ok(current) = open_shared(from)
            && FileIdentity::of(&current)? == self.identity
            && final_path(&current)? != candidate
        {
            return Ok(None);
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
            || final_path(&self.open)? != candidate
        {
            return Ok(None);
        }
        Ok(Some(candidate))
    }
}

fn open_shared(path: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "原路径不是普通文件",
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
                "Windows 返回了无效的文件路径",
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
        "Windows 文件路径超出查询范围或正在变更",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    #[test]
    fn unicode_rename_follows_the_open_original_past_a_same_name_replacement_and_back() {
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
        let resolved = opened.moved_path(&original).unwrap().unwrap();
        assert_eq!(resolved, moved.canonicalize().unwrap());
        assert_eq!(fs::read(&resolved).unwrap(), "原稿字节".as_bytes());
        assert_eq!(fs::read(&original).unwrap(), "另外一个文件".as_bytes());
        assert_eq!(opened.moved_path(&resolved).unwrap(), None);

        fs::remove_file(&original).unwrap();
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
