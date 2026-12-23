//! Bounded discovery and lossless extraction. No Shell, UI handles or editor owners on workers.
use super::*;
use crate::quick_open::{Policy, linked};
use std::{
    fs::{self, File},
    io::Read,
};
use texzi_document::files::{LoadedBytes, is_binary_sample, is_binary_text};
use texzi_search::Rope;

pub(super) const LIMIT: usize = 128;
pub(super) const BYTES: usize = 1024 * 1024;

pub(super) struct Buffer {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) path: Option<PathBuf>,
    pub(super) dirty: bool,
    pub(super) snapshot: Option<(u64, Rope)>,
}

pub(super) enum Request {
    Paths(Vec<PathBuf>),
    Hits(Vec<Hit>),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Version {
    Buffer(u64, u64),
    File(FileIdentity, [u8; 32]),
}

#[derive(Clone)]
pub(super) struct Item {
    pub(super) label: String,
    pub(super) path: Option<PathBuf>,
    pub(super) version: Version,
    pub(super) dirty: bool,
    pub(super) range: Range<usize>,
    pub(super) text: RcText,
}

// Cloning a preview to reorder it never copies the source payload.
type RcText = Arc<str>;

#[derive(Default, Clone)]
pub(super) struct Preview {
    pub(super) root: Option<PathBuf>,
    pub(super) destination: Option<Destination>,
    pub(super) items: Vec<Item>,
    pub(super) skipped: Vec<(String, &'static str)>,
    pub(super) omitted: usize,
}

impl Preview {
    pub(super) fn skip(&mut self, label: String, reason: &'static str) {
        if self.skipped.len() < LIMIT {
            self.skipped.push((label, reason));
        } else {
            self.omitted += 1;
        }
    }
}

fn ordinary(path: &Path) -> bool {
    path.is_absolute()
        && path
            .ancestors()
            .all(|part| fs::symlink_metadata(part).is_ok_and(|m| !linked(&m)))
}

fn label(root: Option<&Path>, path: &Path) -> String {
    root.and_then(|base| path.strip_prefix(base).ok())
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.as_os_str())
        .or_else(|| path.file_name())
        .map(|v| v.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| ".".into())
}

fn image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png"
                | "jpeg"
                | "jpg"
                | "gif"
                | "svg"
                | "webp"
                | "ico"
                | "tif"
                | "tiff"
                | "bmp"
                | "avif"
                | "heic"
        )
    })
}

pub(super) fn read_disk(
    path: &Path,
    cancel: &AtomicBool,
) -> Result<(Version, String), &'static str> {
    if !ordinary(path) {
        return Err("collect.excluded");
    }
    let mut file = File::open(path).map_err(|_| "collect.read")?;
    let identity = FileIdentity::of(&file).map_err(|_| "collect.read")?;
    let meta = file.metadata().map_err(|_| "collect.read")?;
    if !meta.is_file() {
        return Err("collect.read");
    }
    if meta.len() > BYTES as u64 {
        return Err("collect.limit");
    }
    let mut raw = Vec::new();
    (&mut file)
        .take(BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "collect.read")?;
    if raw.len() > BYTES {
        return Err("collect.limit");
    }
    if meta.len() != raw.len() as u64
        || file.metadata().and_then(|m| m.modified()).ok() != meta.modified().ok()
        || FileIdentity::read(path).ok() != Some(identity)
    {
        return Err("collect.changed");
    }
    if is_binary_sample(&raw, None) {
        return Err("collect.binary");
    }
    let digest = Sha256::digest(&raw).into();
    let loaded =
        LoadedBytes::decode_cancellable(raw.into(), None, || cancel.load(Ordering::Acquire))
            .map_err(|_| "collect.encoding")?;
    if is_binary_text(loaded.text()) {
        return Err("collect.binary");
    }
    Ok((
        Version::File(identity, digest),
        loaded.text().replace("\r\n", "\n").replace('\r', "\n"),
    ))
}

fn candidates(
    root: &Path,
    policy: &Policy,
    paths: Vec<PathBuf>,
    cancel: &AtomicBool,
    out: &mut Preview,
) -> Vec<PathBuf> {
    let mut list = Vec::new();
    let mut pending: Vec<_> = paths.into_iter().rev().collect();
    let mut budget = policy.limits.max_entries;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let shown = label(Some(root), &path);
        if budget == 0
            || list.len() >= policy.limits.max_files
            || std::time::Instant::now() >= deadline
        {
            out.skip(shown, "collect.truncated");
            break;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            out.skip(shown, "collect.excluded");
            continue;
        };
        if relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || policy.pruned(relative)
            || !ordinary(&path)
        {
            out.skip(shown, "collect.excluded");
            continue;
        }
        if path.is_file() {
            list.push(path);
            continue;
        }
        let Ok(entries) = fs::read_dir(path) else {
            out.skip(shown, "collect.read");
            continue;
        };
        let mut children = Vec::new();
        for child in entries {
            if cancel.load(Ordering::Acquire) {
                return vec![];
            }
            if budget == 0 || std::time::Instant::now() >= deadline {
                break;
            }
            budget -= 1;
            match child {
                Ok(entry) => children.push(entry.path()),
                Err(_) => out.skip(shown.clone(), "collect.scan"),
            }
        }
        if budget == 0 || std::time::Instant::now() >= deadline {
            out.skip(shown, "collect.truncated");
            break;
        }
        children.sort();
        pending.extend(children.into_iter().rev());
    }
    list
}

