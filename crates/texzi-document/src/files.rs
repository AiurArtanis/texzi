//! Document file formats and serialization.
use crate::{DocId, SaveCapture, Snapshot, Store, TargetKey};
use std::sync::Arc;
#[allow(unsafe_code)]
pub(crate) mod history_file;
pub(crate) mod legacy_aliases;
pub mod paged;
pub mod scan;
pub(crate) const IMPORT_CHUNK: usize = 64 * 1024;
pub const BYTE_PREVIEW_BYTES: usize = 4096;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod save;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Gbk936,
    GbkWebEncodingRs0844,
    Windows1252,
    /// Strict standard: disabled until the mapping differences are adapted/tested.
    Gb18030_2022,
    /// Explicit alternative; never silently substituted for the strict standard.
    Gb18030WebEncodingRs0844,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub encoding: Encoding,
    pub bom: bool,
}

fn bom_signature(bytes: &[u8]) -> Option<(Encoding, usize)> {
    if bytes.starts_with(b"\xef\xbb\xbf") {
        Some((Encoding::Utf8, 3))
    } else if bytes.starts_with(b"\xff\xfe") {
        Some((Encoding::Utf16Le, 2))
    } else if bytes.starts_with(b"\xfe\xff") {
        Some((Encoding::Utf16Be, 2))
    } else {
        None
    }
}

/// A bounded, printable representation of the original bytes for the read-only viewer.
#[derive(Debug, PartialEq, Eq)]
pub struct BytePreview {
    pub text: String,
    pub start: u64,
    pub shown: u64,
    pub total: u64,
}

impl BytePreview {
    pub fn from_prefix(bytes: &[u8], total: u64) -> Self {
        Self::from_block(0, bytes, total)
    }

    fn from_block(start: u64, bytes: &[u8], total: u64) -> Self {
        use std::fmt::Write as _;

        let bytes = &bytes[..bytes.len().min(BYTE_PREVIEW_BYTES)];
        let mut text = String::new();
        for (row, chunk) in bytes.chunks(16).enumerate() {
            if row != 0 {
                text.push('\n');
            }
            let _ = write!(text, "{:08X}  ", start + (row * 16) as u64);
            for byte in chunk {
                let _ = write!(text, "{byte:02X} ");
            }
            for _ in chunk.len()..16 {
                text.push_str("   ");
            }
            text.push_str("  ");
            for &byte in chunk {
                text.push(if byte.is_ascii_graphic() || byte == b' ' {
                    char::from(byte)
                } else {
                    '.'
                });
            }
        }
        Self {
            text,
            start,
            shown: bytes.len() as u64,
            total,
        }
    }
}

/// Positive evidence for a byte preview. Check signatures before considering the
/// requested codec; UTF-16 uses zero bytes in legitimate text.
pub fn is_binary_sample(sample: &[u8], choice: Option<Encoding>) -> bool {
    let sample = &sample[..sample.len().min(BYTE_PREVIEW_BYTES)];
    if [
        b"\x00\x00\xfe\xff".as_slice(),
        b"\xff\xfe\x00\x00",
        b"\x89PNG\r\n\x1a\n",
        b"\xff\xd8\xff",
        b"PK\x03\x04",
        b"PK\x05\x06",
        b"\x1f\x8b\x08",
        b"\x7fELF",
        b"SQLite format 3\x00",
    ]
    .iter()
    .any(|prefix| sample.starts_with(prefix))
        || is_pdf(sample)
    {
        return true;
    }
    if matches!(choice, Some(Encoding::Utf16Le | Encoding::Utf16Be))
        || sample.starts_with(b"\xff\xfe")
        || sample.starts_with(b"\xfe\xff")
    {
        return false;
    }
    sample.contains(&0)
}

fn is_pdf(sample: &[u8]) -> bool {
    if !matches!(
        sample,
        [
            b'%',
            b'P',
            b'D',
            b'F',
            b'-',
            b'1' | b'2',
            b'.',
            b'0'..=b'9',
            b'\r' | b'\n',
            ..
        ]
    ) {
        return false;
    }
    sample[9..]
        .split(|b| matches!(b, b'\r' | b'\n'))
        .any(|line| {
            let mut tokens = line
                .split(u8::is_ascii_whitespace)
                .filter(|token| !token.is_empty());
            match (tokens.next(), tokens.next(), tokens.next()) {
                (Some(id), Some(generation), Some(b"obj")) => {
                    id.iter().all(u8::is_ascii_digit) && generation.iter().all(u8::is_ascii_digit)
                }
                _ => false,
            }
        })
}

