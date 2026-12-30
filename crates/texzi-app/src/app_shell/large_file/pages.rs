//! Stable page numbers are session-local. A saved edit moves subsequent byte and
//! line offsets, but never changes which pending edits own those ranges.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use texzi_document::{
    Eol,
    files::{
        self, Encoding, Format, LoadedBytes,
        paged::{FileSource, LinePosition, LineReadError, PagedFile},
        save::{self, SaveFileIdentity},
    },
};

mod journal;
pub(super) fn directory() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|path| PathBuf::from(path).join("texzi").join("page-drafts"))
}
pub(in crate::app_shell) fn has_record(path: &Path) -> bool {
    directory().is_some_and(|dir| Journal::base(&dir, path).with_extension("json").is_file())
}
use journal::Journal;

pub(super) const MAX_FILE: u64 = 2 << 30;
const MAX_PAGE: usize = 8 << 20;
const MAX_STAGED: usize = 16 << 20;
const MAX_SPANS: usize = 524_288;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Span {
    pub start: u64,
    pub end: u64,
    pub first_line: u64,
    pub last_line: u64,
    pub continued: bool,
    // A nonfinal terminating line break is outside the editable text.
    edge: &'static str,
}

#[derive(Clone)]
pub(super) struct Book {
    source: Arc<FileSource>,
    pub path: PathBuf,
    pub format: Format,
    pub index: Arc<Vec<Span>>,
    drafts: BTreeMap<usize, Arc<str>>,
    journal: Arc<Journal>,
}

pub(super) struct Page {
    pub text: String,
    #[cfg(test)]
    pub span: Span,
    pub eol: Eol,
    pub endings: &'static str,
    pub staged: bool,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn checked(text: &str) -> io::Result<()> {
    if files::is_binary_text(text) || text.len() > MAX_PAGE {
        return Err(invalid(
            "分页内容含空字符或超过 8 MiB，请缩短本页或使用只读预览",
        ));
    }
    Ok(())
}

fn edge(text: &str, more: bool) -> &'static str {
    if !more {
        ""
    } else if text.ends_with("\r\n") {
        "\r\n"
    } else if text.ends_with('\n') {
        "\n"
    } else if text.ends_with('\r') {
        "\r"
    } else {
        ""
    }
}

fn breaks(text: &str) -> [usize; 3] {
    let mut result = [0; 3];
    let mut cr = false;
    for b in text.bytes() {
        if b == b'\n' {
            if cr {
                result[2] -= 1;
                result[1] += 1;
            } else {
                result[0] += 1;
            }
        } else if b == b'\r' {
            result[2] += 1;
        }
        cr = b == b'\r';
    }
    result
}

