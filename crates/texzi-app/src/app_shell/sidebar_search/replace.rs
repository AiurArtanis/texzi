pub(super) mod drafts;
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
};
use texzi_document::{
    Body, Eol, Profile,
    files::{
        paged::{FileSource, FileVersion},
        save,
    },
};
use texzi_search::pcre::Piece;

const DISK_REPLACE_BYTES: usize = 1024 * 1024;
const MAX_FILE_OUTPUT: usize = 2 * DISK_REPLACE_BYTES;
const MAX_PREVIEW_BYTES: usize = 24 * DISK_REPLACE_BYTES;
const MAX_UNDO_BYTES: usize = 2 * MAX_PREVIEW_BYTES;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct HitKey {
    path: PathBuf,
    start: usize,
    end: usize,
}

impl From<&SearchHit> for HitKey {
    fn from(hit: &SearchHit) -> Self {
        Self {
            path: hit.path.clone(),
            start: hit.source_match.start,
            end: hit.source_match.end,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Counts {
    open: usize,
    changed: usize,
    unavailable: usize,
    stale: usize,
}

impl Counts {
    fn summary(self) -> String {
        let mut summary = crate::i18n::format(
            "replaceFiles.skipped",
            &[
                ("open", &self.open),
                ("changed", &self.changed),
                ("unavailable", &self.unavailable),
            ],
        );
        if self.stale > 0 {
            summary.push_str(&crate::i18n::format(
                "replaceFiles.stale",
                &[("stale", &self.stale)],
            ));
        }
        summary
    }

    fn record(&mut self, reason: Skip, hits: usize) {
        match reason {
            Skip::Open => self.open += hits,
            Skip::Changed => self.changed += hits,
            Skip::Unavailable => self.unavailable += hits,
            Skip::Stale => self.stale += hits,
        }
    }
}

#[derive(Debug)]
enum Skip {
    Open,
    Changed,
    Unavailable,
    Stale,
}

#[derive(Debug)]
struct Recovery {
    bytes_written: usize,
    state: &'static str,
    path: Option<PathBuf>,
    detail: String,
}

impl Recovery {
    fn render(self, action: &str, target: &Path) -> String {
        let state = match self.state {
            "restored_to_target" => crate::i18n::text("replaceFiles.displacedFileRestored"),
            "preserved_backup" => crate::i18n::text("replaceFiles.recoveryCopyRetained"),
            "location_unconfirmed" => crate::i18n::text("replaceFiles.recoveryLocationUnconfirmed"),
            state => state,
        };
        let location = self
            .path
            .as_deref()
            .map(|path| {
                crate::i18n::format("replaceFiles.location", &[("path", &display_path(path))])
            })
            .unwrap_or_default();
        crate::i18n::format(
            "replaceFiles.conflict",
            &[
                ("action", &action),
                ("path", &display_path(target)),
                ("bytes", &self.bytes_written),
                ("state", &state),
                ("location", &location),
                ("detail", &self.detail),
            ],
        )
    }
}

#[derive(Debug)]
enum MutationError {
    Skipped(Skip),
    Recovery(Recovery),
}

impl From<Skip> for MutationError {
    fn from(skip: Skip) -> Self {
        Self::Skipped(skip)
    }
}

fn completed_write<T>(
    result: std::io::Result<T>,
    recovery: impl FnOnce(&std::io::Error) -> Option<Recovery>,
) -> Result<T, MutationError> {
    result.map_err(|error| match recovery(&error) {
        Some(proof) => MutationError::Recovery(proof),
        None => MutationError::Skipped(Skip::Unavailable),
    })
}

fn post_replace_recovery(error: &std::io::Error) -> Option<Recovery> {
    let conflict = error
        .get_ref()?
        .downcast_ref::<save::PostReplaceConflict>()?;
    Some(Recovery {
        bytes_written: conflict.bytes_written,
        state: conflict.recovery_state,
        path: conflict.recovery_path.clone(),
        detail: conflict.to_string(),
    })
}

struct PreparedFile {
    path: PathBuf,
    identity: Arc<FileSource>,
    original: Vec<u8>,
    next: Vec<u8>,
    hits: usize,
}

struct AppliedFile {
    root: PathBuf,
    path: PathBuf,
    // The file that made way for this one.
    replaced: Option<save::SaveFileIdentity>,
    // A receipt can outlive the search, its tabs and the open folder.
    stamp: FileVersion,
    original: Vec<u8>,
    written: Vec<u8>,
}

struct Preview {
    drafts: Vec<drafts::Plan>,
    rejected: Vec<PathBuf>,
    root: PathBuf,
    files: Vec<PreparedFile>,
    hits: usize,
    skipped: Counts,
}

struct SearchTicket {
    root: PathBuf,
    query: String,
    flags: Flags,
    scan: u64,
}

impl SearchTicket {
    fn capture(shell: &Shell) -> Option<Self> {
        if !folder_current(shell) || shell.searching.get_untracked() {
            return None;
        }
        let (root, query, flags) = shell.search_origin.get_untracked()?;
        Some(Self {
            root,
            query,
            flags,
            scan: shell.search_generation.get(),
        })
    }

    fn current(&self, shell: &Shell) -> bool {
        folder_current(shell)
            && self.scan == shell.search_generation.get()
            && shell.search_origin.with_untracked(|origin| {
                origin.as_ref().is_some_and(|(root, query, flags)| {
                    root == &self.root && query == &self.query && *flags == self.flags
                })
            })
    }
}

struct Confirmed {
    search: SearchTicket,
    preview: Preview,
}

type FileClaims = Rc<RefCell<Vec<(PathBuf, Option<Arc<FileSource>>)>>>;

/// A file that Texzi put in the place of another.
#[derive(Clone, Copy)]
struct Publication {
    at: u64,
    version: FileVersion,
}

struct Reservation {
    claims: FileClaims,
    paths: Vec<PathBuf>,
}

impl Reservation {
    /// Add the file found behind a path that was claimed by name. False when
    /// another claim already covers that file under a different name.
    fn identify(&self, path: &Path, file: Arc<FileSource>) -> bool {
        let mut claims = self.claims.borrow_mut();
        let own = |claimed: &Path| self.paths.iter().any(|path| same_target(claimed, path));
        if claims.iter().any(|(claimed, source)| {
            !own(claimed)
                && source
                    .as_deref()
                    .is_some_and(|source| source.is_same_file(&file))
        }) {
            return false;
        }
        for (_, source) in claims
            .iter_mut()
            .filter(|(claimed, _)| same_target(claimed, path))
        {
            *source = Some(file.clone());
        }
        true
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.claims
            .borrow_mut()
            .retain(|(active, _)| !self.paths.iter().any(|path| same_target(active, path)))
    }
}

fn path_key(path: &Path) -> String {
    display_path(path).replace('/', "\\").to_ascii_lowercase()
}

fn same_target(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}

#[derive(Clone, PartialEq)]
enum Stage {
    Select,
    Preparing(PathBuf),
    Confirm {
        root: PathBuf,
        hits: usize,
        files: Vec<(String, usize)>,
        skipped: String,
    },
    Applying(PathBuf),
}

impl Stage {
    fn visible_in(self, root: &Path) -> Self {
        let owner = match &self {
            Self::Select => return self,
            Self::Preparing(owner) | Self::Applying(owner) => owner,
            Self::Confirm { root, .. } => root,
        };
        if same_target(owner, root) {
            self
        } else {
            Self::Select
        }
    }
}

#[derive(Clone, Default, PartialEq)]
struct WorkspaceFeedback {
    apply: Option<String>,
    undo: Option<String>,
}

#[derive(Clone)]
pub(in crate::app_shell) struct Controller {
    expanded: Signal<bool>,
    template: Signal<String>,
    composing: Signal<bool>,
    unchecked: Signal<BTreeSet<HitKey>>,
    stage: Signal<Stage>,
    generation: Signal<u64>,
    prepared: Rc<RefCell<Option<Confirmed>>>,
    cancel: Rc<RefCell<Option<Arc<AtomicBool>>>>,
    undo: Rc<RefCell<Vec<AppliedFile>>>,
    undo_targets: Signal<Vec<(PathBuf, PathBuf)>>,
    feedback: Signal<Vec<(PathBuf, WorkspaceFeedback)>>,
    undo_busy: Signal<bool>,
    claims: FileClaims,
    publications: Rc<RefCell<HashMap<save::SaveFileIdentity, Publication>>>,
    published: Rc<Cell<u64>>,
}

impl Controller {
    pub(in crate::app_shell) fn new() -> Self {
        Self {
            expanded: signal(false),
            template: signal(String::new()),
            composing: signal(false),
            unchecked: signal(BTreeSet::new()),
            stage: signal(Stage::Select),
            generation: signal(0),
            prepared: Rc::new(RefCell::new(None)),
            cancel: Rc::new(RefCell::new(None)),
            undo: Rc::new(RefCell::new(Vec::new())),
            undo_targets: signal(Vec::new()),
            feedback: signal(Vec::new()),
            undo_busy: signal(false),
            claims: Rc::new(RefCell::new(Vec::new())),
            publications: Rc::default(),
            published: Rc::default(),
        }
    }

    pub(super) fn install(&self, shell: &Rc<Shell>) {
        let scope = Rc::downgrade(shell);
        let reset = self.clone();
        effect(move || {
            let Some(shell) = scope.upgrade() else { return };
            let _ = (
                folder_scope(&shell),
                shell.root.get(),
                shell.panel.get(),
                shell.search_query.get(),
                shell.search_flags.get(),
                shell.searching.get(),
            );
            untracked(|| {
                reset.unchecked.set(BTreeSet::new());
                if matches!(
                    reset.stage.get_untracked(),
                    Stage::Preparing(_) | Stage::Confirm { .. }
                ) {
                    reset.reset();
                }
            });
        });
    }

    pub(in crate::app_shell) fn reserves(
        &self,
        path: &Path,
        identity: Option<&FileSource>,
    ) -> bool {
        self.claims.borrow().iter().any(|(claimed, source)| {
            same_target(path, claimed)
                || identity
                    .zip(source.as_deref())
                    .is_some_and(|(file, source)| file.is_same_file(source))
        })
    }

    pub(in crate::app_shell) fn reserves_inside(&self, root: &Path) -> bool {
        self.claims
            .borrow()
            .iter()
            .any(|(path, _)| path.ancestors().any(|part| same_target(part, root)))
    }

    pub(in crate::app_shell) fn in_progress(&self) -> bool {
        self.undo_busy.get() || matches!(self.stage.get(), Stage::Applying(_))
    }

    /// Counts the files replaced or restored so far. A closed tab keeps the
    /// number of its time.
    pub(in crate::app_shell) fn published(&self) -> u64 {
        self.published.get()
    }

    /// What Texzi itself made of the file `from` after `generation`, across any
    /// number of replacements and undos. The answer names one version of one
    /// file. It says nothing about paths: the caller must find that version.
    pub(in crate::app_shell) fn successor(
        &self,
        from: save::SaveFileIdentity,
        generation: u64,
    ) -> Option<FileVersion> {
        let publications = self.publications.borrow();
        let (mut from, mut after, mut found) = (from, generation, None);
        // Each step is later than the one before, so this ends.
        while let Some(next) = publications.get(&from).filter(|next| next.at > after) {
            (from, after, found) = (next.version.identity(), next.at, Some(next.version));
        }
        found
    }

    /// Only a write whose result was read back and identified counts.
    pub(in crate::app_shell) fn record_publish(
        &self,
        from: save::SaveFileIdentity,
        version: FileVersion,
    ) {
        let at = self.published.get() + 1;
        self.published.set(at);
        self.publications
            .borrow_mut()
            .insert(from, Publication { at, version });
    }

    fn claim(
        &self,
        files: impl IntoIterator<Item = (PathBuf, Option<Arc<FileSource>>)>,
    ) -> Option<Reservation> {
        let files: Vec<_> = files.into_iter().collect();
        if files
            .iter()
            .any(|(path, identity)| self.reserves(path, identity.as_deref()))
        {
            return None;
        }
        let paths = files.iter().map(|(path, _)| path.clone()).collect();
        self.claims.borrow_mut().extend(files);
        Some(Reservation {
            claims: self.claims.clone(),
            paths,
        })
    }

    fn workspace_feedback(&self, root: &Path) -> WorkspaceFeedback {
        self.feedback.with(|messages| {
            messages
                .iter()
                .find(|(owner, _)| same_target(owner, root))
                .map(|(_, message)| message.clone())
                .unwrap_or_default()
        })
    }

    fn update_feedback(&self, root: &Path, update: impl FnOnce(&mut WorkspaceFeedback)) {
        self.feedback.update(|messages| {
            if let Some((_, feedback)) = messages
                .iter_mut()
                .find(|(owner, _)| same_target(owner, root))
            {
                update(feedback);
            } else {
                let mut feedback = WorkspaceFeedback::default();
                update(&mut feedback);
                messages.push((root.to_owned(), feedback));
            }
        });
    }

    fn visible_undo(&self, root: &Path) -> Vec<PathBuf> {
        self.undo_targets.with(|targets| {
            targets
                .iter()
                .filter(|(owner, _)| same_target(owner, root))
                .map(|(_, path)| path.clone())
                .collect()
        })
    }

    fn reset(&self) {
        self.generation
            .set(self.generation.get_untracked().wrapping_add(1));
        if let Some(cancel) = self.cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Release);
        }
        self.prepared.borrow_mut().take();
        self.stage.set(Stage::Select);
    }

    fn selected(&self, shell: &Shell) -> Vec<SearchHit> {
        shell.hits.with(|hits| {
            self.unchecked.with(|unchecked| {
                hits.iter()
                    .filter(|hit| !unchecked.contains(&HitKey::from(*hit)))
                    .cloned()
                    .collect()
            })
        })
    }

    pub(super) fn check(&self, hit: &SearchHit) -> impl IntoElement + use<> {
        let label = crate::i18n::format(
            "replaceFiles.include",
            &[("line", &hit.line), ("column", &hit.column)],
        );
        let key = HitKey::from(hit);
        let check_key = key.clone();
        let change = self.clone();
        let expanded = self.expanded;
        let unchecked = self.unchecked;
        let stage = self.stage;
        when(expanded, move || {
            let check_key = check_key.clone();
            let key = key.clone();
            let change = change.clone();
            nsh_base::checkbox()
                .accessibility_label(label.clone())
                .checked(move || !unchecked.with(|rows| rows.contains(&check_key)))
                .disabled(move || !matches!(stage.get(), Stage::Select))
                .w(px(22.0))
                .h(px(24.0))
                .flex_shrink_0()
                .justify_center()
                .items_center()
                .app_class(CONTROL_STATES)
                .indicator_class("size-3 rounded-sm border border-input checked:bg-primary")
                .indicator(
                    text("✓")
                        .text_color(|| color("on-primary"))
                        .text_size(px(9.0)),
                )
                .on_change(move |on: &bool| {
                    let mut next = unchecked.get_untracked();
                    if *on {
                        next.remove(&key);
                    } else {
                        next.insert(key.clone());
                    }
                    unchecked.set(next);
                    change.reset();
                })
        })
    }

    pub(super) fn view(&self, shell: &Rc<Shell>) -> impl IntoElement + use<> {
        let toggle = self.clone();
        let state = self.clone();
        let s = shell.clone();
        let expanded = self.expanded;
        let stage = self.stage;
        when(
            {
                let s = shell.clone();
                move || folder_scope(&s)
            },
            move || {
                let toggle = toggle.clone();
                let state = state.clone();
                let s = s.clone();
                view()
                    .gap(px(4.0))
                    .child(
                        action(crate::i18n::text("replaceFiles.replaceInFiles"))
                            .accessibility_label(move || {
                                Some(SharedString::from(if expanded.get() {
                                    crate::i18n::text("replaceFiles.collapseReplaceInFiles")
                                } else {
                                    crate::i18n::text("replaceFiles.expandReplaceInFiles")
                                }))
                            })
                            .on_press(move |_: &()| {
                                if expanded.get_untracked() {
                                    if matches!(
                                        stage.get_untracked(),
                                        Stage::Preparing(_) | Stage::Confirm { .. }
                                    ) {
                                        toggle.reset();
                                    }
                                    expanded.set(false);
                                } else {
                                    expanded.set(true);
                                }
                            }),
                    )
                    .child(when(expanded, move || state.controls(&s)))
            },
        )
    }

    fn controls(&self, shell: &Rc<Shell>) -> impl IntoElement + use<> {
        let template = self.template;
        let composing = self.composing;
        let stage = self.stage;
        let changed = self.clone();
        let state = self.clone();
        let undo_list = self.clone();
        let undo_shell = shell.clone();
        let s = shell.clone();
        let scan_notice = shell.search_notice;
        view()
            .gap(px(5.0))
            .p(px(5.0))
            .rounded(px(7.0))
            .bg(recessed_surface)
            .child(
                input()
                    .value(move || template.get())
                    .label(crate::i18n::text("replaceFiles.replacementTextForFiles"))
                    .placeholder(crate::i18n::text(
                        "replaceFiles.replaceWithLeaveEmptyToDeleteMatches",
                    ))
                    .h(px(28.0))
                    .px(px(6.0))
                    .app_class(INPUT_FOCUS_WITHIN)
                    .placeholder_color(secondary_foreground)
                    .disabled(move || matches!(stage.get(), Stage::Applying(_)))
                    .on_blur(move |_: &()| composing.set(false))
                    .on_change(move |next: &str| {
                        template.set(next.to_string());
                        changed.reset();
                    })
                    .on_composition_change(move |next: &Composition| composing.set(next.composing)),
            )
            .child(dynamic(move || {
                scan_notice.with(|notice| {
                    notice.detail.lines().next().map(|summary| {
                        text(summary.to_owned())
                            .text_size(px(font_size("meta")))
                            .text_color(secondary_foreground)
                    })
                })
            }))
            .child(dynamic(move || {
                let s = s.clone();
                let state = state.clone();
                let label = |value: String| {
                    text(value)
                        .text_size(px(font_size("meta")))
                        .text_color(secondary_foreground)
                        .role(AccessibilityRole::Text)
                        .accessible(true)
                };
                let root = s.root.get();
                let active = stage.get();
                let busy = matches!(&active, Stage::Applying(_)) || state.undo_busy.get();
                let active = match root.as_deref() {
                    Some(root) => active.visible_in(root),
                    None => Stage::Select,
                };
                match active {
                    Stage::Select => {
                        let picked = state.selected(&s).len();
                        let disabled = picked == 0
                            || s.searching.get()
                            || !folder_current(&s)
                            || composing.get()
                            || busy;
                        let receipt = root
                            .as_deref()
                            .and_then(|root| state.workspace_feedback(root).apply);
                        view()
                            .gap(px(4.0))
                            .child(label(crate::i18n::format(
                                "replaceFiles.picked",
                                &[("picked", &picked)],
                            )))
                            .child(
                                receipt.map(|report| scroll().max_h(px(100.)).child(label(report))),
                            )
                            .child(
                                action(crate::i18n::text(
                                    "replaceFiles.previewSelectedReplacements",
                                ))
                                .disabled(disabled)
                                .on_press(move |_: &()| state.preview(&s)),
                            )
                    }
                    Stage::Preparing(_) => {
                        let stop = state.clone();
                        view()
                            .gap(px(4.0))
                            .child(label(
                                crate::i18n::text("replaceFiles.checkingSelectedFiles").into(),
                            ))
                            .child(
                                action(crate::i18n::text("common.cancel"))
                                    .on_press(move |_: &()| stop.reset()),
                            )
                    }
                    Stage::Confirm {
                        hits,
                        files,
                        skipped,
                        ..
                    } => {
                        let stop = state.clone();
                        view()
                            .gap(px(4.0))
                            .child(label(crate::i18n::format(
                                "replaceFiles.confirm",
                                &[("count", &files.len()), ("hits", &hits)],
                            )))
                            .child(scroll().max_h(px(70.0)).child(view().gap(px(2.0)).children(
                                files.into_iter().map(|(path, count)| {
                                    text(crate::i18n::format(
                                        "replaceFiles.matches",
                                        &[("path", &path), ("count", &count)],
                                    ))
                                    .text_size(px(font_size("meta")))
                                    .text_color(secondary_foreground)
                                    .number_of_lines(1)
                                    .text_overflow(EllipsizeMode::Head)
                                }),
                            )))
                            .child(label(skipped))
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(4.0))
                                    .child(
                                        action(crate::i18n::text("replaceFiles.confirmReplace"))
                                            .on_press(move |_: &()| state.apply(&s)),
                                    )
                                    .child(
                                        action(crate::i18n::text("common.cancel"))
                                            .on_press(move |_: &()| stop.reset()),
                                    ),
                            )
                    }
                    Stage::Applying(_) => view().gap(px(4.0)).child(label(
                        crate::i18n::text("replaceFiles.writingSelectedFiles").into(),
                    )),
                }
            }))
            .child(dynamic(move || {
                let root = undo_shell.root.get()?;
                let actions = undo_list
                    .visible_undo(&root)
                    .into_iter()
                    .map(|path| {
                        let shell = undo_shell.clone();
                        let run = undo_list.clone();
                        let busy = run.undo_busy;
                        let label = crate::i18n::format(
                            "replaceFiles.undoFile",
                            &[(
                                "path",
                                &display_path(path.strip_prefix(&root).unwrap_or(&path)),
                            )],
                        );
                        center_action(nsh_base::button())
                            .h(px(25.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .app_class(CONTROL_STATES)
                            .disabled(move || {
                                busy.get() || matches!(stage.get(), Stage::Applying(_))
                            })
                            .child(
                                text(label)
                                    .text_size(px(font_size("meta")))
                                    .number_of_lines(1)
                                    .text_overflow(EllipsizeMode::Head),
                            )
                            .on_press(move |_: &()| run.undo_file(&shell, &path))
                    })
                    .collect::<Vec<_>>();
                let notice = undo_list.workspace_feedback(&root).undo;
                if actions.is_empty() && notice.is_none() {
                    return None;
                }
                Some(
                    view()
                        .gap(px(3.0))
                        .child(notice.map(|notice| {
                            text(notice)
                                .text_size(px(font_size("meta")))
                                .text_color(secondary_foreground)
                        }))
                        .child(
                            scroll()
                                .max_h(px(88.0))
                                .child(view().gap(px(3.0)).children(actions)),
                        ),
                )
            }))
    }

    fn undo_file(&self, shell: &Rc<Shell>, path: &Path) {
        if self.undo_busy.get_untracked()
            || matches!(self.stage.get_untracked(), Stage::Applying(_))
        {
            return;
        }
        let (pending, reservation) = {
            let mut files = self.undo.borrow_mut();
            let Some(index) = files.iter().position(|file| file.path == path) else {
                return;
            };
            if shell.root.with(|root| {
                !root
                    .as_deref()
                    .is_some_and(|root| same_target(root, &files[index].root))
            }) {
                return;
            }
            // The name is claimed here. The file behind it is opened on a
            // worker below, because its drive may be slow to answer.
            let Some(reservation) = self.claim([(files[index].path.clone(), None)]) else {
                return;
            };
            (files.remove(index), reservation)
        };
        let root = pending.root.clone();
        let state = self.clone();
        let weak = Rc::downgrade(shell);
        let owner = shell.owner.clone();
        self.undo_busy.set(true);
        self.update_feedback(&root, |feedback| {
            feedback.undo = Some(crate::i18n::text("replaceFiles.undoing").into())
        });
        owner.run(|| {
            spawn(async move {
                // Hold the file only while this undo runs. A missing file still
                // reserves its path and is reported by the restore itself.
                let path = pending.path.clone();
                let current = blocking(move || FileSource::open(&path).ok().map(Arc::new))
                    .await
                    .ok()
                    .flatten();
                let Some(paths) = weak.upgrade().map(|shell| open_paths(&shell)) else {
                    return;
                };
                if let Some(current) = current
                    && !reservation.identify(&pending.path, current)
                {
                    state.update_feedback(&root, |feedback| {
                        feedback.undo = Some(
                            crate::i18n::text("replaceFiles.anotherReplacementOrUndoIsThisFile")
                                .into(),
                        )
                    });
                    state.undo.borrow_mut().push(pending);
                    state.sync_undo_paths();
                    drop(reservation);
                    state.undo_busy.set(false);
                    return;
                }
                let restored = blocking(move || {
                    let done = restore_file(&paths, &pending);
                    (pending, done)
                })
                .await;
                let Ok((file, done)) = restored else {
                    state.update_feedback(&root, |feedback| {
                        feedback.undo =
                            Some(crate::i18n::text("replaceFiles.undoDidNotFinish").into())
                    });
                    state.sync_undo_paths();
                    drop(reservation);
                    state.undo_busy.set(false);
                    return;
                };
                let name = display_path(file.path.file_name().map(Path::new).unwrap_or(&file.path));
                let published = match done {
                    Ok(restored) => {
                        if let Some(version) = restored {
                            state.record_publish(file.stamp.identity(), version);
                        }
                        state.update_feedback(&root, |feedback| {
                            feedback.undo = Some(crate::i18n::format(
                                "replaceFiles.undone",
                                &[("name", &name)],
                            ))
                        });
                        true
                    }
                    Err(MutationError::Skipped(reason)) => {
                        let reason = match reason {
                            Skip::Open => crate::i18n::text("replaceFiles.closeThisFileFirst"),
                            Skip::Changed => {
                                crate::i18n::text("replaceFiles.theFileOnDiskHasChanged")
                            }
                            Skip::Unavailable => {
                                crate::i18n::text("replaceFiles.theFileIsNotWritable")
                            }
                            Skip::Stale => {
                                crate::i18n::text("replaceFiles.replacementResultsExpired")
                            }
                        };
                        state.update_feedback(&root, |feedback| {
                            feedback.undo = Some(crate::i18n::format(
                                "replaceFiles.undoError",
                                &[("name", &name), ("reason", &reason)],
                            ))
                        });
                        state.undo.borrow_mut().push(file);
                        false
                    }
                    Err(MutationError::Recovery(proof)) => {
                        state.update_feedback(&root, |feedback| {
                            feedback.undo = Some(
                                proof.render(crate::i18n::text("replaceFiles.undo"), &file.path),
                            );
                        });
                        true
                    }
                };
                state.sync_undo_paths();
                drop(reservation);
                state.undo_busy.set(false);
                if published
                    && let Some(shell) = weak.upgrade()
                    && shell.root.with(|active| {
                        active
                            .as_deref()
                            .is_some_and(|path| same_target(path, &root))
                    })
                {
                    run_folder(&shell, false);
                }
            })
        });
    }

    fn upsert_receipts(&self, incoming: Vec<AppliedFile>) {
        {
            let mut known = self.undo.borrow_mut();
            for file in incoming {
                known.retain(|previous| !same_target(&previous.path, &file.path));
                known.push(file);
            }
            let mut remaining = MAX_UNDO_BYTES;
            let keep = known
                .iter()
                .rev()
                .take_while(|file| {
                    let bytes = file.original.len() + file.written.len();
                    if bytes > remaining {
                        return false;
                    }
                    remaining -= bytes;
                    true
                })
                .count();
            let old = known.len() - keep;
            known.drain(..old);
        }
        self.sync_undo_paths();
    }

    fn sync_undo_paths(&self) {
        self.undo_targets.set(
            self.undo
                .borrow()
                .iter()
                .map(|file| (file.root.clone(), file.path.clone()))
                .collect(),
        );
    }

    fn preview(&self, shell: &Rc<Shell>) {
        if self.composing.get_untracked()
            || self.undo_busy.get_untracked()
            || matches!(self.stage.get_untracked(), Stage::Applying(_))
        {
            return;
        }
        let Some(search) = SearchTicket::capture(shell) else {
            return;
        };
        let root = search.root.clone();
        let query = search.query.clone();
        let flags = search.flags;
        let selected = self.selected(shell);
        if selected.is_empty() {
            return;
        }
        self.reset();
        let generation = self.generation.get_untracked();
        let template = self.template.get_untracked();
        let sources = drafts::capture(shell, &root);
        let open = open_paths(shell);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel.replace(Some(cancel.clone()));
        self.stage.set(Stage::Preparing(root.clone()));
        let state = self.clone();
        let owner = shell.owner.clone();
        let shell = Rc::downgrade(shell);
        owner.run(|| {
            spawn(async move {
                let preview = blocking(move || {
                    let (memory, disk): (Vec<_>, Vec<_>) = selected
                        .into_iter()
                        .partition(|h| h.stamp.as_ref().is_some_and(|s| s.draft.is_some()));
                    let mut preview = prepare(
                        root,
                        query.clone(),
                        flags,
                        template.clone(),
                        disk,
                        open,
                        &cancel,
                    );
                    let mut groups: BTreeMap<u64, Vec<SearchHit>> = BTreeMap::new();
                    for hit in memory {
                        let id = hit.stamp.as_ref().unwrap().draft.unwrap().0;
                        groups.entry(id).or_default().push(hit);
                    }
                    for (id, hits) in groups {
                        match sources
                            .iter()
                            .find(|d| d.id == id)
                            .cloned()
                            .ok_or(Skip::Stale)
                            .and_then(|d| {
                                drafts::plan(
                                    &preview.root,
                                    d,
                                    &hits,
                                    &query,
                                    flags,
                                    &template,
                                    cancel.clone(),
                                )
                            }) {
                            Ok(plan) => {
                                preview.hits += plan.hits;
                                preview.drafts.push(plan)
                            }
                            Err(reason) => {
                                preview.skipped.record(reason, hits.len());
                                preview.rejected.push(hits[0].path.clone());
                            }
                        }
                    }
                    preview
                })
                .await;
                let Some(sh) = shell.upgrade() else { return };
                if state.generation.get_untracked() != generation || !search.current(&sh) {
                    return;
                }
                state.cancel.borrow_mut().take();
                let Ok(preview) = preview else {
                    state.update_feedback(&search.root, |feedback| {
                        feedback.apply =
                            Some(crate::i18n::text("replaceFiles.previewDidNotFinish").into())
                    });
                    state.stage.set(Stage::Select);
                    return;
                };
                let files = preview
                    .files
                    .iter()
                    .map(|file| {
                        (
                            format!(
                                "{} · {}",
                                display_path(
                                    file.path.strip_prefix(&preview.root).unwrap_or(&file.path)
                                ),
                                crate::i18n::text("replaceFiles.disk")
                            ),
                            file.hits,
                        )
                    })
                    .chain(preview.drafts.iter().map(|p| {
                        (
                            format!(
                                "{} · {}",
                                display_path(
                                    p.draft
                                        .path
                                        .strip_prefix(&preview.root)
                                        .unwrap_or(&p.draft.path)
                                ),
                                crate::i18n::text("replaceFiles.draft")
                            ),
                            p.hits,
                        )
                    }))
                    .collect::<Vec<_>>();
                let hits = preview.hits;
                let mut skipped = preview.skipped.summary();
                for path in &preview.rejected {
                    skipped.push_str(&format!(
                        "\n{} · {}",
                        display_path(path),
                        crate::i18n::text("replaceFiles.expired")
                    ));
                }
                if hits == 0 {
                    state.update_feedback(&search.root, |feedback| {
                        feedback.apply = Some(crate::i18n::format(
                            "replaceFiles.empty",
                            &[("skipped", &skipped)],
                        ))
                    });
                    state.stage.set(Stage::Select);
                } else {
                    let root = search.root.clone();
                    state.prepared.replace(Some(Confirmed { search, preview }));
                    state.stage.set(Stage::Confirm {
                        root,
                        hits,
                        files,
                        skipped,
                    });
                }
            })
        });
    }

    fn apply(&self, shell: &Rc<Shell>) {
        if self.composing.get_untracked() || self.undo_busy.get_untracked() {
            return;
        }
        let Some(Confirmed { search, preview }) = self.prepared.borrow_mut().take() else {
            return;
        };
        if !search.current(shell) {
            self.reset();
            return;
        }
        let Some(reservation) = self.claim(
            preview
                .files
                .iter()
                .map(|file| (file.path.clone(), Some(file.identity.clone()))),
        ) else {
            self.update_feedback(&search.root, |feedback| {
                feedback.apply = Some(
                    crate::i18n::text("replaceFiles.anotherReplacementOrUndoIsThisFile").into(),
                )
            });
            self.stage.set(Stage::Select);
            return;
        };
        self.stage.set(Stage::Applying(search.root.clone()));
        let state = self.clone();
        let weak = Rc::downgrade(shell);
        shell.owner.run(|| {
            spawn(async move {
                let Preview {
                    root,
                    files,
                    mut skipped,
                    ..
                } = preview;
                let mut outcomes = preview
                    .rejected
                    .iter()
                    .map(|path| {
                        format!(
                            "{} · {}",
                            display_path(path),
                            crate::i18n::text("replaceFiles.expired")
                        )
                    })
                    .collect::<Vec<_>>();
                let mut drafted = 0;
                let mut draft_matches = 0;
                for plan in preview.drafts {
                    let Some(shell) = weak.upgrade() else { return };
                    let name = display_path(&plan.draft.path);
                    let count = plan.hits;
                    let result = plan.apply(&shell, &search).await;
                    let label = match result {
                        Ok(()) => {
                            drafted += 1;
                            draft_matches += count;
                            "replaceFiles.draftDone"
                        }
                        Err(reason) => {
                            skipped.record(reason, count);
                            "replaceFiles.expired"
                        }
                    };
                    outcomes.push(format!("{} · {}", name, crate::i18n::text(label)));
                }
                let mut written = 0;
                let mut matches = 0;
                let mut unverified = 0;
                let mut recovery = Vec::new();
                let mut undo = Vec::new();
                for file in files {
                    let Some(shell) = weak.upgrade() else { return };
                    if !search.current(&shell) {
                        skipped.record(Skip::Stale, file.hits);
                        outcomes.push(format!(
                            "{} · {}",
                            display_path(&file.path),
                            crate::i18n::text("replaceFiles.expired")
                        ));
                        continue;
                    }
                    let open = open_paths(&shell);
                    let root = root.clone();
                    let hits = file.hits;
                    let target = file.path.clone();
                    match blocking(move || write_file(&root, &open, file))
                        .await
                        .unwrap_or(Err(MutationError::Skipped(Skip::Unavailable)))
                    {
                        Ok(rollback) => {
                            if let Some(file) = &rollback
                                && let Some(replaced) = file.replaced
                            {
                                state.record_publish(replaced, file.stamp);
                            }
                            outcomes.push(format!(
                                "{} · {}",
                                display_path(&target),
                                crate::i18n::text("replaceFiles.diskDone")
                            ));
                            written += 1;
                            matches += hits;
                            if let Some(rollback) = rollback {
                                undo.push(rollback);
                            } else {
                                unverified += 1;
                            }
                        }
                        Err(MutationError::Skipped(reason)) => {
                            outcomes.push(format!(
                                "{} · {}",
                                display_path(&target),
                                crate::i18n::text(if matches!(reason, Skip::Unavailable) {
                                    "replaceFiles.theFileIsNotWritable"
                                } else {
                                    "replaceFiles.expired"
                                })
                            ));
                            skipped.record(reason, hits);
                        }
                        Err(MutationError::Recovery(proof)) => {
                            recovery.push(proof.render(crate::i18n::text("find.replace"), &target));
                        }
                    }
                }
                let Some(shell) = weak.upgrade() else { return };
                let mut receipt = crate::i18n::format(
                    "replaceFiles.success",
                    &[
                        ("written", &(written + drafted)),
                        ("matches", &(matches + draft_matches)),
                        ("summary", &skipped.summary()),
                    ],
                );
                for outcome in outcomes {
                    receipt.push('\n');
                    receipt.push_str(&outcome);
                }
                if unverified > 0 {
                    receipt.push_str(&crate::i18n::format(
                        "replaceFiles.uncertain",
                        &[("unverified", &unverified)],
                    ));
                }
                let conflicted = !recovery.is_empty();
                for item in recovery {
                    receipt.push('\n');
                    receipt.push_str(&item);
                }
                state.update_feedback(&root, |feedback| {
                    feedback.apply = Some(receipt);
                    if written > 0 {
                        feedback.undo = None;
                    }
                });
                if written > 0 {
                    state.upsert_receipts(undo);
                }
                drop(reservation);
                state.stage.set(Stage::Select);
                if (written > 0 || drafted > 0 || conflicted)
                    && shell.root.with(|path| {
                        path.as_deref()
                            .is_some_and(|active| same_target(active, &root))
                    })
                {
                    run_folder(&shell, false);
                }
            })
        });
    }
}

fn action(label: &'static str) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(25.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .app_class(CONTROL_STATES)
        .child(text(label).text_size(px(font_size("meta"))))
}

fn open_paths(shell: &Shell) -> Vec<PathBuf> {
    shell.docs.with_untracked(|docs| {
        docs.iter()
            .filter_map(|doc| doc.path.get_untracked())
            .chain(
                shell
                    .split
                    .get_untracked()
                    .and_then(|doc| doc.path.get_untracked()),
            )
            .collect()
    })
}

fn is_open(path: &Path, identity: &FileSource, open: &[PathBuf]) -> bool {
    open.iter().any(|other| {
        other.as_os_str().eq_ignore_ascii_case(path.as_os_str())
            || FileSource::open(other).is_ok_and(|other| identity.is_same_file(&other))
    })
}

fn below_root(root: &Path, path: &Path) -> bool {
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    use std::path::Component;

    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let valid = |path: &Path| {
        fs::symlink_metadata(path).is_ok_and(|metadata| {
            let ordinary = !metadata.file_type().is_symlink();
            #[cfg(windows)]
            let ordinary = ordinary && metadata.file_attributes() & 0x400 == 0;
            ordinary
        })
    };
    let mut cursor = root.to_owned();
    !relative.as_os_str().is_empty()
        && valid(root)
        && relative.components().all(|component| {
            let Component::Normal(name) = component else {
                return false;
            };
            cursor.push(name);
            valid(&cursor)
        })
}

fn prepare(
    root: PathBuf,
    query: String,
    flags: Flags,
    template: String,
    hits: Vec<SearchHit>,
    open: Vec<PathBuf>,
    cancel: &AtomicBool,
) -> Preview {
    let mut paths: BTreeMap<PathBuf, Vec<SearchHit>> = BTreeMap::new();
    for hit in hits {
        paths.entry(hit.path.clone()).or_default().push(hit);
    }
    let mut preview = Preview {
        drafts: vec![],
        rejected: vec![],
        root,
        files: Vec::new(),
        hits: 0,
        skipped: Counts::default(),
    };
    // A path is not an identity. Never plan two atomic replacements of the
    // same file, or silently combine different checkboxes on hard links.
    let mut groups = BTreeMap::new();
    for (path, hits) in paths {
        let Some(id) = hits[0].stamp.as_ref().and_then(|s| s.disk_id) else {
            preview.rejected.push(path);
            preview.skipped.record(Skip::Unavailable, hits.len());
            continue;
        };
        groups
            .entry((id.volume, id.file))
            .or_insert_with(Vec::new)
            .push((path, hits));
    }
    let mut remaining = MAX_PREVIEW_BYTES;
    // Preserve the existing path order, including which files fit the budget.
    let mut groups = groups.into_values().collect::<Vec<_>>();
    groups.sort_unstable_by(|a, b| a[0].0.cmp(&b[0].0));
    for aliases in groups {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let (path, hits) = &aliases[0];
        if aliases.iter().skip(1).any(|(alias, selected)| {
            cancel.load(Ordering::Acquire)
                || selected.len() != hits.len()
                || selected
                    .iter()
                    .zip(hits)
                    .any(|(a, b)| a.source_match != b.source_match || a.stamp != b.stamp)
                || !below_root(&preview.root, alias)
                || FileSource::open(alias).and_then(|f| f.save_identity()).ok()
                    != hits[0].stamp.as_ref().and_then(|s| s.disk_id)
        }) {
            for (alias, selected) in aliases {
                preview.rejected.push(alias);
                preview.skipped.record(Skip::Stale, selected.len());
            }
            continue;
        }
        if cancel.load(Ordering::Acquire) {
            break;
        }
        match plan_file(
            &preview.root,
            path.clone(),
            &open,
            &query,
            flags,
            &template,
            hits,
            remaining,
            cancel,
        ) {
            Ok(file) => {
                remaining -= file.original.len() + file.next.len();
                preview.hits += file.hits;
                preview.files.push(file);
            }
            Err(reason) => {
                preview.rejected.push(hits[0].path.clone());
                preview.skipped.record(reason, hits.len());
            }
        }
    }
    preview
}

fn plan_file(
    root: &Path,
    path: PathBuf,
    open: &[PathBuf],
    query: &str,
    flags: Flags,
    template: &str,
    hits: &[SearchHit],
    budget: usize,
    cancel: &AtomicBool,
) -> Result<PreparedFile, Skip> {
    if !below_root(root, &path) {
        return Err(Skip::Changed);
    }
    let identity = FileSource::open(&path).map_err(|_| Skip::Unavailable)?;
    let disk_id = identity.save_identity().map_err(|_| Skip::Unavailable)?;
    if hits
        .iter()
        .any(|h| h.stamp.as_ref().and_then(|s| s.disk_id) != Some(disk_id))
    {
        return Err(Skip::Changed);
    }
    if is_open(&path, &identity, open) {
        return Err(Skip::Open);
    }
    if identity.len as usize > DISK_REPLACE_BYTES || identity.len as usize > budget {
        return Err(Skip::Unavailable);
    }
    let original = identity
        .complete_bytes(DISK_REPLACE_BYTES as u64, cancel)
        .map_err(|_| Skip::Unavailable)?;
    identity.verify_path(&path).map_err(|_| Skip::Changed)?;
    if original.contains(&0) {
        return Err(Skip::Unavailable);
    }
    let text = std::str::from_utf8(&original).map_err(|_| Skip::Unavailable)?;
    let body = Body::import_utf8(text, Profile::default());
    let stamp = FileStamp::new(body.source()).include_original(&original);
    if hits.iter().any(|hit| {
        !hit.stamp
            .as_deref()
            .is_some_and(|observed| observed.matches_original(&stamp))
    }) {
        return Err(Skip::Changed);
    }
    let ranges = hits
        .iter()
        .map(|hit| (hit.source_match.start, hit.source_match.end))
        .collect::<BTreeSet<_>>();
    let limit = MAX_FILE_OUTPUT.min(budget - original.len());
    let (next, changed) = replace_ranges(&body, query, flags, template, &ranges, limit, cancel)?;
    if changed == 0 || next == original {
        return Err(Skip::Unavailable);
    }
    Ok(PreparedFile {
        path,
        identity: Arc::new(identity),
        original,
        next,
        hits: changed,
    })
}

fn replace_ranges(
    body: &Body,
    query: &str,
    flags: Flags,
    template: &str,
    ranges: &BTreeSet<(usize, usize)>,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<u8>, usize), Skip> {
    let mut result = Vec::new();
    fn append(result: &mut Vec<u8>, text: &str, limit: usize) -> Result<(), Skip> {
        if text.len() > limit.saturating_sub(result.len()) {
            return Err(Skip::Unavailable);
        }
        result.extend(text.as_bytes());
        Ok(())
    }
    if body.profile.utf8_bom {
        append(&mut result, "\u{feff}", limit)?;
    }
    let newline = match body.dominant_eol() {
        Eol::Lf => "\n",
        Eol::CrLf => "\r\n",
        Eol::Cr => "\r",
    };
    let spell = |text: &str| {
        text.replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', newline)
    };
    let mut at = 0;
    let mut count = 0;
    let mut changed = 0;
    let mut insert = |range: Range<usize>, replacement: &[String]| {
        if range.start < at || cancel.load(Ordering::Acquire) {
            return Err(Skip::Unavailable);
        }
        append(
            &mut result,
            &body.source_spelling(at..range.start).ok_or(Skip::Changed)?,
            limit,
        )?;
        let before = body.source_spelling(range.clone()).ok_or(Skip::Changed)?;
        if !replacement
            .iter()
            .flat_map(|text| text.bytes())
            .eq(before.bytes())
        {
            changed += 1;
        }
        for text in replacement {
            append(&mut result, text, limit)?;
        }
        at = range.end;
        count += 1;
        Ok(())
    };
    if flags.regex {
        let budget = Budget::new(cancel);
        let subject = RegexSubject::stage(body.source(), &budget).map_err(|_| Skip::Unavailable)?;
        let work = subject.replacements(
            RegexQuery {
                pattern: query,
                options: flags.options,
                scope: &Scope::Document,
            },
            template,
            None,
            &budget,
            |range, replacement| {
                if !ranges.contains(&(range.start, range.end)) {
                    return Ok(());
                }
                let mut parts = Vec::new();
                let mut bytes = 0;
                for part in replacement.pieces() {
                    let part = match part {
                        Piece::Text(text) => spell(text),
                        Piece::Source(source) => {
                            body.source_spelling(source).ok_or(Skip::Changed)?
                        }
                    };
                    bytes += part.len();
                    if bytes > limit {
                        return Err(Skip::Unavailable);
                    }
                    parts.push(part);
                }
                insert(range, &parts)
            },
        );
        subject.retire();
        work.map_err(|_| Skip::Unavailable)?;
    } else {
        let replacement = [spell(template)];
        for &(start, end) in ranges {
            insert(start..end, &replacement)?;
        }
    }
    if count != ranges.len() {
        return Err(Skip::Changed);
    }
    append(
        &mut result,
        &body
            .source_spelling(at..body.source().len_bytes())
            .ok_or(Skip::Changed)?,
        limit,
    )?;
    Ok((result, changed))
}

fn write_file(
    root: &Path,
    open: &[PathBuf],
    file: PreparedFile,
) -> Result<Option<AppliedFile>, MutationError> {
    let PreparedFile {
        path,
        identity,
        original,
        next,
        ..
    } = file;
    if !below_root(root, &path) {
        return Err(Skip::Changed.into());
    }
    let fresh = FileSource::open_for_writeback(&path).map_err(|_| Skip::Unavailable)?;
    if is_open(&path, &fresh, open) {
        return Err(Skip::Open.into());
    }
    if !fresh.is_same_file(&identity) || identity.verify_path(&path).is_err() {
        return Err(Skip::Changed.into());
    }
    let replaced = fresh.save_identity().ok();
    // Atomic replacement changes the file identity, so take the new one from
    // the write itself. Without it nothing can prove what an undo would hit.
    let wrote = completed_write(
        save::write_from(&path, &next, Some(&fresh), &path, &fresh, &original),
        post_replace_recovery,
    )?;
    let stamp = wrote.and_then(|identity| written_version(&path, identity, &next));
    Ok(stamp.map(|stamp| AppliedFile {
        root: root.to_owned(),
        path,
        replaced,
        stamp,
        original,
        written: next,
    }))
}

/// The version to undo: the very file the write published, still at its path
/// with the written bytes. A file that took the name since then, even one with
/// the same bytes, belongs to someone else and gets no receipt.
fn written_version(
    path: &Path,
    wrote: save::SaveFileIdentity,
    bytes: &[u8],
) -> Option<FileVersion> {
    let source = FileSource::open(path).ok()?;
    let version = source.version().ok()?;
    (version.identity() == wrote
        && source
            .complete_bytes(MAX_FILE_OUTPUT as u64, &AtomicBool::new(false))
            .is_ok_and(|written| written == bytes)
        && source.verify_path(path).is_ok())
    .then_some(version)
}

/// Returns the version now at the path, unless that cannot be proven.
fn restore_file(
    open: &[PathBuf],
    file: &AppliedFile,
) -> Result<Option<FileVersion>, MutationError> {
    let AppliedFile {
        root,
        path,
        stamp,
        original,
        written,
        ..
    } = file;
    if !below_root(root, path) {
        return Err(Skip::Changed.into());
    }
    let fresh = FileSource::open_for_writeback(path).map_err(|_| Skip::Unavailable)?;
    if is_open(path, &fresh, open) {
        return Err(Skip::Open.into());
    }
    if fresh.version().ok() != Some(*stamp) || fresh.verify_path(path).is_err() {
        return Err(Skip::Changed.into());
    }
    let wrote = completed_write(
        save::write_from(path, original, Some(&fresh), path, &fresh, written),
        post_replace_recovery,
    )?;
    Ok(wrote.and_then(|identity| written_version(path, identity, original)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_literal_preserves_bom_mixed_eol_and_unselected_hits() {
        let body = Body::import_utf8("\u{feff}cat cat\r\nnext cat\n", Profile::default());
        let picked = [(4, 7), (13, 16)].into_iter().collect();
        let next = replace_ranges(
            &body,
            "cat",
            Flags::default(),
            "X",
            &picked,
            128,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(next, ("\u{feff}cat X\r\nnext X\n".as_bytes().to_vec(), 2));
    }

    struct Tree(PathBuf);

    impl Tree {
        fn new() -> Self {
            let root = std::env::temp_dir().canonicalize().unwrap();
            let unique = format!(
                "texzi-checked-replace-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let path = root.join(unique);
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            // This fixture owns only the freshly created direct temp child.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn replace_preview_checks_search_identity_and_collapses_only_equal_alias_selections() {
        let tree = Tree::new();
        let root = &tree.0;
        let first = root.join("a.md");
        let alias = root.join("b.md");
        let other = root.join("c.md");
        let original = b"cat cat";
        fs::write(&first, original).unwrap();
        fs::hard_link(&first, &alias).unwrap();
        fs::write(&other, original).unwrap();
        let hits = scan_folder(
            root.clone(),
            "cat".into(),
            Flags::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .hits;
        let preview = |hits| {
            prepare(
                root.clone(),
                "cat".into(),
                Flags::default(),
                "new".into(),
                hits,
                vec![],
                &AtomicBool::new(false),
            )
        };
        let all = preview(hits.clone());
        assert_eq!((all.files.len(), all.hits), (2, 4));
        let mut subset = hits.clone();
        subset.retain(|h| h.path != alias || h.source_match.start == 4);
        let partial = preview(subset);
        assert_eq!((partial.files.len(), partial.skipped.stale), (1, 3));
        assert_eq!(partial.files[0].path, other);
        fs::rename(&other, root.join("old.md")).unwrap();
        fs::write(&other, original).unwrap();
        let changed = preview(hits);
        assert_eq!((changed.files.len(), changed.skipped.changed), (1, 2));
        assert_eq!(changed.files[0].path, first);
        for path in [first, alias, other] {
            assert_eq!(fs::read(path).unwrap(), original);
        }
    }

    #[test]
    fn checked_files_write_and_revert_independently_with_real_guards() {
        let tree = Tree::new();
        let root = &tree.0;
        let west = root.join("west.txt");
        let east = root.join("east.txt");
        let changed = root.join("changed.txt");
        let open = root.join("open.txt");
        let original = b"\xEF\xBB\xBFcat cat\r\nUnchanged\n";
        for path in [&east, &west, &changed, &open] {
            fs::write(path, original).unwrap();
        }
        fs::write(root.join("binary"), b"cat\0").unwrap();
        fs::File::create(root.join("large"))
            .unwrap()
            .set_len((FOLDER_SEARCH_BYTES + 1) as u64)
            .unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join(".git").join("ignored"), b"cat").unwrap();
        let report = scan_folder(
            root.clone(),
            "cat".into(),
            Flags::default(),
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(
            (report.unsupported, report.large, report.ignored),
            (1, 1, 1)
        );
        let mut hits = report.hits;
        hits.retain(|hit| hit.path != east || hit.source_match.start == 4);
        let preview = prepare(
            root.clone(),
            "cat".into(),
            Flags::default(),
            "new".into(),
            hits,
            vec![open.clone()],
            &AtomicBool::new(false),
        );
        assert_eq!(
            (preview.files.len(), preview.hits, preview.skipped.open),
            (3, 5, 2)
        );
        assert_eq!(fs::read(&east).unwrap(), original);
        assert_eq!(fs::read(&west).unwrap(), original);
        fs::write(&changed, b"changed plus cat").unwrap();
        let mut rollback = Vec::new();
        for file in preview.files {
            if file.path == changed {
                assert!(matches!(
                    write_file(root, &[], file),
                    Err(MutationError::Skipped(Skip::Changed))
                ));
            } else {
                rollback.push(write_file(root, &[], file).unwrap().unwrap());
            }
        }
        assert_eq!(
            fs::read(&east).unwrap(),
            b"\xEF\xBB\xBFcat new\r\nUnchanged\n"
        );
        assert_eq!(
            fs::read(&west).unwrap(),
            b"\xEF\xBB\xBFnew new\r\nUnchanged\n"
        );
        assert_eq!(fs::read(&open).unwrap(), original);
        assert_eq!(fs::read(&changed).unwrap(), b"changed plus cat");
        let previous = rollback.iter().find(|file| file.path == east).unwrap();
        restore_file(&[], previous).unwrap();
        assert_eq!(fs::read(&east).unwrap(), original);
        assert_eq!(
            fs::read(&west).unwrap(),
            b"\xEF\xBB\xBFnew new\r\nUnchanged\n"
        );
        let previous = rollback.iter().find(|file| file.path == west).unwrap();
        assert!(matches!(
            restore_file(&[west.clone()], previous),
            Err(MutationError::Skipped(Skip::Open))
        ));
        fs::write(&west, b"new externally now").unwrap();
        assert!(matches!(
            restore_file(&[], previous),
            Err(MutationError::Skipped(Skip::Changed | Skip::Unavailable))
        ));
        assert_eq!(fs::read(&west).unwrap(), b"new externally now");
    }

    #[test]
    fn a_same_byte_stand_in_never_receives_or_satisfies_an_undo_receipt() {
        let tree = Tree::new();
        let path = tree.0.join("note.txt");
        let aside = tree.0.join("aside.txt");
        let (original, next) = (b"cat".as_slice(), b"new".as_slice());
        fs::write(&path, original).unwrap();
        let wrote = {
            let fresh = FileSource::open_for_writeback(&path).unwrap();
            save::write_from(&path, next, Some(&fresh), &path, &fresh, original)
                .unwrap()
                .expect("the volume reports identities")
        };
        let stamp = written_version(&path, wrote, next).unwrap();
        // Another program puts an equal file there before the receipt is made.
        fs::rename(&path, &aside).unwrap();
        fs::write(&path, next).unwrap();
        assert!(written_version(&path, wrote, next).is_none());
        // The same swap after the receipt: the stranger is left alone.
        let applied = AppliedFile {
            root: tree.0.clone(),
            path: path.clone(),
            replaced: None,
            stamp,
            original: original.to_vec(),
            written: next.to_vec(),
        };
        assert!(matches!(
            restore_file(&[], &applied),
            Err(MutationError::Skipped(Skip::Changed))
        ));
        assert_eq!(fs::read(&path).unwrap(), next);
        // The file that was written can still be undone once it is back.
        fs::remove_file(&path).unwrap();
        fs::rename(&aside, &path).unwrap();
        let restored = restore_file(&[], &applied).unwrap().unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_ne!(restored.identity(), stamp.identity());
    }

    #[test]
    fn only_the_files_texzi_put_there_later_succeed_a_closed_one() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let tree = Tree::new();
        let version = |name: &str| {
            let path = tree.0.join(name);
            fs::write(&path, name).unwrap();
            FileSource::open(&path).unwrap().version().unwrap()
        };
        let [a, b, c, stranger] = ["a", "b", "c", "stranger"].map(version);
        let controller = Controller::new();
        assert!(controller.successor(a.identity(), 0).is_none());
        controller.record_publish(a.identity(), b);
        // Closed after that write: its own file was already another one.
        let closed = controller.published();
        assert!(controller.successor(a.identity(), closed).is_none());
        assert_eq!(controller.successor(a.identity(), 0), Some(b));
        controller.record_publish(b.identity(), c);
        assert_eq!(controller.successor(a.identity(), 0), Some(c));
        assert_eq!(controller.successor(b.identity(), closed), Some(c));
        // Another file at the same path is no link of this chain.
        controller.record_publish(stranger.identity(), a);
        assert_eq!(controller.successor(a.identity(), 0), Some(c));
        assert!(controller.successor(c.identity(), 0).is_none());
    }

    thread_local! {
        static CLAIM_FIXTURE: RefCell<Option<(PathBuf, Rc<Cell<bool>>)>> = const { RefCell::new(None) };
    }

    #[component]
    fn ReplacementReservationFixture() -> impl IntoElement {
        let (root, done) = CLAIM_FIXTURE.with(|fixture| fixture.borrow_mut().take().unwrap());
        let first = root.join("first.md");
        let second = root.join("second.md");
        let alias = root.join("alias.md");
        fs::write(&first, b"one").unwrap();
        fs::write(&second, b"two").unwrap();
        fs::hard_link(&first, &alias).unwrap();
        let first_source = Arc::new(FileSource::open(&first).unwrap());
        let second_source = Arc::new(FileSource::open(&second).unwrap());
        let alias_source = FileSource::open(&alias).unwrap();
        let controller = Controller::new();
        let lease = controller
            .claim([(first.clone(), Some(first_source.clone()))])
            .unwrap();
        assert!(controller.reserves(&PathBuf::from(display_path(&first)), None));
        assert!(controller.reserves(&alias, Some(&alias_source)));
        assert!(controller.reserves_inside(&root));
        assert!(!controller.reserves(&second, Some(&second_source)));
        assert!(
            controller
                .claim([(alias, Some(Arc::new(alias_source)))])
                .is_none()
        );
        // An undo claims the name first and learns the file later.
        let by_name = controller.claim([(second.clone(), None)]).unwrap();
        assert!(!by_name.identify(&second, first_source.clone()));
        assert!(by_name.identify(&second, second_source.clone()));
        assert!(controller.reserves(&root.join("other.md"), Some(&second_source)));
        drop(by_name);
        drop(lease);
        assert!(!controller.reserves(&first, Some(&first_source)));

        let applied = |path: &Path, identity: &Arc<FileSource>, bytes: u8| AppliedFile {
            root: root.clone(),
            path: path.to_owned(),
            replaced: None,
            stamp: identity.version().unwrap(),
            original: vec![bytes],
            written: vec![bytes + 1],
        };
        controller.upsert_receipts(vec![
            applied(&first, &first_source, 1),
            applied(&second, &second_source, 2),
        ]);
        controller.upsert_receipts(vec![applied(&first, &first_source, 3)]);
        let receipts = controller.undo.borrow();
        assert_eq!(
            receipts
                .iter()
                .map(|receipt| (receipt.path.as_path(), receipt.original[0]))
                .collect::<Vec<_>>(),
            [(&*second, 2), (&*first, 3)]
        );
        done.set(true);
        view()
    }

    #[test]
    fn replacement_reservations_hold_the_exact_file_and_unrelated_undo_remains() {
        use nsh_core::{ApproxTextEngine, Core, Size, element::Root};
        let tree = Tree::new();
        let done = Rc::new(Cell::new(false));
        CLAIM_FIXTURE.with(|fixture| fixture.replace(Some((tree.0.clone(), done.clone()))));
        let mut core = Core::new(ApproxTextEngine, Size::new(px(320.0), px(240.0)));
        core.mount_root(&Root::new::<ReplacementReservationFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
        assert!(
            done.get(),
            "replacement reservation assertions executed in the mounted shell"
        );
    }

    #[test]
    fn post_replace_conflict_keeps_recovery_location_out_of_ordinary_skip_counts() {
        let backup = PathBuf::from(r"D:\synthetic\recovery.txt");
        let target = Path::new(r"D:\synthetic\target.txt");
        let inject = |error: &std::io::Error| {
            assert_eq!(error.kind(), std::io::ErrorKind::Other);
            Some(Recovery {
                bytes_written: 42,
                state: "preserved_backup",
                path: Some(backup.clone()),
                detail: "合成写入恢复结果".into(),
            })
        };
        for action in ["替换", "撤回"] {
            let err = completed_write::<()>(Err(std::io::Error::other("injected outcome")), inject)
                .unwrap_err();
            let MutationError::Recovery(proof) = err else {
                panic!("proven publication requires a recovery receipt")
            };
            let receipt = proof.render(action, target);
            assert!(receipt.contains(action));
            assert!(receipt.contains("曾发布 42 字节"));
            assert!(receipt.contains("恢复副本已保留"));
            assert!(receipt.contains(backup.to_str().unwrap()));
            assert!(receipt.contains("合成写入恢复结果"));
        }
        assert!(matches!(
            completed_write::<()>(
                Err(std::io::Error::other("ordinary failure")),
                post_replace_recovery
            ),
            Err(MutationError::Skipped(Skip::Unavailable))
        ));
        let mut skipped = Counts::default();
        skipped.record(Skip::Stale, 2);
        skipped.record(Skip::Changed, 1);
        assert!(skipped.summary().contains("已变更 1"));
        assert!(skipped.summary().contains("搜索已过期 2"));
    }

    thread_local! {
        static ROOT_RECEIPT_FIXTURE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    #[component]
    fn ExactRootReceiptFixture() -> impl IntoElement {
        let parent = ROOT_RECEIPT_FIXTURE.with(|fixture| fixture.borrow_mut().take().unwrap());
        let child = parent.join("child");
        fs::create_dir(&child).unwrap();
        let shell = Shell::new();
        shell.root.set(Some(parent.clone()));
        let controller = shell.folder_replace.clone();
        let applied = |root: &Path, path: PathBuf| {
            fs::write(&path, b"after").unwrap();
            AppliedFile {
                root: root.to_owned(),
                replaced: None,
                stamp: FileSource::open(&path).unwrap().version().unwrap(),
                path,
                original: b"before".to_vec(),
                written: b"after".to_vec(),
            }
        };
        // Both files reside under child, but only the second write belongs
        // to that workspace. Checking starts_with(path) would expose both.
        let from_parent = child.join("from-parent.txt");
        let from_child = child.join("from-child.txt");
        controller.upsert_receipts(vec![
            applied(&parent, from_parent.clone()),
            applied(&child, from_child.clone()),
        ]);
        controller.update_feedback(&parent, |feedback| {
            feedback.apply = Some("父根初次应用".into());
            feedback.undo = Some("父根撤回回执".into());
        });
        controller.update_feedback(&child, |feedback| {
            feedback.apply = Some("子根应用回执".into());
            feedback.undo = Some("子根撤回回执".into());
        });
        let root = shell.root;
        let back = parent.clone();
        let owner = parent.clone();
        let busy = controller.clone();
        let finish = controller.clone();
        view()
            .child(
                nsh_base::button()
                    .accessibility_label("切子根")
                    .on_press(move |_: &()| root.set(Some(child.clone()))),
            )
            .child(
                nsh_base::button()
                    .accessibility_label("切父根")
                    .on_press(move |_: &()| root.set(Some(back.clone()))),
            )
            .child(
                nsh_base::button()
                    .accessibility_label("开始父根发布")
                    .on_press(move |_: &()| {
                        busy.stage.set(Stage::Applying(owner.clone()));
                        assert!(busy.in_progress());
                    }),
            )
            .child(
                nsh_base::button()
                    .accessibility_label("完成父根发布")
                    .on_press(move |_: &()| {
                        finish.update_feedback(&parent, |feedback| {
                            feedback.apply = Some("父根最终应用".into())
                        });
                        finish.stage.set(Stage::Select);
                        assert!(!finish.in_progress());
                    }),
            )
            .child(controller.controls(&shell))
    }

    #[test]
    fn root_receipts_stay_with_exact_parent_or_child_root_through_completion() {
        use nsh_core::{
            ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Size,
            element::{Environment, Root},
            platform::Os,
        };
        let tree = Tree::new();
        ROOT_RECEIPT_FIXTURE.with(|fixture| fixture.replace(Some(tree.0.clone())));
        let size = Size::new(px(232.0), px(700.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<ExactRootReceiptFixture>(|| ()));
        let mut buttons = BTreeMap::new();
        let mut text = BTreeMap::new();
        let settle = |core: &mut Core<ApproxTextEngine>,
                      buttons: &mut BTreeMap<String, _>,
                      text: &mut BTreeMap<_, String>| {
            for _ in 0..4 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => {
                                if let Some(label) = props.accessibility.label.as_deref() {
                                    buttons.insert(label.to_owned(), id);
                                }
                            }
                            MountItem::Text {
                                id, text: value, ..
                            } => {
                                text.insert(id, value.visible_text().to_string());
                            }
                            MountItem::Delete { id } => {
                                text.remove(&id);
                            }
                            _ => {}
                        }
                    }
                }
            }
        };
        let visible = |values: &BTreeMap<_, String>, expected: &str| {
            values.values().any(|text| text.contains(expected))
        };
        settle(&mut core, &mut buttons, &mut text);
        assert!(visible(&text, "父根初次应用"));
        assert!(visible(&text, "父根撤回回执"));
        assert!(visible(&text, "from-parent.txt"));
        assert!(!visible(&text, "from-child.txt"));
        for (button, seen, missing) in [
            ("开始父根发布", "正在写入所选文件", "子根应用回执"),
            ("切子根", "子根应用回执", "正在写入所选文件"),
            ("完成父根发布", "子根撤回回执", "父根最终应用"),
            ("切父根", "父根最终应用", "子根撤回回执"),
        ] {
            assert!(core.component_event(buttons[button], EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut buttons, &mut text);
            assert!(visible(&text, seen), "expected visible: {seen}");
            assert!(!visible(&text, missing), "expected hidden: {missing}");
            if button == "切子根" {
                assert!(visible(&text, "from-child.txt"));
                assert!(!visible(&text, "from-parent.txt"));
            }
        }
        assert!(visible(&text, "from-parent.txt"));
        assert!(!visible(&text, "from-child.txt"));
    }
}
#[cfg(test)]
impl Shell {
    pub(in crate::app_shell) fn replace_named_test_draft(self: &Rc<Self>) {
        let doc = self.current().unwrap();
        let root = doc.path.get().unwrap().parent().unwrap().to_owned();
        self.root.set(Some(root.clone()));
        self.panel.set("folder".into());
        self.search_scope.set(SearchScope::Folder);
        self.search_query.set("original".into());
        self.search_rules.set(self.settings.folder_rules(&root));
        self.search_origin.set(Some((
            root.clone(),
            "original".into(),
            self.search_flags.get(),
        )));
        let ticket = SearchTicket::capture(self).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let draft = drafts::capture(self, &root)
            .into_iter()
            .find(|d| d.id == doc.id)
            .unwrap();
        let result = scan_documents(
            root.clone(),
            ticket.query.clone(),
            ticket.flags,
            cancel.clone(),
            Default::default(),
            None,
            vec![draft.clone()],
        );
        assert_eq!(result.hits.len(), 1);
        let prepared = drafts::plan(
            &root,
            draft,
            &result.hits,
            &ticket.query,
            ticket.flags,
            "draft",
            cancel,
        )
        .unwrap();
        let shell = self.clone();
        spawn(async move {
            prepared.apply(&shell, &ticket).await.unwrap();
        });
    }
}
