//! Explicit attachments must be ordinary local files below the document directory.
use super::{WikiError, local_page_name};
use std::{
    borrow::Cow,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) fn has_pdf_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn valid_relative_path(path: &str) -> bool {
    let name = path.strip_prefix("./").unwrap_or(path);
    !name.contains('#')
        && has_pdf_extension(Path::new(name))
        && name.split('/').all(local_page_name)
}

/// Standard Markdown hrefs are URL-encoded; a wiki spelling is a filename.
/// Validate each decoded component separately so encoding cannot introduce a path boundary.
pub(crate) fn markdown_pdf_path(href: &str) -> Option<Cow<'_, str>> {
    if !href.contains('%') {
        return valid_relative_path(href).then_some(Cow::Borrowed(href));
    }
    let mut decoded = Vec::with_capacity(href.len());
    let mut bytes = href.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            let value = (hi * 16 + lo) as u8;
            if matches!(value, b'/' | b'\\') {
                return None;
            }
            decoded.push(value);
        } else {
            decoded.push(byte);
        }
    }
    let decoded = String::from_utf8(decoded).ok()?;
    valid_relative_path(&decoded).then_some(Cow::Owned(decoded))
}

#[cfg(windows)]
fn local_disk(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let Some(Component::Prefix(p)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = p.kind() else {
        return false;
    };
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive root. Accept removable, fixed, CD-ROM and RAM disks.
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6)
}

fn regular_metadata(path: &Path) -> Result<fs::Metadata, WikiError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| WikiError::FileUnavailable)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(WikiError::UnsupportedTarget);
        }
    }
    if metadata.is_symlink() {
        return Err(WikiError::UnsupportedTarget);
    }
    Ok(metadata)
}

/// Returns a shell-usable absolute path after validating the authored local target.
pub(crate) fn resolve_relative_pdf(
    current: Option<&Path>,
    authored: &str,
) -> Result<PathBuf, WikiError> {
    if !valid_relative_path(authored) {
        return Err(WikiError::UnsupportedTarget);
    }
    resolve_checked(current, authored, |path, file| {
        let mut magic = [0u8; 5];
        has_pdf_extension(path) && file.read_exact(&mut magic).is_ok() && &magic == b"%PDF-"
    })
}

pub(super) fn resolve_relative_image(
    current: Option<&Path>,
    name: &str,
    mime: &str,
) -> Result<PathBuf, WikiError> {
    if !name.split('/').all(local_page_name) {
        return Err(WikiError::UnsupportedTarget);
    }
    resolve_checked(current, name, |path, file| {
        if super::super::wiki_images::picture_mime(path) != Some(mime) {
            return false;
        }
        let mut signature = Vec::new();
        if file.take(4096).read_to_end(&mut signature).is_err() {
            return false;
        }
        if mime == "image/svg+xml" {
            nsh_core::svg::sniff(&signature)
        } else {
            nsh_core::platform::clipboard::image_mime(&signature) == Some(mime)
        }
    })
}

fn resolve_checked(
    current: Option<&Path>,
    authored: &str,
    check: impl FnOnce(&Path, &mut fs::File) -> bool,
) -> Result<PathBuf, WikiError> {
    let current = current.ok_or(WikiError::UnsavedDocument)?;
    let parent = current
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or(WikiError::UnsupportedTarget)?;
    #[cfg(windows)]
    if !local_disk(parent) {
        return Err(WikiError::UnsupportedTarget);
    }
    let candidate = parent.join(authored.strip_prefix("./").unwrap_or(authored));
    // Check from the volume down before asking for canonicalization or opening file contents.
    for dir in candidate
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if !regular_metadata(dir)?.is_dir() {
            return Err(WikiError::UnsupportedTarget);
        }
    }
    if !regular_metadata(&candidate)?.is_file() {
        return Err(WikiError::UnsupportedTarget);
    }
    let root = fs::canonicalize(parent).map_err(|_| WikiError::FileUnavailable)?;
    let final_path = fs::canonicalize(&candidate).map_err(|_| WikiError::FileUnavailable)?;
    if !final_path.starts_with(root) {
        return Err(WikiError::UnsupportedTarget);
    }
    let mut file = fs::File::open(&final_path).map_err(|_| WikiError::FileUnavailable)?;
    if !check(&final_path, &mut file) {
        return Err(WikiError::UnsupportedTarget);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::{Component, Prefix};
        if matches!(final_path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_)))
        {
            let ordinary = std::ffi::OsString::from_wide(
                &final_path
                    .as_os_str()
                    .encode_wide()
                    .skip(4)
                    .collect::<Vec<_>>(),
            );
            let ordinary = PathBuf::from(ordinary);
            if fs::canonicalize(&ordinary).ok().as_ref() != Some(&final_path) {
                return Err(WikiError::UnsupportedTarget);
            }
            return Ok(ordinary);
        }
    }
    Ok(final_path)
}
