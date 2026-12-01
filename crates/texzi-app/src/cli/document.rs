use super::{
    args::{DocumentArgs, EolArgs, EolMode},
    output::{Report, path_text},
};
use serde_json::{Value, json};
use std::{io, path::Path};
use texzi_document::files::{
    Encoding, FileError,
    paged::FileSource,
    scan::{LineEndings, ScanStatus},
};

mod convert;
#[cfg(test)]
mod tests;

const CHOOSE_ENCODING: &str = "无 BOM，且不是严格 UTF-8。请使用 --encoding gb18030、gbk、windows-1252、utf-16le 或 utf-16be 指定编码。";
const MODEL_LIMIT: &str = "超出完整模型上限（256 MiB 或 2,000,000 行）。";

struct Failure {
    reason: &'static str,
    message: String,
}

impl Failure {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::new("io_error", e.to_string())
    }
}

impl From<FileError> for Failure {
    fn from(e: FileError) -> Self {
        match e {
            FileError::Io(e) => e.into(),
            FileError::BomMismatch => Self::new("bom_mismatch", "所选编码与文件的 BOM 不一致。"),
            FileError::UnsupportedBom => Self::new("unsupported_bom", "不支持此 BOM。"),
            FileError::EncodingChoiceRequired => {
                Self::new("encoding_undetermined", CHOOSE_ENCODING)
            }
            FileError::InvalidBytes => {
                Self::new("invalid_encoding", "文件含不能按所选编码解码的字节。")
            }
            FileError::Document(texzi_document::Error::LineLimit) => {
                Self::new("exceeds_complete_model_limit", MODEL_LIMIT)
            }
            other => Self::new("document_error", format!("文档处理失败（{other:?}）")),
        }
    }
}

fn require_complete(status: ScanStatus) -> Result<LineEndings, Failure> {
    match status {
        ScanStatus::Complete(counts) => Ok(counts),
        ScanStatus::ModelLimit => Err(Failure::new("exceeds_complete_model_limit", MODEL_LIMIT)),
        ScanStatus::Binary => Err(Failure::new("binary_file", "文件仅支持字节预览。")),
        ScanStatus::EncodingChoiceRequired => {
            Err(Failure::new("encoding_undetermined", CHOOSE_ENCODING))
        }
    }
}

fn encoding_name(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf8 => "utf-8",
        Encoding::Utf16Le => "utf-16le",
        Encoding::Utf16Be => "utf-16be",
        Encoding::GbkWebEncodingRs0844 | Encoding::Gbk936 => "gbk",
        Encoding::Gb18030WebEncodingRs0844 | Encoding::Gb18030_2022 => "gb18030",
        Encoding::Windows1252 => "windows-1252",
    }
}

fn inspect_one(path: &Path, encoding: Option<Encoding>) -> Result<Value, Failure> {
    let source = FileSource::open(path)?;
    let scan = source.scan_text(encoding, |_, _| {})?;
    source.verify_path(path)?;
    let mut item = json!({
        "path": path_text(path), "status": "inspected", "bytes": source.len, "bom": scan.bom,
        "encoding": scan.encoding.map(encoding_name).unwrap_or("undetermined"),
        "modeEligibility": if scan.byte_preview { "byte-preview" } else { "paged-readonly" },
        "completeScan": false, "logicalLines": null, "eol": "unknown", "eolCounts": null
    });
    match scan.status {
        ScanStatus::Complete(c) => {
            item["completeScan"] = json!(true);
            item["modeEligibility"] = json!("editable");
            item["logicalLines"] = json!(c.logical_lines());
            item["eolCounts"] = json!({"lf": c.lf, "crlf": c.crlf, "cr": c.cr});
            item["eol"] = json!(match (c.lf != 0, c.crlf != 0, c.cr != 0) {
                (true, false, false) => "LF",
                (false, true, false) => "CRLF",
                (false, false, true) => "CR",
                (false, false, false) => "none",
                _ => "mixed",
            });
        }
        ScanStatus::ModelLimit => item["incompleteReason"] = json!("exceeds_complete_model_limit"),
        ScanStatus::Binary => item["incompleteReason"] = json!("binary_file"),
        ScanStatus::EncodingChoiceRequired => {
            item["incompleteReason"] = json!("encoding_undetermined");
            item["candidateEncodings"] = json!(["gbk", "gb18030", "windows-1252"]);
        }
    }
    Ok(item)
}

fn failed(report: &mut Report, path: &Path, error: Failure) -> Value {
    let item = json!({
        "path": path_text(path), "status": "failed",
        "error": {"reason": error.reason, "message": error.message}
    });
    report.fail(3, error.reason, Some(path), error.message);
    item
}

pub(super) fn inspect(args: &DocumentArgs) -> Report {
    let mut report = Report::new("inspect");
    let mut files = Vec::new();
    for path in &args.files {
        let item =
            inspect_one(path, args.encoding).unwrap_or_else(|e| failed(&mut report, path, e));
        files.push(item);
    }
    report.data.insert("files".into(), Value::Array(files));
    report
}

pub(super) fn eol(args: &EolArgs) -> Report {
    let mut report = Report::new("eol");
    if matches!(args.mode, EolMode::Stdout) {
        report.raw = Some(Vec::new());
    }
    let mut files = Vec::new();
    for path in &args.documents.files {
        let item = match convert::one(path, args) {
            Ok(outcome) => {
                if outcome.status == "mismatch" {
                    report.negative();
                }
                if let Some(bytes) = outcome.raw {
                    report.raw = Some(bytes);
                }
                json!({"path": path_text(path), "status": outcome.status, "bytesWritten": outcome.written, "error": null})
            }
            Err(e) => {
                let mut item = failed(&mut report, path, e);
                item["bytesWritten"] = json!(0);
                item
            }
        };
        files.push(item);
    }
    report.data.insert("files".into(), Value::Array(files));
    report
}

pub(super) fn search_text(path: &Path, encoding: Option<Encoding>) -> Result<String, String> {
    let read = || -> Result<String, Failure> {
        let source = FileSource::open(path)?;
        let mut text = String::new();
        let scan = source.scan_text(encoding, |_, part| text.push_str(part))?;
        require_complete(scan.status)?;
        source.verify_path(path)?;
        Ok(text)
    };
    read().map_err(|e| e.message)
}
