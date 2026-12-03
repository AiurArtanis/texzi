use super::{OWNERS, owner};
use crate::rich_projection::image_width;
use nsh_base::{editor::ExternalDocument, rich_editor::view::EditorSession};

pub(crate) fn session_owner(session: &EditorSession) -> Option<u64> {
    OWNERS.with(|all| {
        all.borrow()
            .values()
            .filter_map(|w| w.upgrade())
            .find(|o| o.session == *session)
            .map(|o| o.id)
    })
}
pub(crate) fn width(id: u64, pos: usize) -> Option<Option<u32>> {
    let owner = owner(id)?;
    let p = owner.projection.try_borrow().ok()?;
    image_width::at(&p, pos).map(|target| target.width)
}
#[derive(Clone, Copy)]
pub(crate) struct Gesture {
    owner: u64,
    pos: usize,
    revision: u64,
    epoch: u64,
}
pub(crate) fn begin(id: u64, pos: usize) -> Option<Gesture> {
    let o = owner(id)?;
    if !o.session.is_editable() || o.session.composing() || o.native.is_composing() {
        return None;
    }
    let state = o.session.state();
    let sel = state.selection();
    if sel.from() != pos || sel.as_node()?.node().ty().name() != "image" {
        return None;
    }
    width(id, pos)?;
    let snapshot = o.native.snapshot().ok()?;
    Some(Gesture {
        owner: id,
        pos,
        revision: snapshot.revision,
        epoch: snapshot.view_epoch,
    })
}
impl Gesture {
    pub(crate) fn finish(self, width: u32) {
        let Some(o) = owner(self.owner) else { return };
        if !o.session.is_editable() || o.session.composing() || o.native.is_composing() {
            return;
        }
        let Ok(now) = o.native.snapshot() else { return };
        if now.revision != self.revision || now.view_epoch != self.epoch {
            return;
        }
        let tr =
            image_width::transaction(&o.projection.borrow(), &o.session.state(), self.pos, width);
        if let Err(error) = tr.and_then(|tr| o.dispatch(&o.session, tr)) {
            o.status.set(error);
        }
    }
}
