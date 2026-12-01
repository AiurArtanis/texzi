//! Bounded, deterministic CLI inspection. Only normalized LF advances a logical line.
use super::{
    Encoding, FileError, IMPORT_CHUNK, bom_signature, decode, decode_chunk_len, is_binary_sample,
    is_binary_text, paged::FileSource,
};
use crate::{MAX_EDIT_BYTES, MAX_EDIT_LINES};
use std::borrow::Cow;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LineEndings {
    pub lf: usize,
    pub crlf: usize,
    pub cr: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScanStatus {
    Complete(LineEndings),
    ModelLimit,
    Binary,
    EncodingChoiceRequired,
}

#[derive(Debug)]
pub struct TextScan {
    pub status: ScanStatus,
    /// A BOM, an explicit choice or strict whole-file UTF-8 validation established this value.
    pub encoding: Option<Encoding>,
    pub bom: bool,
    pub byte_preview: bool,
}

impl FileSource {
    /// Visit the original bytes and the corresponding decoded, LF-normalized source.
    /// A BOM is delivered with empty text. Consumers must discard the visited prefix
    /// unless the final status is Complete; no callback needs to retain it for inspect.
    pub fn scan_text(
        &self,
        choice: Option<Encoding>,
        visit: impl FnMut(&[u8], &str),
    ) -> Result<TextScan, FileError> {
        self.scan_limited(choice, MAX_EDIT_BYTES, MAX_EDIT_LINES, visit)
    }

    fn scan_limited(
        &self,
        choice: Option<Encoding>,
        max_bytes: u64,
        max_lines: usize,
        mut visit: impl FnMut(&[u8], &str),
    ) -> Result<TextScan, FileError> {
        let prefix = self.preview_bytes(0).map_err(FileError::Io)?;
        let utf32 = prefix.starts_with(b"\0\0\xfe\xff") || prefix.starts_with(b"\xff\xfe\0\0");
        let signature = bom_signature(&prefix).filter(|_| !utf32);
        let detected = signature.map(|(encoding, _)| encoding);
        let hint = detected.or(choice);
        let bom = signature.is_some() || utf32;
        let binary = is_binary_sample(&prefix, choice);
        let partial = |status, byte_preview| TextScan {
            status,
            encoding: hint,
            bom,
            byte_preview,
        };
        if self.len > max_bytes || max_lines == 0 {
            return Ok(partial(ScanStatus::ModelLimit, binary));
        }
        if binary {
            return Ok(partial(ScanStatus::Binary, true));
        }
        if choice.zip(detected).is_some_and(|(a, b)| a != b) {
            return Err(FileError::BomMismatch);
        }
        let encoding = hint.unwrap_or(Encoding::Utf8);
        let skip = signature.map_or(0, |(_, n)| n);
        if skip != 0 {
            visit(&prefix[..skip], "");
        }
        let mut offset = skip as u64;
        let mut bytes = vec![0; IMPORT_CHUNK + 3];
        let mut counts = LineEndings::default();
        let mut previous_cr = false;
        while offset < self.len {
            let size = (self.len - offset).min(bytes.len() as u64) as usize;
            self.read_at(offset, &mut bytes[..size])
                .map_err(FileError::Io)?;
            let used = decode_chunk_len(&bytes[..size], encoding)?;
            let raw = &bytes[..used];
            let decoded = if encoding == Encoding::Utf8 {
                std::str::from_utf8(raw)
                    .map(Cow::Borrowed)
                    .map_err(|_| FileError::InvalidBytes)
            } else {
                decode(raw, encoding).map(Cow::Owned)
            };
            let decoded = match decoded {
                Err(FileError::InvalidBytes) if hint.is_none() => {
                    return Ok(partial(ScanStatus::EncodingChoiceRequired, true));
                }
                other => other?,
            };
            if is_binary_text(&decoded) {
                return Ok(partial(ScanStatus::Binary, true));
            }
            let normalized = counts.normalize(&decoded, &mut previous_cr);
            if counts.logical_lines() > max_lines {
                return Ok(partial(ScanStatus::ModelLimit, false));
            }
            visit(raw, &normalized);
            offset += used as u64;
        }
        Ok(TextScan {
            status: ScanStatus::Complete(counts),
            encoding: Some(encoding),
            bom,
            byte_preview: false,
        })
    }
}

impl LineEndings {
    pub fn logical_lines(&self) -> usize {
        1 + self.lf + self.crlf + self.cr
    }

    fn normalize<'a>(&mut self, text: &'a str, previous_cr: &mut bool) -> Cow<'a, str> {
        let joined = *previous_cr && text.starts_with('\n');
        *previous_cr = text.ends_with('\r');
        let text = if joined {
            // The preceding block already emitted one LF for the trailing CR.
            self.cr -= 1;
            self.crlf += 1;
            &text[1..]
        } else {
            text
        };
        let bytes = text.as_bytes();
        if !bytes.contains(&b'\r') {
            self.lf += memchr::memchr_iter(b'\n', bytes).count();
            return Cow::Borrowed(text);
        }
        let mut result = String::with_capacity(bytes.len());
        let mut start = 0;
        while let Some(pos) = memchr::memchr2(b'\r', b'\n', &bytes[start..]) {
            let at = start + pos;
            result.push_str(&text[start..at]);
            result.push('\n');
            start = at + 1;
            match bytes[at] {
                b'\n' => self.lf += 1,
                _ if bytes.get(start) == Some(&b'\n') => {
                    self.crlf += 1;
                    start += 1;
                }
                _ => self.cr += 1,
            }
        }
        result.push_str(&text[start..]);
        Cow::Owned(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{Format, encode, paged::tests::Fixture};

    #[test]
    fn editor_row_budget_still_follows_the_rope_build() {
        let text = "a\u{2028}b\u{0085}c";
        let loaded =
            super::super::LoadedBytes::decode(std::sync::Arc::from(text.as_bytes()), None).unwrap();
        let mut store = crate::Store::new(Default::default());
        let opened = store.open_loaded_with_line_limit(loaded, 1, || false);
        if ropey::RopeSlice::from(text).len_lines() > 1 {
            assert!(matches!(opened, Err(crate::Error::LineLimit)));
        } else {
            assert_eq!(opened.unwrap().body.logical_line_count(), 1);
        }
    }

    #[test]
    fn strict_codecs_normalize_across_read_boundaries_and_preserve_wire_bytes() {
        for (encoding, prefix, scalar, bom) in [
            (Encoding::Utf8, IMPORT_CHUNK - 1, "🌊", true),
            (Encoding::Utf16Le, IMPORT_CHUNK / 2 - 1, "🌊", true),
            (Encoding::Utf16Be, IMPORT_CHUNK / 2 - 1, "🌊", false),
            (
                Encoding::GbkWebEncodingRs0844,
                IMPORT_CHUNK - 1,
                "汉",
                false,
            ),
            (
                Encoding::Gb18030WebEncodingRs0844,
                IMPORT_CHUNK - 2,
                "🌊",
                false,
            ),
            (Encoding::Windows1252, IMPORT_CHUNK - 1, "€", false),
        ] {
            let body = "x".repeat(prefix) + scalar + "\r\nlast\rmiddle\n";
            let original = encode(&body, Format { encoding, bom }).unwrap();
            let fixture = Fixture::new(&original);
            let source = FileSource::open(&fixture.0).unwrap();
            let mut disk = Vec::new();
            let mut text = String::new();
            let outcome = source
                .scan_text(Some(encoding), |raw, part| {
                    disk.extend_from_slice(raw);
                    text.push_str(part);
                })
                .unwrap();
            assert_eq!(outcome.encoding, Some(encoding));
            assert_eq!(outcome.bom, bom);
            assert_eq!(
                outcome.status,
                ScanStatus::Complete(LineEndings {
                    lf: 1,
                    crlf: 1,
                    cr: 1
                })
            );
            assert_eq!(disk, original);
            assert_eq!(text, body.replace("\r\n", "\n").replace('\r', "\n"));
        }
    }

    #[test]
    fn split_crlf_counts_once_at_the_line_limit_and_rejects_before_an_invalid_tail() {
        // Place CR at the end of a 64 KiB block and LF at the start of the next.
        let mut original = vec![b'x'; IMPORT_CHUNK - 1];
        original.extend_from_slice(b"\r\n");
        let fixture = Fixture::new(&original);
        let source = FileSource::open(&fixture.0).unwrap();
        let mut text = String::new();
        let scan = source
            .scan_limited(None, u64::MAX, 2, |_, s| text.push_str(s))
            .unwrap();
        assert_eq!(
            scan.status,
            ScanStatus::Complete(LineEndings {
                lf: 0,
                crlf: 1,
                cr: 0
            })
        );
        assert_eq!(text.len(), IMPORT_CHUNK);
        assert!(text.ends_with('\n'));

        let mut dense = b"\x80\r\n".repeat(IMPORT_CHUNK);
        dense.extend_from_slice(&[0xff]); // Invalid even with GB18030 explicitly selected.
        let fixture = Fixture::new(&dense);
        let source = FileSource::open(&fixture.0).unwrap();
        let scan = source
            .scan_limited(
                Some(Encoding::Gb18030WebEncodingRs0844),
                u64::MAX,
                2000,
                |_, _| panic!("over-budget decoded block must never be published"),
            )
            .unwrap();
        assert_eq!(scan.status, ScanStatus::ModelLimit);
        let scan = source
            .scan_limited(None, 4096, usize::MAX, |_, _| {
                panic!("byte over-limit file must not be scanned")
            })
            .unwrap();
        assert_eq!(scan.status, ScanStatus::ModelLimit);
    }
}
