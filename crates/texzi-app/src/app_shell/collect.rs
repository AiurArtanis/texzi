//! Snapshot-only collection. Workers have no access to clipboard, foreground or draft.
use super::*;
use crate::i18n::text as tr;
use file_location::FileIdentity;
use nsh_base::editor::ExternalSelections;
use nsh_core::element::{ClipboardWrite, blocking};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
mod scan;
pub(super) mod tree;
use scan::{Buffer, Item, Preview, Request, Version};
mod panel;
#[cfg(test)]
mod tests;

pub(super) const PANEL: &str = "collect";

pub(super) struct Hit {
    pub(super) path: Option<PathBuf>,
    pub(super) doc: Option<u64>,
    pub(super) revision: Option<u64>,
    pub(super) raw_digest: Option<[u8; 32]>,
    pub(super) range: Range<usize>,
    pub(super) text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Links,
    Quote,
    Full,
}

struct Target {
    document: Weak<Document>,
    path: Option<PathBuf>,
    selection: FocusSelection,
    second: bool,
    point: usize,
    name: String,
}
impl Target {
    fn capture(shell: &Shell) -> Option<Self> {
        let doc = shell.current()?;
        if !doc.editable_body_ready() || doc.pending_mode.get_untracked().is_some() {
            return None;
        }
        let selection = doc.gate.capture_focus_selection()?;
        let snap = doc.gate.selection_view().snapshot().ok()?;
        let [(a, b)] = snap.selections.ranges.as_slice() else {
            return None;
        };
        if a != b || snap.rectangular {
            return None;
        }
        Some(Self {
            document: Rc::downgrade(&doc),
            path: doc.path.get_untracked(),
            selection,
            second: shell.second_active.get_untracked(),
            point: *a,
            name: doc.name(),
        })
    }

    fn checked(&self, shell: &Shell) -> Option<Rc<Document>> {
        let doc = self.document.upgrade()?;
        (Rc::ptr_eq(&doc, &shell.current()?)
            && self.second == shell.second_active.get_untracked()
            && !shell.modal.get()
            && !shell.handoff_pending.get_untracked()
            && !shell.settings_active()
            && !doc.controls.open()
            && doc.name() == self.name
            && doc.path.get_untracked() == self.path
            && doc.pending_mode.get_untracked().is_none()
            && doc.gate.capture_focus_selection()? == self.selection)
            .then_some(doc)
    }

    fn insert(&self, shell: &Shell, payload: &str) -> Result<(), String> {
        let stale = tr("collect.changed");
        let doc = self.checked(shell).ok_or(stale)?;
        let view = doc.gate.selection_view();
        let snap = view.snapshot()?;
        let mut next = snap.rope.to_string();
        if !next.is_char_boundary(self.point) {
            return Err(stale.into());
        }
        next.insert_str(self.point, payload);
        let end = self.point + payload.len();
        let after = ExternalSelections {
            ranges: vec![(end, end)],
            primary: 0,
        };
        if !doc.gate.can_project_draft(&next, &after) || self.checked(shell).is_none() {
            return Err(stale.into());
        }
        view.edit_scoped(
            snap.revision,
            snap.view_epoch,
            vec![(self.point..self.point, payload.into())],
            after,
            texzi_document::InputKind::Structural,
        )?;
        view.notify();
        Ok(())
    }
}

pub(super) struct State {
    picks: Signal<Option<(PathBuf, Vec<PathBuf>)>>,
    focus: ElementRef,
    data: Signal<Option<Rc<Preview>>>,
    last: RefCell<Option<(Rc<Preview>, Format, bool)>>,
    mode: Signal<Format>,
    hide: Signal<bool>,
    page: Signal<usize>,
    feedback: Signal<String>,
    target: RefCell<Option<Target>>,
    job: RefCell<Option<Arc<AtomicBool>>>,
    serial: Arc<Mutex<()>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            picks: signal(None),
            focus: element_ref(),
            data: signal_with(None, SignalEquals::Never),
            last: Default::default(),
            mode: signal(Format::Links),
            hide: signal(false),
            page: signal(0),
            feedback: signal(String::new()),
            target: Default::default(),
            job: Default::default(),
            serial: Default::default(),
        }
    }
    fn stop(&self) {
        if let Some(cancel) = self.job.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.stop();
    }
}

