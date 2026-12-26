//! Local image references and document-side assets for RichEditor PasteFiles.
use super::{ModeGate, RichOwner};
use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorPastedFiles};
use nsh_core::prelude::*;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use url::Url;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, FileIdInfo,
    GetFileInformationByHandleEx, SetFileInformationByHandle,
};

const EACH: usize = 20 * 1024 * 1024;
const BATCH: usize = 40 * 1024 * 1024;
const ITEMS: usize = 32;

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq)]
struct Destination {
    owner: u64,
    revision: u64,
    epoch: u64,
    selection: (usize, usize),
    path: PathBuf,
}

impl Destination {
    fn capture(rich: &RichOwner, path: PathBuf) -> Option<Self> {
        if !rich.session.is_focused() || rich.session.composing() || rich.native.is_composing() {
            return None;
        }
        let s = rich.native.snapshot().ok()?;
        let state = rich.session.state();
        let selection = state.selection();
        Some(Self {
            owner: rich.id,
            revision: s.revision,
            epoch: s.view_epoch,
            selection: (selection.anchor(), selection.head()),
            path,
        })
    }

    fn finish(
        self,
        gate: &ModeGate,
        path: Signal<Option<PathBuf>>,
        result: Result<Prepared, String>,
    ) {
        self.finish_checked(gate, path, result, Prepared::lock_references);
    }

    fn finish_checked(
        self,
        gate: &ModeGate,
        path: Signal<Option<PathBuf>>,
        result: Result<Prepared, String>,
        check: impl FnOnce(&Prepared) -> Result<Vec<File>, String>,
    ) {
        let Some(rich) = gate
            .active
            .borrow()
            .clone()
            .filter(|r| r.id == self.owner && gate.rich_mode.get_untracked())
        else {
            return;
        };
        let Some(active_path) = path.get_untracked() else {
            return;
        };
        if Self::capture(&rich, active_path).as_ref() != Some(&self) {
            return;
        }
        let outcome = result.and_then(|mut result| {
            let _publication_guards = check(&result)?;
            if super::slash::paste_images(&rich, &result.links)? {
                result.commit();
                Ok(())
            } else {
                Err("当前选区不能插入图片。".into())
            }
        });
        rich.status.set(outcome.err().unwrap_or_default());
    }
}

impl ModeGate {
    pub(crate) fn paste_quiet_images(
        self: &std::rc::Rc<Self>,
        path: Signal<Option<PathBuf>>,
        event: &RichEditorPastedFiles,
    ) {
        let Some(rich) = self
            .active
            .borrow()
            .clone()
            .filter(|_| self.rich_mode.get_untracked())
        else {
            return;
        };
        if !rich.session.is_focused() || rich.session.composing() || rich.native.is_composing() {
            return;
        }
        let Some(location) = path.get_untracked() else {
            self.status
                .set("请先保存 Markdown 文档，再粘贴图片。".into());
            return;
        };
        let Some(target) = Destination::capture(&rich, location) else {
            return;
        };
        if let Err(e) = batch_allowed(event) {
            self.status.set(e);
            return;
        }
        let gate = std::rc::Rc::downgrade(self);
        let mut payload = RichEditorPastedFiles::default();
        if event.files.is_empty() {
            payload.uris.clone_from(&event.uris);
        } else {
            payload.files.clone_from(&event.files);
        }
        let doc = target.path.clone();
        spawn(async move {
            let result = blocking(move || Prepared::from_paste(&doc, &payload))
                .await
                .map_err(|error| format!("图片准备任务未完成：{error}"))
                .and_then(|result| result);
            if let Some(gate) = gate.upgrade() {
                target.finish(&gate, path, result);
            }
        });
    }
}

fn batch_allowed(event: &RichEditorPastedFiles) -> Result<(), String> {
    // A clipboard can offer both PNG and a path for the same copied picture.
    // Quiet uses the native image in that case.
    let count = if event.files.is_empty() {
        event.uris.len()
    } else {
        event.files.len()
    };
    if count == 0 || count > ITEMS {
        return Err("每次可粘贴 1 至 32 张图片。".into());
    }
    if event.files.is_empty() && event.uris.iter().any(|s| s.len() > 128 * 1024) {
        return Err("图片文件地址过长。".into());
    }
    let mut total = 0;
    for file in &event.files {
        if file.data.len() > EACH {
            return Err("每张粘贴图片最多 20 MiB。".into());
        }
        total += file.data.len();
    }
    if total > BATCH {
        return Err("一次粘贴的图片总量最多 40 MiB。".into());
    }
    Ok(())
}

struct OwnedFile {
    handle: File,
    keep: bool,
}

