//! Independent, read-only comparison. No editor commands or save operations.
use super::*;
use crate::{
    editor_owner::{MAX_EDIT_BYTES, PreparedFile},
    i18n::text as tr,
};
use texzi_document::files::paged::{FileSource, FileVersion};
mod controls;
mod model;
pub(super) const PANEL: &str = "compare";

#[derive(Clone)]
enum Request {
    Clipboard,
    FrozenClipboard(Arc<str>),
    Saved,
    // Reload replaces the view, but keeps the tab id. Reopening the same path does not.
    Peer(u64),
    Files([PathBuf; 2]),
}
#[derive(Clone)]
struct Snapshot {
    label: String,
    raw: Arc<str>,
    origin: Origin,
}
#[derive(Clone)]
enum Origin {
    Clipboard,
    Buffer(Weak<Document>, u64, Option<PathBuf>),
    // The version alone: an open file would block renames of its folders.
    Disk(PathBuf, FileVersion, bool),
}
struct ResultView {
    pair: [Snapshot; 2],
    request: Request,
    diff: model::Diff,
    visible: bool,
}
pub(super) struct State {
    target: Signal<Option<Weak<Document>>>,
    result: Signal<Option<Rc<ResultView>>>,
    generation: Cell<u64>,
    status: Signal<&'static str>,
    tabs: Signal<bool>,
    selection: Signal<bool>,
    spaces: Signal<bool>,
    expired: Signal<bool>,
    position: Signal<(usize, usize)>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            target: signal_with(None, SignalEquals::Never),
            result: signal_with(None, SignalEquals::Never),
            generation: Cell::new(0),
            status: signal("compare.choose"),
            tabs: signal(false),
            selection: signal(false),
            spaces: signal(false),
            expired: signal(false),
            position: signal((0, 0)),
        }
    }
    fn invalidate(&self) -> u64 {
        let epoch = self.generation.get().wrapping_add(1);
        self.generation.set(epoch);
        epoch
    }
    fn document(&self) -> Option<Rc<Document>> {
        self.target.get()?.upgrade()
    }
    fn clear(&self) {
        self.invalidate();
        self.result.set(None);
        self.target.set(None);
        self.tabs.set(false);
        self.selection.set(false);
        self.spaces.set(false);
        self.expired.set(false);
        self.status.set("compare.choose");
    }
}

fn attached(s: &Shell, d: &Rc<Document>) -> bool {
    s.docs.with(|docs| docs.iter().any(|v| Rc::ptr_eq(v, d)))
        || s.split
            .with(|v| v.as_ref().is_some_and(|p| Rc::ptr_eq(p, d)))
}

fn live(s: &Shell, epoch: u64) -> bool {
    s.compare.generation.get() == epoch && s.panel.get_untracked() == PANEL
}

impl Snapshot {
    fn stale(&self, s: &Shell) -> bool {
        match &self.origin {
            Origin::Clipboard => false,
            Origin::Buffer(doc, rev, path) => doc.upgrade().is_none_or(|d| {
                !attached(s, &d)
                    || d.path.get() != *path
                    || d.source
                        .body_snapshot()
                        .is_none_or(|snap| snap.revision.0 != *rev)
            }),
            Origin::Disk(path, _, prefer_open) => {
                *prefer_open && save_status::opened_document(s, path).is_some()
            }
        }
    }
}

pub(super) fn install(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    effect(move || {
        let Some(s) = weak.upgrade() else { return };
        if s.panel.get() != PANEL {
            s.compare.clear();
            return;
        }
        if let Some(v) = s.compare.result.get()
            && v.pair.iter().any(|x| x.stale(&s))
        {
            s.compare.expired.set(true);
        }
    });
}

fn poll(s: &Rc<Shell>, epoch: u64, files: Vec<(PathBuf, FileVersion)>) {
    if files.is_empty() {
        return;
    }
    let weak = Rc::downgrade(s);
    s.owner.run(|| {
        set_timeout(std::time::Duration::from_secs(1), move || {
            let Some(s) = weak
                .upgrade()
                .filter(|s| live(s, epoch) && !s.compare.expired.get_untracked())
            else {
                return;
            };
            let owner = s.owner;
            owner.run(|| {
                spawn(async move {
                    let checked = blocking(move || {
                        files
                            .iter()
                            .all(|(path, version)| {
                                FileSource::open(path)
                                    .and_then(|file| file.version())
                                    .is_ok_and(|now| now == *version)
                            })
                            .then_some(files)
                    })
                    .await;
                    if !live(&s, epoch) {
                        return;
                    }
                    match checked {
                        Ok(Some(files)) => poll(&s, epoch, files),
                        _ => s.compare.expired.set(true),
                    }
                })
            });
        });
    });
}

