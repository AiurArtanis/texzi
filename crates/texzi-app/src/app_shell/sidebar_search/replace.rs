use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};
use texzi_document::{
    Body, Eol, Profile,
    files::{paged::FileSource, save},
};
use texzi_search::pcre::Piece;

const MAX_FILE_OUTPUT: usize = 2 * FOLDER_SEARCH_BYTES;
const MAX_PREVIEW_BYTES: usize = 24 * FOLDER_SEARCH_BYTES;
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
}

impl Counts {
    fn summary(self) -> String {
        format!(
            "跳过匹配：已打开 {} · 已变更 {} · 无法替换 {}",
            self.open, self.changed, self.unavailable
        )
    }

    fn record(&mut self, reason: Skip, hits: usize) {
        match reason {
            Skip::Open => self.open += hits,
            Skip::Changed => self.changed += hits,
            Skip::Unavailable => self.unavailable += hits,
        }
    }
}

#[derive(Debug)]
enum Skip {
    Open,
    Changed,
    Unavailable,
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
    identity: Arc<FileSource>,
    original: Vec<u8>,
    written: Vec<u8>,
}

struct Preview {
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

type FileClaims = Rc<RefCell<Vec<(PathBuf, Arc<FileSource>)>>>;

struct Reservation {
    claims: FileClaims,
    paths: Vec<PathBuf>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.claims
            .borrow_mut()
            .retain(|(active, _)| !self.paths.iter().any(|path| same_target(active, path)))
    }
}

fn same_target(left: &Path, right: &Path) -> bool {
    display_path(left).eq_ignore_ascii_case(&display_path(right))
}

