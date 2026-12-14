//! Recovery is private to this profile. The same lease covers both file
//! identities around ReplaceFileW. No stale journal is silently applied.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::windows::fs::OpenOptionsExt;

const MAX_RECORD: u64 = 224 << 20;
pub(super) struct Journal {
    path: PathBuf,
    _lease: File,
}
#[derive(Serialize, Deserialize)]
struct Draft {
    n: usize,
    original: [u8; 32],
    text: Arc<str>,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Version {
    volume: u64,
    file: [u8; 16],
    encoding: String,
    first: u64,
    pub ends: Vec<u64>,
    edits: Vec<Draft>,
}

impl Journal {
    pub(super) fn base(directory: &Path, path: &Path) -> PathBuf {
        directory.join(format!(
            "{:x}",
            Sha256::digest(path.as_os_str().as_encoded_bytes())
        ))
    }
    pub(super) fn claim(directory: &Path, path: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let base = Self::base(directory, path);
        let lease = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(base.with_extension("lock"))
            .map_err(|e| io::Error::other(format!("无法独占分页草稿，请检查其他窗口 · {e}")))?;
        Ok(Self {
            path: base.with_extension("json"),
            _lease: lease,
        })
    }

    fn previous(&self) -> io::Result<Option<Vec<u8>>> {
        match self.path.symlink_metadata() {
            Ok(m) if m.file_type().is_file() && m.len() <= MAX_RECORD => {
                fs::read(&self.path).map(Some)
            }
            Ok(_) => Err(invalid("分页恢复记录无效")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub(super) fn load(&self, book: &Book) -> io::Result<Option<Version>> {
        let Some(bytes) = self.previous()? else {
            return Ok(None);
        };
        let versions: Vec<Version> = serde_json::from_slice(&bytes)?;
        let id = book.source.save_identity()?;
        let version = versions.into_iter().find(|v| {
            v.file == id.file
                && v.volume == id.volume
                && v.encoding == format!("{:?}", book.format.encoding)
                && v.ends.last() == Some(&book.size())
                && v.ends.len() <= MAX_SPANS
        });
        version.map(Some).ok_or_else(|| {
            io::Error::other(format!(
                "原件或编码已变，未覆盖。分页草稿保留在 {}",
                self.path.display()
            ))
        })
    }

    pub(super) fn clear(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
    pub(super) fn save(
        &self,
        book: &Book,
        next: Option<(&Book, SaveFileIdentity)>,
    ) -> io::Result<()> {
        if book.drafts.is_empty() {
            return self.clear();
        }
        let mut records = vec![book.version(book.source.save_identity()?, book)?];
        if let Some((next, id)) = next {
            // The only changed range is the page removed from next.drafts.
            records.push(next.version(id, book)?);
        }
        let bytes = serde_json::to_vec(&records)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid("分页恢复记录超过预算"));
        }
        save::write(&self.path, &bytes, self.previous()?.as_deref())
    }
}

impl Book {
    fn fingerprint(&self, n: usize) -> io::Result<[u8; 32]> {
        let span = self.index.get(n).ok_or_else(|| invalid("恢复页超出范围"))?;
        Ok(Sha256::digest(self.read_text(span.start, span.end)?.as_bytes()).into())
    }
    fn version(&self, id: SaveFileIdentity, baseline: &Book) -> io::Result<Version> {
        let mut edits = Vec::new();
        for (&n, text) in &self.drafts {
            edits.push(Draft {
                n,
                original: baseline.fingerprint(n)?,
                text: text.clone(),
            });
        }
        Ok(Version {
            volume: id.volume,
            file: id.file,
            encoding: format!("{:?}", self.format.encoding),
            first: self.index[0].start,
            ends: self.index.iter().map(|s| s.end).collect(),
            edits,
        })
    }
    pub(super) fn restore(&mut self, record: Version) -> io::Result<()> {
        if record.first != self.index[0].start {
            return Err(invalid("原件 BOM 已变，保留分页草稿"));
        }
        for edit in record.edits {
            if self.fingerprint(edit.n)? != edit.original || self.drafts.contains_key(&edit.n) {
                return Err(io::Error::other(format!(
                    "页内容已变，保留分页草稿 {}",
                    self.journal.path.display()
                )));
            }
            self.stage(edit.n, edit.text.to_string())?;
        }
        Ok(())
    }
}
