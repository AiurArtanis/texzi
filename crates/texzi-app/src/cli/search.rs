//! Read-only CLI discovery. Keep filesystem paths intact through matching;
//! convert them to JSON strings only when emitting the result.
#[cfg(test)]
mod tests;

use super::{
    args::{FilesArgs, SearchArgs},
    document::search_text,
    matcher::{MatchError, Matcher},
    output::{Report, path_text},
};
use crate::{quick_open, workspace::resolve_workspace_root};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    ops::ControlFlow,
    path::Path,
    sync::atomic::AtomicBool,
};

const MAX_FOLDER_FILE_BYTES: u64 = 1024 * 1024;

struct Discovery {
    report: Report,
    visited: usize,
    scanned_text: usize,
    skipped: usize,
    io_errors: usize,
    limits: Vec<&'static str>,
}

impl Discovery {
    fn new(command: &'static str, path: &Path) -> Self {
        let mut report = Report::new(command);
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        report
            .data
            .insert("root".into(), json!(path_text(&absolute)));
        report.data.insert("targetKind".into(), json!("unknown"));
        Self {
            report,
            visited: 0,
            scanned_text: 0,
            skipped: 0,
            io_errors: 0,
            limits: Vec::new(),
        }
    }

    fn target(&mut self, path: &Path, kind: &str) {
        self.report
            .data
            .insert("root".into(), json!(path_text(path)));
        self.report.data.insert("targetKind".into(), json!(kind));
    }

    fn io_error(&mut self, path: &Path, error: impl std::fmt::Display) {
        self.io_errors += 1;
        self.report
            .fail(3, "io_error", Some(path), error.to_string());
    }

    fn reportable_path(&mut self, path: &Path) -> bool {
        if path.to_str().is_some() {
            return true;
        }
        self.io_errors += 1;
        self.report.fail(
            3,
            "path_not_unicode",
            Some(path),
            "文件名包含无法以 Unicode 字符串回传的 UTF-16 单元。",
        );
        false
    }

    fn truncate(&mut self, reason: &'static str) {
        if !self.limits.contains(&reason) {
            self.limits.push(reason);
        }
        self.report.truncate(reason);
    }

    fn match_error(&mut self, path: Option<&Path>, error: MatchError) {
        let reason = if error.code == 2 {
            "invalid_pattern"
        } else {
            "worker_error"
        };
        self.report.fail(error.code, reason, path, error.message);
    }

    fn directory(
        &mut self,
        root: &Path,
        max_entries: usize,
        mut on_file: impl FnMut(&mut Self, &Path, &str, u64) -> ControlFlow<()>,
    ) {
        if !self.reportable_path(root) {
            return;
        }
        let walked = quick_open::walk_files(root, max_entries, &AtomicBool::new(false), |entry| {
            match entry {
                quick_open::WalkEntry::File { path, .. } if !self.reportable_path(path) => {}
                quick_open::WalkEntry::File { path, bytes } => match path.strip_prefix(root) {
                    Ok(relative) => {
                        return on_file(self, path, &quick_open::relative_display(relative), bytes);
                    }
                    Err(error) => self.io_error(path, error),
                },
                quick_open::WalkEntry::ReparsePoint | quick_open::WalkEntry::Special(_) => {
                    self.skipped += 1;
                }
                quick_open::WalkEntry::Error(path, error) => self.io_error(path, error),
            }
            ControlFlow::Continue(())
        });
        self.visited = walked.visited;
        if walked.entry_limit {
            self.truncate("max_entries");
        }
    }

    fn stats(&self, max_entries: usize) -> Value {
        json!({
            "visitedEntries": self.visited,
            "skippedByPolicy": self.skipped,
            "ioErrorCount": self.io_errors,
            "maxEntries": max_entries,
        })
    }

    fn finish(mut self, stats: Value) -> Report {
        self.report
            .data
            .insert("truncated".into(), json!(!self.limits.is_empty()));
        self.report
            .data
            .insert("truncationReasons".into(), json!(self.limits));
        self.report.data.insert("stats".into(), stats);
        self.report
    }
}

/// A directory search accepts the same strict UTF-8 files as the sidebar.
/// Recheck the opened file and limit the read if it grew after enumeration.
fn folder_text(path: &Path) -> io::Result<Option<String>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if quick_open::linked(&meta) || !meta.is_file() || meta.len() > MAX_FOLDER_FILE_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FOLDER_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FOLDER_FILE_BYTES || bytes.contains(&0) {
        return Ok(None);
    }
    let Ok(mut text) = String::from_utf8(bytes) else {
        return Ok(None);
    };
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    if text.contains('\r') {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }
    Ok(Some(text))
}