pub(super) fn open(shell: &Rc<Shell>) {
    if let Some(doc) = shell.current() {
        open_for(shell, doc)
    }
}

pub(super) fn open_for(s: &Rc<Shell>, doc: Rc<Document>) {
    if s.modal.get() || !attached(s, &doc) || doc.gate.busy() {
        return;
    }
    batch(|| {
        s.compare.clear();
        s.panel.set(PANEL.into());
        s.compare.target.set(Some(Rc::downgrade(&doc)));
    });
}

fn selected(d: &Document) -> Option<Range<usize>> {
    let snap = d.gate.selection_view().snapshot().ok()?;
    let &[(a, b)] = snap.selections.ranges.as_slice() else {
        return None;
    };
    (!snap.rectangular && a != b).then_some(a.min(b)..a.max(b))
}

// Only the open workspace supplies directory context. Never expose an
// absolute path in the visible or accessible column headings.
fn column_name(root: Option<&Path>, path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    if let Some(root) = root.filter(|p| p.is_absolute() && p.file_name().is_some())
        && let Some(relative) = save_status::workspace_relative(path, root)
        && !relative.is_empty()
        && Path::new(&relative)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Some(relative);
    }
    Some(name.into_owned())
}

fn distinguish(mut pair: [Snapshot; 2]) -> [Snapshot; 2] {
    // Two files outside the workspace can have the same safe display name.
    // Number them once, before any swaps, without revealing their parents.
    if pair[0].label.eq_ignore_ascii_case(&pair[1].label) {
        pair[0].label.push_str(" · 1");
        pair[1].label.push_str(" · 2");
    }
    pair
}

fn buffer(s: &Shell, d: &Rc<Document>, selection: bool) -> Option<Snapshot> {
    if !attached(s, d)
        || !d.editable_body_ready()
        || d.pending_mode.get().is_some()
        || d.gate.busy()
    {
        return None;
    }
    let snap = d.source.body_snapshot()?;
    let range = if selection {
        selected(d)?
    } else {
        0..snap.body.len_bytes()
    };
    let raw = snap.body.source_spelling(range)?;
    let path = d.path.get();
    let mut label = path
        .as_deref()
        .and_then(|p| column_name(s.root.get().as_deref(), p))
        .unwrap_or_else(|| d.name());
    if d.source.is_dirty().ok()? {
        label = crate::i18n::format("compare.unsaved", &[("name", &label)]);
    }
    if selection {
        label.push_str(&format!(" · {}", tr("compare.selection")));
    }
    Some(Snapshot {
        label,
        raw: raw.into(),
        origin: Origin::Buffer(Rc::downgrade(d), snap.revision.0, path),
    })
}

async fn disk(s: &Shell, path: PathBuf, prefer_open: bool) -> Option<Snapshot> {
    if prefer_open && let Some(doc) = save_status::opened_document(s, &path) {
        return buffer(s, &doc, false);
    }
    let p = path.clone();
    let (version, prepared) = blocking(move || {
        let file = Arc::new(FileSource::open(&p).ok()?);
        let prepared =
            PreparedFile::from_source(&file, MAX_EDIT_BYTES, &AtomicBool::new(false), None).ok()?;
        file.verify_path(&p).ok()?;
        Some((file.version().ok()?, prepared))
    })
    .await
    .ok()??;
    let snap = prepared.attach().ok()?.body_snapshot()?;
    let raw = snap.body.source_spelling(0..snap.body.len_bytes())?;
    let name = column_name(s.root.get().as_deref(), &path)?;
    let label = if prefer_open {
        name
    } else {
        format!("{} · {}", tr("compare.saved"), name)
    };
    Some(Snapshot {
        label,
        raw: raw.into(),
        origin: Origin::Disk(path, version, prefer_open),
    })
}

fn peer_buffer(s: &Shell, id: u64) -> Result<Snapshot, &'static str> {
    let peer = s
        .docs
        .with(|docs| docs.iter().find(|d| d.id == id).cloned())
        .ok_or("compare.peerClosed")?;
    buffer(s, &peer, false).ok_or("compare.peerBusy")
}

async fn read(s: &Rc<Shell>, request: &Request, epoch: u64) -> Result<[Snapshot; 2], &'static str> {
    const ERROR: &str = "compare.error";
    if let Request::Files([a, b]) = request {
        let left = disk(s, a.clone(), true).await.ok_or(ERROR)?;
        if !live(s, epoch) {
            return Err(ERROR);
        }
        return Ok([left, disk(s, b.clone(), true).await.ok_or(ERROR)?]);
    }
    let doc = s.compare.document().ok_or(ERROR)?;
    let current = buffer(s, &doc, s.compare.selection.get()).ok_or(ERROR)?;
    let left = match request {
        Request::Clipboard => {
            let value = clipboard_string().await;
            if value.is_empty() {
                return Err(ERROR);
            }
            Snapshot {
                label: tr("compare.clip").into(),
                raw: value.into(),
                origin: Origin::Clipboard,
            }
        }
        Request::FrozenClipboard(raw) => Snapshot {
            label: tr("compare.clip").into(),
            raw: raw.clone(),
            origin: Origin::Clipboard,
        },
        Request::Saved => disk(s, doc.path.get().ok_or(ERROR)?, false)
            .await
            .ok_or(ERROR)?,
        Request::Peer(id) => peer_buffer(s, *id)?,
        Request::Files(_) => unreachable!(),
    };
    Ok([left, current])
}