impl Drop for OwnedFile {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the handle is ours with DELETE access and the structure
        // lives until the synchronous call returns. No path is reopened.
        let deleted = unsafe {
            SetFileInformationByHandle(
                self.handle.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if deleted == 0 {
            log::debug!("image paste cleanup: {}", io::Error::last_os_error());
        }
    }
}

struct LocalImage {
    file: File,
    // Every checked directory denies rename until its reference is published.
    _directories: Vec<File>,
}

type FileIdentity = (u64, [u8; 16]);

fn identity(file: &File) -> Option<FileIdentity> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: the handle is live and the output has the exact FileIdInfo size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            std::ptr::from_mut(&mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    (ok != 0 && id.FileId.Identifier != [0; 16])
        .then_some((id.VolumeSerialNumber, id.FileId.Identifier))
}

struct ExistingImage {
    _source: LocalImage,
    verify: Option<(PathBuf, FileIdentity)>,
}

impl ExistingImage {
    fn retain(path: PathBuf, mut image: LocalImage) -> Result<Self, String> {
        let id = identity(&image.file);
        if id.is_some() {
            // Both handles overlap while the original leaf and its parents are
            // locked. Keep its bytes and ID alive while allowing a user rename.
            image.file = read_image(&path, FILE_SHARE_READ | FILE_SHARE_DELETE)
                .map_err(|e| format!("无法保留已检查的图片：{e}"))?;
        }
        // A filesystem with no reliable file ID keeps the original path locked.
        Ok(Self {
            _source: image,
            verify: id.map(|id| (path, id)),
        })
    }
}

struct Prepared {
    references: Vec<ExistingImage>,
    links: Vec<(String, String)>,
    files: Vec<OwnedFile>,
    // Field order matters: close the staged files first, then their directory.
    directory: Option<OwnedFile>,
}

impl Prepared {
    fn from_paste(doc: &Path, event: &RichEditorPastedFiles) -> Result<Self, String> {
        batch_allowed(event)?;
        let mut p = Self {
            references: Vec::new(),
            links: Vec::new(),
            files: Vec::new(),
            directory: None,
        };
        let mut sequence = 1;
        if event.files.is_empty() {
            let mut remaining = BATCH;
            for uri in &event.uris {
                let url = Url::parse(uri).map_err(|_| "无法识别图片文件地址。")?;
                if url.scheme() != "file"
                    || url.host_str().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                {
                    return Err("粘贴图片只读取本机文件。".into());
                }
                let path = url.to_file_path().map_err(|_| "文件地址不是本机路径。")?;
                let alt = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_owned();
                let ext = path
                    .extension()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !matches!(
                    ext.as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"
                ) {
                    return Err("本次内容包含非图片文件；可使用插入链接。".into());
                }
                let image = open_local_image(&path)?;
                let cap = remaining.min(EACH);
                let mut bytes = Vec::new();
                (&image.file)
                    .take(cap as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() > cap {
                    return Err("图片超过 20 MiB 单张或 40 MiB 总量限制。".into());
                }
                let actual = raster(&bytes)?;
                if actual != ext && !(ext == "jpeg" && actual == "jpg") {
                    return Err("图片扩展名与文件内容不符。".into());
                }
                remaining -= bytes.len();
                let href = match relative_href(doc, &path) {
                    Some(href) => {
                        p.references.push(ExistingImage::retain(path, image)?);
                        href
                    }
                    None => p.stage(doc, &bytes, actual, &mut sequence)?,
                };
                p.links.push((href, alt));
            }
            return Ok(p);
        }
        for img in &event.files {
            let ext = raster(&img.data)?;
            let href = p.stage(doc, &img.data, ext, &mut sequence)?;
            let alt = Path::new(&img.name)
                .file_stem()
                .and_then(|n| n.to_str())
                .filter(|s| *s != "image")
                .unwrap_or("");
            p.links.push((href, alt.to_owned()));
        }
        Ok(p)
    }

    fn stage(
        &mut self,
        doc: &Path,
        bytes: &[u8],
        ext: &str,
        sequence: &mut usize,
    ) -> Result<String, String> {
        let folder = doc.parent().ok_or("当前文档缺少本机保存目录。")?;
        let stem = doc.file_stem().ok_or("当前文档缺少文件名。")?;
        let mut dir_name = stem.to_os_string();
        dir_name.push(".assets");
        let dir = folder.join(dir_name);
        if self.directory.is_none() {
            self.directory = Some(open_directory(&dir)?);
        }
        let name = stem.to_str().unwrap_or("image");
        let (asset, handle) = loop {
            let path = dir.join(format!("{name}-{sequence}.{ext}"));
            *sequence += 1;
            match OpenOptions::new()
                .access_mode(FILE_GENERIC_WRITE | DELETE)
                .write(true)
                .create_new(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)
            {
                Ok(f) => break (path, f),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && *sequence <= 65_536 => {
                    continue;
                }
                Err(e) => return Err(format!("无法新建图片文件：{e}")),
            }
        };
        let mut owned = OwnedFile {
            handle,
            keep: false,
        };
        owned
            .handle
            .write_all(bytes)
            .and_then(|()| owned.handle.sync_all())
            .map_err(|e| format!("写入图片失败：{e}"))?;
        self.files.push(owned);
        relative_href(doc, &asset).ok_or_else(|| "无法生成文档相对图片地址。".into())
    }

    fn lock_references(&self) -> Result<Vec<File>, String> {
        let mut locked = Vec::new();
        for reference in &self.references {
            if let Some((path, expected)) = &reference.verify {
                let file = read_image(path, FILE_SHARE_READ)
                    .map_err(|e| format!("所选图片已变更或不可用，请重新粘贴：{e}"))?;
                if identity(&file) != Some(*expected) {
                    return Err("所选图片已变更，请重新粘贴。".into());
                }
                locked.push(file);
            }
        }
        Ok(locked)
    }

    fn commit(&mut self) {
        for owned in &mut self.files {
            owned.keep = true;
        }
        if let Some(folder) = &mut self.directory {
            folder.keep = true
        }
    }
}

pub(crate) fn relative_href(doc: &Path, source: &Path) -> Option<String> {
    let document = Url::from_file_path(doc).ok()?;
    let asset = Url::from_file_path(source).ok()?;
    let volume = |url: &Url| {
        url.path_segments()
            .and_then(|mut s| s.next())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    if document.host_str() != asset.host_str() || volume(&document) != volume(&asset) {
        return None;
    }
    let relative = document.make_relative(&asset)?;
    if relative.starts_with('/') || document.join(&relative).ok().as_ref() != Some(&asset) {
        return None;
    }
    Some(relative.replace('(', "%28").replace(')', "%29"))
}

fn raster(bytes: &[u8]) -> Result<&'static str, String> {
    match nsh_platform_windows::pasted_raster_mime(bytes) {
        Some("image/png") => Ok("png"),
        Some("image/jpeg") => Ok("jpg"),
        Some("image/gif") => Ok("gif"),
        Some("image/webp") => Ok("webp"),
        Some("image/bmp") => Ok("bmp"),
        _ => Err("无法解码图片；支持 PNG、JPEG、GIF、WebP 和 BMP。".into()),
    }
}

fn open_directory(dir: &Path) -> Result<OwnedFile, String> {
    // Receive the new directory's own handle at creation. If there is a
    // collision we never claim the existing directory for rollback.
    let (handle, created) = match new_directory_handle(dir) {
        Ok(file) => (file, true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let existing = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(dir)
                .map_err(|e| format!("无法打开文档的图片目录：{e}"))?;
            (existing, false)
        }
        Err(e) => return Err(format!("无法创建文档的图片目录：{e}")),
    };
    let folder = OwnedFile {
        handle,
        keep: !created,
    };
    let metadata = folder.handle.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("图片目录必须是文档旁的普通目录。".into());
    }
    Ok(folder)
}

fn new_directory_handle(dir: &Path) -> io::Result<File> {
    use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_CREATE, FILE_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT,
                FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
            },
        },
        Win32::{
            Foundation::{OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING},
            Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_LIST_DIRECTORY, SYNCHRONIZE},
            System::IO::IO_STATUS_BLOCK,
        },
    };
    let parent = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dir.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut name: Vec<u16> = dir
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .encode_wide()
        .collect();
    let len = u16::try_from(name.len() * 2).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name = UNICODE_STRING {
        Buffer: name.as_mut_ptr(),
        Length: len,
        MaximumLength: len,
    };
    let attr = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut io_status = IO_STATUS_BLOCK::default();
    let mut handle = std::ptr::null_mut();
    // SAFETY: one child component relative to the live parent handle. The
    // name, object attributes and output locations outlive this synchronous
    // call. FILE_CREATE never opens an object which already exists.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE,
            &attr,
            &mut io_status,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_CREATE,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            std::ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: this stateless function translates a native status value.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    // SAFETY: NtCreateFile succeeded and transferred ownership of this handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn read_image(path: &Path, share: u32) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn open_local_image(path: &Path) -> Result<LocalImage, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err("仅支持本机图片文件。".into());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err("粘贴图片不访问网络路径。".into());
    };
    let wide: Vec<_> = std::ffi::OsStr::new(&format!("{}:\\", drive as char))
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: this is a NUL-terminated local drive root.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } == 4 {
        return Err("粘贴图片不访问映射的网络驱动器。".into());
    }
    // Hold each checked ancestor until the leaf is open. An ordinary
    // metadata check on the pathname would leave the next open unprotected.
    let mut directories = Vec::new();
    let parent = path.parent().ok_or("图片路径缺少文件名。")?;
    for ancestor in parent
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip(1)
    {
        let directory = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(ancestor)
            .map_err(|e| format!("无法访问本机图片目录：{e}"))?;
        let info = directory.metadata().map_err(|e| e.to_string())?;
        if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("为避免从外部位置读取图片，请选择实际本机文件。".into());
        }
        directories.push(directory);
    }
    let file = read_image(path, FILE_SHARE_READ).map_err(|e| format!("无法读取所选图片：{e}"))?;
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("请选择本机的普通图片文件。".into());
    }
    Ok(LocalImage {
        file,
        _directories: directories,
    })
}
