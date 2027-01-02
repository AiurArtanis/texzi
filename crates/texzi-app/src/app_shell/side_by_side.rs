//! One Markdown document in two views, rendered in one pane and as source in
//! the other. They share the text, the undo history and saving. The command is
//! its own switch: the mode capsule of a pane still tells the view of that
//! pane only, and splitting an editor group is another command.
use super::*;
use nsh_base::editor::ExternalSelections;

pub(super) const COMMAND: &str = "texzi.markdown.toggleSideBySide";
pub(super) const BUTTON_ID: &str = "texzi.workbench.omnibar.sideBySide";
pub(super) const BUTTON_SIZE: f32 = 24.0;
/// A window narrower than this shows the views one above the other.
const STACK_BELOW: f32 = 600.0;

/// The view that a pane shows or is about to show.
fn rich(doc: &Document) -> bool {
    let pending = doc.pending_mode.get();
    pending.unwrap_or_else(|| doc.displayed_rich())
}

/// Where the user was in the pane that closes.
struct Place {
    rich: bool,
    revision: u64,
    selections: ExternalSelections,
    location: Option<reading::SplitLocation>,
    caret_top: Option<f32>,
}

impl Place {
    fn capture(doc: &Document) -> Option<Self> {
        let snap = doc.gate.selection_view().snapshot().ok()?;
        Some(Self {
            rich: rich(doc),
            revision: snap.revision,
            selections: snap.selections,
            location: reading::SplitLocation::capture(doc),
            caret_top: doc.viewport_caret_top(),
        })
    }

    fn show(self, shell: &Rc<Shell>, doc: &Rc<Document>) -> Result<(), String> {
        if doc.displayed_rich() {
            doc.gate.to_source();
            if doc.displayed_rich() {
                return Err(doc.gate.status.get_untracked());
            }
        }
        let snap = doc.source.snapshot().map_err(|e| format!("{e:?}"))?;
        if snap.revision != self.revision {
            return Ok(());
        }
        doc.source
            .select(snap.revision, snap.view_epoch, self.selections)
            .map_err(|e| format!("{e:?}"))?;
        if let Some(location) = &self.location {
            location.queue(doc, doc, false);
        }
        if self.rich {
            if let Some(api) = doc.reference.api::<EditorApi>() {
                api.reveal_primary_caret(self.caret_top);
            }
            shell.choose_editor_mode(doc.clone(), true);
        }
        Ok(())
    }
}

impl Shell {
    /// Both panes have the same document, one rendered and one as source.
    pub(super) fn side_by_side(&self) -> bool {
        let panes = self.primary().zip(self.visible_split());
        panes.is_some_and(|(first, second)| first.id == second.id && rich(&first) != rich(&second))
    }

    pub(super) fn side_by_side_blocked(&self) -> Option<&'static str> {
        let doc = self.current()?;
        if !doc.is_markdown() {
            return Some(crate::i18n::text("shell.thisDocumentIsNotInMarkdownMode"));
        }
        if doc.source.disk_len() > large_file::SOURCE_ONLY_BYTES {
            return Some(crate::i18n::text("sideBySide.sourceOnly"));
        }
        let other = |second: Rc<Document>| Some(second.id) != self.primary().map(|doc| doc.id);
        (self.settings_pane.get().is_some() || self.visible_split().is_some_and(other))
            .then(|| crate::i18n::text("shell.onlyTwoEditorGroupsAreUnchanged"))
    }

    pub(super) fn toggle_side_by_side(self: &Rc<Self>) {
        if self.side_by_side() {
            self.leave_side_by_side();
            return;
        }
        let Some(doc) = self.current() else { return };
        let shown = rich(&doc);
        if let Some((first, second)) = self.primary().zip(self.visible_split()) {
            // A split of this document only lacks its other view.
            let other = if self.second_active.get_untracked() {
                first
            } else {
                second
            };
            self.choose_editor_mode(other, !shown);
            return;
        }
        let location = reading::SplitLocation::capture(&doc);
        let narrow = self.content_width() < STACK_BELOW;
        let Some(second) = self.mount_split(&doc, narrow) else {
            return;
        };
        self.stack_when_narrow.set(true);
        if let Some(location) = location {
            location.queue(&second, &second, false);
        }
        if !shown {
            self.choose_editor_mode(second, true);
        }
        self.recovery_split.borrow_mut().take();
        self.notice.set(SAME_DOCUMENT_SPLIT_NOTICE.into());
        self.restore_editor_focus();
    }

    /// The view that has the caret stays, at the place where it is.
    fn leave_side_by_side(self: &Rc<Self>) {
        let Some((first, second)) = self.primary().zip(self.visible_split()) else {
            return;
        };
        let active = self.second_active.get_untracked();
        let place = active.then(|| Place::capture(&second)).flatten();
        self.leave_second_group();
        if let Some(Err(error)) = place.map(|place| place.show(self, &first)) {
            self.notice.set(error);
        }
        self.restore_editor_focus();
    }
}

/// Turns the axis when the window becomes narrow or wide again. A split that
/// the user made in one direction keeps it.
pub(super) fn install(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = weak.upgrade() else { return };
        let narrow = shell.content_width() < STACK_BELOW;
        let open = shell.split.with(Option::is_some);
        if !shell.stack_when_narrow.get() {
            return;
        }
        if !open {
            shell.stack_when_narrow.set(false);
            return;
        }
        untracked(|| {
            if shell.split_down.get() == narrow {
                return;
            }
            for doc in [shell.primary(), shell.visible_split()]
                .into_iter()
                .flatten()
            {
                session_recovery::keep_scroll(&doc);
            }
            shell.split_down.set(narrow);
        });
    });
}

/// The button at the end of the path row. It stands before the slot of the
/// mode capsule, which keeps its place.
pub(super) fn button(shell: Rc<Shell>) -> impl IntoElement {
    let label = || crate::i18n::text("sideBySide.label");
    let on = computed({
        let shell = shell.clone();
        move || shell.side_by_side()
    });
    let blocked = shell.clone();
    icon_button_base(BUTTON_SIZE)
        .test_id(BUTTON_ID)
        .accessibility_label(move || Some(SharedString::from(label())))
        .selected(move || on.get())
        .disabled(move || {
            blocked.handoff_pending.get()
                || (!blocked.side_by_side() && blocked.side_by_side_blocked().is_some())
        })
        .bg(move || {
            if on.get() {
                color("selected-bg")
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .child(hints::with_label(
            hints::Group::Title,
            SPLIT_ICON,
            label,
            COMMAND,
            || true,
        ))
        .child(
            crate::origami_icons::state_glyph(SPLIT_ICON, 18.0, move || on.get())
                .text_color(move || color(if on.get() { "iris" } else { "ink-2" })),
        )
        .on_press(move |_: &()| {
            if !shell.modal.get() && shell.blocked(COMMAND).is_none() {
                shell.run(COMMAND);
            }
        })
}
