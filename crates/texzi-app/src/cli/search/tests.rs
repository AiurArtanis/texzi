use super::*;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture {
    root: PathBuf,
    files: Vec<PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let name = format!(
                "texzi-cli-scan-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let root = std::env::temp_dir().join(name);
            match fs::create_dir(&root) {
                Ok(()) => {
                    return Self {
                        root,
                        files: Vec::new(),
                    };
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create fixture: {error}"),
            }
        }
    }
    fn file(&mut self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        self.files.push(path.clone());
        fs::write(&path, bytes).unwrap();
        path
    }
    fn search(&self, pattern: &str, max_entries: usize, max_hits: usize) -> Report {
        search(&SearchArgs {
            pattern: pattern.into(),
            path: self.root.clone(),
            case_sensitive: true,
            whole_word: false,
            regex: false,
            encoding: None,
            max_entries,
            max_hits,
        })
    }
    fn files(&self, max_entries: usize, max_files: usize) -> Report {
        files(&FilesArgs {
            path: self.root.clone(),
            max_entries,
            max_files,
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for path in &self.files {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(&self.root);
    }
}

#[test]
fn directory_search_reports_only_actual_extra_hits_and_keeps_policy_skips_separate() {
    let mut f = Fixture::new();
    let body = f.file(
        "A 中文.txt",
        "\u{feff}α\u{2028}goal\r\n尾 goal\r末".as_bytes(),
    );
    let extra = f.file("B.txt", b"none");
    f.file("C.bin", b"x\0goal");
    f.file("D.txt", &[0xff]);
    let big = f.file("E.txt", b"");
    fs::OpenOptions::new()
        .write(true)
        .open(big)
        .unwrap()
        .set_len(MAX_FOLDER_FILE_BYTES + 1)
        .unwrap();

    // Root + five entries exactly exhaust the entry budget. A and B are
    // readable, but B adds no third match even though A used both result slots.
    let exact = f.search("goal", 6, 2);
    assert_eq!(exact.code, 0);
    assert_eq!(exact.data["truncated"], false);
    assert_eq!(
        exact.data["stats"],
        json!({
            "visitedEntries":6, "skippedByPolicy":3, "ioErrorCount":0, "maxEntries":6,
            "hitCount":2, "scannedTextFiles":2, "maxHits":2
        })
    );
    let hits = exact.data["hits"].as_array().unwrap();
    assert_eq!(
        hits[0]["path"],
        json!(path_text(&fs::canonicalize(body).unwrap()))
    );
    assert_eq!(hits[0]["relativePath"], "A 中文.txt");
    assert_eq!(
        (hits[0]["line"].as_u64(), hits[0]["column"].as_u64()),
        (Some(1), Some(3))
    );
    assert_eq!(hits[0]["normalizedByteRange"], json!([5, 9]));
    assert_eq!(hits[1]["normalizedByteRange"], json!([14, 18]));
    assert_eq!(f.search("absent", 6, 2).code, 1);
    let capped = f.search("absent", 1, 2);
    assert_eq!(capped.code, 5);
    assert_eq!(capped.data["truncationReasons"], json!(["max_entries"]));
    assert!(capped.data["hits"].as_array().unwrap().is_empty());

    fs::write(extra, b"goal").unwrap();
    let over = f.search("goal", 6, 2);
    assert_eq!(over.code, 5);
    assert_eq!(over.data["truncationReasons"], json!(["max_hits"]));
    assert_eq!(over.data["hits"].as_array().unwrap().len(), 2);
}

#[test]
fn files_sorts_its_collected_candidates_and_distinguishes_an_exact_fit() {
    let mut f = Fixture::new();
    f.file("z.bin", b"\0");
    f.file("a.txt", b"");
    let exact = f.files(3, 2);
    assert_eq!(exact.code, 0);
    assert_eq!(exact.data["files"][0]["relativePath"], "a.txt");
    assert_eq!(exact.data["files"][1]["relativePath"], "z.bin");
    assert_eq!(exact.data["sortScope"], "complete_tree");
    let capped = f.files(3, 1);
    assert_eq!(capped.code, 5);
    assert_eq!(capped.data["stats"]["fileCount"], 1);
    assert_eq!(capped.data["sortScope"], "collected_subset");
    assert_eq!(capped.data["truncationReasons"], json!(["max_files"]));
}

#[test]
fn unpaired_native_names_never_report_a_different_file_for_goto() {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let mut fixture = Fixture::new();
    let normal = fixture.file("\u{fffd}.txt", b"needle");
    let mut units = vec![0xd800];
    units.extend(".txt".encode_utf16());
    let other = fixture.root.join(OsString::from_wide(&units));
    fixture.files.push(other.clone());
    fs::write(&other, b"needle").unwrap();
    let normal = normal.canonicalize().unwrap();
    let native: Vec<u16> = other
        .canonicalize()
        .unwrap()
        .as_os_str()
        .encode_wide()
        .collect();

    for (report, list) in [
        (fixture.search("needle", 20, 20), "hits"),
        (fixture.files(20, 20), "files"),
    ] {
        assert_eq!(report.code, 3);
        let mut out = Vec::new();
        report
            .write(crate::cli::args::Format::Json, &mut out, &mut Vec::new())
            .unwrap();
        let payload: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(payload[list].as_array().unwrap().len(), 1);
        assert_eq!(payload[list][0]["path"].as_str(), normal.to_str());
        assert_eq!(payload["errors"][0]["reason"], "path_not_unicode");
        assert!(payload["errors"][0]["path"].is_null());
        assert_eq!(payload["errors"][0]["pathUtf16"], json!(native));
    }
}

#[cfg(windows)]
#[test]
fn a_locked_member_outranks_truncation_and_preserves_the_known_hit() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut f = Fixture::new();
    let locked = f.file("a-locked.txt", b"x");
    f.file("b-matches.txt", b"x x");
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(locked)
        .unwrap();
    let result = f.search("x", 3, 1);
    assert_eq!(result.code, 3);
    assert_eq!(result.data["stats"]["ioErrorCount"], 1);
    assert_eq!(result.data["stats"]["skippedByPolicy"], 0);
    assert_eq!(result.data["truncationReasons"], json!(["max_hits"]));
    assert_eq!(result.data["hits"][0]["relativePath"], "b-matches.txt");
}
