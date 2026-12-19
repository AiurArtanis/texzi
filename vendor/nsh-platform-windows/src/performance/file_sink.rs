//! Optional mirror for a synthetic launch without an inherited stderr pipe.
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, Prefix},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub(super) fn create(root: &Path) -> io::Result<File> {
    if !root.is_absolute()
        || !matches!(root.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || root.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Pin the chain against replacement while creating the fixed leaf. Never
    // follow a junction or truncate a previous run, including a hard link.
    let mut pins = Vec::new();
    for dir in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let pin = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(dir)?;
        let meta = pin.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        pins.push(pin);
    }
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(root.join("events.txt"))
}

pub(super) fn write(mut file: &File, line: &str) -> io::Result<()> {
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_sink_never_replaces_an_existing_leaf() {
        let dir = std::env::temp_dir().join(format!("texzi-startup-sink-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let leaf = dir.join("events.txt");
        let retained = dir.join("retained");
        std::fs::write(&retained, b"retain").unwrap();
        std::fs::hard_link(&retained, &leaf).unwrap();
        assert!(create(&dir).is_err());
        assert_eq!(std::fs::read(&retained).unwrap(), b"retain");
        std::fs::remove_file(&leaf).unwrap();
        assert!(create(&dir.join("..")).is_err());
        let f = create(&dir).unwrap();
        write(&f, "TEXZI_PERF1 body 0 7\n").unwrap();
        drop(f);
        assert!(create(&dir).is_err());
        assert_eq!(std::fs::read(&leaf).unwrap(), b"TEXZI_PERF1 body 0 7\n");
        for path in [leaf, retained] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }
}
