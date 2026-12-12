//! A checked Bold projection lives only across the synchronous command dispatch.
//! Transaction clones (plugins, subscribers) cannot keep a document alive.
use super::*;
use std::sync::{Mutex, Weak as SyncWeak};

const KEY: &str = "texziBoldPreview";

pub(crate) struct Preview {
    owner: u64,
    revision: u64,
    epoch: u64,
    state_revision: u64,
    candidate: Mutex<Option<Projection>>,
}

impl ModeGate {
    pub(crate) fn prepare_bold_preview(
        &self,
        state: &EditorState,
        old: &Projection,
        tr: &mut Transaction,
        verified: Projection,
    ) -> Option<Arc<Preview>> {
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        if !self.rich_mode.get() || self.busy() || owner.session.composing()
            || state.selection().as_text().is_none() || state.selection().empty()
            || !state.doc().ptr_eq(tr.before())
            || state.selection() != &tr.selection()
            // Keep syntax-sensitive commands on the original path.
            || !old.source.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b' '|b'#'|b'\n'))
        {
            return None;
        }
        let current = owner.native.snapshot().ok()?;
        let p = owner.projection.borrow();
        if current.revision != owner.revision.get_untracked()
            || current.view_epoch != owner.epoch.get()
            || !selection_matches(&p, state, &current.selections)
            || p.source != old.source
            || !p.literal_footnotes.is_empty()
            || !p.generated_spaces.is_empty()
        {
            return None;
        }
        let preview = Arc::new(Preview {
            owner: owner.id,
            revision: current.revision,
            epoch: current.view_epoch,
            state_revision: state.revision(),
            candidate: Mutex::new(Some(verified)),
        });
        tr.set_meta_any(KEY, Arc::new(Arc::downgrade(&preview)));
        Some(preview)
    }
}

pub(crate) fn take(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
    raw: &str,
) -> Option<Projection> {
    let [tr] = applied else { return None };
    let preview = tr.get_meta_any::<SyncWeak<Preview>>(KEY)?.upgrade()?;
    let candidate = preview.candidate.try_lock().ok()?.take()?;
    let owner = owner(preview.owner)?;
    let state = owner.session.state();
    // The owner already validated the Store snapshot before applying the
    // transaction. Require its actual live projection, not a sibling clone.
    if !std::ptr::eq(&*owner.projection.try_borrow().ok()?, p)
        || owner.revision.get_untracked() != preview.revision
        || owner.epoch.get() != preview.epoch
        || owner.session.composing()
        || owner.native.is_composing()
        || state.revision() != preview.state_revision
        || !state.doc().ptr_eq(tr.before())
        || state.selection() != &tr.selection()
        || !tr.doc().ptr_eq(next)
        || candidate.source != raw
    {
        return None;
    }
    Some(candidate)
}
