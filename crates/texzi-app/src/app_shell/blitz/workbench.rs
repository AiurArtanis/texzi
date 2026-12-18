//! Original workbench input. No fallback to the active tab at dispatch time.
use super::super::{Document, Shell};
use super::{Blitz, Invocation, delivery::Attempt, windows::InsertError};
use crate::rich_owner::FocusSelection;
use nsh_base::{
    editor::{EditorApi, ExternalDocument, ExternalSelections},
    rich_editor::view::RichEditorApi,
};
use nsh_core::{NodeId, prelude::*};
use std::rc::{Rc, Weak};

pub(super) struct Origin {
    shell: Weak<Shell>,
    doc: Weak<Document>,
    second: bool,
    rich: bool,
    body: NodeId,
    input: NodeId,
    panel: String,
    selection: FocusSelection,
    point: usize,
}

fn receiver(doc: &Document, rich: bool) -> Option<NodeId> {
    if rich {
        doc.rich_reference.api::<RichEditorApi>()?.input_node()
    } else {
        doc.reference.api::<EditorApi>()?.input_node()
    }
}
impl Origin {
    fn capture(s: &Rc<Shell>) -> Option<Rc<Self>> {
        let d = s.current()?;
        let rich = d.displayed_rich();
        if d.editing_focus.get() != Some(rich) {
            return None;
        }
        let snap = d.gate.selection_view().snapshot().ok()?;
        let [(a, h)] = snap.selections.ranges.as_slice() else {
            return None;
        };
        if a != h || snap.rectangular {
            return None;
        }
        let target = Rc::new(Self {
            shell: Rc::downgrade(s),
            doc: Rc::downgrade(&d),
            second: s.second_active.get(),
            rich,
            body: d.body.node()?,
            input: receiver(&d, rich)?,
            panel: s.panel.get(),
            selection: d.gate.capture_focus_selection()?,
            point: *h,
        });
        target.live()?;
        Some(target)
    }

    fn live(&self) -> Option<Rc<Document>> {
        let s = self.shell.upgrade()?;
        let d = self.doc.upgrade()?;
        if !s.owner.is_live()
            || s.handoff_pending.get()
            || s.modal.get()
            || s.panel.get() != self.panel
            || s.second_active.get() != self.second
            || !Rc::ptr_eq(&s.current()?, &d)
            || !d.editable_body_ready()
            || d.pending_mode.get().is_some()
            || d.displayed_rich() != self.rich
            || d.body.node() != Some(self.body)
            || receiver(&d, self.rich) != Some(self.input)
            || d.controls.open()
            || d.gate.capture_focus_selection()? != self.selection
        {
            return None;
        }
        Some(d)
    }

    fn insert(
        &self,
        draft: &Blitz,
        attempt: &Attempt,
        text: &str,
        final_guard: impl FnOnce() -> bool,
    ) -> Result<(), InsertError> {
        use InsertError::{NotDelivered, Unconfirmed};
        let d = self.live().ok_or(NotDelivered)?;
        let native = d.gate.selection_view();
        let before = native.snapshot().map_err(|_| NotDelivered)?;
        let mut expected = before.rope.to_string();
        let p = self.point;
        if text.is_empty() || !expected.is_char_boundary(p) {
            return Err(NotDelivered);
        }
        expected.insert_str(p, text);
        let end = p + text.len();
        let after = ExternalSelections {
            ranges: vec![(end, end)],
            primary: 0,
        };
        if !d.gate.can_project_draft(&expected, &after)
            || !draft.current_attempt(attempt)
            || self.live().is_none()
            || d.editing_focus.get() != Some(self.rich)
            || !final_guard()
            || !attempt.begin()
        {
            return Err(NotDelivered);
        }
        native
            .edit_scoped(
                before.revision,
                before.view_epoch,
                vec![(p..p, text.into())],
                after.clone(),
                texzi_document::InputKind::Structural,
            )
            .map_err(|_| NotDelivered)?;
        native.notify();
        let actual = native.snapshot().map_err(|_| Unconfirmed)?;
        if actual.revision != before.revision + 1
            || actual.selections != after
            || actual.rope.to_string() != expected
        {
            return Err(Unconfirmed);
        }
        Ok(())
    }
}

