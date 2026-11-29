//! Local line boundaries for read-only navigation. Offsets always refer to the pinned file.
use super::{Encoding, Page, PagedFile, Position, decode, invalid, unit};
use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::atomic::{AtomicBool, Ordering},
};

pub const MAX_PAGE_LINES: usize = 10_000;
const BLOCK: u64 = 32 * 1024;
const MAX_LINE_BYTES: u64 = 64 * 1024;
const MAX_PAGE_BYTES: u64 = 4 * 1024 * 1024;

// Retain only byte boundaries, never page bodies. This makes reversing direction
// retrace even a partial first/last page after a byte jump or long-line fragment.
#[derive(Clone, Copy)]
pub(super) struct Span {
    setting: usize,
    start: u64,
    end: u64,
    rows: usize,
    has_next: bool,
    limited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinePosition {
    First,
    /// An exclusive end returned by the preceding page, including a final empty row.
    Next(u64),
    Previous(u64),
    Last,
    /// The logical line (or bounded long-line fragment) containing this source byte.
    At(u64),
}

#[derive(Debug)]
pub enum LineReadError {
    File(io::Error),
    /// An ambiguous legacy scalar requires the caller's explicit, cancellable calibration.
    Calibrate(Position),
}

impl From<io::Error> for LineReadError {
    fn from(value: io::Error) -> Self {
        Self::File(value)
    }
}

#[derive(Debug, PartialEq)]
pub struct LinePage {
    pub data: Page,
    pub rows: usize,
    pub has_next: bool,
    pub limited: bool,
}

impl LinePage {
    /// The separator at a nonfinal page edge belongs to its source range. Installing it
    /// in the editor would create an extra empty row already owned by the following page.
    pub fn display_text(&self) -> String {
        let raw = self.data.text.as_str();
        let text = if self.has_next {
            raw.strip_suffix("\r\n")
                .or_else(|| raw.strip_suffix(['\r', '\n']))
                .unwrap_or(raw)
        } else {
            raw
        };
        if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.to_owned()
        }
    }
}

struct Lines<'a> {
    file: &'a PagedFile,
    cancel: &'a AtomicBool,
    rows: usize,
    budget: u64,
    width: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Enough,
    FileEdge,
    Budget,
}

struct Scan {
    last: u64,
    found: usize,
    stop: Stop,
}

impl PagedFile {
    pub fn read_lines(
        &self,
        position: LinePosition,
        rows: usize,
        cancel: &AtomicBool,
    ) -> Result<LinePage, LineReadError> {
        if !(1..=MAX_PAGE_LINES).contains(&rows) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "无效的每页行数").into());
        }
        let wide = matches!(self.encoding, Encoding::Utf16Le | Encoding::Utf16Be);
        if wide {
            let edge = match position {
                LinePosition::Next(at) | LinePosition::Previous(at) => {
                    at.clamp(self.first, self.len)
                }
                _ => self.first,
            };
            if !(self.len - self.first).is_multiple_of(2) || !(edge - self.first).is_multiple_of(2)
            {
                return Err(invalid().into());
            }
        }
        self.source.check(self.source.lock()?.metadata()?)?;
        let lines = Lines {
            file: self,
            cancel,
            rows,
            budget: (rows as u64 * 1024).clamp(MAX_LINE_BYTES, MAX_PAGE_BYTES),
            width: if wide { 2 } else { 1 },
        };
        let recent = self
            .line_spans
            .lock()
            .unwrap()
            .iter()
            .rev()
            .copied()
            .find(|span| {
                span.setting == rows
                    && match position {
                        LinePosition::Next(at) => span.start == at,
                        LinePosition::Previous(at) => {
                            span.end == at && span.start < at && span.has_next
                        }
                        _ => false,
                    }
            });
        let page = if let Some(span) = recent {
            lines.page(span.start, span.end, span.rows, span.has_next, span.limited)?
        } else {
            match position {
                LinePosition::First => lines.forward(self.first)?,
                LinePosition::Next(at) => lines.forward(at.clamp(self.first, self.len))?,
                LinePosition::Last => lines.backward(self.len, true)?,
                LinePosition::Previous(at) => {
                    lines.backward(at.clamp(self.first, self.len), false)?
                }
                LinePosition::At(at) => lines.near(at.clamp(self.first, self.len))?,
            }
        };
        lines.check_cancel()?;
        self.source.check(self.source.lock()?.metadata()?)?;
        self.remember(page.data.start);
        self.remember(page.data.end);
        let mut spans = self.line_spans.lock().unwrap();
        if spans.len() >= 32 {
            spans.pop_front();
        }
        spans.push_back(Span {
            setting: rows,
            start: page.data.start,
            end: page.data.end,
            rows: page.rows,
            has_next: page.has_next,
            limited: page.limited,
        });
        Ok(page)
    }
}

