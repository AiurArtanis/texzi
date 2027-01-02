//! Bookmarks are local navigation metadata. Never use them as edit targets.
use super::reading::{self, Place};
use super::*;
use crate::tab_transfer::Token;
use file_location::FileIdentity;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn title() -> &'static str {
    crate::i18n::text("reading.bookmarks")
}
fn stale() -> &'static str {
    crate::i18n::text("reading.stale")
}
fn write_error() -> &'static str {
    crate::i18n::text("reading.writeError")
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Mark {
    id: Token,
    root: Option<PathBuf>,
    path: PathBuf,
    identity: FileIdentity,
    place: Place,
    note: String,
    created: u64,
}
impl Mark {
    fn label(&self) -> String {
        let path = self
            .root
            .as_deref()
            .and_then(|root| self.path.strip_prefix(root).ok())
            .unwrap_or(&self.path);
        let mut fields = vec![format!(
            "{}:{}",
            display_path(path),
            self.place.line.saturating_add(1)
        )];
        if !self.place.headings.is_empty() {
            fields.push(self.place.headings.join(" › "))
        }
        if !self.note.is_empty() {
            fields.push(self.note.clone())
        }
        fields.join(" · ")
    }
}
fn marks(shell: &Shell) -> Vec<Mark> {
    let root = shell.root.get();
    shell
        .settings
        .reading_marks::<Mark>()
        .into_iter()
        .filter(|m| m.root == root && Token::parse(m.id.as_str()).is_some())
        .collect()
}
fn position(doc: &Document) -> Option<usize> {
    if !doc.editable_body_ready() || doc.gate.busy() || doc.pending_mode.get().is_some() {
        return None;
    }
    let selection = doc.gate.recovery_selection()?;
    Some(selection.ranges.get(selection.primary)?.1)
}
fn capture(doc: &Document, byte: usize) -> Option<Place> {
    let (snap, _) = doc.source.search_snapshot().ok()?;
    Place::at(&snap.body, byte, &reading::outline(doc, true), true)
}

fn add(shell: &Shell, note: String) -> Result<(), &'static str> {
    let doc = shell.current().ok_or_else(stale)?;
    let path = doc
        .path
        .get()
        .ok_or_else(|| crate::i18n::text("reading.saveFirst"))?;
    let identity = reading::identity(&doc).ok_or_else(stale)?;
    if FileIdentity::read(&path).ok() != Some(identity) {
        return Err(stale());
    }
    let place = capture(&doc, position(&doc).ok_or_else(stale)?).ok_or_else(stale)?;
    let root = shell.root.get();
    let mark = Mark {
        id: Token::random().map_err(|_| write_error())?,
        root,
        path,
        identity,
        place,
        note,
        created: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    };
    shell
        .settings
        .edit_reading_marks::<Mark>(|rows| {
            if rows.iter().any(|m| {
                m.root == mark.root
                    && m.path == mark.path
                    && m.place.byte == mark.place.byte
                    && m.identity == mark.identity
                    && m.note == mark.note
            }) {
                return false;
            }
            rows.push(mark);
            true
        })
        .map_err(|_| write_error())?;
    shell.notice.set(crate::i18n::text("reading.added").into());
    Ok(())
}