// The native callback only reads this generation, never any editor text.
// A queued activation must match the original snapshot, including the view epoch.
#[derive(Default)]
pub(super) struct Binding {
    #[cfg(test)]
    deny_final: std::cell::Cell<bool>,
    pub(super) serial: std::sync::Arc<std::sync::atomic::AtomicU64>,
    current: std::cell::RefCell<Option<Rc<Origin>>>,
    pressed: std::cell::RefCell<Option<Option<Rc<Origin>>>>,
    gesture: std::cell::Cell<u64>,
    shell: std::cell::RefCell<Weak<Shell>>,
}

impl Blitz {
    #[cfg(test)]
    pub(in crate::app_shell) fn test_lose_foreground_after_projection(&self) {
        self.binding.deny_final.set(true)
    }
    pub(in crate::app_shell) fn bind_workbench(&self, shell: &Rc<Shell>) {
        self.binding.shell.replace(Rc::downgrade(shell));
        let weak = Rc::downgrade(shell);
        effect(move || {
            let Some(s) = weak.upgrade() else { return };
            if let Some(d) = s.current() {
                d.gate.selection_view().has_single_caret();
            }
            let binding = &s.blitz.binding;
            binding.current.replace(Origin::capture(&s));
            binding
                .serial
                .fetch_add(1, std::sync::atomic::Ordering::Release);
        });
    }
    pub(super) fn local_invocation(&self, serial: u64, input: Option<NodeId>) -> Invocation {
        let b = &self.binding;
        b.current
            .borrow()
            .clone()
            .filter(|o| {
                Some(o.input) == input
                    && serial != 0
                    && b.serial.load(std::sync::atomic::Ordering::Acquire) == serial
                    && o.live()
                        .is_some_and(|d| d.editing_focus.get() == Some(o.rich))
            })
            .map(Invocation::Workbench)
            .unwrap_or(Invocation::Internal)
    }
    fn capture_editor(&self) -> Option<Rc<Origin>> {
        Origin::capture(&self.binding.shell.borrow().upgrade()?)
    }
    pub(in crate::app_shell) fn press_editor(&self) {
        self.binding
            .gesture
            .set(self.binding.gesture.get().wrapping_add(1));
        self.binding.pressed.replace(Some(self.capture_editor()));
    }
    pub(in crate::app_shell) fn release_editor(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let gesture = self.binding.gesture.get();
        spawn(async move {
            let _ = next_frame().await;
            if let Some(b) = weak.upgrade()
                && b.binding.gesture.get() == gesture
            {
                b.binding.pressed.take();
            }
        });
    }
    pub(in crate::app_shell) fn open_editor(self: &Rc<Self>) {
        let target = self
            .binding
            .pressed
            .take()
            .unwrap_or_else(|| self.capture_editor());
        #[cfg(not(test))]
        if let Some(t) = target.as_ref() {
            let (body, input) = (t.body, t.input);
            let owner = self.clone();
            let generation = self.generation.get();
            let started = std::time::Instant::now();
            spawn(async move {
                let same = nsh_core::element::run_on_main_thread(move || {
                    nsh_platform_windows::TextMenuTarget::resume_editor(body, input, None)
                        == Some(true)
                })
                .await
                .unwrap_or(false);
                if generation == owner.generation.get() && started.elapsed() < super::probe::BUDGET
                {
                    owner.open(
                        target
                            .filter(|o| {
                                same && o
                                    .live()
                                    .is_some_and(|d| d.editing_focus.get() == Some(o.rich))
                            })
                            .map(Invocation::Workbench)
                            .unwrap_or(Invocation::Internal),
                    );
                }
            });
            return;
        }
        self.open(
            target
                .filter(|t| t.live().is_some())
                .map(Invocation::Workbench)
                .unwrap_or(Invocation::Internal),
        );
    }