pub(super) fn run(
    root: Option<PathBuf>,
    policy: Option<Policy>,
    request: Request,
    buffers: Vec<Buffer>,
    cancel: &AtomicBool,
) -> Preview {
    let mut out = Preview {
        root: root.clone(),
        ..Preview::default()
    };
    let requests: Vec<_> = match request {
        Request::Paths(paths) => {
            let (Some(root), Some(policy)) = (root.as_deref(), policy) else {
                out.skip(".".into(), "collect.scan");
                return out;
            };
            candidates(root, &policy, paths, cancel, &mut out)
                .into_iter()
                .map(|path| (Some(path), None))
                .collect()
        }
        Request::Hits(rows) => rows
            .into_iter()
            .map(|row| (row.path.clone(), Some(row)))
            .collect(),
    };
    let mut identities = Vec::new();
    let mut bytes = 0;
    let mut previous: Option<(PathBuf, Version, String)> = None;
    let mut buffer_ids: Option<Vec<(FileIdentity, &Buffer)>> = None;
    for (path, hit) in requests {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let named = hit.as_ref().and_then(|h| h.doc);
        let mut buffer = buffers.iter().find(|b| match named {
            Some(id) => b.id == id,
            None => path
                .as_deref()
                .zip(b.path.as_deref())
                .is_some_and(|(a, b)| save_status::same_path(a, b)),
        });
        let shown = path
            .as_deref()
            .map(|p| label(root.as_deref(), p))
            .or_else(|| buffer.map(|b| b.name.clone()))
            .unwrap_or_else(|| "—".into());
        let result = (|| {
            if out.items.len() >= LIMIT {
                return Err("collect.limit");
            }
            if path.as_deref().is_some_and(image) {
                return Err("collect.binary");
            }
            let id = path
                .as_deref()
                .filter(|p| ordinary(p))
                .and_then(|p| FileIdentity::read(p).ok());
            if named.is_none()
                && buffer.is_none()
                && let Some(id) = id
            {
                let pinned = buffer_ids.get_or_insert_with(|| {
                    buffers
                        .iter()
                        .filter_map(|b| {
                            let p = b.path.as_deref()?;
                            Some((FileIdentity::read(p).ok()?, b))
                        })
                        .collect()
                });
                buffer = pinned
                    .iter()
                    .find_map(|(identity, b)| (*identity == id).then_some(*b));
            }
            if named.is_some() && buffer.is_none() {
                return Err("collect.changed");
            }
            // A frozen search result refers to the entire original file, not
            // merely a plausible line at the old offset. A newly opened tab
            // must agree with that file as well.
            if buffer.is_none() || (hit.is_some() && named.is_none()) {
                let p = path.as_deref().ok_or("collect.read")?;
                if previous.as_ref().is_none_or(|(k, _, _)| k != p) {
                    let (v, text) = read_disk(p, cancel)?;
                    previous = Some((p.to_owned(), v, text));
                }
                let Some((_, Version::File(identity, digest), body)) = previous.as_ref() else {
                    return Err("collect.read");
                };
                if Some(*identity) != id
                    || hit.as_ref().is_some_and(|h| h.raw_digest != Some(*digest))
                    || buffer.is_some_and(|b| {
                        b.snapshot
                            .as_ref()
                            .is_none_or(|(_, rope)| rope != body.as_str())
                    })
                {
                    return Err("collect.changed");
                }
            }
            let (version, dirty, range, text) = if let Some(b) = buffer {
                let (rev, rope) = b.snapshot.as_ref().ok_or("collect.read")?;
                if hit
                    .as_ref()
                    .and_then(|h| h.revision)
                    .is_some_and(|r| r != *rev)
                {
                    return Err("collect.changed");
                }
                let range = hit
                    .as_ref()
                    .map_or(0..rope.len_bytes(), |h| h.range.clone());
                if range.len() > BYTES {
                    return Err("collect.limit");
                }
                let text = rope
                    .get_byte_slice(range.clone())
                    .ok_or("collect.changed")?
                    .to_string();
                (Version::Buffer(b.id, *rev), b.dirty, range, text)
            } else {
                let (_, v, body) = previous.as_ref().ok_or("collect.read")?;
                let range = hit.as_ref().map_or(0..body.len(), |h| h.range.clone());
                let text = body.get(range.clone()).ok_or("collect.changed")?.to_owned();
                (v.clone(), false, range, text)
            };
            if hit.as_ref().is_some_and(|h| h.text != text) {
                return Err("collect.changed");
            }
            if text.is_empty() {
                return Err("collect.empty");
            }
            if is_binary_text(&text) {
                return Err("collect.binary");
            }
            if out.items.iter().zip(&identities).any(|(old, identity)| {
                (old.version == version || (id.is_some() && *identity == id)) && old.range == range
            }) {
                return Err("collect.duplicate");
            }
            if bytes + text.len() > BYTES {
                return Err("collect.limit");
            }
            bytes += text.len();
            identities.push(id);
            Ok(Item {
                version,
                path,
                dirty,
                range,
                text: text.into(),
                label: shown.clone(),
            })
        })();
        match result {
            Ok(item) => out.items.push(item),
            Err(reason) => out.skip(shown, reason),
        }
    }
    out
}