fn open(shell: &Rc<Shell>, mark: &Mark) -> Result<(), &'static str> {
    let target = &mark.path;
    if !target.is_absolute()
        || mark.root != shell.root.get()
        || FileIdentity::read(target).ok() != Some(mark.identity)
    {
        return Err(stale());
    }
    let current = shell
        .current()
        .filter(|d| d.path.get().as_ref() == Some(target));
    let existing = current.or_else(|| wiki_navigation::listed_at(shell, target));
    let new = existing.is_none();
    let doc = match existing {
        Some(doc) => doc,
        None => wiki_navigation::read_document(shell, target).map_err(|_| stale())?,
    };
    if !doc.editable_body_ready()
        || doc.gate.busy()
        || doc.pending_mode.get().is_some()
        || reading::identity(&doc) != Some(mark.identity)
    {
        return Err(stale());
    }
    let (snapshot, _) = doc.source.search_snapshot().map_err(|_| stale())?;
    let byte = mark
        .place
        .resolve(&snapshot.body, &reading::outline(&doc, true))
        .ok_or_else(stale)?;
    let revision = snapshot.revision.0;
    if doc.displayed_rich() {
        let p = doc
            .gate
            .with_visible_projection(revision, |p| p.nearest_rich_position(byte))
            .flatten()
            .ok_or_else(stale)?;
        doc.gate
            .find_rich_select(revision, p..p)
            .map_err(|_| stale())?;
    } else {
        doc.source
            .find_select(revision, &[byte..byte])
            .map_err(|_| stale())?;
    }
    if new {
        shell.docs.update(|docs| docs.push(doc.clone()));
    }
    if !shell.current().is_some_and(|d| Rc::ptr_eq(&d, &doc)) {
        shell.activate_primary(doc.id);
        shell.focus_group(1);
    }
    shell.remember(target);
    shell.restore_editor_focus();
    let weak = Rc::downgrade(shell);
    let epoch = doc
        .gate
        .selection_view()
        .search_snapshot()
        .ok()
        .map(|(_, epoch)| epoch);
    shell.owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if weak
                .upgrade()
                .and_then(|s| s.current())
                .is_some_and(|d| Rc::ptr_eq(&d, &doc))
                && doc
                    .gate
                    .selection_view()
                    .search_snapshot()
                    .is_ok_and(|(s, e)| s.revision.0 == revision && Some(e) == epoch)
            {
                if let Some(api) = doc.rich_reference.api::<RichEditorApi>() {
                    api.reveal_primary_caret(None)
                } else if let Some(api) = doc.reference.api::<EditorApi>() {
                    api.reveal_primary_caret(None)
                }
            }
        })
    });
    Ok(())
}

