use super::*;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};
use texzi_document::{Eol, files::save};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "texzi-cli-document-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lf(files: &[&Path], encoding: Option<Encoding>, mode: EolMode) -> Report {
    eol(&EolArgs {
        documents: DocumentArgs {
            files: files.iter().map(|p| p.to_path_buf()).collect(),
            encoding,
        },
        ending: Eol::Lf,
        mode,
    })
}

#[test]
fn inspect_and_transform_preserve_wire_encoding_and_report_each_file() {
    let root = Fixture::new();
    let gb = root.file("legacy.txt", b"\x80\r\nX\r");
    let utf = root.file("unicode.txt", b"\xef\xbb\xbfZ\xe2\x80\xa8Y\r\nX\rQ\n");
    let args = DocumentArgs {
        files: vec![gb.clone(), utf.clone()],
        encoding: None,
    };
    let report = inspect(&args);
    assert_eq!(report.code, 0);
    let files = &report.data["files"];
    assert_eq!(files[0]["encoding"], "undetermined");
    assert!(files[0]["logicalLines"].is_null());
    assert_eq!(
        files[0]["candidateEncodings"],
        json!(["gbk", "gb18030", "windows-1252"])
    );
    assert_eq!(files[1]["logicalLines"], 4);
    assert_eq!(files[1]["eolCounts"], json!({"lf": 1,"crlf": 1,"cr": 1}));
    assert_eq!(files[1]["eol"], "mixed");
    assert_eq!(search_text(&utf, None).unwrap(), "Z\u{2028}Y\nX\nQ\n");

    let refused = lf(&[&gb], None, EolMode::Stdout);
    assert_eq!(refused.code, 3);
    assert_eq!(refused.raw, Some(Vec::new()));
    let converted = lf(
        &[&gb],
        Some(Encoding::Gb18030WebEncodingRs0844),
        EolMode::Stdout,
    );
    assert_eq!(converted.code, 0);
    assert_eq!(converted.raw.as_deref(), Some(b"\x80\nX\n".as_slice()));
    assert_eq!(fs::read(&gb).unwrap(), b"\x80\r\nX\r");

    let tail = root.file("last.txt", b"last\r");
    let check = lf(&[&utf, &tail], None, EolMode::Check);
    assert_eq!(check.code, 1);
    let batch = lf(&[&utf, &gb, &tail], None, EolMode::InPlace);
    assert_eq!(batch.code, 3);
    assert_eq!(batch.data["files"][0]["status"], "converted");
    assert_eq!(batch.data["files"][1]["status"], "failed");
    assert_eq!(batch.data["files"][2]["status"], "converted");
    assert_eq!(
        fs::read(&utf).unwrap(),
        b"\xef\xbb\xbfZ\xe2\x80\xa8Y\nX\nQ\n"
    );
    assert_eq!(fs::read(&gb).unwrap(), b"\x80\r\nX\r");
    assert_eq!(fs::read(&tail).unwrap(), b"last\n");
}

