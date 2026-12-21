use super::{Document, SaveError, Shell, settings};
use nsh_core::prelude::*;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

const EDIT_DELAY: Duration = Duration::from_millis(1000);
const FOCUS_SETTLE: Duration = Duration::from_millis(60);
const WAIT_FOR_SAVE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Delay,
    Blur,
}

#[derive(PartialEq, Eq)]
struct Target {
    mode: Mode,
    path: PathBuf,
    revision: u64,
}

pub(super) struct State {
    focused_editor: Cell<Option<(bool, bool)>>,
    focused_control: RefCell<Option<Rc<()>>>,
    blurred: Signal<bool>,
    paused: Signal<bool>,
    manual_revision: Cell<Option<u64>>,
    generation: Cell<u64>,
    pending: RefCell<Option<Target>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            focused_editor: Cell::new(None),
            focused_control: RefCell::new(None),
            blurred: signal(false),
            paused: signal(false),
            manual_revision: Cell::new(None),
            generation: Cell::new(0),
            pending: RefCell::new(None),
        }
    }

    pub(super) fn focus_editor(&self, second: bool, rich: bool) {
        self.focused_control.borrow_mut().take();
        self.focused_editor.set(Some((second, rich)));
        self.blurred.set(false);
    }

    pub(super) fn blur_editor(&self, second: bool, rich: bool, same_document_switch: bool) {
        if self.focused_editor.get() == Some((second, rich)) && !same_document_switch {
            self.leave_document();
        }
    }

    pub(super) fn leave_document(&self) {
        let had_editor = self.focused_editor.take().is_some();
        let had_control = self.focused_control.borrow_mut().take().is_some();
        if had_editor || had_control {
            self.blurred.set(true);
        }
    }

    pub(super) fn control_focus(
        self: &Rc<Self>,
        transitioning: impl Fn() -> bool + 'static,
    ) -> ElementRef {
        let reference = element_ref();
        let token = Rc::new(());
        let enter = self.clone();
        let active = token.clone();
        // Pointer and Tab assign focus before the button's eventual Press.
        // Taking ownership on focus makes a hold on the control safe too.
        reference.on_focus_in(move || {
            enter.focused_editor.set(None);
            enter.focused_control.replace(Some(active.clone()));
            enter.blurred.set(false);
        });
        let leave = self.clone();
        reference.on_focus_out(move || {
            let owns_focus = leave
                .focused_control
                .borrow()
                .as_ref()
                .is_some_and(|focused| Rc::ptr_eq(focused, &token));
            if owns_focus && !transitioning() {
                leave.leave_document();
            }
        });
        reference
    }

    pub(super) fn finish_control_interaction(&self) {
        if self.focused_control.borrow_mut().take().is_some() {
            self.blurred.set(false);
        }
    }

    pub(super) fn after_explicit_save(&self) {
        self.blurred.set(false);
        self.paused.set(false);
    }

    // A recovery or a draft-only folder replacement must stay in memory.
    // Invalidate any earlier timer, but let the next ordinary edit schedule its own.
    pub(super) fn protect_revision(&self, revision: Option<u64>) {
        self.manual_revision.set(revision);
        self.change_target(None);
    }

    fn change_target(&self, target: Option<Target>) -> Option<(u64, Mode)> {
        let mut pending = self.pending.borrow_mut();
        if *pending == target {
            return None;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let schedule = target.as_ref().map(|target| (generation, target.mode));
        *pending = target;
        schedule
    }
}

fn mode(shell: &Shell) -> Option<Mode> {
    match shell.preference(settings::AUTO_SAVE).as_str() {
        Some("afterDelay") => Some(Mode::Delay),
        Some("onFocusChange") => Some(Mode::Blur),
        _ => None,
    }
}

fn target(shell: &Shell, doc: &Document, mode: Option<Mode>) -> Option<Target> {
    let state = &doc.auto_save;
    if mode != Some(Mode::Blur) {
        state.blurred.set(false);
    }
    let mode = mode?;
    let path = doc.path.get()?;
    if state.paused.get() || !doc.editable_body_ready() || !doc.source.has_disk_baseline() {
        return None;
    }
    if mode == Mode::Blur && !state.blurred.get() {
        return None;
    }
    if doc.gate.busy()
        || shell.split.with(|split| {
            split
                .as_ref()
                .is_some_and(|other| other.id == doc.id && other.gate.busy())
        })
    {
        return None;
    }
    let revision = match doc.source.dirty_revision() {
        Some(revision) => revision,
        None => {
            state.blurred.set(false);
            return None;
        }
    };
    if state.manual_revision.get() == Some(revision) {
        return None;
    }
    Some(Target {
        mode,
        path,
        revision,
    })
}

pub(super) fn install(shell: &Rc<Shell>) {
    let shell = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = shell.upgrade() else { return };
        let mode = mode(&shell);
        for doc in shell.docs.get() {
            let target = target(&shell, &doc, mode);
            if let Some((generation, when)) = doc.auto_save.change_target(target) {
                let delay = if when == Mode::Delay {
                    EDIT_DELAY
                } else {
                    FOCUS_SETTLE
                };
                schedule(&shell, &doc, generation, delay);
            }
        }
    });
}

fn schedule(shell: &Rc<Shell>, doc: &Document, generation: u64, delay: Duration) {
    let owner = shell.owner;
    let shell = Rc::downgrade(shell);
    let id = doc.id;
    let state = Rc::downgrade(&doc.auto_save);
    owner.run(|| {
        set_timeout(delay, move || {
            let (Some(shell), Some(state)) = (shell.upgrade(), state.upgrade()) else {
                return;
            };
            if state.generation.get() != generation {
                return;
            }
            let Some(doc) = shell
                .docs
                .with(|docs| docs.iter().find(|doc| doc.id == id).cloned())
            else {
                return;
            };
            if !Rc::ptr_eq(&doc.auto_save, &state) {
                return;
            }
            let current = target(&shell, &doc, mode(&shell));
            if current.as_ref() != state.pending.borrow().as_ref() {
                return;
            }
            let Some(Target { path, .. }) = current else {
                return;
            };
            if shell.modal.get()
                || shell.handoff_pending.get()
                || shell.saving_explicitly.get()
                || shell.auto_saving.get().is_some()
            {
                schedule(&shell, &doc, generation, WAIT_FOR_SAVE);
                return;
            }
            shell.auto_saving.set(Some(id));
            spawn(async move {
                let saved = doc.source.save_file(path.clone(), true, false).await;
                match saved {
                    Ok(completion) => {
                        if !doc.source.is_dirty().unwrap_or(true) {
                            state.blurred.set(false);
                        }
                        shell.record_save(
                            &doc,
                            &path,
                            Some(completion.revision),
                            completion.newer_edits,
                        );
                        super::session_recovery::saved(&shell, &doc);
                    }
                    Err(error) => {
                        state.paused.set(true);
                        state.blurred.set(false);
                        let info = match error {
                            SaveError::Encoding => {
                                crate::i18n::text("autoSave.encodingError").into()
                            }
                            SaveError::Other(info) => info,
                        };
                        shell.notice.set(crate::i18n::format(
                            "autoSave.paused",
                            &[("name", &doc.name()), ("info", &info)],
                        ));
                    }
                }
                shell.auto_saving.set(None);
            });
        })
    });
}
