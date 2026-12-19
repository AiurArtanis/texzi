//! Bounded, cancellable root-file discovery for Quick Open. This module reads
//! directory entries and metadata only; opening/decoding a chosen file belongs
//! to the shell's existing document path.
mod discovery;
pub use discovery::{FolderRules, Policy, discover};
use std::{
    fs::{self, Metadata},
    io,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanLimits {
    pub max_entries: usize,
    pub max_files: usize,
    pub max_errors: usize,
}
impl Default for ScanLimits {
    fn default() -> Self {
        // Share the current 2000-node enumeration bound. Folder search's
        // 200 matching-text-lines limit is not a file-candidate unit. These
        // bounds are not measured latency guarantees or an opened-file cap.
        Self {
            max_entries: 2000,
            max_files: 2000,
            max_errors: 20,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub display: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub files: Vec<Candidate>,
    /// Metadata attempts, including the root and in-budget read_dir failures.
    pub scanned: usize,
    /// Observed links, special files and failures; not an estimate of unseen files.
    pub skipped: usize,
    pub excluded: usize,
    pub limited: bool,
    pub cancelled: bool,
    pub errors: Vec<String>,
    pub errors_omitted: usize,
}

pub(crate) fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}
fn error(
    report: &mut ScanReport,
    limits: ScanLimits,
    path: &Path,
    message: impl std::fmt::Display,
) {
    if report.errors.len() < limits.max_errors {
        report.errors.push(format!("{}：{message}", path.display()));
    } else {
        report.errors_omitted = report.errors_omitted.saturating_add(1);
    }
}
pub(crate) fn relative_display(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Enumerate only the requested root. Directory links and Windows reparse
/// points are skipped before traversal; no file body is opened or decoded.
/// The shell owns job/root invalidation and decides whether to publish this
/// partial report. Complete and partial candidate lists are sorted; a limited
/// subset is not advertised as the globally first filenames in a larger tree.
pub fn scan(root: PathBuf, limits: ScanLimits, cancel: Arc<AtomicBool>) -> ScanReport {
    let mut report = ScanReport::default();
    if limits.max_files == 0 {
        report.cancelled = cancel.load(Ordering::Relaxed);
        report.limited = !report.cancelled;
        return report;
    }
    let walked = walk_files(&root, limits.max_entries, &cancel, |entry| {
        match entry {
            WalkEntry::File { path, .. } => match path.strip_prefix(&root) {
                Ok(relative) => {
                    report.files.push(Candidate {
                        display: relative_display(relative),
                        path: path.to_owned(),
                    });
                    if report.files.len() == limits.max_files {
                        return ControlFlow::Break(());
                    }
                }
                Err(reason) => {
                    report.skipped += 1;
                    error(&mut report, limits, path, reason);
                }
            },
            WalkEntry::ReparsePoint => report.skipped += 1,
            WalkEntry::Special(path) => {
                report.skipped += 1;
                error(&mut report, limits, path, "不是普通文件或目录");
            }
            WalkEntry::Error(path, reason) => {
                report.skipped += 1;
                error(&mut report, limits, path, reason);
            }
        }
        ControlFlow::Continue(())
    });
    report.scanned = walked.visited;
    report.limited = walked.entry_limit || walked.pending_at_stop;
    report.cancelled = walked.cancelled;
    report.files.sort_by(|left, right| {
        left.display
            .cmp(&right.display)
            .then_with(|| left.path.cmp(&right.path))
    });
    report
}

pub(crate) enum WalkEntry<'a> {
    File { path: &'a Path, bytes: u64 },
    ReparsePoint,
    Special(&'a Path),
    Error(&'a Path, io::Error),
}

#[derive(Default)]
pub(crate) struct WalkReport {
    pub visited: usize,
    pub entry_limit: bool,
    /// A file visitor stopped while other entries were still queued.
    pub pending_at_stop: bool,
    pub cancelled: bool,
}

/// Share the metadata walk with CLI search and files. A caller that accepts an
/// explicit root junction resolves it first. Descendant reparse points are skipped.
pub(crate) fn walk_files(
    root: &Path,
    max_entries: usize,
    cancel: &AtomicBool,
    mut visit: impl FnMut(WalkEntry<'_>) -> ControlFlow<()>,
) -> WalkReport {
    let mut report = WalkReport::default();
    let mut pending = vec![(root.to_owned(), true)];
    while let Some((path, is_root)) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        if report.visited >= max_entries {
            report.entry_limit = true;
            break;
        }
        report.visited += 1;
        let next = match fs::symlink_metadata(&path) {
            Err(reason) => visit(WalkEntry::Error(&path, reason)),
            Ok(meta) if linked(&meta) && is_root => visit(WalkEntry::Error(
                &path,
                io::Error::other("快速打开根目录不能是链接或重解析点"),
            )),
            Ok(meta) if linked(&meta) => visit(WalkEntry::ReparsePoint),
            Ok(meta) if meta.is_dir() => match fs::read_dir(&path) {
                Ok(entries) => queue_children(
                    &path,
                    entries.map(|entry| entry.map(|child| child.path())),
                    &mut pending,
                    max_entries,
                    cancel,
                    &mut report,
                    &mut visit,
                ),
                Err(reason) => visit(WalkEntry::Error(&path, reason)),
            },
            Ok(_) if is_root => visit(WalkEntry::Error(
                &path,
                io::Error::other("快速打开根路径不是目录"),
            )),
            Ok(meta) if meta.is_file() => visit(WalkEntry::File {
                path: &path,
                bytes: meta.len(),
            }),
            Ok(_) => visit(WalkEntry::Special(&path)),
        };
        if next.is_break() {
            report.pending_at_stop = !pending.is_empty() && !cancel.load(Ordering::Relaxed);
            break;
        }
    }
    report.cancelled |= cancel.load(Ordering::Relaxed);
    report
}

fn queue_children(
    path: &Path,
    mut entries: impl Iterator<Item = io::Result<PathBuf>>,
    pending: &mut Vec<(PathBuf, bool)>,
    max_entries: usize,
    cancel: &AtomicBool,
    report: &mut WalkReport,
    visit: &mut impl FnMut(WalkEntry<'_>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut children = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return ControlFlow::Break(());
        }
        let Some(entry) = entries.next() else { break };
        // Count queued children against the budget before keeping another.
        // One lookahead distinguishes a full directory from an unvisited entry.
        let reserved = report
            .visited
            .saturating_add(pending.len())
            .saturating_add(children.len());
        if reserved >= max_entries {
            report.entry_limit = true;
            // The lookahead does not spend another slot, but a failed read
            // has already happened and must reach the caller's I/O report.
            if let Err(reason) = entry {
                visit(WalkEntry::Error(path, reason))?;
            }
            break;
        }
        match entry {
            Ok(child) => children.push(child),
            Err(reason) => {
                report.visited += 1;
                visit(WalkEntry::Error(path, reason))?;
            }
        }
    }
    children.sort();
    pending.extend(children.into_iter().rev().map(|child| (child, false)));
    ControlFlow::Continue(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);
    struct Fixture {
        root: PathBuf,
        temp: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
            let root = temp.join(format!(
                "texzi-quick-open-{}-{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self {
                root: fs::canonicalize(root).unwrap(),
                temp,
            }
        }
        fn file(&self, relative: &str, contents: &[u8]) {
            let path = self.root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // Cleanup can only target this test's resolved direct Temp child.
            if self.root.is_absolute()
                && self.root.parent() == Some(self.temp.as_path())
                && self
                    .root
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("texzi-quick-open-"))
                && fs::symlink_metadata(&self.root)
                    .is_ok_and(|metadata| metadata.is_dir() && !linked(&metadata))
            {
                if let Err(reason) = fs::remove_dir_all(&self.root) {
                    eprintln!(
                        "Quick Open fixture cleanup failed: {}: {reason}",
                        self.root.display()
                    );
                }
            }
        }
    }
    fn not_cancelled() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn directory_budget_lookahead_distinguishes_eof_extra_child_and_read_error() {
        let root = Path::new("fixture");
        let first = root.join("first.txt");
        let denied = io::ErrorKind::PermissionDenied;
        for extra in [
            None,
            Some(Ok(root.join("extra.txt"))),
            Some(Err(denied.into())),
        ] {
            let limited = extra.is_some();
            let expected_error = extra
                .as_ref()
                .and_then(|r| r.as_ref().err())
                .map(io::Error::kind);
            let mut records = std::iter::once(Ok(first.clone())).chain(extra);
            let mut polls = 0;
            let entries = std::iter::from_fn(|| {
                polls += 1;
                assert!(polls <= 2, "read past the single lookahead");
                records.next()
            });
            let mut report = WalkReport {
                visited: 1,
                ..WalkReport::default()
            };
            let mut pending = Vec::new();
            let mut observed = None;
            let result = queue_children(
                root,
                entries,
                &mut pending,
                2,
                &AtomicBool::new(false),
                &mut report,
                &mut |entry| {
                    let WalkEntry::Error(path, reason) = entry else {
                        panic!("unexpected visit")
                    };
                    assert_eq!(path, root);
                    assert_eq!(observed.replace(reason.kind()), None);
                    ControlFlow::Continue(())
                },
            );
            assert!(result.is_continue());
            assert_eq!(polls, 2);
            assert_eq!(pending, [(first.clone(), false)]);
            assert_eq!(report.visited + pending.len(), 2);
            assert_eq!(report.entry_limit, limited);
            assert_eq!(observed, expected_error);
        }
    }

    #[test]
    fn quick_open_metadata_scan_returns_nested_relative_files_in_stable_order() {
        let fixture = Fixture::new();
        fixture.file("Z.txt", b"z");
        fixture.file("a.md", b"a");
        fixture.file("nested/b.rs", b"b");
        fixture.file("nested/深层/猫.txt", b"cat");
        fixture.file("z.bin", &[0, 0xff, 0x81]);
        let report = scan(fixture.root.clone(), ScanLimits::default(), not_cancelled());
        assert_eq!(
            report
                .files
                .iter()
                .map(|file| file.display.as_str())
                .collect::<Vec<_>>(),
            vec![
                "Z.txt",
                "a.md",
                "nested/b.rs",
                "nested/深层/猫.txt",
                "z.bin"
            ]
        );
        assert_eq!(report.scanned, 8);
        assert_eq!(report.skipped, 0);
        assert!(!report.limited && !report.cancelled);
        assert!(report.errors.is_empty());
        for file in &report.files {
            assert!(file.path.starts_with(&fixture.root));
            assert!(file.path.is_file());
        }
        assert_eq!(
            fs::read(fixture.root.join("z.bin")).unwrap(),
            [0, 0xff, 0x81],
            "binary candidates are not filtered or rewritten as text"
        );
        assert_eq!(
            scan(fixture.root.clone(), ScanLimits::default(), not_cancelled()),
            report
        );
    }

    #[test]
    fn quick_open_scan_reports_pre_cancel_and_both_budgets_without_claiming_complete_results() {
        let fixture = Fixture::new();
        for name in ["c.txt", "a.txt", "b.txt"] {
            fixture.file(name, b"fixture");
        }
        let cancelled = scan(
            fixture.root.clone(),
            ScanLimits::default(),
            Arc::new(AtomicBool::new(true)),
        );
        assert!(cancelled.cancelled);
        assert_eq!(cancelled.scanned, 0);
        assert!(cancelled.files.is_empty());
        let one_entry = scan(
            fixture.root.clone(),
            ScanLimits {
                max_entries: 1,
                ..ScanLimits::default()
            },
            not_cancelled(),
        );
        assert_eq!(one_entry.scanned, 1);
        assert!(one_entry.files.is_empty());
        assert!(one_entry.limited);
        assert!(!one_entry.cancelled);
        let two_files = scan(
            fixture.root.clone(),
            ScanLimits {
                max_files: 2,
                ..ScanLimits::default()
            },
            not_cancelled(),
        );
        assert_eq!(two_files.files.len(), 2);
        assert_eq!(two_files.scanned, 3);
        assert!(two_files.limited);
        assert!(
            two_files
                .files
                .windows(2)
                .all(|pair| pair[0].display <= pair[1].display)
        );
        let zero = scan(
            fixture.root.clone(),
            ScanLimits {
                max_entries: 0,
                ..ScanLimits::default()
            },
            not_cancelled(),
        );
        assert!(zero.limited);
        assert_eq!(zero.scanned, 0);
        assert!(zero.files.is_empty());
        let empty = Fixture::new();
        let exact = scan(
            empty.root.clone(),
            ScanLimits {
                max_entries: 1,
                ..ScanLimits::default()
            },
            not_cancelled(),
        );
        assert!(!exact.limited && !exact.cancelled);
        assert_eq!(exact.scanned, 1);
        assert!(exact.files.is_empty());
    }

    #[test]
    fn quick_open_invalid_roots_report_errors_and_do_not_return_a_root_file_as_a_candidate() {
        let fixture = Fixture::new();
        fixture.file("only.txt", b"kept");
        let missing = scan(
            fixture.root.join("missing"),
            ScanLimits::default(),
            not_cancelled(),
        );
        assert!(missing.files.is_empty());
        assert_eq!(missing.scanned, 1);
        assert_eq!(missing.skipped, 1);
        assert_eq!(missing.errors.len(), 1);
        assert!(missing.errors[0].contains("missing"));
        assert!(!missing.limited && !missing.cancelled);
        let file = scan(
            fixture.root.join("only.txt"),
            ScanLimits::default(),
            not_cancelled(),
        );
        assert!(file.files.is_empty());
        assert_eq!(file.skipped, 1);
        assert!(file.errors[0].contains("不是目录"));
        let omitted = scan(
            fixture.root.join("missing"),
            ScanLimits {
                max_errors: 0,
                ..ScanLimits::default()
            },
            not_cancelled(),
        );
        assert!(omitted.errors.is_empty());
        assert_eq!(omitted.errors_omitted, 1);
        assert_eq!(omitted.skipped, 1);
        assert_eq!(fs::read(fixture.root.join("only.txt")).unwrap(), b"kept");
    }
}