fn start(s: &Rc<Shell>, request: Request) {
    if s.panel.get_untracked() != PANEL || s.modal.get() {
        return;
    }
    let state = &s.compare;
    let epoch = state.invalidate();
    state.tabs.set(false);
    state.expired.set(false);
    state.status.set("compare.busy");
    state.result.set(None);
    let shell = s.clone();
    s.owner.run(|| {
        spawn(async move {
            if !live(&shell, epoch) {
                return;
            }
            let pair = read(&shell, &request, epoch).await;
            if !live(&shell, epoch) {
                return;
            }
            let pair = match pair {
                Ok(pair) => pair,
                Err(reason) => {
                    shell.compare.status.set(reason);
                    return;
                }
            };
            // Recompare refreshes documents, never the system clipboard.
            let request = if matches!(request, Request::Clipboard) {
                Request::FrozenClipboard(pair[0].raw.clone())
            } else {
                request
            };
            compute(&shell, epoch, request, distinguish(pair), false)
        })
    });
}

#[derive(Clone)]
enum Reuse {
    Swap,
    Toggle,
}
fn recompute(s: &Rc<Shell>, v: &Rc<ResultView>, action: Reuse) {
    if !s
        .compare
        .result
        .with_untracked(|value| value.as_ref().is_some_and(|old| Rc::ptr_eq(old, v)))
    {
        return;
    }
    let epoch = s.compare.invalidate();
    let mut pair = v.pair.clone();
    let visible = match action {
        Reuse::Swap => {
            pair.swap(0, 1);
            v.visible
        }
        Reuse::Toggle => !v.visible,
    };
    s.compare.status.set("compare.busy");
    s.compare.result.set(None);
    compute(s, epoch, v.request.clone(), pair, visible);
}

fn compute(s: &Rc<Shell>, epoch: u64, request: Request, pair: [Snapshot; 2], visible: bool) {
    let shell = s.clone();
    let raw = pair.each_ref().map(|p| p.raw.clone());
    s.owner.run(|| {
        spawn(async move {
            let diff = blocking(move || model::Diff::new([&raw[0], &raw[1]], visible)).await;
            if !live(&shell, epoch) {
                return;
            }
            let state = &shell.compare;
            let Ok(Some(diff)) = diff else {
                state.status.set("compare.error");
                return;
            };
            let files = pair
                .iter()
                .filter_map(|p| match &p.origin {
                    Origin::Disk(path, version, _) => Some((path.clone(), version.clone())),
                    _ => None,
                })
                .collect();
            state.position.set((
                0,
                diff.changes
                    .first()
                    .map_or(0, |r| r.start.saturating_sub(2)),
            ));
            state.result.set(Some(Rc::new(ResultView {
                pair,
                request,
                diff,
                visible,
            })));
            poll(&shell, epoch, files);
        })
    });
}

fn pick(s: &Rc<Shell>) {
    if s.modal.get() {
        return;
    }
    let epoch = s.compare.generation.get();
    let shell = s.clone();
    await_shell_modal(
        &s.owner,
        s.modal.clone(),
        || {
            let request = OpenDialog::files().multiple(true);
            #[cfg(not(test))]
            {
                nsh_platform_windows::pick_workbench_paths(&s.draft_dialog_host, request)
            }
            #[cfg(test)]
            {
                pick_paths(request)
            }
        },
        move |answer| {
            if !live(&shell, epoch) {
                return;
            }
            match answer {
                Ok(Some(paths)) => match <[PathBuf; 2]>::try_from(paths) {
                    Ok(pair) => start(&shell, Request::Files(pair)),
                    Err(_) => {
                        shell.compare.clear_result("compare.pick");
                    }
                },
                Ok(None) => (),
                Err(_) => shell.compare.clear_result("compare.error"),
            }
        },
    );
}

impl State {
    fn clear_result(&self, status: &'static str) {
        self.invalidate();
        self.result.set(None);
        self.tabs.set(false);
        self.status.set(status);
    }
}

pub(super) fn view(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        if shell.panel.get() != PANEL {
            return None;
        }
        Some(controls::card(shell.clone()))
    })
}
#[cfg(test)]
mod tests;