struct Search<'a> {
    matcher: Matcher,
    hits: &'a mut Vec<Value>,
    max_hits: usize,
}
impl Search<'_> {
    fn text(
        &mut self,
        run: &mut Discovery,
        path: &Path,
        relative: &str,
        text: &str,
    ) -> ControlFlow<()> {
        run.scanned_text += 1;
        let remaining = self.max_hits - self.hits.len();
        match self
            .matcher
            .hits(text, path, relative, remaining, self.hits)
        {
            Ok(true) => {
                run.truncate("max_hits");
                ControlFlow::Break(())
            }
            Ok(false) => ControlFlow::Continue(()),
            Err(error) => {
                run.match_error(Some(path), error);
                ControlFlow::Break(())
            }
        }
    }

    fn member(
        &mut self,
        run: &mut Discovery,
        path: &Path,
        relative: &str,
        bytes: u64,
    ) -> ControlFlow<()> {
        if bytes > MAX_FOLDER_FILE_BYTES {
            run.skipped += 1;
        } else {
            // With an exact fit, keep the same entry/byte limits and ask the
            // matcher for zero rows. It stops at the first additional match.
            match folder_text(path) {
                Ok(Some(text)) => return self.text(run, path, relative, &text),
                Ok(None) => run.skipped += 1,
                Err(error) => run.io_error(path, error),
            }
        }
        ControlFlow::Continue(())
    }
}

pub(super) fn search(args: &SearchArgs) -> Report {
    let mut run = Discovery::new("search", &args.path);
    run.report.data.insert(
        "query".into(),
        json!({
            "pattern": args.pattern, "regex": args.regex,
            "caseSensitive": args.case_sensitive, "wholeWord": args.whole_word,
        }),
    );
    let mut hits = Vec::new();
    run_search(args, &mut run, &mut hits);
    let mut stats = run.stats(args.max_entries);
    stats["hitCount"] = json!(hits.len());
    stats["scannedTextFiles"] = json!(run.scanned_text);
    stats["maxHits"] = json!(args.max_hits);
    if hits.is_empty() && run.report.code == 0 {
        run.report.negative();
    }
    run.report.data.insert("hits".into(), Value::Array(hits));
    run.finish(stats)
}

fn run_search(args: &SearchArgs, run: &mut Discovery, hits: &mut Vec<Value>) {
    let compiled = Matcher::new(
        &args.pattern,
        args.regex,
        args.case_sensitive,
        args.whole_word,
    );
    let matcher = match compiled {
        Ok(matcher) => Some(matcher),
        Err(error) => {
            run.match_error(None, error);
            if run.report.code == 2 {
                return;
            }
            None
        }
    };
    let path = &args.path;
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return run.io_error(path, error),
    };
    if metadata.is_dir() && args.encoding.is_some() {
        run.report.fail(
            2,
            "invalid_arguments",
            Some(path),
            "--encoding 只适用于指定的单个文件",
        );
        return;
    }
    let Some(matcher) = matcher else { return };
    let mut search = Search {
        matcher,
        hits,
        max_hits: args.max_hits,
    };
    if metadata.is_dir() {
        match resolve_workspace_root(path) {
            Ok(root) => {
                run.target(&root, "directory");
                run.directory(&root, args.max_entries, |run, path, relative, bytes| {
                    search.member(run, path, relative, bytes)
                });
            }
            Err(error) => run.io_error(path, error),
        }
    } else if metadata.is_file() {
        let path = match fs::canonicalize(path) {
            Ok(path) => path,
            Err(error) => return run.io_error(path, error),
        };
        run.target(&path, "file");
        if !run.reportable_path(&path) {
            return;
        }
        if args.max_entries == 0 {
            run.truncate("max_entries");
            return;
        }
        run.visited = 1;
        match search_text(&path, args.encoding) {
            Ok(text) => {
                let relative = path.file_name().unwrap_or_default().to_string_lossy();
                let _ = search.text(run, &path, &relative, &text);
            }
            Err(error) => run.io_error(&path, error),
        }
    } else {
        run.io_error(path, "目标不是普通文件或目录");
    }
}

pub(super) fn files(args: &FilesArgs) -> Report {
    let mut run = Discovery::new("files", &args.path);
    let mut files = Vec::new();
    match resolve_workspace_root(&args.path) {
        Ok(root) => {
            run.target(&root, "directory");
            run.directory(&root, args.max_entries, |run, path, relative, _| {
                if files.len() == args.max_files {
                    run.truncate("max_files");
                    return ControlFlow::Break(());
                }
                files.push((relative.to_owned(), path.to_owned()));
                ControlFlow::Continue(())
            });
        }
        Err(error) => run.io_error(&args.path, error),
    }
    files.sort_unstable();
    let mut stats = run.stats(args.max_entries);
    stats["fileCount"] = json!(files.len());
    stats["maxFiles"] = json!(args.max_files);
    let files = files
        .into_iter()
        .map(|(relative, path)| json!({"path": path_text(&path), "relativePath": relative}))
        .collect();
    run.report.data.insert("files".into(), Value::Array(files));
    run.report.data.insert(
        "sortScope".into(),
        json!(if run.report.code == 0 {
            "complete_tree"
        } else {
            "collected_subset"
        }),
    );
    run.finish(stats)
}