#[derive(Clone, PartialEq)]
enum Stage {
    Select,
    Preparing,
    Confirm {
        hits: usize,
        files: Vec<(String, usize)>,
        skipped: String,
    },
    Applying,
    Receipt(String),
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
    undo_paths: Signal<Vec<PathBuf>>,
    undo_notice: Signal<String>,
    undo_busy: Signal<bool>,
    claims: FileClaims,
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
            undo_paths: signal(Vec::new()),
            undo_notice: signal(String::new()),
            undo_busy: signal(false),
            claims: Rc::new(RefCell::new(Vec::new())),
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
                    Stage::Preparing | Stage::Confirm { .. }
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
            same_target(path, claimed) || identity.is_some_and(|file| file.is_same_file(source))
        })
    }

    pub(in crate::app_shell) fn reserves_inside(&self, root: &Path) -> bool {
        self.claims
            .borrow()
            .iter()
            .any(|(path, _)| path.ancestors().any(|part| same_target(part, root)))
    }

    fn claim(
        &self,
        files: impl IntoIterator<Item = (PathBuf, Arc<FileSource>)>,
    ) -> Option<Reservation> {
        let files: Vec<_> = files.into_iter().collect();
        if files
            .iter()
            .any(|(path, identity)| self.reserves(path, Some(identity)))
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
        let label = format!("纳入替换，第 {} 行第 {} 列", hit.line, hit.column);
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
                .disabled(move || !matches!(stage.get(), Stage::Select | Stage::Receipt(_)))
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
                        action("跨文件替换")
                            .accessibility_label(move || {
                                Some(SharedString::from(if expanded.get() {
                                    "收起跨文件替换"
                                } else {
                                    "展开跨文件替换"
                                }))
                            })
                            .disabled(move || stage.get() == Stage::Applying)
                            .on_press(move |_: &()| {
                                if expanded.get_untracked() {
                                    if matches!(
                                        stage.get_untracked(),
                                        Stage::Preparing | Stage::Confirm { .. }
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
                    .label("跨文件替换为")
                    .placeholder("替换为（空白则删除匹配）")
                    .h(px(28.0))
                    .px(px(6.0))
                    .app_class(INPUT_FOCUS_WITHIN)
                    .placeholder_color(secondary_foreground)
                    .disabled(move || stage.get() == Stage::Applying)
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
                match stage.get() {
                    Stage::Select | Stage::Receipt(_) => {
                        let picked = state.selected(&s).len();
                        let disabled = picked == 0
                            || s.searching.get()
                            || !folder_current(&s)
                            || composing.get();
                        view()
                            .gap(px(4.0))
                            .child(label(format!("已选 {picked} 处")))
                            .child(match stage.get() {
                                Stage::Receipt(value) => Some(label(value)),
                                _ => None,
                            })
                            .child(
                                action("预览已选替换")
                                    .disabled(disabled)
                                    .on_press(move |_: &()| state.preview(&s)),
                            )
                    }
                    Stage::Preparing => {
                        let stop = state.clone();
                        view()
                            .gap(px(4.0))
                            .child(label("正在检查所选文件…".into()))
                            .child(action("取消").on_press(move |_: &()| stop.reset()))
                    }
                    Stage::Confirm {
                        hits,
                        files,
                        skipped,
                    } => {
                        let stop = state.clone();
                        view()
                            .gap(px(4.0))
                            .child(label(format!(
                                "将替换 {} 个文件中的 {hits} 处匹配。",
                                files.len()
                            )))
                            .child(scroll().max_h(px(70.0)).child(view().gap(px(2.0)).children(
                                files.into_iter().map(|(path, count)| {
                                    text(format!("{path} · {count} 处"))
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
                                        action("确认替换").on_press(move |_: &()| state.apply(&s)),
                                    )
                                    .child(action("取消").on_press(move |_: &()| stop.reset())),
                            )
                    }
                    Stage::Applying => view().gap(px(4.0)).child(label("正在写入所选文件…".into())),
                }
            }))
            .child(dynamic(move || {
                let root = undo_shell.root.get()?;
                let paths = undo_list.undo_paths.get();
                let actions = paths
                    .into_iter()
                    .filter(|path| path.starts_with(&root))
                    .map(|path| {
                        let shell = undo_shell.clone();
                        let run = undo_list.clone();
                        let busy = run.undo_busy;
                        let label = format!(
                            "撤回 {}",
                            display_path(path.strip_prefix(&root).unwrap_or(&path))
                        );
                        center_action(nsh_base::button())
                            .h(px(25.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .app_class(CONTROL_STATES)
                            .disabled(move || busy.get() || stage.get() == Stage::Applying)
                            .child(
                                text(label)
                                    .text_size(px(font_size("meta")))
                                    .number_of_lines(1)
                                    .text_overflow(EllipsizeMode::Head),
                            )
                            .on_press(move |_: &()| run.undo_file(&shell, &path))
                    })
                    .collect::<Vec<_>>();
                let notice = undo_list.undo_notice;
                if actions.is_empty() && notice.with(String::is_empty) {
                    return None;
                }
                Some(
                    view()
                        .gap(px(3.0))
                        .child(
                            text(move || notice.get())
                                .text_size(px(font_size("meta")))
                                .text_color(secondary_foreground),
                        )
                        .child(
                            scroll()
                                .max_h(px(88.0))
                                .child(view().gap(px(3.0)).children(actions)),
                        ),
                )
            }))
    }

    fn undo_file(&self, shell: &Rc<Shell>, path: &Path) {
        if self.undo_busy.get_untracked() || self.stage.get_untracked() == Stage::Applying {
            return;
        }
        let (pending, reservation) = {
            let mut files = self.undo.borrow_mut();
            let Some(index) = files.iter().position(|file| file.path == path) else {
                return;
            };
            if shell
                .root
                .with(|root| root.as_ref() != Some(&files[index].root))
            {
                return;
            }
            let file = &files[index];
            let Some(reservation) = self.claim([(file.path.clone(), file.identity.clone())]) else {
                return;
            };
            (files.remove(index), reservation)
        };
        let paths = open_paths(shell);
        let state = self.clone();
        let weak = Rc::downgrade(shell);
        let owner = shell.owner.clone();
        self.undo_busy.set(true);
        self.undo_notice.set("正在撤回…".into());
        owner.run(|| {
            spawn(async move {
                let restored = blocking(move || {
                    let done = restore_file(&paths, &pending);
                    (pending, done)
                })
                .await;
                drop(reservation);
                state.undo_busy.set(false);
                let Ok((file, done)) = restored else {
                    state.undo_notice.set("撤回任务未完成。".into());
                    state.sync_undo_paths();
                    return;
                };
                let name = display_path(file.path.file_name().map(Path::new).unwrap_or(&file.path));
                match done {
                    Ok(()) => {
                        state.undo_notice.set(format!("已撤回「{name}」的替换。"));
                        state.sync_undo_paths();
                        if let Some(shell) = weak.upgrade()
                            && shell.root.with(|root| root.as_ref() == Some(&file.root))
                        {
                            run_folder(&shell, false);
                        }
                    }
                    Err(reason) => {
                        let reason = match reason {
                            Skip::Open => "请先关闭该文件",
                            Skip::Changed => "磁盘文件已变更",
                            Skip::Unavailable => "文件当前不可写",
                        };
                        state
                            .undo_notice
                            .set(format!("无法撤回「{name}」：{reason}。"));
                        state.undo.borrow_mut().push(file);
                        state.sync_undo_paths();
                    }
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
        self.undo_paths.set(
            self.undo
                .borrow()
                .iter()
                .map(|file| file.path.clone())
                .collect(),
        );
    }

    fn preview(&self, shell: &Rc<Shell>) {
        if self.composing.get_untracked() || self.undo_busy.get_untracked() {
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
        let open = open_paths(shell);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel.replace(Some(cancel.clone()));
        self.stage.set(Stage::Preparing);
        let state = self.clone();
        let owner = shell.owner.clone();
        let shell = Rc::downgrade(shell);
        owner.run(|| {
            spawn(async move {
                let preview = blocking(move || {
                    prepare(root, query, flags, template, selected, open, &cancel)
                })
                .await;
                let Some(sh) = shell.upgrade() else { return };
                if state.generation.get_untracked() != generation || !search.current(&sh) {
                    return;
                }
                state.cancel.borrow_mut().take();
                let Ok(preview) = preview else {
                    state.stage.set(Stage::Receipt("预览任务未完成。".into()));
                    return;
                };
                let files = preview
                    .files
                    .iter()
                    .map(|file| {
                        (
                            display_path(
                                file.path.strip_prefix(&preview.root).unwrap_or(&file.path),
                            ),
                            file.hits,
                        )
                    })
                    .collect::<Vec<_>>();
                let hits = preview.hits;
                let skipped = preview.skipped.summary();
                if hits == 0 {
                    state
                        .stage
                        .set(Stage::Receipt(format!("没有可替换的匹配。{skipped}")));
                } else {
                    state.prepared.replace(Some(Confirmed { search, preview }));
                    state.stage.set(Stage::Confirm {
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
                .map(|file| (file.path.clone(), file.identity.clone())),
        ) else {
            self.stage
                .set(Stage::Receipt("文件正在执行另一次替换或撤回。".into()));
            return;
        };
        self.stage.set(Stage::Applying);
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
                let mut written = 0;
                let mut matches = 0;
                let mut unverified = 0;
                let mut undo = Vec::new();
                for file in files {
                    let Some(shell) = weak.upgrade() else { return };
                    if !search.current(&shell) {
                        skipped.record(Skip::Changed, file.hits);
                        continue;
                    }
                    let open = open_paths(&shell);
                    let root = root.clone();
                    let hits = file.hits;
                    match blocking(move || write_file(&root, &open, file))
                        .await
                        .unwrap_or(Err(Skip::Unavailable))
                    {
                        Ok(rollback) => {
                            written += 1;
                            matches += hits;
                            if let Some(rollback) = rollback {
                                undo.push(rollback);
                            } else {
                                unverified += 1;
                            }
                        }
                        Err(reason) => skipped.record(reason, hits),
                    }
                }
                drop(reservation);
                let Some(shell) = weak.upgrade() else { return };
                let mut receipt = format!(
                    "已替换 {written} 个文件中的 {matches} 处匹配。{}",
                    skipped.summary()
                );
                if unverified > 0 {
                    receipt.push_str(&format!(
                        "。{unverified} 个文件的写入结果已无法复核，未提供撤回。"
                    ));
                }
                state.stage.set(Stage::Receipt(receipt));
                if written > 0 {
                    state.undo_notice.set(String::new());
                    state.upsert_receipts(undo);
                    if shell.root.with(|path| path.as_ref() == Some(&root)) {
                        run_folder(&shell, false);
                    }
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
        root,
        files: Vec::new(),
        hits: 0,
        skipped: Counts::default(),
    };
    let mut remaining = MAX_PREVIEW_BYTES;
    for (path, hits) in paths {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        match plan_file(
            &preview.root,
            path,
            &open,
            &query,
            flags,
            &template,
            &hits,
            remaining,
            cancel,
        ) {
            Ok(file) => {
                remaining -= file.original.len() + file.next.len();
                preview.hits += file.hits;
                preview.files.push(file);
            }
            Err(reason) => preview.skipped.record(reason, hits.len()),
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
    if is_open(&path, &identity, open) {
        return Err(Skip::Open);
    }
    if identity.len as usize > FOLDER_SEARCH_BYTES || identity.len as usize > budget {
        return Err(Skip::Unavailable);
    }
    let original = identity
        .complete_bytes(FOLDER_SEARCH_BYTES as u64, cancel)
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
) -> Result<Option<AppliedFile>, Skip> {
    let PreparedFile {
        path,
        identity,
        original,
        next,
        ..
    } = file;
    if !below_root(root, &path) {
        return Err(Skip::Changed);
    }
    let fresh = FileSource::open_for_writeback(&path).map_err(|_| Skip::Unavailable)?;
    if is_open(&path, &fresh, open) {
        return Err(Skip::Open);
    }
    if !fresh.is_same_file(&identity) || identity.verify_path(&path).is_err() {
        return Err(Skip::Changed);
    }
    save::write_from(&path, &next, Some(&fresh), &path, &fresh, &original)
        .map_err(|_| Skip::Unavailable)?;
    // Atomic replacement changes the file identity. Record the resulting
    // version; restoring requires that version and its exact written bytes.
    let actual = FileSource::open(&path).ok().filter(|source| {
        source
            .complete_bytes(MAX_FILE_OUTPUT as u64, &AtomicBool::new(false))
            .is_ok_and(|bytes| bytes == next)
            && source.verify_path(&path).is_ok()
    });
    Ok(actual.map(|identity| AppliedFile {
        root: root.to_owned(),
        path,
        identity: Arc::new(identity),
        original,
        written: next,
    }))
}

fn restore_file(open: &[PathBuf], file: &AppliedFile) -> Result<(), Skip> {
    let AppliedFile {
        root,
        path,
        identity,
        original,
        written,
    } = file;
    if !below_root(root, path) {
        return Err(Skip::Changed);
    }
    let fresh = FileSource::open_for_writeback(path).map_err(|_| Skip::Unavailable)?;
    if is_open(path, &fresh, open) {
        return Err(Skip::Open);
    }
    if !fresh.is_same_file(identity) || identity.verify_path(path).is_err() {
        return Err(Skip::Changed);
    }
    save::write_from(path, original, Some(&fresh), path, &fresh, written)
        .map_err(|_| Skip::Unavailable)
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
                assert!(matches!(write_file(root, &[], file), Err(Skip::Changed)));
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
            Err(Skip::Open)
        ));
        fs::write(&west, b"new externally now").unwrap();
        assert!(matches!(
            restore_file(&[], previous),
            Err(Skip::Changed | Skip::Unavailable)
        ));
        assert_eq!(fs::read(&west).unwrap(), b"new externally now");
    }

    #[test]
    fn replacement_reservations_hold_the_exact_file_and_unrelated_undo_remains() {
        let tree = Tree::new();
        let first = tree.0.join("first.md");
        let second = tree.0.join("second.md");
        let alias = tree.0.join("alias.md");
        fs::write(&first, b"one").unwrap();
        fs::write(&second, b"two").unwrap();
        fs::hard_link(&first, &alias).unwrap();
        let first_source = Arc::new(FileSource::open(&first).unwrap());
        let second_source = Arc::new(FileSource::open(&second).unwrap());
        let alias_source = FileSource::open(&alias).unwrap();
        Owner::detached().run(|| {
            let controller = Controller::new();
            let lease = controller
                .claim([(first.clone(), first_source.clone())])
                .unwrap();
            assert!(controller.reserves(&PathBuf::from(display_path(&first)), None));
            assert!(controller.reserves(&alias, Some(&alias_source)));
            assert!(controller.reserves_inside(&tree.0));
            assert!(!controller.reserves(&second, Some(&second_source)));
            assert!(
                controller
                    .claim([(alias, Arc::new(alias_source))])
                    .is_none()
            );
            drop(lease);
            assert!(!controller.reserves(&first, Some(&first_source)));

            let applied = |path: &Path, identity: &Arc<FileSource>, bytes: u8| AppliedFile {
                root: tree.0.clone(),
                path: path.to_owned(),
                identity: identity.clone(),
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
        });
    }
}