fn begin(shell: &Rc<Shell>) {
    let state = &shell.collect;
    state.stop();
    state.target.replace(Target::capture(shell));
    state.page.set(0);
    state.feedback.set(String::new());
    if shell.compact_menu() {
        shell.compact_drawer.set(false);
        shell.toolbox_open.set(false);
    }
    shell.panel.set(PANEL.into());
    let weak = Rc::downgrade(shell);
    shell.owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if let Some(shell) = weak.upgrade()
                && shell.owner.is_live()
                && shell.panel.get_untracked() == PANEL
            {
                shell.collect.focus.focus();
            }
        })
    });
}

pub(super) fn cancel(shell: &Rc<Shell>) {
    if shell.panel.get_untracked() != PANEL {
        return;
    }
    shell.collect.stop();
    shell.panel.set(String::new());
    shell.collect.data.set(None);
    shell.collect.target.take();
    shell.restore_editor_focus();
}

pub(super) fn reopen(shell: &Rc<Shell>) {
    let state = &shell.collect;
    let Some((data, mode, hide)) = state.last.borrow().clone() else {
        shell.notice.set(tr("collect.empty").into());
        return;
    };
    batch(|| {
        begin(shell);
        state.mode.set(mode);
        state.hide.set(hide);
        state.data.set(Some(data));
    });
}