pub fn is_binary_text(text: &str) -> bool {
    // A NUL anywhere in an editable buffer can truncate native text controls.
    text.as_bytes().contains(&0)
}
#[derive(Debug)]
pub enum FileError {
    Io(std::io::Error),
    InvalidBytes,
    BomMismatch,
    EncodingChoiceRequired,
    UnsupportedStandard,
    Unrepresentable,
    UnsupportedBom,
    NeedsDecodedImportApi,
    WrongDocument,
    ProfileChangeNeedsCoordination,
    Document(crate::Error),
}
impl From<crate::Error> for FileError {
    fn from(e: crate::Error) -> Self {
        Self::Document(e)
    }
}

pub struct LoadedBytes {
    original: Arc<[u8]>,
    text: String,
    format: Format,
}
impl LoadedBytes {
    pub fn decode(original: Arc<[u8]>, explicit: Option<Encoding>) -> Result<Self, FileError> {
        Self::decode_cancellable(original, explicit, || false)
    }
    pub fn decode_cancellable(
        original: Arc<[u8]>,
        explicit: Option<Encoding>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, FileError> {
        if !matches!(explicit, Some(Encoding::Utf16Le | Encoding::Utf16Be))
            && (original.starts_with(&[0, 0, 0xfe, 0xff])
                || original.starts_with(&[0xff, 0xfe, 0, 0]))
        {
            return Err(FileError::UnsupportedBom);
        }
        let signature = bom_signature(&original);
        if let (Some(wanted), Some((detected, _))) = (explicit, signature) {
            if wanted != detected {
                return Err(FileError::BomMismatch);
            }
        }
        let encoding = explicit
            .or(signature.map(|v| v.0))
            .unwrap_or(Encoding::Utf8);
        let data = &original[signature.map_or(0, |v| v.1)..];
        let text = decode_chunks(data, encoding, cancelled).map_err(|e| {
            if explicit.is_none() && signature.is_none() && matches!(e, FileError::InvalidBytes) {
                FileError::EncodingChoiceRequired
            } else {
                e
            }
        })?;
        Ok(Self {
            original,
            text,
            format: Format {
                encoding,
                bom: signature.is_some(),
            },
        })
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Transfer the text to the document's shared provenance before building its indexes.
    pub fn into_shared_text(self) -> Arc<str> {
        self.text.into()
    }
    /// An explicit BOM policy disambiguates a signature from literal FEFF text.
    pub fn decode_exact(original: Arc<[u8]>, format: Format) -> Result<Self, FileError> {
        let prefix: &[u8] = if format.bom {
            match format.encoding {
                Encoding::Utf8 => &[0xef, 0xbb, 0xbf],
                Encoding::Utf16Le => &[0xff, 0xfe],
                Encoding::Utf16Be => &[0xfe, 0xff],
                _ => return Err(FileError::UnsupportedBom),
            }
        } else {
            &[]
        };
        if !original.starts_with(prefix) {
            return Err(FileError::BomMismatch);
        }
        let text = decode(&original[prefix.len()..], format.encoding)?;
        Ok(Self {
            original,
            text,
            format,
        })
    }
    pub fn format(&self) -> Format {
        self.format
    }
    pub fn original(&self) -> &[u8] {
        &self.original
    }

    /// Serialize a one-shot transform using the editor's EOL and legacy-origin
    /// logic without creating an undo group or charging an editor's history.
    pub fn encode_with_eol(self, ending: crate::Eol) -> Result<Vec<u8>, FileError> {
        let format = self.format;
        let mut body =
            Store::loaded_body(self, crate::body::ImportLineBudget::CliLogicalLines, || {
                false
            })?;
        body.change_eols(ending)?;
        encode_body(&body, format)
    }
    /// No Store mutation happens until decoding and the import precondition pass.
    pub fn attach(self, store: &mut Store) -> Result<(Snapshot, FileBinding), FileError> {
        // File identity is not yet resolved: even a real read is not a verified
        // filesystem binding. Import decoded content without claiming disk identity.
        let original = self.original.clone();
        let format = self.format;
        let snapshot = store.open_loaded_with_line_limit(self, usize::MAX, || false)?;
        let binding = FileBinding {
            imported: snapshot.clone(),
            original,
            format,
        };
        Ok((snapshot, binding))
    }
}

pub struct FileBinding {
    imported: Snapshot,
    original: Arc<[u8]>,
    format: Format,
}
pub struct PreparedSave {
    capture: SaveCapture,
    bytes: Arc<[u8]>,
    format: Format,
}
impl PreparedSave {
    pub fn capture(&self) -> &SaveCapture {
        &self.capture
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn format(&self) -> Format {
        self.format
    }
}
impl FileBinding {
    pub fn doc(&self) -> DocId {
        self.imported.doc
    }
    pub fn format(&self) -> Format {
        self.format
    }
    pub fn encode_snapshot(&self, s: &Snapshot, format: Format) -> Result<Arc<[u8]>, FileError> {
        if s.doc != self.imported.doc {
            return Err(FileError::WrongDocument);
        }
        if s.body.profile.utf8_bom || s.body.profile.file_format != Some(format) {
            return Err(FileError::ProfileChangeNeedsCoordination);
        }
        // Token plus exact immutable body identity, not revision or text equality.
        if format == self.format
            && s.token == self.imported.token
            && Arc::ptr_eq(&s.body, &self.imported.body)
        {
            return Ok(self.original.clone());
        }
        encode_body(&s.body, format).map(Arc::from)
    }
    /// Encode before reserving the save. &mut Store keeps capture/encoding serial.
    /// The returned bytes always belong to the captured token, never a later edit.
    pub fn prepare(
        &self,
        store: &mut Store,
        target: TargetKey,
        guard: String,
        format: Format,
    ) -> Result<PreparedSave, FileError> {
        let snapshot = store.snapshot(self.doc())?;
        let bytes = self.encode_snapshot(&snapshot, format)?;
        let capture = store.begin_save(self.doc(), target, guard)?;
        Ok(PreparedSave {
            capture,
            bytes,
            format,
        })
    }
}

/// Serialize the requested format, preserving an imported legacy spelling
/// wherever the current document still has that source provenance.
pub fn encode_body(body: &crate::Body, format: Format) -> Result<Vec<u8>, FileError> {
    if format.encoding == Encoding::Utf8 {
        return Ok(body.serialized_utf8(format.bom));
    }
    if body
        .legacy
        .as_ref()
        .is_some_and(|m| m.encoding == format.encoding)
    {
        return body.encode_aliases(format);
    }
    let utf8 = body.serialized_utf8(false);
    encode(
        std::str::from_utf8(&utf8).map_err(|_| FileError::InvalidBytes)?,
        format,
    )
}

fn legacy(e: Encoding) -> Result<&'static encoding_rs::Encoding, FileError> {
    match e {
        Encoding::Gbk936 => Err(FileError::UnsupportedStandard),
        Encoding::GbkWebEncodingRs0844 => Ok(encoding_rs::GBK),
        Encoding::Windows1252 => Ok(encoding_rs::WINDOWS_1252),
        Encoding::Gb18030WebEncodingRs0844 => Ok(encoding_rs::GB18030),
        Encoding::Gb18030_2022 => Err(FileError::UnsupportedStandard),
        _ => Err(FileError::InvalidBytes),
    }
}
fn gbk_shape(data: &[u8]) -> bool {
    let mut at = 0;
    while at < data.len() {
        let b = data[at];
        at += 1;
        if b <= 0x80 {
            continue;
        }
        if !(0x81..=0xfe).contains(&b) || at == data.len() {
            return false;
        }
        let trail = data[at];
        at += 1;
        if !(0x40..=0xfe).contains(&trail) || trail == 0x7f {
            return false;
        }
    }
    true
}
fn decode_chunks(
    mut data: &[u8],
    encoding: Encoding,
    cancelled: impl Fn() -> bool,
) -> Result<String, FileError> {
    let check = || {
        if cancelled() {
            Err(FileError::Document(crate::Error::Cancelled))
        } else {
            Ok(())
        }
    };
    check()?;
    if data.len() <= IMPORT_CHUNK {
        return decode(data, encoding);
    }
    let mut text = String::with_capacity(data.len());
    while !data.is_empty() {
        check()?;
        let end = decode_chunk_len(data, encoding)?;
        let (chunk, remaining) = data.split_at(end);
        if encoding == Encoding::Utf8 {
            text.push_str(std::str::from_utf8(chunk).map_err(|_| FileError::InvalidBytes)?);
        } else {
            text.push_str(&decode(chunk, encoding)?);
        }
        data = remaining;
    }
    check()?;
    Ok(text)
}

// Both the full loader and the bounded scanner start each chunk at a verified
// character boundary. Up to three lookahead bytes complete a GB18030 scalar.
fn decode_chunk_len(data: &[u8], encoding: Encoding) -> Result<usize, FileError> {
    if data.len() <= IMPORT_CHUNK {
        return Ok(data.len());
    }
    Ok(match encoding {
        Encoding::Utf8 => {
            let mut end = IMPORT_CHUNK;
            while data[end] & 0xc0 == 0x80 && IMPORT_CHUNK - end < 3 {
                end -= 1;
            }
            end
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let last = paged::unit(&data[IMPORT_CHUNK - 2..], encoding);
            IMPORT_CHUNK
                - if (0xd800..=0xdbff).contains(&last) {
                    2
                } else {
                    0
                }
        }
        Encoding::GbkWebEncodingRs0844 | Encoding::Gb18030WebEncodingRs0844 => {
            paged::gb_advance(data, 0, IMPORT_CHUNK, encoding)
                .map_err(|_| FileError::InvalidBytes)?
        }
        _ => IMPORT_CHUNK,
    })
}

fn decode(data: &[u8], e: Encoding) -> Result<String, FileError> {
    match e {
        Encoding::Utf8 => std::str::from_utf8(data)
            .map(str::to_owned)
            .map_err(|_| FileError::InvalidBytes),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            if data.len() % 2 != 0 {
                return Err(FileError::InvalidBytes);
            }
            let units = data.chunks_exact(2).map(|b| {
                if e == Encoding::Utf16Le {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            });
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| FileError::InvalidBytes)
        }
        _ => {
            if e == Encoding::GbkWebEncodingRs0844 && !gbk_shape(data) {
                return Err(FileError::InvalidBytes);
            }
            // Strict 1252 policy: undefined code points require an explicit choice.
            if e == Encoding::Windows1252
                && data
                    .iter()
                    .any(|b| [0x81, 0x8d, 0x8f, 0x90, 0x9d].contains(b))
            {
                return Err(FileError::InvalidBytes);
            }
            legacy(e)?
                .decode_without_bom_handling_and_without_replacement(data)
                .map(|s| s.into_owned())
                .ok_or(FileError::InvalidBytes)
        }
    }
}
pub fn encode(text: &str, f: Format) -> Result<Vec<u8>, FileError> {
    let mut out = Vec::new();
    if f.bom {
        out.extend_from_slice(match f.encoding {
            Encoding::Utf8 => &[0xef, 0xbb, 0xbf],
            Encoding::Utf16Le => &[0xff, 0xfe],
            Encoding::Utf16Be => &[0xfe, 0xff],
            _ => return Err(FileError::UnsupportedBom),
        });
    }
    match f.encoding {
        Encoding::Utf8 => out.extend_from_slice(text.as_bytes()),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            for unit in text.encode_utf16() {
                let bytes = if f.encoding == Encoding::Utf16Le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                };
                out.extend_from_slice(&bytes);
            }
        }
        _ => {
            let (bytes, _, had_errors) = legacy(f.encoding)?.encode(text);
            if had_errors {
                return Err(FileError::Unrepresentable);
            }
            // Includes GBK byte-shape and undefined-1252 checks; never emit lossy output.
            if decode(&bytes, f.encoding)? != text {
                return Err(FileError::Unrepresentable);
            }
            out.extend_from_slice(&bytes);
        }
    }
    Ok(out)
}
