use super::{EolArgs, EolMode, Failure, FileSource, require_complete};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};
use texzi_document::{
    Eol,
    files::{LoadedBytes, save},
};

enum Destination {
    Check,
    Stdout,
    InPlace(PathBuf),
    Output {
        path: PathBuf,
        previous: Option<FileSource>,
    },
}

impl Destination {
    fn prepare(mode: &EolMode, input: &Path, source: &FileSource) -> Result<Self, Failure> {
        let (path, force) = match mode {
            EolMode::Check => return Ok(Self::Check),
            EolMode::Stdout => return Ok(Self::Stdout),
            EolMode::InPlace => return Ok(Self::InPlace(input.canonicalize()?)),
            EolMode::Output { path, force } => (std::path::absolute(path)?, *force),
        };
        let previous = match fs::symlink_metadata(&path) {
            Ok(_) => {
                let target = FileSource::open_for_writeback(&path)?;
                if input.canonicalize()? == path.canonicalize()? || source.is_same_file(&target) {
                    return Err(Failure::new("same_file", "输出与输入指向同一文件。"));
                }
                if !force {
                    return Err(Failure::new(
                        "output_exists",
                        "输出已存在；请另选文件，或使用 --force。",
                    ));
                }
                Some(target)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self::Output { path, previous })
    }
}

pub(super) struct Outcome {
    pub status: &'static str,
    pub written: usize,
    pub raw: Option<Vec<u8>>,
}

pub(super) fn one(path: &Path, args: &EolArgs) -> Result<Outcome, Failure> {
    let source = match &args.mode {
        EolMode::Check | EolMode::Stdout => FileSource::open(path)?,
        _ => FileSource::open_for_writeback(path)?,
    };
    let dest = Destination::prepare(&args.mode, path, &source)?;
    let check = matches!(dest, Destination::Check);
    let encoding = args.documents.encoding;
    let mut original = Vec::new();
    let scan = source.scan_text(encoding, |bytes, _| {
        if !check {
            original.extend_from_slice(bytes);
        }
    })?;
    let counts = require_complete(scan.status)?;
    source.verify_path(path)?;
    let mismatch = match args.ending {
        Eol::CrLf => counts.cr != 0 || counts.lf != 0,
        Eol::Lf => counts.cr != 0 || counts.crlf != 0,
        Eol::Cr => counts.crlf != 0 || counts.lf != 0,
    };
    if check || (!mismatch && matches!(dest, Destination::InPlace(_))) {
        return Ok(Outcome {
            status: if mismatch { "mismatch" } else { "unchanged" },
            written: 0,
            raw: None,
        });
    }
    let (bytes, before) = if mismatch {
        let before = Arc::<[u8]>::from(original);
        let loaded = LoadedBytes::decode_cancellable(before.clone(), encoding, || false)?;
        (loaded.encode_with_eol(args.ending)?, Some(before))
    } else {
        (original, None)
    };
    let mut outcome = Outcome {
        status: if mismatch { "converted" } else { "unchanged" },
        written: bytes.len(),
        raw: None,
    };
    let expected = before.as_deref().unwrap_or(&bytes);
    match dest {
        Destination::Check => unreachable!("check returned before conversion"),
        Destination::Stdout => outcome.raw = Some(bytes),
        Destination::InPlace(target) => {
            save::write_from(&target, &bytes, Some(&source), path, &source, expected)?;
        }
        Destination::Output {
            path: target,
            previous,
        } => {
            save::write_from(&target, &bytes, previous.as_ref(), path, &source, expected)?;
        }
    }
    Ok(outcome)
}
