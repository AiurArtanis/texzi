//! Shared admission and normalized coordinates for CLI and sidebar folder search.
use std::{
    io::{self, Read},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use texzi_document::files::{Encoding, FileError, LoadedBytes, encode};

pub const LIMIT: usize = 16 * 1024 * 1024;
const LINE: usize = 1024 * 1024;
const CHUNK: usize = 256 * 1024;
#[derive(Debug)]
pub enum Skip {
    Io(io::Error),
    Large,
    LongLine,
    Binary,
    Encoding,
    Cancelled,
}
pub struct Subject {
    pub text: String,
    pub bytes: Arc<[u8]>,
    pub gbk: bool,
    pub identity: Option<texzi_document::files::save::SaveFileIdentity>,
}
pub fn read(path: &Path, cancel: &AtomicBool) -> Result<Subject, Skip> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x0020_0000)
        .open(path)
        .map_err(Skip::Io)?;
    let meta = file.metadata().map_err(Skip::Io)?;
    if crate::quick_open::linked(&meta) || !meta.is_file() {
        return Err(Skip::Binary);
    }
    if meta.len() > LIMIT as u64 {
        return Err(Skip::Large);
    }
    let mut subject = read_chunks(&mut file, CHUNK, cancel)?;
    // The handle that supplied the bytes is authoritative, even if its name
    // was replaced during the read. Missing identity permits search only.
    subject.identity = texzi_document::files::save::SaveFileIdentity::of(&file).ok();
    Ok(subject)
}
fn read_chunks(input: &mut impl Read, chunk: usize, cancel: &AtomicBool) -> Result<Subject, Skip> {
    let stopped = || cancel.load(Ordering::Acquire);
    // Retain the bounded original for exact-byte replacement guards. The document
    // decoder handles split characters; normalize CRLF before indexing both paths.
    let mut raw = Vec::new();
    let mut buffer = vec![0; chunk];
    loop {
        if stopped() {
            return Err(Skip::Cancelled);
        }
        let n = input.read(&mut buffer).map_err(Skip::Io)?;
        if n == 0 {
            break;
        }
        if n + raw.len() > LIMIT {
            return Err(Skip::Large);
        }
        raw.extend_from_slice(&buffer[..n]);
    }
    let bytes: Arc<[u8]> = raw.into();
    let loaded = match LoadedBytes::decode_cancellable(bytes.clone(), None, stopped) {
        Ok(v) => v,
        Err(_) if stopped() => return Err(Skip::Cancelled),
        Err(FileError::EncodingChoiceRequired) => {
            let v = LoadedBytes::decode_cancellable(
                bytes.clone(),
                Some(Encoding::GbkWebEncodingRs0844),
                stopped,
            )
            .map_err(|_| {
                if stopped() {
                    Skip::Cancelled
                } else {
                    Skip::Binary
                }
            })?;
            if encode(v.text(), v.format()).as_deref().ok() != Some(bytes.as_ref()) {
                return Err(Skip::Encoding);
            }
            v
        }
        Err(FileError::UnsupportedBom | FileError::UnsupportedStandard) => {
            return Err(Skip::Encoding);
        }
        Err(_) => return Err(Skip::Binary),
    };
    if stopped() {
        return Err(Skip::Cancelled);
    }
    let raw = loaded.text();
    if raw.contains('\0') {
        return Err(Skip::Binary);
    }
    if raw.split(['\r', '\n']).any(|s| s.len() > LINE) {
        return Err(Skip::LongLine);
    }
    let text = if raw.contains('\r') {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.to_owned()
    };
    Ok(Subject {
        text,
        bytes,
        identity: None,
        gbk: loaded.format().encoding == Encoding::GbkWebEncodingRs0844,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use texzi_document::files::Format;
    #[test]
    fn cancellation_at_decoder_handoff_does_not_count_as_binary() {
        struct CancelAtEof<'a>(&'a AtomicBool);
        impl Read for CancelAtEof<'_> {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                self.0.store(true, Ordering::Release);
                Ok(0)
            }
        }
        let cancel = AtomicBool::new(false);
        let mut input = "中文\r\n".as_bytes().chain(CancelAtEof(&cancel));
        assert!(matches!(
            read_chunks(&mut input, 7, &cancel),
            Err(Skip::Cancelled)
        ));
    }

    #[test]
    fn folder_seven_byte_reads_preserve_boundaries_and_reject_incomplete_subjects() {
        let c = AtomicBool::new(false);
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::GbkWebEncodingRs0844,
        ] {
            let gbk = encoding == Encoding::GbkWebEncodingRs0844;
            let raw = if gbk {
                "中文\r\n测试\r尾"
            } else {
                "中😀\r\n测试\r尾"
            };
            let bytes = encode(
                raw,
                Format {
                    encoding,
                    bom: !gbk,
                },
            )
            .unwrap();
            let r = read_chunks(&mut bytes.as_slice(), 7, &c).unwrap();
            assert_eq!(r.text, raw.replace("\r\n", "\n").replace('\r', "\n"));
            assert_eq!(r.gbk, gbk);
            assert_eq!(&*r.bytes, bytes);
        }
        let big = "中文\r\n".repeat(CHUNK + 1);
        assert_eq!(
            read_chunks(&mut big.as_bytes(), CHUNK, &c).unwrap().text,
            "中文\n".repeat(CHUNK + 1)
        );
        assert!(matches!(
            read_chunks(&mut &b"a\0b"[..], 7, &c),
            Err(Skip::Binary)
        ));
        assert!(matches!(
            read_chunks(&mut vec![b'x'; LINE + 1].as_slice(), CHUNK, &c),
            Err(Skip::LongLine)
        ));
        c.store(true, Ordering::Release);
        assert!(matches!(
            read_chunks(&mut big.as_bytes(), 7, &c),
            Err(Skip::Cancelled)
        ));
    }
}