#[test]
fn force_cannot_overwrite_input_aliases_or_a_replaced_destination() {
    let root = Fixture::new();
    let input = root.file("input.txt", b"A\r\n");
    let alias = root.0.join("hard-link.txt");
    fs::hard_link(&input, &alias).unwrap();
    let output = |path: &Path, force| EolMode::Output {
        path: path.to_owned(),
        force,
    };
    let conflict = lf(&[&input], None, output(&alias, true));
    assert_eq!(conflict.code, 3);
    assert_eq!(conflict.data["files"][0]["error"]["reason"], "same_file");
    let dest = root.file("out.txt", b"competitor");
    let fresh = root.0.join("初次写入.txt");
    assert_eq!(lf(&[&input], None, output(&fresh, false)).code, 0);
    assert_eq!(fs::read(&fresh).unwrap(), b"A\n");
    assert_eq!(lf(&[&input], None, output(&dest, false)).code, 3);
    assert_eq!(fs::read(&dest).unwrap(), b"competitor");
    assert_eq!(lf(&[&input], None, output(&dest, true)).code, 0);
    assert_eq!(fs::read(&dest).unwrap(), b"A\n");
    assert_eq!(fs::read(&alias).unwrap(), b"A\r\n");

    let pinned = FileSource::open_for_writeback(&input).unwrap();
    let previous = FileSource::open_for_writeback(&dest).unwrap();
    let old = root.0.join("old-output.txt");
    fs::rename(&dest, &old).unwrap();
    fs::write(&dest, b"new occupant").unwrap();
    assert!(
        save::write_from(
            &dest,
            b"replacement",
            Some(&previous),
            &input,
            &pinned,
            b"A\r\n"
        )
        .is_err()
    );
    assert!(save::write_from(&dest, b"replacement", None, &input, &pinned, b"A\r\n").is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"new occupant");
    assert_eq!(fs::read(&old).unwrap(), b"A\n");
    assert_eq!(fs::read(&input).unwrap(), b"A\r\n");
}

#[test]
fn actual_line_limit_and_binary_suffix_leave_statistics_unknown_and_stdout_empty() {
    let root = Fixture::new();
    let mut legacy = vec![b'\n'; texzi_document::MAX_EDIT_LINES + 1];
    legacy[0] = 0x80;
    let dense = root.file("dense-gb.txt", &legacy);
    let gb = Some(Encoding::Gb18030WebEncodingRs0844);
    let inspect_dense = inspect(&DocumentArgs {
        files: vec![dense.clone()],
        encoding: gb,
    });
    let row = &inspect_dense.data["files"][0];
    assert_eq!(row["bytes"], legacy.len());
    assert_eq!(row["modeEligibility"], "paged-readonly");
    assert_eq!(row["incompleteReason"], "exceeds_complete_model_limit");
    assert_eq!(row["completeScan"], false);
    assert!(row["logicalLines"].is_null() && row["eolCounts"].is_null());
    assert_eq!(row["eol"], "unknown");
    assert_eq!(lf(&[&dense], gb, EolMode::InPlace).code, 3);
    assert_eq!(fs::read(dense).unwrap(), legacy);

    let mut binary = vec![b'x'; 70_000];
    binary.push(0);
    let file = root.file("late-nul.bin", &binary);
    let result = lf(&[&file], None, EolMode::Stdout);
    assert_eq!(result.code, 3);
    assert_eq!(result.raw, Some(Vec::new()));
    assert!(search_text(&file, None).is_err());
}