fn select(shell: &Rc<Shell>, action: &str, query: &str) -> Result<(), &'static str> {
    if shell.settings_active()
        || shell.modal.get()
        || shell.handoff_pending.get()
        || shell.panel_composing()
    {
        return Err(stale());
    }
    let mut rows = marks(shell);
    match action {
        "add" => add(shell, note(query)),
        "next" | "previous" => {
            let doc = shell.current().ok_or_else(stale)?;
            let path = doc.path.get().ok_or_else(stale)?;
            let byte = position(&doc).ok_or_else(stale)?;
            rows.sort_by(|a, b| (&a.path, a.place.byte).cmp(&(&b.path, b.place.byte)));
            let candidate = if action == "next" {
                rows.iter()
                    .find(|m| (&m.path, m.place.byte) > (&path, byte))
                    .or_else(|| rows.first())
            } else {
                rows.iter()
                    .rev()
                    .find(|m| (&m.path, m.place.byte) < (&path, byte))
                    .or_else(|| rows.last())
            };
            open(shell, candidate.ok_or_else(stale)?)
        }
        _ => {
            let (operation, id) = action.split_once(':').ok_or_else(stale)?;
            let mark = rows
                .iter()
                .find(|m| m.id.as_str() == id)
                .ok_or_else(stale)?;
            match operation {
                "go" => open(shell, mark),
                "remove" => {
                    let removed = shell
                        .settings
                        .edit_reading_marks::<Mark>(|rows| {
                            let Some(index) = rows.iter().position(|m| m == mark) else {
                                return false;
                            };
                            rows.remove(index);
                            true
                        })
                        .map_err(|_| write_error())?;
                    if !removed {
                        return Err(stale());
                    }
                    shell
                        .notice
                        .set(crate::i18n::text("reading.removed").into());
                    Ok(())
                }
                _ => Err(stale()),
            }
        }
    }
}
fn note(query: &str) -> String {
    query
        .trim()
        .strip_prefix("书签 +")
        .or_else(|| query.trim().strip_prefix("bookmark +"))
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

pub(super) fn items(shell: &Shell, query: &str) -> Vec<nsh_base::CommandItem> {
    let row = |id: String, name: String| {
        nsh_base::CommandItem::new(format!("reading:{id}"), name)
            .keywords(["bookmark", "书签"])
            .group(title())
    };
    let memo = note(query);
    let add = if memo.is_empty() {
        crate::i18n::text("reading.addHint").into()
    } else {
        format!("{} · {}", crate::i18n::text("reading.add"), query.trim())
    };
    let mut items = vec![row("add".into(), add)];
    let rows = marks(shell);
    if !rows.is_empty() {
        items.push(row(
            "previous".into(),
            crate::i18n::text("reading.previous").into(),
        ));
        items.push(row("next".into(), crate::i18n::text("reading.next").into()));
    }
    for m in &rows {
        items.push(row(
            format!("go:{}", m.id.as_str()),
            format!("{} · {}", title(), m.label()),
        ));
    }
    for m in &rows {
        items.push(row(
            format!("remove:{}", m.id.as_str()),
            format!("{} · {}", crate::i18n::text("reading.remove"), m.label()),
        ));
    }
    items
}
pub(super) fn run(shell: &Rc<Shell>, action: &str) {
    let query = shell.palette_query.get_untracked();
    let stale_origin = matches!(action, "add" | "previous" | "next")
        && shell
            .quick_focus_origin
            .borrow()
            .as_ref()
            .is_some_and(|origin| {
                !origin.document.upgrade().zip(shell.current()).is_some_and(
                    |(original, current)| {
                        shell.second_active.get() == origin.second
                            && Rc::ptr_eq(&original, &current)
                            && current.displayed_rich() == origin.rich
                            && origin.selection.is_some()
                            && current.gate.capture_focus_selection() == origin.selection
                    },
                )
            });
    shell.hide_quick();
    if stale_origin {
        shell.notice.set(stale().into());
        return;
    }
    if let Err(reason) = select(shell, action, &query) {
        shell.notice.set(reason.into())
    }
    if !action.starts_with("go:") {
        shell.restore_editor_focus()
    }
}

pub(super) fn saved(shell: &Shell, doc: &Document, path: &Path) {
    let Some(old) = shell
        .tracked_file_locations
        .borrow()
        .get(&doc.id)
        .filter(|p| p.path == path)
        .map(|p| p.pinned.identity())
    else {
        return;
    };
    let Some(identity) = reading::identity(doc) else {
        return;
    };
    if !shell.settings.has_reading_marks()
        || !shell
            .settings
            .reading_marks::<Mark>()
            .iter()
            .any(|m| m.path == path && m.identity == old)
    {
        return;
    }
    let Ok((snap, _)) = doc.source.search_snapshot() else {
        return;
    };
    let entries = reading::outline(doc, true);
    let result = shell.settings.edit_reading_marks::<Mark>(|rows| {
        let mut changed = false;
        for m in rows
            .iter_mut()
            .filter(|m| m.path == path && m.identity == old)
        {
            if let Some(byte) = m.place.resolve(&snap.body, &entries)
                && let Some(place) = Place::at(&snap.body, byte, &entries, true)
            {
                m.identity = identity;
                m.place = place;
                changed = true;
            }
        }
        changed
    });
    if result.is_err() {
        shell.notice.set(write_error().into())
    }
}

/// Every marked file, for a caller that asks the disk about them on a worker.
pub(super) fn marked_paths(shell: &Shell) -> Vec<PathBuf> {
    if !shell.settings.has_reading_marks() {
        return Vec::new();
    }
    let marks = shell.settings.reading_marks::<Mark>();
    marks.into_iter().map(|mark| mark.path).collect()
}

/// Marks follow a file or folder from one place to another. `now_at` tells what
/// the caller has found at a new place. This does not ask the disk itself.
pub(super) fn moved(
    shell: &Shell,
    from: &Path,
    to: &Path,
    now_at: impl Fn(&Path) -> Option<FileIdentity>,
) {
    if !shell.settings.has_reading_marks() {
        return;
    }
    let result = shell.settings.edit_reading_marks::<Mark>(|rows| {
        let mut changed = false;
        for mark in rows {
            let Ok(suffix) = mark.path.strip_prefix(from) else {
                continue;
            };
            let path = if suffix.as_os_str().is_empty() {
                to.to_owned()
            } else {
                to.join(suffix)
            };
            if now_at(&path) == Some(mark.identity) {
                mark.path = path;
                changed = true
            }
        }
        changed
    });
    if result.is_err() {
        shell.notice.set(write_error().into())
    }
}
