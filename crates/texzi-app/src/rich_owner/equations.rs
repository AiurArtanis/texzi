use super::{ModeGate, RichOwner, owner};
use crate::rich_projection::equations::{self as projection, Target};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::model::Node,
    rich_editor::state::{
        ClickEvent, EditorState, NodeSelection, Plugin, PluginSpec, TextSelection, Transaction,
    },
};
use std::{ops::Range, sync::Arc};
#[cfg(all(test, windows))]
pub(crate) mod tests;
pub(super) mod typed;

const STALE: &str = "公式或编辑组已变化，请重新点击公式";

fn is_display_equation(node: &Node) -> bool {
    node.ty().name() == projection::NODE
        && node
            .attrs()
            .get("display")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EquationToken {
    owner: u64,
    serial: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EquationEditor {
    pub(crate) token: EquationToken,
    pub(crate) latex: String,
    pub(crate) block: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EquationEntry {
    owner: u64,
    revision: u64,
    pub(crate) pos: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Form {
    field: EquationEditor,
    pos: usize,
    revision: u64,
    epoch: u64,
}
struct Click(u64);
pub(super) fn plugin(id: u64) -> Plugin {
    Arc::new(Click(id))
}
impl PluginSpec for Click {
    fn completed_click_target(
        &self,
        state: &EditorState,
        pos: usize,
        event: &ClickEvent,
        hit: &dyn Fn(usize, usize) -> bool,
    ) -> Option<Range<usize>> {
        if event.read_only
            || event.button != 0
            || event.ctrl
            || event.mod_key
            || event.shift
            || event.alt
            || event.meta
        {
            return None;
        }
        [Some(pos), pos.checked_sub(1)]
            .into_iter()
            .flatten()
            .find_map(|i| {
                let n = state.doc().node_at(i)?;
                (n.ty().name() == projection::NODE && hit(i, i + 1)).then_some(i..i + 1)
            })
    }
    fn handle_completed_click(
        &self,
        _: &EditorState,
        range: Range<usize>,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        owner(self.0).is_some_and(|o| o.open_equation(range.start).is_ok())
    }
}
impl RichOwner {
    pub(super) fn field_session(&self, tr: &[Transaction]) -> Option<u64> {
        if !tr.iter().any(|t| t.get_meta(projection::META).is_some()) {
            return None;
        }
        let f = self.equation.get_untracked()?;
        self.current_form(f.field.token)
            .ok()
            .map(|_| f.field.token.serial)
    }
    pub(super) fn open_equation(&self, pos: usize) -> Result<(), String> {
        if !self.session.is_editable() {
            return Err("此公式只读".into());
        }
        if self.session.composing() || self.native.is_composing() {
            return Err("请先完成当前组字".into());
        }
        let target = self.projection.borrow().equation_at(pos).ok_or(STALE)?;
        let serial = self.equation_serial.get().checked_add(1).ok_or(STALE)?;
        let state = self.session.state();
        let mut tr = state.tr();
        tr.set_selection(NodeSelection::create(state.doc(), pos));
        self.dispatch(&self.session, tr)?;
        self.native.fence();
        // The ordinary display is back, now that the formula is selected.
        let pos = self.session.state().selection().from();
        self.equation_serial.set(serial);
        self.equation.set(Some(Form {
            field: EquationEditor {
                token: EquationToken {
                    owner: self.id,
                    serial,
                },
                latex: target.latex,
                block: target.display,
            },
            pos,
            revision: self.revision.get_untracked(),
            epoch: self.epoch.get(),
        }));
        Ok(())
    }
    fn current_form(&self, token: EquationToken) -> Result<(Form, Target), String> {
        if !self.session.is_editable() {
            return Err("此公式只读".into());
        }
        let snap = self.native.snapshot()?;
        let form = self.equation.get_untracked().ok_or(STALE)?;
        if form.field.token != token
            || self.id != token.owner
            || form.revision != snap.revision
            || form.epoch != snap.view_epoch
        {
            return Err(STALE.into());
        }
        let state = self.session.state();
        if state.selection().as_node().is_none() || state.selection().from() != form.pos {
            return Err(STALE.into());
        }
        let target = self
            .projection
            .borrow()
            .equation_at(form.pos)
            .ok_or(STALE)?;
        if target.latex != form.field.latex || target.display != form.field.block {
            return Err(STALE.into());
        }
        Ok((form, target))
    }
}
impl ModeGate {
    pub(crate) fn equation_editor(&self) -> Option<EquationEditor> {
        if !self.rich_mode.get() {
            return None;
        }
        let active = self.active.borrow().clone()?;
        active.track();
        active.native.track();
        let form = active.equation.get()?;
        active
            .current_form(form.field.token)
            .ok()
            .map(|(f, _)| f.field)
    }
    pub(crate) fn has_display_equations(&self) -> bool {
        if !self.rich_mode.get() {
            return false;
        }
        let Some(owner) = self.active.borrow().clone() else {
            return false;
        };
        owner.track();
        let mut found = false;
        owner
            .session
            .state()
            .doc()
            .descendants(&mut |node, _, _, _| {
                found = found || is_display_equation(node);
                !found
            });
        found
    }

    pub(crate) fn visible_display_equations(&self, visible: Range<usize>) -> Vec<EquationEntry> {
        if !self.rich_mode.get() {
            return Vec::new();
        }
        let Some(owner) = self.active.borrow().clone() else {
            return Vec::new();
        };
        let revision = owner.track();
        let state = owner.session.state();
        let limit = state.doc().content().size();
        let from = visible.start.saturating_sub(1).min(limit);
        let to = visible.end.saturating_add(1).min(limit);
        let mut entries = Vec::new();
        if from < to {
            state.doc().nodes_between(from, to, &mut |node, pos, _, _| {
                if entries.len() >= 32 {
                    return false;
                }
                if is_display_equation(node) {
                    entries.push(EquationEntry {
                        owner: owner.id,
                        revision,
                        pos,
                    });
                }
                true
            });
        }
        entries
    }

    pub(crate) fn open_equation_entry(&self, entry: EquationEntry) -> Result<(), String> {
        if !self.rich_mode.get_untracked() {
            return Err(STALE.into());
        }
        let owner = self.active.borrow().clone().ok_or(STALE)?;
        if owner.id != entry.owner
            || owner.revision.get_untracked() != entry.revision
            || owner.native.snapshot()?.revision != entry.revision
        {
            return Err(STALE.into());
        }
        owner.open_equation(entry.pos)
    }

    pub(crate) fn open_equation_at(&self, pos: usize) -> Result<(), String> {
        if !self.rich_mode.get_untracked() {
            return Err(STALE.into());
        }
        self.active
            .borrow()
            .clone()
            .ok_or(STALE)?
            .open_equation(pos)
    }
    pub(crate) fn update_equation(&self, token: EquationToken, value: &str) -> Result<(), String> {
        if self.busy() || !self.rich_mode.get_untracked() {
            return Err(STALE.into());
        }
        let owner = self.active.borrow().clone().ok_or(STALE)?;
        let (mut form, target) = owner.current_form(token)?;
        let tr = projection::transaction(
            &owner.session.state(),
            &owner.projection.borrow(),
            &target,
            value,
        )?;
        if !tr.doc_changed() {
            return Ok(());
        }
        owner.dispatch(&owner.session, tr)?;
        form.revision = owner.revision.get_untracked();
        form.epoch = owner.epoch.get();
        form.field.latex = value.to_owned();
        owner.equation.set(Some(form));
        Ok(())
    }
    pub(crate) fn close_equation(&self, token: EquationToken, after: bool) -> Result<(), String> {
        let owner = self.active.borrow().clone().ok_or(STALE)?;
        if !self.rich_mode.get_untracked() || self.busy() {
            return Err(STALE.into());
        }
        let (form, _) = owner.current_form(token)?;
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(
            state.doc(),
            form.pos + usize::from(after),
            None,
        ));
        owner.dispatch(&owner.session, tr)?;
        owner.equation.set(None);
        owner.native.fence();
        Ok(())
    }
    /// Dismiss on blur without navigating. A stale callback must never close
    /// a newer field, even when the same equation was opened twice.
    pub(crate) fn dismiss_equation(&self, token: EquationToken) -> bool {
        let Some(owner) = self.active.borrow().clone() else {
            return false;
        };
        if owner.id != token.owner
            || !owner
                .equation
                .get_untracked()
                .is_some_and(|f| f.field.token == token)
        {
            return false;
        }
        owner.equation.set(None);
        owner.native.fence();
        true
    }
}