pub(super) fn open(shell: &Rc<Shell>) {
    // The active results tab owns this command even if a tree selection
    // or an earlier collection preview is still alive in the background.
    if super::results::collect_active(shell) {
        return;
    }
    let chosen = tree::picked(shell);
    if !chosen.is_empty() {
        paths(shell, chosen);
        return;
    }
    let mut rows = Vec::new();
    if let Some(doc) = shell.current()
        && doc.editable_body_ready()
        && doc.gate.capture_focus_selection().is_some()
        && let Ok(snap) = doc.gate.selection_view().snapshot()
    {
        for (a, b) in snap.selections.ranges {
            if a == b {
                continue;
            }
            let range = a.min(b)..a.max(b);
            // Oversize entries are rejected by the worker before comparing their text.
            let text = if range.len() <= scan::BYTES {
                snap.rope
                    .get_byte_slice(range.clone())
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            rows.push(Hit {
                path: doc.path.get_untracked(),
                doc: Some(doc.id),
                revision: Some(snap.revision),
                raw_digest: None,
                range,
                text,
            });
        }
    }
    if rows.is_empty() {
        if shell.collect.last.borrow().is_some() {
            reopen(shell);
        } else {
            shell.notice.set(tr("collect.select").into());
        }
        return;
    }
    results(shell, rows);
}

pub(super) fn paths(shell: &Rc<Shell>, paths: Vec<PathBuf>) {
    start(shell, Request::Paths(paths));
}
pub(super) fn results(shell: &Rc<Shell>, rows: Vec<Hit>) {
    start(shell, Request::Hits(rows));
}

fn start(shell: &Rc<Shell>, request: Request) {
    let state = &shell.collect;
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = cancel.clone();
    let serial = state.serial.clone();
    let root = shell.root.get_untracked();
    let policy = root
        .as_deref()
        .and_then(|r| shell.settings.folder_rules(r).compile());
    let buffers = shell.docs.with_untracked(|docs| {
        docs.iter()
            .map(|d| Buffer {
                id: d.id,
                name: d.name(),
                path: d.path.get_untracked(),
                dirty: d.path.get_untracked().is_none() || d.source.is_dirty().unwrap_or(true),
                snapshot: if d.editable_body_ready() && !d.gate.busy() {
                    d.source.snapshot().ok().map(|s| (s.revision, s.rope))
                } else {
                    None
                },
            })
            .collect()
    });
    batch(|| {
        begin(shell);
        state.mode.set(Format::Links);
        state.hide.set(false);
        state.data.set(None);
        state.job.replace(Some(cancel.clone()));
    });
    let weak = Rc::downgrade(shell);
    shell.owner.run(|| {
        spawn(async move {
            let result = blocking(move || {
                let _guard = serial.lock().unwrap_or_else(|err| err.into_inner());
                scan::run(root, policy, request, buffers, &worker)
            })
            .await;
            let Some(shell) = weak.upgrade() else { return };
            if !shell.owner.is_live()
                || shell.panel.get_untracked() != PANEL
                || shell
                    .collect
                    .job
                    .borrow()
                    .as_ref()
                    .is_none_or(|job| !Arc::ptr_eq(job, &cancel))
            {
                return;
            }
            shell.collect.job.take();
            let mut data = result.unwrap_or_else(|_| {
                let mut p = Preview::default();
                p.skip(".".into(), "collect.scan");
                p
            });
            data.items.retain(|item| {
                if let Version::Buffer(id, revision) = item.version
                    && !shell.docs.with_untracked(|docs| {
                        docs.iter().any(|d| {
                            d.id == id && d.source.snapshot().is_ok_and(|s| s.revision == revision)
                        })
                    })
                {
                    data.skipped.push((item.label.clone(), "collect.changed"));
                    return false;
                }
                true
            });
            shell.collect.data.set(Some(Rc::new(data)));
        })
    });
}

fn short_name(name: &str, hide: bool) -> &str {
    if hide {
        name.rsplit(['\\', '/']).next().unwrap_or(name)
    } else {
        name
    }
}

fn markdown_label(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\n', '\r'], " ")
}

#[derive(Clone)]
enum Destination {
    Insert(PathBuf),
    Save(PathBuf),
}

impl Preview {
    fn folder(&self) -> Option<&Path> {
        match &self.destination {
            Some(Destination::Insert(path) | Destination::Save(path)) => path.parent(),
            None => self.root.as_deref(),
        }
    }

    fn directed(&self, destination: Option<Destination>) -> Self {
        Self {
            destination,
            ..self.clone()
        }
    }
}

// Resolve only ordinary paths on the same drive or UNC share. Never derive
// an address from a display label (which can be shortened or disambiguated).
fn relative_href(folder: &Path, path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    fn parts(path: &Path) -> Option<(String, Vec<&str>)> {
        let mut iter = path.components();
        let Component::Prefix(prefix) = iter.next()? else {
            return None;
        };
        let volume = match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                char::from(d).to_ascii_uppercase().to_string()
            }
            Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                format!("//{}/{}", host.to_str()?, share.to_str()?).to_ascii_lowercase()
            }
            _ => return None,
        };
        if iter.next()? != Component::RootDir {
            return None;
        }
        let names = iter
            .map(|c| match c {
                Component::Normal(n) => n.to_str().filter(|s| {
                    !s.ends_with(['.', ' '])
                        && !s.contains([':', '/', '\\'])
                        && !s.contains(char::is_control)
                }),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        Some((volume, names))
    }
    let (drive, base) = parts(folder)?;
    let (target, parts) = parts(path)?;
    if drive != target {
        return None;
    }
    let common = base.iter().zip(&parts).take_while(|(a, b)| a == b).count();
    if common == parts.len() {
        return None;
    }
    let prefix = if common == base.len() {
        "./".to_owned()
    } else {
        "../".repeat(base.len() - common)
    };
    let suffix = parts[common..]
        .join("/")
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('?', "%3F")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('<', "%3C")
        .replace('>', "%3E")
        .replace('&', "%26");
    Some(prefix + &suffix)
}