#[cfg(test)]
mod tests;

impl Lines<'_> {
    fn check_cancel(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::new(io::ErrorKind::Interrupted, "已取消读页"))
        } else {
            Ok(())
        }
    }

    /// Seek and read stay atomic on Windows. Release the handle lock between blocks;
    /// scanning and decoding never retain it.
    fn bytes(&self, start: u64, end: u64) -> io::Result<Vec<u8>> {
        self.check_cancel()?;
        let mut bytes = vec![0; (end - start) as usize];
        let mut offset = start;
        for chunk in bytes.chunks_mut(BLOCK as usize) {
            self.check_cancel()?;
            let mut file = self.file.source.lock()?;
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(chunk)?;
            offset += chunk.len() as u64;
        }
        Ok(bytes)
    }

    fn code_unit(&self, bytes: &[u8]) -> u16 {
        if self.width == 1 {
            u16::from(bytes[0])
        } else {
            unit(bytes, self.file.encoding)
        }
    }

    // In UTF-8, GBK and GB18030, ASCII LF/CR cannot be part of a multibyte scalar.
    // For UTF-16 inspect only aligned code units, including the unit across a block edge.
    fn is_start(&self, bytes: &[u8], base: u64, at: u64) -> bool {
        if at == self.file.first {
            return true;
        }
        let index = (at - base) as usize;
        match self.code_unit(&bytes[index - self.width as usize..]) {
            10 => true,
            13 => at == self.file.len || self.code_unit(&bytes[index..]) != 10,
            _ => false,
        }
    }

    fn at_line_start(&self, at: u64) -> io::Result<bool> {
        let base = at.saturating_sub(self.width).max(self.file.first);
        let end = (at + self.width).min(self.file.len);
        Ok(self.is_start(&self.bytes(base, end)?, base, at))
    }

    /// Scan towards one edge, yielding the Nth line start or the last complete boundary
    /// we could prove within the budgets. No global line count or index is constructed.
    fn scan(
        &self,
        edge: u64,
        backward: bool,
        include_edge: bool,
        count: usize,
    ) -> io::Result<Scan> {
        let mut result = Scan {
            last: edge,
            found: 0,
            stop: Stop::FileEdge,
        };
        let mut cursor = edge;
        let limit = if backward {
            edge.saturating_sub(self.budget).max(self.file.first)
        } else {
            edge.saturating_add(self.budget).min(self.file.len)
        };
        loop {
            let (lo, hi) = if backward {
                (cursor.saturating_sub(BLOCK).max(limit), cursor)
            } else {
                (cursor, (cursor + BLOCK).min(limit))
            };
            let base = lo.saturating_sub(self.width).max(self.file.first);
            let end = hi.saturating_add(self.width).min(self.file.len);
            let bytes = self.bytes(base, end)?;
            let steps = ((hi - lo) / self.width) as usize;
            for i in 0..=steps {
                let at = if backward {
                    hi - i as u64 * self.width
                } else {
                    lo + i as u64 * self.width
                };
                if at == cursor && !(cursor == edge && include_edge) {
                    continue;
                }
                if self.is_start(&bytes, base, at) {
                    if at.abs_diff(result.last) > MAX_LINE_BYTES {
                        result.stop = Stop::Budget;
                        return Ok(result);
                    }
                    result.found += 1;
                    result.last = at;
                    if result.found == count {
                        result.stop = Stop::Enough;
                        return Ok(result);
                    }
                }
            }
            cursor = if backward { lo } else { hi };
            let at_file_edge = cursor
                == if backward {
                    self.file.first
                } else {
                    self.file.len
                };
            if cursor.abs_diff(result.last) >= MAX_LINE_BYTES && !at_file_edge {
                result.stop = Stop::Budget;
                return Ok(result);
            }
            if cursor == limit {
                if !at_file_edge || cursor.abs_diff(result.last) > MAX_LINE_BYTES {
                    result.stop = Stop::Budget;
                }
                return Ok(result);
            }
        }
    }

    fn page(
        &self,
        start: u64,
        end: u64,
        rows: usize,
        has_next: bool,
        limited: bool,
    ) -> io::Result<LinePage> {
        let text = decode(&self.bytes(start, end)?, self.file.encoding).map_err(|_| invalid())?;
        Ok(LinePage {
            data: Page { start, end, text },
            rows,
            has_next,
            limited,
        })
    }

    fn fragment(&self, pos: Position) -> Result<Page, LineReadError> {
        self.check_cancel()?;
        match self.file.read(pos) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                Err(LineReadError::Calibrate(pos))
            }
            other => Ok(other?),
        }
    }

    fn forward(&self, start: u64) -> Result<LinePage, LineReadError> {
        let partial = !self.at_line_start(start)?;
        let scan = self.scan(start, false, false, if partial { 1 } else { self.rows })?;
        if scan.stop == Stop::FileEdge {
            return Ok(self.page(start, self.file.len, scan.found + 1, false, partial)?);
        }
        if scan.found > 0 {
            return Ok(self.page(
                start,
                scan.last,
                scan.found,
                true,
                partial || scan.stop == Stop::Budget,
            )?);
        }
        let data = self.fragment(Position::Boundary(start))?;
        Ok(LinePage {
            has_next: data.end < self.file.len,
            data,
            rows: 1,
            limited: true,
        })
    }

    fn backward(&self, end: u64, tail: bool) -> Result<LinePage, LineReadError> {
        let partial = !tail && end < self.file.len && !self.at_line_start(end)?;
        let scan = self.scan(end, true, tail, if partial { 1 } else { self.rows })?;
        if scan.found > 0 || end == self.file.first {
            return Ok(self.page(
                scan.last,
                end,
                scan.found.max(1),
                !tail,
                partial || scan.stop == Stop::Budget,
            )?);
        }
        let data = self.fragment(Position::Before(end))?;
        Ok(LinePage {
            data,
            rows: 1,
            has_next: !tail,
            limited: true,
        })
    }

    fn near(&self, at: u64) -> Result<LinePage, LineReadError> {
        if at == self.file.len {
            return self.backward(at, true);
        }
        // Round down to a code-unit boundary, not the next scalar/line: a request
        // for the second byte of LF in UTF-16 still belongs to the preceding row.
        let aligned = at - (at - self.file.first) % self.width;
        let previous = self.scan(aligned, true, true, 1)?;
        if previous.found > 0 {
            let page = self.forward(previous.last)?;
            if page.data.end > at {
                return Ok(page);
            }
        }
        // The requested byte is inside a protected long row. Four bytes of overlap
        // guarantee the aligned position falls at or before the requested scalar.
        let fallback = at.saturating_sub(3).max(self.file.first);
        let start = self.fragment(Position::Near(fallback))?.start;
        self.forward(start)
    }
}
