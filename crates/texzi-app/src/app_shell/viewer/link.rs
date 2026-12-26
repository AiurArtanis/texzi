//! The preview never owns a document. A click can only edit the same saved
//! Markdown note at the same collapsed selection that opened the preview.
use super::*;
use nsh_base::editor::ExternalSelections;

pub(super) struct Target {
    doc: Weak<Document>,
    path: PathBuf,
    second: bool,
    selection: FocusSelection,
}

impl Target {
    pub(super) fn capture(s: &Shell) -> Option<Self> {
        let doc = s.current()?;
        let path = doc.path.get_untracked()?;
        if !is_markdown(&path)
            || !doc.editable_body_ready()
            || doc.pending_mode.get_untracked().is_some()
        {
            return None;
        }
        Some(Self {
            doc: Rc::downgrade(&doc),
            path,
            second: s.second_active.get_untracked(),
            selection: doc.gate.capture_focus_selection()?,
        })
    }
    fn valid(&self, s: &Shell, doc: &Rc<Document>) -> bool {
        s.selected_document().is_some_and(|d| Rc::ptr_eq(&d, doc))
            && s.second_active.get_untracked() == self.second
            && doc.path.get_untracked().as_ref() == Some(&self.path)
            && !s.settings_active()
            && !s.handoff_pending.get()
            && !s.modal.get()
            && !doc.controls.open()
            && doc.pending_mode.get_untracked().is_none()
            && doc.gate.capture_focus_selection().as_ref() == Some(&self.selection)
    }
    fn apply(&self, s: &Shell, path: &Path) -> Result<(), &'static str> {
        let stale = "viewer.target";
        let doc = self.doc.upgrade().ok_or(stale)?;
        if !self.valid(s, &doc) {
            return Err(stale);
        }
        let href = image_href(&self.path, path)
            .filter(|p| !p.is_empty())
            .ok_or("viewer.relative")?;
        let payload = format!("![]({href})");
        let body = doc.gate.selection_view();
        let snap = body.snapshot().map_err(|_| stale)?;
        let [(start, end)] = snap.selections.ranges.as_slice() else {
            return Err(stale);
        };
        let mut next = snap.rope.to_string();
        if snap.rectangular || start != end || !next.is_char_boundary(*start) {
            return Err(stale);
        }
        next.insert_str(*start, &payload);
        let caret = *start + payload.len();
        let after = ExternalSelections {
            ranges: vec![(caret, caret)],
            primary: 0,
        };
        if !doc.gate.can_project_draft(&next, &after) || !self.valid(s, &doc) {
            return Err(stale);
        }
        body.edit_scoped(
            snap.revision,
            snap.view_epoch,
            vec![(*start..*end, payload)],
            after,
            texzi_document::InputKind::Structural,
        )
        .map_err(|_| stale)?;
        body.notify();
        Ok(())
    }
}

// The viewer opens canonical paths. Ordinary Save As keeps the picker's
// spelling, which may use a short name or different casing for the folder.
// Shorten only a proven sibling link, without changing the saved identity.
pub(super) fn image_href(note: &Path, picture: &Path) -> Option<String> {
    let folder = note.parent()?;
    let images = picture.parent()?;
    if folder != images && folder.canonicalize().is_ok_and(|p| p == images) {
        return crate::rich_owner::relative_href(&images.join(note.file_name()?), picture);
    }
    crate::rich_owner::relative_href(note, picture)
}

pub(super) fn insert(
    s: &Rc<Shell>,
    stamp: decode::Stamp,
    generation: u64,
) -> Result<(), &'static str> {
    let v = &s.viewer;
    let path = v.path.get_untracked().ok_or("viewer.replaced")?;
    if !v.active.get_untracked()
        || v.generation.get_untracked() != generation
        || !stamp.current(&path)
    {
        return Err("viewer.replaced");
    }
    v.target
        .borrow()
        .as_ref()
        .ok_or("viewer.target")?
        .apply(s, &path)?;
    v.deactivate(s);
    s.restore_editor_focus();
    Ok(())
}