fn compose(data: &Preview, format: Format, hide: bool) -> (String, bool) {
    let mut missing = false;
    let items = &data.items;
    let mut output = String::new();
    for item in items {
        if !output.is_empty() {
            output.push_str(if format == Format::Links {
                "\n"
            } else {
                "\n\n"
            });
        }
        let name = short_name(&item.label, hide);
        let badge = tr(if item.dirty {
            "collect.buffer"
        } else {
            "collect.disk"
        });
        let title = markdown_label(name);
        match format {
            Format::Links => {
                output.push_str(&format!("- [{title}]"));
                if !hide {
                    if let Some(href) = data
                        .folder()
                        .zip(item.path.as_deref())
                        .and_then(|(base, path)| relative_href(base, path))
                    {
                        output.push_str(&format!("({href})"));
                    } else {
                        missing = true;
                    }
                }
                if item.dirty {
                    output.push_str(&format!(" ({badge})"));
                }
            }
            Format::Quote => {
                output.push_str(&format!(
                    "> {} · {title} ({badge})\n> ",
                    tr("collect.source")
                ));
                output.push_str(&item.text.replace('\n', "\n> "));
            }
            Format::Full => {
                output.push_str(&format!("### {title} ({badge} · {} B)\n", item.text.len()));
                output.push_str(&item.text);
            }
        }
    }
    (output, missing)
}

pub(super) fn independent(shell: &Shell, text: &str) -> Result<Rc<NativeView>, String> {
    let source = shell.owner.run(NativeView::reader_placeholder);
    let snap = source.snapshot()?;
    source.edit_scoped(
        snap.revision,
        snap.view_epoch,
        vec![(0..0, text.into())],
        ExternalSelections {
            ranges: vec![(0, 0)],
            primary: 0,
        },
        texzi_document::InputKind::Structural,
    )?;
    source.notify();
    Ok(source)
}

fn remember(state: &State) {
    if let Some(data) = state.data.get_untracked() {
        let data = if data.destination.is_some() {
            Rc::new(data.directed(None))
        } else {
            data
        };
        state.last.replace(Some((
            data,
            state.mode.get_untracked(),
            state.hide.get_untracked(),
        )));
    }
}

fn jump(shell: &Rc<Shell>, item: &Item) -> Result<(), String> {
    let stale = tr("collect.changed");
    let doc = match &item.version {
        Version::Buffer(id, revision) => {
            let doc = shell
                .docs
                .with_untracked(|docs| docs.iter().find(|d| d.id == *id).cloned())
                .ok_or(stale)?;
            if doc.source.snapshot()?.revision != *revision
                || doc.gate.busy()
                || !shell.focus_open_document(*id)
            {
                return Err(stale.into());
            }
            shell.current().filter(|d| d.id == *id).ok_or(stale)?
        }
        Version::File(..) => {
            let path = item.path.as_deref().ok_or(stale)?;
            let (version, original) =
                scan::read_disk(path, &AtomicBool::new(false)).map_err(|_| stale)?;
            if version != item.version {
                return Err(stale.into());
            }
            let doc = if let Some(doc) = save_status::opened_document(shell, path) {
                if doc.source.snapshot()?.rope != original.as_str()
                    || !shell.focus_open_document(doc.id)
                {
                    return Err(stale.into());
                }
                shell.current().filter(|d| d.id == doc.id).ok_or(stale)?
            } else {
                shell.open_with_encoding_hint(path.to_path_buf(), None, false, None)?
            };
            if doc.source.snapshot()?.rope != original.as_str() {
                return Err(stale.into());
            }
            doc
        }
    };
    let snap = doc.source.snapshot()?;
    if !doc.editable_body_ready()
        || doc.gate.busy()
        || snap
            .rope
            .get_byte_slice(item.range.clone())
            .is_none_or(|s| s != item.text.as_ref())
    {
        return Err(stale.into());
    }
    doc.gate.to_source();
    if doc.displayed_rich() {
        return Err(stale.into());
    }
    doc.source
        .find_select(snap.revision, std::slice::from_ref(&item.range))?;
    shell.restore_editor_focus();
    let s = shell.clone();
    shell.owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if s.current().is_some_and(|d| Rc::ptr_eq(&d, &doc))
                && !doc.displayed_rich()
                && let Some(api) = doc.reference.api::<EditorApi>()
            {
                api.reveal_primary_caret(None);
            }
        })
    });
    Ok(())
}

pub(super) fn view(shell: Rc<Shell>) -> impl IntoElement {
    panel::overlay(shell)
}