impl Book {
    pub fn open(
        path: PathBuf,
        preview: &FileSource,
        choice: Option<Encoding>,
        rows: usize,
        directory: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        preview.verify_path(&path)?;
        let source = Arc::new(FileSource::open_for_writeback(&path)?);
        preview.verify_path(&path)?;
        if !preview.is_same_file(&source) || source.len > MAX_FILE {
            return Err(invalid("原件已更换或超过 2 GiB，仅可预览"));
        }
        let reader = PagedFile::for_text_preview(source.clone(), choice)?
            .map_err(|_| invalid("无法无损解码，仅可预览"))?;
        if !matches!(
            reader.encoding,
            Encoding::Utf8 | Encoding::Utf16Le | Encoding::Utf16Be
        ) {
            return Err(invalid("分页编辑支持 UTF-8 和 UTF-16，当前编码仅可预览"));
        }
        let format = Format {
            encoding: reader.encoding,
            bom: false,
        };
        let journal = Arc::new(Journal::claim(directory, &path)?);
        let mut book = Self {
            source,
            path,
            format,
            index: Arc::default(),
            drafts: BTreeMap::new(),
            journal,
        };
        let restored = book.journal.load(&book)?;
        let mut spans = Vec::new();
        let mut start = reader.first;
        let mut line = 1;
        let mut continuation = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::other("已取消建立分页索引"));
            }
            if spans.len() >= MAX_SPANS {
                return Err(invalid("分页索引超出预算，请增加每页行数"));
            }
            let (text, end, more) = if let Some(record) = &restored {
                let end = *record
                    .ends
                    .get(spans.len())
                    .ok_or_else(|| invalid("分页恢复索引不完整"))?;
                (
                    book.read_text(start, end)?,
                    end,
                    spans.len() + 1 < record.ends.len(),
                )
            } else {
                // For dense input, grow the minimum only when the requested
                // row count would exhaust the index budget.
                // A run of N line feeds contains N+1 logical rows.
                // Count the terminal empty row even when the file ends
                // exactly at the last available page boundary.
                let remaining = (reader.len - start + 1).div_ceil((MAX_SPANS - spans.len()) as u64);
                let rows = if spans.len() >= MAX_SPANS / 2 {
                    rows.max(remaining.min(10_000) as usize)
                } else {
                    rows
                };
                let result = reader
                    .read_lines(LinePosition::Next(start), rows, cancel)
                    .map_err(|e| match e {
                        LineReadError::File(e) => e,
                        LineReadError::Calibrate(_) => invalid("编码需要校准"),
                    })?;
                (result.data.text, result.data.end, result.has_next)
            };
            if end < start
                || end > reader.len
                || (!more && end != reader.len)
                || (more && end == start && restored.is_none())
            {
                return Err(invalid("分页边界无效"));
            }
            let edge = edge(&text, more);
            // Apply the same editable-text limit as stage(). A separator
            // owned by the file is not part of the editor's 8 MiB budget.
            checked(&text[..text.len() - edge.len()])?;
            let next = line + breaks(&text).iter().sum::<usize>() as u64;
            spans.push(Span {
                start,
                end,
                first_line: line,
                last_line: next - u64::from(!edge.is_empty()),
                continued: continuation || more && edge.is_empty(),
                edge,
            });
            if !more {
                break;
            }
            continuation = edge.is_empty();
            start = end;
            line = next;
        }
        book.index = Arc::new(spans);
        if let Some(record) = restored {
            book.restore(record)?;
        }
        book.source.verify_path(&book.path)?;
        Ok(book)
    }

    fn read_text(&self, start: u64, end: u64) -> io::Result<String> {
        if end < start || end > self.source.len || end - start > (2 * MAX_PAGE + 4) as u64 {
            return Err(invalid("分页字节范围无效"));
        }
        let mut bytes = vec![0; (end - start) as usize];
        self.source.read_at(start, &mut bytes)?;
        LoadedBytes::decode_exact(bytes.into(), self.format)
            .map(|loaded| loaded.text().to_owned())
            .map_err(|_| invalid("无法严格解码此页"))
    }

    pub fn size(&self) -> u64 {
        self.source.len
    }
    pub fn dirty_count(&self) -> usize {
        self.drafts.len()
    }
    pub fn first_dirty(&self) -> Option<usize> {
        self.drafts.keys().next().copied()
    }

    pub fn page(&self, n: usize) -> io::Result<Page> {
        let span = *self.index.get(n).ok_or_else(|| invalid("页码超出范围"))?;
        let staged = self.drafts.get(&n);
        let mut text = match staged {
            Some(text) => text.to_string() + span.edge,
            None => self.read_text(span.start, span.end)?,
        };
        let counts = breaks(&text);
        let endings = match counts {
            [0, 0, 0] => "—",
            [_, 0, 0] => "LF",
            [0, _, 0] => "CRLF",
            [0, 0, _] => "CR",
            _ => "混合",
        };
        let eol = if counts[1] > counts[0] && counts[1] >= counts[2] {
            Eol::CrLf
        } else if counts[2] > counts[0] {
            Eol::Cr
        } else {
            Eol::Lf
        };
        text.truncate(text.len() - span.edge.len());
        Ok(Page {
            text,
            #[cfg(test)]
            span,
            eol,
            endings,
            staged: staged.is_some(),
        })
    }

    fn edits_with(&self, n: usize, text: String) -> io::Result<BTreeMap<usize, Arc<str>>> {
        checked(&text)?;
        let span = *self.index.get(n).ok_or_else(|| invalid("页码超出范围"))?;
        let original = self.read_text(span.start, span.end)?;
        let mut drafts = self.drafts.clone();
        if original.strip_suffix(span.edge) == Some(text.as_str()) {
            drafts.remove(&n);
        } else {
            drafts.insert(n, text.into());
        }
        Ok(drafts)
    }

    pub fn stage(&mut self, n: usize, text: String) -> io::Result<()> {
        let drafts = self.edits_with(n, text)?;
        if drafts.values().map(|s| s.len()).sum::<usize>() > MAX_STAGED {
            return Err(invalid("暂存已达 16 MiB，请先保存或导出修改"));
        }
        self.drafts = drafts;
        Ok(())
    }

    pub fn checkpoint(&self) -> io::Result<()> {
        self.journal.save(self, None)
    }
    pub fn discard(&self) -> io::Result<()> {
        self.journal.clear()
    }

    fn encoded(&self, n: usize) -> io::Result<Vec<u8>> {
        let text = &self.drafts[&n];
        let span = self.index[n];
        // In a BOM-less document a leading signature would change the next
        // open's decoder. Never silently consume it as metadata.
        if span.start == 0 && text.starts_with('\u{feff}') {
            return Err(invalid("开头字符会改变 BOM 识别"));
        }
        files::encode(&[text.as_ref(), span.edge].concat(), self.format)
            .map_err(|_| invalid("本页无法按原编码保存"))
    }

    fn copy(&self, mut from: u64, to: u64, out: &mut dyn Write) -> io::Result<()> {
        let mut chunk = vec![0; 256 * 1024];
        while from < to {
            let len = (to - from).min(chunk.len() as u64) as usize;
            self.source.read_at(from, &mut chunk[..len])?;
            out.write_all(&chunk[..len])?;
            from += len as u64;
        }
        Ok(())
    }

    /// The writeback handle, which must close with the tab.
    pub fn file(&self) -> Arc<FileSource> {
        self.source.clone()
    }

    /// A full journal must not trap an additional valid page in the editor.
    /// Overlay it on an ephemeral snapshot just for the create-only copy.
    pub fn export_with_current(&self, path: &Path, n: usize, text: String) -> io::Result<()> {
        let mut copy = self.clone();
        copy.drafts = self.edits_with(n, text)?;
        copy.export(path)
    }

    // Export is deliberately create-only and includes ALL pending pages. It
    // never advances the active document's baseline, even after a conflict.
    pub fn export(&self, path: &Path) -> io::Result<()> {
        let mut len = self.source.len;
        for &n in self.drafts.keys() {
            let span = self.index[n];
            len = len - (span.end - span.start) + self.encoded(n)?.len() as u64;
        }
        save::write_page_stream(
            path,
            None,
            len,
            &|out| {
                let mut at = 0;
                for &n in self.drafts.keys() {
                    let span = self.index[n];
                    self.copy(at, span.start, out)?;
                    out.write_all(&self.encoded(n)?)?;
                    at = span.end;
                }
                self.copy(at, self.source.len, out)
            },
            |_| Ok(()),
        )?;
        Ok(())
    }

    pub fn save(&self, n: usize) -> io::Result<Self> {
        self.checkpoint()?;
        if !self.drafts.contains_key(&n) {
            return Ok(self.clone());
        }
        let span = self.index[n];
        let bytes = self.encoded(n)?;
        let len = self.source.len - (span.end - span.start) + bytes.len() as u64;
        if len > MAX_FILE {
            return Err(invalid("写回后超过 2 GiB，请另存副本"));
        }
        let mut next = self.clone();
        let text = next.drafts.remove(&n).unwrap();
        let spans = Arc::make_mut(&mut next.index);
        let last_line = span.first_line + breaks(&text).iter().sum::<usize>() as u64;
        let end = span.start + bytes.len() as u64;
        spans[n].end = end;
        spans[n].last_line = last_line;
        for s in &mut spans[n + 1..] {
            s.start = s.start - span.end + end;
            s.end = s.end - span.end + end;
            s.first_line = s.first_line - span.last_line + last_line;
            s.last_line = s.last_line - span.last_line + last_line;
        }
        let id = save::write_page_stream(
            &self.path,
            Some(&self.source),
            len,
            &|out| {
                self.copy(0, span.start, out)?;
                out.write_all(&bytes)?;
                self.copy(span.end, self.source.len, out)
            },
            |id| self.journal.save(self, Some((&next, id))),
        )?;
        let source = FileSource::open_for_writeback(&self.path)?;
        if source.save_identity()? != id || source.len != len {
            return Err(invalid("写回后原件已被替换，暂存仍保留"));
        }
        source.verify_path(&self.path)?;
        next.source = Arc::new(source);
        // If compacting fails, the two-version record is still recoverable.
        let _ = next.checkpoint();
        Ok(next)
    }
}

#[cfg(test)]
mod tests;
