//! The sidebar searches either one folder on disk or the active editor pane.
mod replace;
pub(super) mod results;
#[cfg(test)]
mod tests;
mod view;
use super::*;
pub(super) use replace::Controller as ReplaceController;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
};
use texzi_search::{
    Literal, Navigation, Options, Rope, Scope,
    pcre::{Budget, RegexQuery, RegexSubject, SearchWindow},
};
pub(super) use view::panel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchScope {
    CurrentFile,
    Folder,
}

pub(super) fn folder_scope(shell: &Shell) -> bool {
    shell.search_scope.get() == SearchScope::Folder && shell.root.with(Option::is_some)
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Flags {
    pub options: Options,
    pub regex: bool,
}

impl Flags {
    pub(super) fn description(self) -> String {
        format!(
            "{} · {} · {}",
            if self.regex {
                crate::i18n::text("folderSearch.regularExpression")
            } else {
                crate::i18n::text("find.plain")
            },
            if self.options.whole_word {
                crate::i18n::text("folderSearch.wholeWords")
            } else {
                crate::i18n::text("folderSearch.anywhere")
            },
            if self.options.case_sensitive {
                crate::i18n::text("find.case")
            } else {
                crate::i18n::text("find.ignoreCase")
            }
        )
    }
}

pub(super) fn install(s: &Rc<Shell>) {
    s.folder_replace.install(s);
    let weak = Rc::downgrade(s);
    effect(move || {
        let Some(s) = weak.upgrade() else { return };
        let panel = s.panel.get();
        let folder = folder_scope(&s);
        let query = s.search_query.get();
        let _rules = s.root.get().map(|path| s.settings.folder_rules(&path));
        let _flags = s.search_flags.get();
        let composing = s.search_composing.get();
        untracked(|| {
            if panel == "folder" && folder && !composing && !query.is_empty() {
                if !folder_current(&s) {
                    run_folder(&s, true);
                }
            } else {
                cancel_folder(&s);
                if panel != "folder" {
                    s.search_help.set(false);
                }
                if panel != "folder" && composing {
                    s.search_composing.set(false);
                }
                s.search_origin.set(None);
                s.hits.set(Vec::new());
                s.folder_match.set(None);
                s.sidebar_selected.set(None);
                s.search_notice.set(SearchStatus::default());
            }
        });
    });
}

fn cancel_folder(s: &Shell) {
    s.search_snapshot.take();
    s.search_generation
        .set(s.search_generation.get().wrapping_add(1));
    if let Some(flag) = s.search_cancel.take() {
        flag.store(true, Ordering::Release);
    }
    s.searching.set(false);
}

pub(super) fn folder_current(s: &Shell) -> bool {
    s.search_origin.with(|origin| {
        origin.as_ref().is_some_and(|(root, q, opts)| {
            s.panel.get() == "folder"
                && folder_scope(s)
                && s.root.with(|r| r.as_ref() == Some(root))
                && s.search_rules.get() == s.settings.folder_rules(root)
                && s.search_query.with(|v| v == q)
                && s.search_flags.get() == *opts
                && !s.search_composing.get()
        })
    })
}

pub(super) fn run_folder(s: &Rc<Shell>, debounce: bool) {
    run_folder_update(s, debounce, None);
}

type Delta = (SearchReport, BTreeSet<PathBuf>);
pub(super) fn refresh_paths(s: &Rc<Shell>, changed: BTreeSet<PathBuf>) {
    if !changed.is_empty() && folder_current(s) {
        // During a pending scan there is no complete snapshot to patch. Start
        // a new generation so neither overlapping batch can overwrite the other.
        let previous = s.search_snapshot.take();
        run_folder_update(s, true, previous.map(|report| (report, changed)));
    }
}

fn run_folder_update(s: &Rc<Shell>, debounce: bool, delta: Option<Delta>) {
    if !folder_scope(s) {
        return;
    }
    let Some(root) = s.root.get() else { return };
    let query = s.search_query.get();
    let flags = s.search_flags.get();
    cancel_folder(s);
    s.hits.set(Vec::new());
    s.folder_match.set(None);
    s.sidebar_selected.set(None);
    if query.is_empty() || s.search_composing.get() {
        s.search_origin.set(None);
        s.search_notice
            .set(crate::i18n::text("findJob.enterSearchText").into());
        return;
    }
    let rules = s.settings.folder_rules(&root);
    s.search_rules.set(rules.clone());
    let generation = s.search_generation.get();
    s.search_origin
        .set(Some((root.clone(), query.clone(), flags)));
    let cancel = Arc::new(AtomicBool::new(false));
    s.search_cancel.replace(Some(cancel.clone()));
    s.searching.set(true);
    s.search_notice
        .set(crate::i18n::text("folderSearch.searchingFolder").into());
    let weak = Rc::downgrade(s);
    let start = move || {
        let Some(s) = weak.upgrade() else { return };
        if s.search_generation.get() != generation || !folder_current(&s) {
            return;
        }
        let worker_cancel = cancel.clone();
        let drafts = replace::drafts::capture(&s, &root);
        let registration = s.watch_registration();
        let weak = Rc::downgrade(&s);
        s.owner.run(|| {
            spawn(async move {
                registration.await;
                // A cancellation during watch registration must still publish
                // the cancelled state for this generation. scan_documents checks
                // the flag before opening any file.
                let report = blocking(move || {
                    scan_documents(root, query, flags, worker_cancel, rules, delta, drafts)
                })
                .await;
                let Some(s) = weak.upgrade() else { return };
                if s.search_generation.get() != generation || !folder_current(&s) {
                    return;
                }
                s.search_cancel.take();
                s.searching.set(false);
                match report {
                    Ok(mut report) => {
                        report.cancelled |= cancel.load(Ordering::Acquire);
                        if report.file_limit && !report.cancelled {
                            if let Some(root) = s.root.get_untracked() {
                                s.warn_scan_limit(root);
                            }
                        }
                        s.search_notice.set(report.status());
                        if !report.limited
                            && !report.cancelled
                            && report.failure.is_none()
                            && report.errors.is_empty()
                        {
                            s.hits.set(report.hits.clone());
                            s.search_snapshot.replace(Some(report));
                        } else {
                            s.hits.set(report.hits);
                        }
                    }
                    Err(e) => s
                        .search_notice
                        .set(crate::i18n::format("folderSearch.error", &[("e", &e)]).into()),
                }
            });
        });
    };
    if debounce {
        set_timeout(std::time::Duration::from_millis(160), start);
    } else {
        start();
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct FileStamp {
    lines: BTreeMap<usize, (Range<usize>, Arc<str>)>,
    length: usize,
    digest: [u8; 32],
    pub(super) draft: Option<(u64, u64)>,
    // A clean open document still needs its original revision for navigation.
    dirty_at_capture: bool,
    pub(super) gbk: bool,
    raw_digest: Option<[u8; 32]>,
    disk_id: Option<texzi_document::files::save::SaveFileIdentity>,
}

impl FileStamp {
    pub(super) fn new(rope: &Rope) -> Self {
        let mut hash = Sha256::new();
        for chunk in rope.chunks() {
            hash.update(chunk.as_bytes());
        }
        Self {
            lines: BTreeMap::new(),
            length: rope.len_bytes(),
            digest: hash.finalize().into(),
            draft: None,
            dirty_at_capture: false,
            gbk: false,
            raw_digest: None,
            disk_id: None,
        }
    }

    fn include_original(mut self, bytes: &[u8]) -> Self {
        self.raw_digest = Some(Sha256::digest(bytes).into());
        self
    }

    pub(super) fn matches(&self, rope: &Rope) -> bool {
        rope.len_bytes() == self.length && self.digest == Self::new(rope).digest
    }

    fn matches_original(&self, original: &Self) -> bool {
        self.length == original.length
            && self.digest == original.digest
            && self.raw_digest.is_some()
            && self.raw_digest == original.raw_digest
    }
}

impl SearchHit {
    pub(super) fn preview(
        path: &Path,
        rope: &Rope,
        range: Range<usize>,
        stamp: Option<Arc<FileStamp>>,
    ) -> Self {
        let line = rope.byte_to_line(range.start);
        let hit = rope.byte_to_char(range.start);
        let first = rope.line_to_char(line);
        let left = hit.saturating_sub(40).max(first);
        let right = (left + 160).min(rope.len_chars());
        let line_end = if line + 1 < rope.len_lines() {
            rope.line_to_char(line + 1)
        } else {
            rope.len_chars()
        };
        let right = right.min(line_end);
        let start = rope.char_to_byte(left);
        let mut text = rope.slice(left..right).to_string();
        let displayed = text.trim_end_matches(['\n', '\r']).len();
        text.truncate(displayed);
        let prefix = if left == first { "" } else { "…" };
        let clipped = |at: usize| prefix.len() + at.saturating_sub(start).min(displayed);
        let matched = clipped(range.start)..clipped(range.end);
        if right < line_end || range.end > start + displayed {
            text.push('…');
        }
        Self {
            path: path.to_owned(),
            line: line + 1,
            column: rope.char_to_utf16_cu(hit) - rope.char_to_utf16_cu(first) + 1,
            text: format!("{prefix}{text}"),
            matched,
            adjacent: stamp.as_ref().map(|_| {
                let snippet = |index: usize| {
                    if index >= rope.len_lines() {
                        return String::new();
                    }
                    rope.line(index)
                        .chars()
                        .take(120)
                        .take_while(|c| !matches!(c, '\r' | '\n'))
                        .collect::<String>()
                };
                (
                    line.checked_sub(1).map(snippet).unwrap_or_default(),
                    snippet(line + 1),
                )
            }),
            source_match: range,
            stamp,
        }
    }

    pub(super) fn verified_range(
        &self,
        body: &texzi_document::Body,
    ) -> Option<nsh_base::editor::EditorRange> {
        let rope = body.source();
        if !self.stamp.as_ref()?.matches(rope)
            || rope.get_byte_slice(self.source_match.clone()).is_none()
        {
            return None;
        }
        Some(nsh_base::editor::EditorRange::new(
            find_panel::source_position(rope, self.source_match.start),
            find_panel::source_position(rope, self.source_match.end),
        ))
    }
}

enum Matcher {
    Literal(Literal),
    Regex,
}

struct Matches {
    ranges: Vec<Range<usize>>,
    more: bool,
}

fn regex_hits(
    rope: &Rope,
    query: &str,
    options: Options,
    cap: usize,
    cancel: &AtomicBool,
) -> Result<Matches, String> {
    let budget = Budget::new(cancel);
    let subject = RegexSubject::stage(rope, &budget).map_err(|e| e.to_string())?;
    let plan = SearchWindow {
        navigation: Navigation::NextFrom(0),
        viewport: 0..0,
        select_cap: None,
        preview_limit: cap,
    };
    let request = RegexQuery {
        pattern: query,
        options,
        scope: &Scope::Document,
    };
    let result = subject
        .search_window(request, plan, &budget, |_| {})
        .map_err(|e| e.to_string());
    subject.retire();
    result.map(|r| Matches {
        more: r.total > cap as u64,
        ranges: r.previews,
    })
}

impl Matcher {
    fn ranges(
        &self,
        rope: &Rope,
        q: &str,
        options: Options,
        cap: usize,
        cancel: &AtomicBool,
    ) -> Result<Matches, String> {
        match self {
            Self::Regex => regex_hits(rope, q, options, cap, cancel),
            Self::Literal(matcher) => {
                let mut ranges = Vec::new();
                let mut more = false;
                let _ = matcher
                    .scan(
                        rope,
                        0,
                        &Scope::Document,
                        || cancel.load(Ordering::Relaxed),
                        |range| {
                            if ranges.len() == cap {
                                more = true;
                                ControlFlow::Break(())
                            } else {
                                ranges.push(range);
                                ControlFlow::Continue(())
                            }
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok(Matches { ranges, more })
            }
        }
    }
}

enum Admitted {
    Long,
    Encoding,
    Text,
    Unsupported,
    Large,
}

#[derive(Default)]
pub(super) struct SearchReport {
    admitted: BTreeMap<PathBuf, Admitted>,
    #[cfg(test)]
    visited: Vec<PathBuf>,
    failure: Option<String>,
    pub(super) hits: Vec<SearchHit>,
    pub(super) scanned: usize,
    skipped: usize,
    long_line: usize,
    encoding: usize,
    unsupported: usize,
    large: usize,
    ignored: usize,
    file_limit: bool,
    max_files: usize,
    limited: bool,
    pub(super) cancelled: bool,
    errors: Vec<String>,
}

impl SearchReport {
    fn skip(&mut self, path: &Path, error: std::io::Error) {
        self.skipped += 1;
        if self.errors.len() < 20 {
            self.errors.push(format!("{}：{error}", path.display()));
        }
    }

    pub(super) fn status(&self) -> SearchStatus {
        let incomplete = self.limited || self.skipped > self.ignored || !self.errors.is_empty();
        let completion = if self.cancelled {
            crate::i18n::text("folderSearch.canceled")
        } else if incomplete {
            crate::i18n::text("folderSearch.partial")
        } else {
            crate::i18n::text("folderSearch.searchComplete")
        };
        let summary = self.failure.clone().unwrap_or_else(|| {
            crate::i18n::format(
                "folderSearch.summary",
                &[("completion", &completion), ("count", &self.hits.len())],
            )
        });

        let counts = crate::i18n::format(
            "folderSearch.counts",
            &[("scanned", &self.scanned), ("skipped", &self.skipped)],
        );
        let budget = crate::i18n::format(
            "folderSearch.limits",
            &[
                ("FOLDER_SEARCH_ENTRIES", &self.max_files),
                ("FOLDER_SEARCH_HITS", &FOLDER_SEARCH_HITS),
                ("size", &(FOLDER_SEARCH_BYTES / (1024 * 1024))),
            ],
        );
        let mut detail = crate::i18n::format(
            "folderSearch.detail",
            &[
                ("unsupported", &self.unsupported),
                ("line", &self.long_line),
                ("encoding", &self.encoding),
                ("limit", &usize::from(self.file_limit)),
                ("large", &self.large),
                ("ignored", &self.ignored),
            ],
        );
        let other = self.skipped.saturating_sub(
            self.unsupported + self.large + self.ignored + self.long_line + self.encoding,
        );
        if other > 0 {
            detail.push_str(&crate::i18n::format(
                "folderSearch.other",
                &[("other", &other)],
            ));
        }
        if !self.errors.is_empty() {
            detail.push('\n');
            detail.push_str(&self.errors.join("\n"));
        }
        SearchStatus {
            summary,
            counts,
            budget,
            detail,
            limited: incomplete && !self.cancelled,
            no_matches: !incomplete
                && !self.cancelled
                && self.failure.is_none()
                && self.hits.is_empty(),
        }
    }
}

#[cfg(test)]
pub(super) fn scan_folder(
    root: PathBuf,
    query: String,
    flags: Flags,
    cancel: Arc<AtomicBool>,
) -> SearchReport {
    scan_folder_with_rules(root, query, flags, cancel, Default::default())
}

#[cfg(test)]
fn scan_folder_with_rules(
    root: PathBuf,
    query: String,
    flags: Flags,
    cancel: Arc<AtomicBool>,
    rules: crate::quick_open::FolderRules,
) -> SearchReport {
    scan_update(root, query, flags, cancel, rules, None)
}

// Resolve only the names supplied by the watcher. Membership is established
// at every ancestor, never by following a junction into another workspace.
fn patch_index(
    root: &Path,
    policy: &crate::quick_open::Policy,
    mut previous: SearchReport,
    changed: BTreeSet<PathBuf>,
) -> Option<(SearchReport, Vec<PathBuf>)> {
    if previous.max_files != policy.limits.max_files
        || previous.limited
        || previous.failure.is_some()
        || previous.cancelled
        || !previous.errors.is_empty()
        || crate::quick_open::linked(&std::fs::symlink_metadata(root).ok()?)
    {
        return None;
    }
    let mut paths = Vec::new();
    for relative in changed {
        if policy.pruned(&relative) {
            continue;
        }
        let mut path = root.to_owned();
        let mut present = false;
        let mut components = relative.components().peekable();
        while let Some(part) = components.next() {
            if !matches!(part, std::path::Component::Normal(_)) {
                return None;
            }
            path.push(part);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if crate::quick_open::linked(&meta) => return None,
                Ok(meta) if meta.is_dir() && components.peek().is_some() => {}
                Ok(meta) if meta.is_file() && components.peek().is_none() => present = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    present = false;
                    break;
                }
                _ => return None,
            }
        }
        if present {
            paths.push(path.clone());
        } else if previous
            .admitted
            .range(path.clone()..)
            .next()
            .is_some_and(|(old, _)| old != &path && old.starts_with(&path))
        {
            return None;
        }
        if let Some(kind) = previous.admitted.remove(&path) {
            match kind {
                Admitted::Long => {
                    previous.long_line -= 1;
                    previous.skipped -= 1;
                }
                Admitted::Encoding => {
                    previous.encoding -= 1;
                    previous.skipped -= 1;
                }
                Admitted::Text => previous.scanned -= 1,
                Admitted::Large => {
                    previous.large -= 1;
                    previous.skipped -= 1;
                }
                Admitted::Unsupported => {
                    previous.unsupported -= 1;
                    previous.skipped -= 1;
                }
            }
        }
        previous.hits.retain(|hit| hit.path != path);
    }
    if previous.admitted.len() + paths.len() > policy.limits.max_files {
        return None;
    }
    log::debug!(
        "folder search reason=watch-delta root=workspace reread={} retained={}",
        paths.len(),
        previous.admitted.len()
    );
    Some((previous, paths))
}

#[cfg(test)]
fn scan_update(
    root: PathBuf,
    query: String,
    flags: Flags,
    cancel: Arc<AtomicBool>,
    rules: crate::quick_open::FolderRules,
    delta: Option<Delta>,
) -> SearchReport {
    scan_documents(root, query, flags, cancel, rules, delta, vec![])
}
fn scan_documents(
    root: PathBuf,
    query: String,
    flags: Flags,
    cancel: Arc<AtomicBool>,
    rules: crate::quick_open::FolderRules,
    delta: Option<Delta>,
    drafts: Vec<replace::drafts::Draft>,
) -> SearchReport {
    let mut result = SearchReport {
        max_files: rules.max_scan_files,
        ..Default::default()
    };
    let Some(policy) = rules.compile() else {
        result.failure = Some(crate::i18n::text("folders.invalid").into());
        return result;
    };
    let cancelled = || cancel.load(Ordering::Acquire);
    if cancelled() {
        result.cancelled = true;
        return result;
    }
    let matcher = if flags.regex {
        // Validate even an empty directory. The same isolated PCRE2 engine and
        // watchdog handle real files; at most one subject is active at a time.
        if let Err(error) = regex_hits(&Rope::new(), &query, flags.options, 0, &cancel) {
            if cancelled() {
                result.cancelled = true;
            } else {
                result.failure = Some(error);
            }
            return result;
        }
        Matcher::Regex
    } else {
        match Literal::try_new(&query, flags.options, cancelled) {
            Ok(Some(literal)) => Matcher::Literal(literal),
            Ok(None) => return result,
            Err(_) => {
                result.cancelled = true;
                return result;
            }
        }
    };
    let reason = if delta.is_some() {
        "delta-invalid"
    } else {
        "folder-search"
    };
    let patch = delta.and_then(|(report, names)| patch_index(&root, &policy, report, names));
    let incremental = patch.is_some();
    let mut paths = if let Some((prior, paths)) = patch {
        result = prior;
        paths
    } else {
        let discovered = crate::quick_open::discover(&root, &policy, &cancel, reason);
        result.skipped = discovered.skipped;
        result.ignored = discovered.excluded;
        result.limited = discovered.limited;
        result.file_limit = discovered.limited;
        result.errors = discovered.errors;
        discovered.files.into_iter().map(|file| file.path).collect()
    };
    #[cfg(test)]
    result.visited.clear();
    if !incremental {
        paths.extend(
            drafts
                .iter()
                .filter(|d| d.unnamed())
                .map(|d| d.path.clone()),
        );
    }
    let mut seen = BTreeSet::new();
    for path in paths {
        #[cfg(test)]
        result.visited.push(path.clone());
        if cancelled() {
            result.cancelled = true;
            break;
        }
        if result.hits.len() >= FOLDER_SEARCH_HITS {
            result.limited = true;
            break;
        }
        use texzi_app::folder_subject::{self, Skip};
        let named = drafts.iter().find(|d| d.path == path);
        let alias = if named.is_none() && drafts.iter().any(|d| !d.unnamed()) {
            texzi_document::files::paged::FileSource::open(&path)
                .and_then(|f| f.save_identity())
                .ok()
        } else {
            None
        };
        let draft = named.or_else(|| drafts.iter().find(|d| d.matches(&path, alias)));
        let (rope, subject) = if let Some(d) = draft {
            if !seen.insert(d.id) {
                continue;
            }
            (d.snapshot.body.source().clone(), None)
        } else {
            let subject = match folder_subject::read(&path, &cancel) {
                Ok(subject) => subject,
                Err(Skip::Cancelled) => {
                    result.cancelled = true;
                    break;
                }
                Err(Skip::Io(error)) => {
                    result.skip(&path, error);
                    continue;
                }
                Err(reason) => {
                    result.skipped += 1;
                    let kind = match reason {
                        Skip::Large => {
                            result.large += 1;
                            Admitted::Large
                        }
                        Skip::LongLine => {
                            result.long_line += 1;
                            Admitted::Long
                        }
                        Skip::Encoding => {
                            result.encoding += 1;
                            Admitted::Encoding
                        }
                        _ => {
                            result.unsupported += 1;
                            Admitted::Unsupported
                        }
                    };
                    result.admitted.insert(path, kind);
                    continue;
                }
            };
            (Rope::from_str(&subject.text), Some(subject))
        };
        result.scanned += 1;
        result.admitted.insert(path.clone(), Admitted::Text);
        match matcher.ranges(
            &rope,
            &query,
            flags.options,
            FOLDER_SEARCH_HITS - result.hits.len(),
            &cancel,
        ) {
            Ok(Matches { ranges, more }) if !ranges.is_empty() => {
                let mut stamp = FileStamp::new(&rope);
                if let Some(subject) = subject {
                    stamp = stamp.include_original(&subject.bytes);
                    stamp.gbk = subject.gbk;
                    stamp.disk_id = subject.identity;
                }
                stamp.dirty_at_capture = draft.is_some_and(|d| d.dirty);
                stamp.draft = draft.map(|d| (d.id, d.snapshot.revision.0));
                stamp.capture_lines(&rope, &ranges);
                let stamp = Arc::new(stamp);
                result.hits.extend(
                    ranges
                        .into_iter()
                        .map(|range| SearchHit::preview(&path, &rope, range, Some(stamp.clone()))),
                );
                if more {
                    result.limited = true;
                    break;
                }
            }
            Ok(_) => {}
            Err(_) if cancelled() => {
                result.cancelled = true;
                break;
            }
            Err(error) => {
                result.failure = Some(error);
                result.limited = true;
                break;
            }
        }
    }
    if incremental && !cancelled() {
        if result.limited {
            // Preserve the deterministic first N matches when a delta reaches the hit limit.
            return scan_documents(root, query, flags, cancel, rules, None, drafts);
        }
        result
            .hits
            .sort_by(|left, right| left.path.cmp(&right.path));
    }
    result.cancelled |= cancelled();
    result
}