#[test]
fn two_logical_lines_with_two_million_unicode_separators_convert_only_the_cr() {
    let root = Fixture::new();
    let mut raw = b"\xef\xbb\xbfLEFT".to_vec();
    raw.extend_from_slice("\u{2028}".repeat(texzi_document::MAX_EDIT_LINES).as_bytes());
    raw.extend_from_slice("\u{000b}\u{000c}\u{0085}\u{2029}\u{feff}".as_bytes());
    let at = raw.len();
    raw.extend_from_slice(b"\rRIGHT");
    let path = root.file("unicode-separators.txt", &raw);
    let inspected = inspect(&DocumentArgs {
        files: vec![path.clone()],
        encoding: None,
    });
    let item = &inspected.data["files"][0];
    assert_eq!(item["completeScan"], true);
    assert_eq!(item["logicalLines"], 2);
    assert_eq!(item["eolCounts"], json!({"lf": 0, "crlf": 0, "cr": 1}));
    assert_eq!(item["bom"], true);
    assert_eq!(lf(&[&path], None, EolMode::InPlace).code, 0);
    raw[at] = b'\n';
    assert!(
        fs::read(&path).unwrap() == raw,
        "bytes outside the CR changed"
    );

    // A second FEFF is content. Bytes 00/0D inside other UTF-16 scalars also stay exact.
    let mut wide = b"\xff\xfe".to_vec();
    let text = "L\u{feff}\u{2028}\u{0d00}\r\n\u{1000d}";
    wide.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let path = root.file("wide.txt", &wide);
    let actual = lf(&[&path], None, EolMode::Stdout);
    let expected: Vec<_> = b"\xff\xfe"
        .iter()
        .copied()
        .chain(
            text.replace("\r\n", "\n")
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    assert_eq!(actual.code, 0);
    assert_eq!(actual.raw, Some(expected));
    assert_eq!(fs::read(path).unwrap(), wide);
}

#[test]
fn lf_budget_is_inclusive_for_inspect_and_stdout_at_the_real_threshold() {
    let root = Fixture::new();
    let limit = texzi_document::MAX_EDIT_LINES;
    for lines in [limit - 1, limit, limit + 1] {
        let mut raw = b"L\r\n".to_vec();
        raw.resize(raw.len() + lines - 2, b'\n');
        raw.push(b'R');
        let path = root.file(&format!("{lines}.txt"), &raw);
        let inspected = inspect(&DocumentArgs {
            files: vec![path.clone()],
            encoding: None,
        });
        let item = &inspected.data["files"][0];
        let converted = lf(&[&path], None, EolMode::Stdout);
        if lines <= limit {
            assert_eq!(item["logicalLines"], lines);
            assert_eq!(item["eolCounts"]["lf"], lines - 2);
            assert_eq!(item["eolCounts"]["crlf"], 1);
            assert_eq!(converted.code, 0);
            let output = converted.raw.unwrap();
            assert_eq!(output.len(), raw.len() - 1);
            assert_eq!(output[0], b'L');
            assert!(output[1..] == raw[2..], "bytes after the CR changed");
        } else {
            assert_eq!(item["incompleteReason"], "exceeds_complete_model_limit");
            assert!(item["logicalLines"].is_null());
            assert_eq!(converted.code, 3);
            assert_eq!(converted.raw, Some(Vec::new()));
        }
        assert!(fs::read(path).unwrap() == raw, "stdout modified the source");
    }
}

#[test]
fn published_conflict_receipts_reach_file_rows_and_json_errors() {
    use crate::cli::args::Format;

    let root = Fixture::new();
    let input = root.0.join("目标.txt");
    let backup = root.0.join("保存备份.bak");
    for (state, location) in [
        ("restored_to_target", Some(input.clone())),
        ("preserved_backup", Some(backup.clone())),
        ("location_unconfirmed", None),
    ] {
        let message = match &location {
            Some(path) => format!("已发布 4 字节，恢复位置 {}", path.display()),
            None => "已发布 4 字节，无法核实恢复位置".to_owned(),
        };
        let mut report = Report::new("eol");
        let error = Failure::post_replace(message.clone(), 4, state, location.clone());
        let file = failed(&mut report, &input, error);
        report.data.insert("files".into(), json!([file]));
        let mut out = Vec::new();
        let mut err = Vec::new();
        report.write(Format::Json, &mut out, &mut err).unwrap();
        let json: Value = serde_json::from_slice(&out).unwrap();
        let file = &json["files"][0];
        assert_eq!(json["exitCode"], 3);
        assert_eq!(json["ok"], false);
        assert_eq!(json["errors"][0]["message"], message);
        assert_eq!(file["error"]["message"], message);
        assert_eq!(file["error"]["reason"], "target_changed_during_replace");
        assert_eq!(file["bytesWritten"], 4);
        assert_eq!(file["replaceCommitted"], true);
        assert_eq!(file["recoveryState"], state);
        assert_eq!(
            file["recoveryPath"].as_str(),
            location.as_ref().and_then(|p| p.to_str())
        );
        println!("{}", String::from_utf8(out).unwrap().trim());
    }
    let precommit = lf(&[&input], None, EolMode::InPlace);
    assert_eq!(precommit.code, 3);
    assert_eq!(precommit.data["files"][0]["bytesWritten"], 0);
    assert!(precommit.data["files"][0].get("replaceCommitted").is_none());
}