    pub(super) async fn deliver_local(
        self: &Rc<Self>,
        o: Rc<Origin>,
        attempt: &Attempt,
        text: &str,
    ) -> Result<(), InsertError> {
        use InsertError::*;
        #[cfg(not(test))]
        let active = super::windows::active_blitz(self.native_title.get()).ok_or(FocusFailed)?;
        if !super::delivery::wait_release(|| {
            if !self.current_attempt(attempt) || o.live().is_none() {
                return None;
            }
            #[cfg(not(test))]
            if super::windows::active_blitz(self.native_title.get()) != Some(active) {
                return None;
            }
            self.submit_keys.released()
        })
        .await
            || !self.current_attempt(attempt)
            || !attempt.start_restore()
        {
            return Err(BeforeRestore);
        }
        let shell = o.shell.upgrade().ok_or(FocusFailed)?;
        let doc = o.live().ok_or(BeforeRestore)?;
        #[cfg(not(test))]
        let final_guard = {
            use nsh_core::element::run_on_main_thread;
            let draft_input = if self.gate.rich_mode.get() {
                self.draft_rich
                    .get()
                    .ok_or(FocusFailed)?
                    .api::<RichEditorApi>()
                    .and_then(|api| api.input_node())
            } else {
                self.draft_plain
                    .get()
                    .ok_or(FocusFailed)?
                    .api::<EditorApi>()
                    .and_then(|api| api.input_node())
            }
            .ok_or(FocusFailed)?;
            use std::time::{Duration, Instant};
            let deadline = Instant::now() + Duration::from_millis(200);
            let body = o.body;
            let input = o.input;
            let guard = attempt.clone();
            let Some(hwnd) = run_on_main_thread(move || {
                if !guard.live() || Instant::now() >= deadline || !super::delivery::released() {
                    return None;
                }
                let hwnd = nsh_platform_windows::TextMenuTarget::editor_window(body, input)?;
                active.activate_workbench(hwnd).then_some(hwnd)
            })
            .await
            .ok()
            .flatten() else {
                return Err(FocusFailed);
            };
            let mut restore = true;
            let witness = loop {
                if !self.current_attempt(attempt)
                    || o.live().is_none()
                    || Instant::now() >= deadline
                    || !super::windows::foreground_is(hwnd)
                {
                    return Err(FocusFailed);
                }
                let guard = attempt.clone();
                let focused = run_on_main_thread(move || {
                    if !guard.live()
                        || Instant::now() >= deadline
                        || !super::windows::foreground_is(hwnd)
                    {
                        return None;
                    }
                    let ready = nsh_platform_windows::TextMenuTarget::resume_editor(
                        body,
                        input,
                        restore.then_some((active.handle(), draft_input)),
                    )?;
                    if !ready {
                        return Some(None);
                    }
                    Some(Some(
                        nsh_platform_windows::TextMenuTarget::editor_focus_witness(input)?,
                    ))
                })
                .await
                .ok()
                .flatten()
                .ok_or(FocusFailed)?;
                restore = false;
                if let Some(witness) = focused
                    && doc.editing_focus.get() == Some(o.rich)
                    && shell.window.state().is_some_and(|s| s.focused)
                {
                    break witness;
                }
                nsh_core::element::timer(Duration::from_millis(8)).await;
            };
            move || {
                Instant::now() < deadline
                    && super::windows::foreground_is(hwnd)
                    && super::delivery::released()
                    && witness.strong_count() != 0
            }
        };
        #[cfg(test)]
        let final_guard = || !self.binding.deny_final.replace(false);
        #[cfg(test)]
        {
            let _ = shell;
            if o.rich {
                doc.rich_reference
                    .api::<RichEditorApi>()
                    .ok_or(FocusFailed)?
                    .focus()
            } else {
                doc.reference.api::<EditorApi>().ok_or(FocusFailed)?.focus()
            }
            for _ in 0..20 {
                if doc.editing_focus.get() == Some(o.rich) {
                    break;
                }
                nsh_core::element::timer(std::time::Duration::from_millis(8)).await;
            }
        }
        o.insert(self, attempt, text, final_guard)
    }
}
