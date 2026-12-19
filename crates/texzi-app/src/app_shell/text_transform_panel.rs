//! Preview and apply single-document transforms in the editor group that opened them.
use super::{
    Document, Shell, center_action, color, form_input, local_glass_surface, recessed_surface,
};
use crate::origami::CONTROL_STATES;
use crate::text_transforms::{
    self, DedupOptions, Operation, Preview, RegexOptions, Row, Scope, SortOptions, Stats,
    WhitespaceOperation,
};
use nsh_base::editor::{ExternalDocument, ExternalSelections};
use nsh_core::{
    AccessibilityRole, LiveRegion, PointerEvents, SubmitBehavior, element::scroll, prelude::*,
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use texzi_document::{PreparedBulk, Revision, Snapshot};

use crate::text_transforms::formatter::Format;
pub(super) const FORMAT: &str = "texzi.tools.formatDocument";
pub(super) const COMMAND: &str = "texzi.text.transform";
pub(super) const PANEL: &str = "text-transform";
pub(super) const UNDO_NOTICE: &str = "已应用文本处理，可按 Ctrl+Z 一次撤销";

const STALE: &str = "正文、选区或活动文档已变化，当前预览已过期";
const MORE_PREVIEW_ROWS: usize = 2_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Sort,
    Deduplicate,
    Whitespace,
    Regex,
    Format(Format),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Form {
    kind: Kind,
    selected_only: bool,
    sort: SortOptions,
    dedup: DedupOptions,
    whitespace: WhitespaceOperation,
    regex: RegexOptions,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            kind: Kind::Sort,
            selected_only: false,
            sort: SortOptions::default(),
            dedup: DedupOptions::default(),
            whitespace: WhitespaceOperation::TrimLineEnd,
            regex: RegexOptions::default(),
        }
    }
}

impl Form {
    fn operation(&self) -> Operation {
        match self.kind {
            Kind::Sort => Operation::Sort(self.sort),
            Kind::Deduplicate => Operation::Deduplicate(self.dedup),
            Kind::Whitespace => Operation::Whitespace(self.whitespace),
            Kind::Format(format) => Operation::Format(format),
            Kind::Regex => Operation::Regex(self.regex.clone()),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    rich: bool,
    revision: u64,
    epoch: u64,
    selections: ExternalSelections,
}

impl Stamp {
    fn read(doc: &Document, track: bool) -> Result<Self, String> {
        let view = doc.gate.selection_view();
        if track {
            view.track();
            view.track_selection();
        }
        let selection = view.snapshot()?;
        Ok(Self {
            rich: doc.displayed_rich(),
            revision: selection.revision,
            epoch: selection.view_epoch,
            selections: selection.selections,
        })
    }

    fn has_selection(&self) -> bool {
        self.selections.ranges.iter().any(|(a, b)| a != b)
    }

    fn scope(&self, selected_only: bool) -> Scope {
        if !selected_only {
            return Scope::Document;
        }
        Scope::Selection(
            self.selections
                .ranges
                .iter()
                .map(|&(a, b)| a.min(b)..a.max(b))
                .collect(),
        )
    }
}

struct Target {
    document: Weak<Document>,
    name: String,
    format: Option<Format>,
    second: bool,
    split: bool,
    stamp: Signal<Stamp>,
}

impl Target {
    fn document(&self, shell: &Shell) -> Option<Rc<Document>> {
        let current = shell.current()?;
        (self.second == shell.second_active.get()
            && self.split == shell.split.with(Option::is_some)
            && Weak::ptr_eq(&self.document, &Rc::downgrade(&current))
            && self
                .format
                .is_none_or(|format| document_format(&current) == Some(format))
            && current.editable_body_ready()
            && current.pending_mode.get().is_none())
        .then_some(current)
    }

    fn checked(&self, shell: &Shell, track: bool) -> Option<Rc<Document>> {
        let doc = self.document(shell)?;
        let stamp = Stamp::read(&doc, track).ok()?;
        (stamp == self.stamp.get()).then_some(doc)
    }
}

struct Display {
    stats: Stats,
    rows: Vec<Row>,
    rows_truncated: bool,
    limit: usize,
}

struct AppliedNotice {
    document: Weak<Document>,
    second: bool,
    revision: Revision,
}

pub(super) struct State {
    target: Signal<Option<Rc<Target>>>,
    applied_notice: Signal<Option<AppliedNotice>>,
    form: Signal<Form>,
    display: Signal<Option<Rc<Display>>>,
    prepared: RefCell<Option<PreparedBulk>>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
    serial: Arc<Mutex<()>>,
    busy: Signal<bool>,
    stale: Signal<bool>,
    error: Signal<Option<String>>,
    pattern_composing: Signal<bool>,
    replacement_composing: Signal<bool>,
    initial_focus: ElementRef,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            target: signal_with(None, SignalEquals::Never),
            applied_notice: signal_with(None, SignalEquals::Never),
            form: signal(Form::default()),
            display: signal_with(None, SignalEquals::Never),
            prepared: RefCell::new(None),
            cancel: RefCell::new(None),
            serial: Arc::new(Mutex::new(())),
            busy: signal(false),
            stale: signal(false),
            error: signal(None),
            pattern_composing: signal(false),
            replacement_composing: signal(false),
            initial_focus: element_ref(),
        }
    }

    pub(super) fn composing(&self) -> bool {
        self.pattern_composing.get() || self.replacement_composing.get()
    }

    pub(super) fn undo_notice_matches(&self, doc: &Rc<Document>, second: bool) -> bool {
        self.applied_notice.with(|notice| {
            let Some(notice) = notice.as_ref().filter(|notice| {
                notice.second == second && Weak::ptr_eq(&notice.document, &Rc::downgrade(doc))
            }) else {
                return false;
            };
            doc.source.track();
            doc.source
                .search_snapshot()
                .is_ok_and(|(snapshot, _)| snapshot.revision == notice.revision)
                && doc.source.can_history().0
        })
    }

    fn clear_result(&self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.prepared.take();
        self.display.set(None);
        self.busy.set(false);
        self.error.set(None);
    }

    fn invalidate(&self) {
        self.clear_result();
        self.stale.set(true);
    }

    fn owns(&self, target: &Rc<Target>) -> bool {
        self.target.with_untracked(|current| {
            current
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, target))
        })
    }

    fn owns_job(&self, cancel: &Arc<AtomicBool>) -> bool {
        self.cancel
            .borrow()
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, cancel))
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.get_mut().take() {
            cancel.store(true, Ordering::Release);
        }
    }
}

pub(super) fn command_block_reason(shell: &Shell) -> Option<String> {
    if shell.settings_active() {
        return Some(crate::i18n::text("transform.switchToAnEditableDocumentFirst").into());
    }
    let Some(doc) = shell.current() else {
        return Some(crate::i18n::text("transform.openAnEditableDocumentFirst").into());
    };
    if !doc.editable_body_ready() {
        return Some(crate::i18n::text("transform.textToolsArenTAvailableOnlyFiles").into());
    }
    if doc.pending_mode.get().is_some() {
        return Some(crate::i18n::text("transform.waitForTheEditorToSwitchModes").into());
    }
    if doc.gate.busy() {
        return Some(crate::i18n::text("transform.finishOrCancelTextCompositionFirst").into());
    }
    None
}

fn visible(shell: &Shell, target: &Rc<Target>) -> bool {
    shell.panel.get_untracked() == PANEL && shell.text_transform.owns(target)
}

pub(super) fn install(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = weak.upgrade() else { return };
        let state = &shell.text_transform;
        if shell.panel.get() != PANEL {
            if state.target.get_untracked().is_some() {
                state.clear_result();
                state.target.set(None);
                state.pattern_composing.set(false);
                state.replacement_composing.set(false);
            }
            return;
        }
        if let Some(target) = state.target.get()
            && !state.stale.get()
            && target.checked(&shell, true).is_none()
        {
            untracked(|| {
                state.invalidate();
                // The captured pane can have closed, so also expose the reason
                // on the current workbench when no editor overlay is mounted.
                shell
                    .notice
                    .set(crate::i18n::registry_text("transform.expired", STALE).into());
            });
        }
    });
}

fn document_format(doc: &Document) -> Option<Format> {
    doc.path
        .with(|path| Format::extension(path.as_deref()?.extension()?.to_str()?))
}

pub(super) fn format_block_reason(shell: &Shell) -> Option<String> {
    command_block_reason(shell).or_else(|| {
        shell
            .current()
            .and_then(|doc| document_format(&doc))
            .is_none()
            .then(|| crate::i18n::text("transform.unsupported").into())
    })
}

pub(super) fn open_format(shell: &Rc<Shell>) {
    let Some(format) = shell.current().and_then(|doc| document_format(&doc)) else {
        shell
            .notice
            .set(crate::i18n::text("transform.unsupported").into());
        return;
    };
    open_with(shell, Some(format))
}

pub(super) fn open(shell: &Rc<Shell>) {
    open_with(shell, None)
}

fn open_with(shell: &Rc<Shell>, format: Option<Format>) {
    if let Some(reason) = command_block_reason(shell) {
        shell.notice.set(reason);
        return;
    }
    let Some(doc) = shell.current() else { return };
    let stamp = match Stamp::read(&doc, false) {
        Ok(stamp) => stamp,
        Err(error) => {
            shell.notice.set(error);
            return;
        }
    };
    let selected_only = format.is_none() && stamp.has_selection();
    let target = Rc::new(Target {
        document: Rc::downgrade(&doc),
        name: doc.name(),
        format,
        second: shell.second_active.get(),
        split: shell.split.with(Option::is_some),
        stamp: signal(stamp),
    });
    let state = &shell.text_transform;
    batch(|| {
        if shell.compact_menu() {
            shell.toolbox_open.set(false);
            shell.compact_drawer.set(false);
        }
        state.clear_result();
        state.stale.set(false);
        state.form.set(Form {
            selected_only,
            kind: format.map_or(Kind::Sort, Kind::Format),
            ..Form::default()
        });
        state.pattern_composing.set(false);
        state.replacement_composing.set(false);
        state.target.set(Some(target.clone()));
        shell.panel.set(PANEL.into());
    });
    focus_initial(shell, &target);
}

fn focus_initial(shell: &Rc<Shell>, target: &Rc<Target>) {
    let weak = Rc::downgrade(shell);
    let target = target.clone();
    shell.owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if let Some(shell) = weak.upgrade()
                && visible(&shell, &target)
                && target.document(&shell).is_some()
            {
                shell.text_transform.initial_focus.focus();
            }
        })
    });
}

pub(super) fn escape(shell: &Rc<Shell>) {
    if let Some(target) = shell.text_transform.target.get_untracked() {
        close(shell, &target);
    }
}

fn close(shell: &Rc<Shell>, target: &Rc<Target>) {
    if !visible(shell, target) || shell.modal.get() || shell.text_transform.composing() {
        return;
    }
    if target.document(shell).is_some() {
        shell.close_panel();
    } else {
        // Do not move focus to a different tab or pane after the original closed.
        shell.panel.set(String::new());
    }
}

fn refresh(shell: &Rc<Shell>, target: &Rc<Target>) {
    let state = &shell.text_transform;
    if !visible(shell, target) || shell.modal.get() || state.composing() {
        return;
    }
    let Some(doc) = target.document(shell).filter(|doc| !doc.gate.busy()) else {
        return;
    };
    let stamp = match Stamp::read(&doc, false) {
        Ok(stamp) => stamp,
        Err(error) => {
            state.error.set(Some(error));
            return;
        }
    };
    let rich = stamp.rich;
    batch(|| {
        state.clear_result();
        target.stamp.set(stamp);
        state.stale.set(false);
    });
    if rich {
        focus_initial(shell, target);
    } else {
        begin(shell, target, texzi_search::MAX_PREVIEWS);
    }
}

fn switch_to_source(shell: &Rc<Shell>, target: &Rc<Target>) {
    let state = &shell.text_transform;
    if !visible(shell, target) || shell.modal.get() || state.stale.get() || state.composing() {
        return;
    }
    let Some(doc) = target
        .checked(shell, false)
        .filter(|doc| doc.displayed_rich() && !doc.gate.busy())
    else {
        state.invalidate();
        return;
    };
    batch(|| {
        doc.gate.to_source();
        if doc.displayed_rich() {
            state.error.set(Some(doc.gate.status.get()));
            return;
        }
        match Stamp::read(&doc, false) {
            Ok(stamp) => {
                target.stamp.set(stamp);
                state.error.set(None);
            }
            Err(error) => {
                state.invalidate();
                state.error.set(Some(error));
            }
        }
    });
    focus_initial(shell, target);
}

fn update_form(shell: &Rc<Shell>, target: &Rc<Target>, update: impl FnOnce(&mut Form)) {
    let state = &shell.text_transform;
    if visible(shell, target) && !state.stale.get() && !shell.modal.get() {
        batch(|| {
            state.form.update(update);
            state.clear_result();
        });
    }
}

fn begin(shell: &Rc<Shell>, target: &Rc<Target>, limit: usize) {
    let state = &shell.text_transform;
    if !visible(shell, target)
        || state.stale.get()
        || state.composing()
        || shell.modal.get()
        || target.stamp.with(|stamp| stamp.rich)
    {
        return;
    }
    let Some(doc) = target.checked(shell, false).filter(|doc| !doc.gate.busy()) else {
        state.invalidate();
        return;
    };
    let stamp = target.stamp.get_untracked();
    let snapshot = match doc.source.search_snapshot() {
        Ok((snapshot, epoch)) if matches_snapshot(&stamp, &snapshot, epoch) => snapshot,
        _ => {
            state.invalidate();
            return;
        }
    };
    let form = state.form.get_untracked();
    let scope = stamp.scope(form.selected_only);
    let operation = form.operation();
    let cancel = Arc::new(AtomicBool::new(false));
    batch(|| {
        state.clear_result();
        state.cancel.replace(Some(cancel.clone()));
        state.busy.set(true);
    });
    let serial = state.serial.clone();
    let worker_cancel = cancel.clone();
    let weak = Rc::downgrade(shell);
    let target = target.clone();
    shell.owner.run(|| {
        spawn(async move {
            let result = blocking(move || {
                let _guard = serial.lock().map_err(|_| None)?;
                text_transforms::preview(snapshot, scope, operation, limit, worker_cancel)
                    .map_err(Some)
            })
            .await;
            let Some(shell) = weak.upgrade() else { return };
            let state = &shell.text_transform;
            if !visible(&shell, &target) || !state.owns_job(&cancel) {
                return;
            }
            if state.stale.get() || target.checked(&shell, false).is_none() {
                state.invalidate();
                return;
            }
            batch(|| {
                // PreparedBulk owns the cancellation flag. Leave it live until
                // this specific preview is explicitly applied or superseded.
                state.busy.set(false);
                match result {
                    Ok(Ok(Preview {
                        stats,
                        rows,
                        rows_truncated,
                        prepared,
                        ..
                    })) => {
                        state.prepared.replace(prepared);
                        state.display.set(Some(Rc::new(Display {
                            stats,
                            rows,
                            rows_truncated,
                            limit,
                        })));
                    }
                    Ok(Err(Some(error))) => state
                        .error
                        .set(Some(super::find_panel::display_status(error.to_string()))),
                    Ok(Err(None)) => state.error.set(Some(
                        crate::i18n::text("transform.theTextPreviewWorkerStopped").to_owned(),
                    )),
                    Err(error) => state.error.set(Some(error.to_string())),
                }
            });
        })
    });
}

fn matches_snapshot(stamp: &Stamp, snapshot: &Snapshot, epoch: u64) -> bool {
    snapshot.revision.0 == stamp.revision && epoch == stamp.epoch
}

fn scope_caption(shell: &Shell, target: &Target, form: &Form) -> String {
    let stamp = target.stamp.get();
    let Some((snapshot, _)) = target
        .document(shell)
        .and_then(|doc| doc.source.search_snapshot().ok())
        .filter(|(snapshot, epoch)| matches_snapshot(&stamp, snapshot, *epoch))
    else {
        return crate::i18n::registry_text("transform.expired", STALE).into();
    };
    if !form.selected_only {
        return crate::i18n::format(
            "transform.whole",
            &[("count", &snapshot.body.logical_line_count())],
        );
    }
    let scope = stamp.scope(true);
    let Ok(ranges) = text_transforms::resolved_ranges(&snapshot, &scope, &form.operation()) else {
        return crate::i18n::text("transform.selectionOnlySelectTextInEditorFirst").into();
    };
    let mut lines = 0;
    let mut last_counted = 0;
    let mut first_last = (1, 1);
    for range in &ranges {
        let (Ok((first, _)), Ok((last, column))) = (
            snapshot.body.line_column(range.start),
            snapshot.body.line_column(range.end),
        ) else {
            return crate::i18n::text("transform.selectionOnly").into();
        };
        let last = last - usize::from(column == 1 && last > first);
        lines += (last + 1).saturating_sub(first.max(last_counted + 1));
        last_counted = last;
        first_last = (first, last);
    }
    match ranges.len() {
        1 if first_last.0 == first_last.1 => {
            crate::i18n::format("transform.one", &[("first", &first_last.0)])
        }
        1 => crate::i18n::format(
            "transform.many",
            &[
                ("lines", &lines),
                ("first", &first_last.0),
                ("last", &first_last.1),
            ],
        ),
        count => crate::i18n::format("transform.ranges", &[("lines", &lines), ("count", &count)]),
    }
}

fn apply(shell: &Rc<Shell>, target: &Rc<Target>) {
    let state = &shell.text_transform;
    if !visible(shell, target)
        || state.stale.get()
        || state.busy.get()
        || state.composing()
        || shell.modal.get()
    {
        return;
    }
    let Some(doc) = target
        .checked(shell, false)
        .filter(|doc| !doc.displayed_rich() && !doc.gate.busy())
    else {
        state.invalidate();
        return;
    };
    let stamp = target.stamp.get_untracked();
    if !doc
        .source
        .search_snapshot()
        .is_ok_and(|(snapshot, epoch)| matches_snapshot(&stamp, &snapshot, epoch))
    {
        state.invalidate();
        return;
    }
    let Some(prepared) = state.prepared.take() else {
        return;
    };
    batch(|| {
        match doc
            .source
            .submit_find_replace_at(stamp.epoch, prepared, None)
        {
            Ok((changed, _)) => {
                if changed {
                    state
                        .applied_notice
                        .set(doc.source.search_snapshot().ok().map(|(snapshot, _)| {
                            AppliedNotice {
                                document: Rc::downgrade(&doc),
                                second: target.second,
                                revision: snapshot.revision,
                            }
                        }));
                }
                shell.close_panel();
                shell.notice.set(
                    if changed {
                        UNDO_NOTICE
                    } else {
                        crate::i18n::text("transform.noTextWasChanged")
                    }
                    .into(),
                );
            }
            Err(error) => {
                state.display.set(None);
                state.error.set(Some(error));
            }
        }
    });
}

pub(super) fn overlay(shell: Rc<Shell>, second: bool) -> impl IntoElement {
    let visible = shell.clone();
    when(
        move || {
            visible.panel.get() == PANEL
                && visible.text_transform.target.with(|target| {
                    target.as_ref().is_some_and(|target| {
                        target.second == second
                            || (target.second && !second && visible.split.get().is_none())
                    })
                })
        },
        move || {
            dynamic({
                let shell = shell.clone();
                move || {
                    shell
                        .text_transform
                        .target
                        .get()
                        .map(|target| panel(shell.clone(), target))
                }
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_base::editor::EditorCommand;
    use nsh_core::{
        ApproxTextEngine, Core, Size,
        element::{Environment, Root},
        geometry::px,
        platform::Os,
    };

    const LEFT: &str = "untouched\r\n";
    const RIGHT: &str = "z\r\na\r\n";
    const SORTED: &str = "a\r\nz\r\n";

    struct Observation {
        applied: String,
        after_left_undo: (String, String),
        after_right_undo: String,
        notices: [bool; 4],
        receipt_preserved: bool,
    }

    thread_local! {
        static OBSERVATION: RefCell<Option<Observation>> = const { RefCell::new(None) };
    }

    #[component]
    fn AppliedNoticeFixture() -> impl IntoElement {
        let shell = Shell::new();
        let left = shell.add_with_mode(
            NativeView::fixture(LEFT),
            Some(r"C:\texzi-test\left\notes.txt".into()),
            Some(false),
        );
        let right = shell.make_document(
            2,
            NativeView::fixture(RIGHT),
            Some(r"C:\texzi-test\right\notes.txt".into()),
            None,
            false,
        );
        shell.record_save(&left, &left.path.get().unwrap(), Some(0), false);
        let saved = shell.last_save_receipt.get();
        shell.split.set(Some(right.clone()));
        shell.focus_group(2);

        open(&shell);
        let target = shell.text_transform.target.get().unwrap();
        let (snapshot, _) = right.source.search_snapshot().unwrap();
        let plan = text_transforms::preview(
            snapshot,
            Scope::Document,
            Operation::Sort(SortOptions::default()),
            20,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        shell.text_transform.prepared.replace(plan.prepared);
        apply(&shell, &target);

        let text = |doc: &Document| {
            String::from_utf8(doc.source.search_snapshot().unwrap().0.body.to_utf8()).unwrap()
        };
        let has_hint = || super::super::workbench_status(&shell).0.contains("Ctrl+Z");
        let applied = text(&right);
        let right_initial = has_hint();

        shell.focus_group(1);
        let left_hint = has_hint();
        let _ = shell.source_action(EditorCommand::Undo);
        let after_left_undo = (text(&left), text(&right));
        let saved_on_left = shell.last_save_receipt.get();

        shell.focus_group(2);
        let right_returned = has_hint();
        shell.source_action(EditorCommand::Undo).unwrap();
        OBSERVATION.set(Some(Observation {
            applied,
            after_left_undo,
            after_right_undo: text(&right),
            notices: [right_initial, left_hint, right_returned, has_hint()],
            receipt_preserved: saved_on_left == saved && shell.last_save_receipt.get() == saved,
        }));
        view()
    }

    #[test]
    fn transform_undo_notice_follows_the_active_group_and_receipt() {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(900.0), px(600.0)));
        core.set_environment(Environment {
            os: Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<AppliedNoticeFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
        let result = OBSERVATION
            .take()
            .expect("split transform fixture completed");
        assert_eq!(result.applied, SORTED);
        assert_eq!(result.after_left_undo, (LEFT.into(), SORTED.into()));
        assert_eq!(result.after_right_undo, RIGHT);
        assert_eq!(result.notices, [true, false, true, false]);
        assert!(result.receipt_preserved);
    }
}

fn button(label: &'static str) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(27.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .child(text(label).text_size(px(11.0)))
}

fn option(
    shell: &Rc<Shell>,
    target: &Rc<Target>,
    label: &'static str,
    active: impl Fn(&Form) -> bool + Copy + 'static,
    change: impl Fn(&mut Form) + 'static,
) -> nsh_base::ButtonElement {
    let form = shell.text_transform.form;
    let shell = shell.clone();
    let target = target.clone();
    center_action(nsh_base::button())
        .h(px(27.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(move || {
            let caption = if form.with(active) {
                crate::i18n::format("transform.selected", &[("label", &label)])
            } else {
                label.into()
            };
            Some(SharedString::from(caption))
        })
        .bg(move || {
            if form.with(active) {
                color("iris-soft")
            } else {
                recessed_surface()
            }
        })
        .child(
            text(move || {
                if form.with(active) {
                    format!("✓ {label}")
                } else {
                    label.into()
                }
            })
            .text_size(px(11.0)),
        )
        .on_press(move |_: &()| update_form(&shell, &target, &change))
}

fn option_row() -> View {
    view().flex_row().flex_wrap().gap(px(5.0)).items_center()
}

fn settings(shell: Rc<Shell>, target: Rc<Target>, kind: Kind) -> AnyElement {
    let options = match kind {
        Kind::Format(Format::Json(_)) => option_row()
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.pretty"),
                |f| f.kind == Kind::Format(Format::Json(true)),
                |f| f.kind = Kind::Format(Format::Json(true)),
            ))
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.minify"),
                |f| f.kind == Kind::Format(Format::Json(false)),
                |f| f.kind = Kind::Format(Format::Json(false)),
            )),
        Kind::Format(format) => option_row().child(text(format.name())),
        Kind::Sort => option_row()
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.descending"),
                |f| f.sort.descending,
                |f| f.sort.descending = !f.sort.descending,
            ))
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.ignoreCase"),
                |f| f.sort.ignore_case,
                |f| f.sort.ignore_case = !f.sort.ignore_case,
            ))
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.natural"),
                |f| f.sort.natural,
                |f| f.sort.natural = !f.sort.natural,
            )),
        Kind::Deduplicate => option_row()
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.trim"),
                |f| f.dedup.ignore_surrounding_whitespace,
                |f| f.dedup.ignore_surrounding_whitespace = !f.dedup.ignore_surrounding_whitespace,
            ))
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.adjacent"),
                |f| f.dedup.adjacent_only,
                |f| f.dedup.adjacent_only = !f.dedup.adjacent_only,
            )),
        Kind::Whitespace => option_row()
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.trailing"),
                |f| f.whitespace == WhitespaceOperation::TrimLineEnd,
                |f| f.whitespace = WhitespaceOperation::TrimLineEnd,
            ))
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.deleteBlank"),
                |f| f.whitespace == WhitespaceOperation::RemoveBlankLines,
                |f| f.whitespace = WhitespaceOperation::RemoveBlankLines,
            ))
            .child(option(
                &shell,
                &target,
                crate::i18n::text("transform.mergeBlank"),
                |f| f.whitespace == WhitespaceOperation::CollapseBlankLines,
                |f| f.whitespace = WhitespaceOperation::CollapseBlankLines,
            )),
        Kind::Regex => {
            let state = &shell.text_transform;
            let form = state.form;
            let pattern_composing = state.pattern_composing;
            let replacement_composing = state.replacement_composing;
            let (pattern_shell, pattern_target) = (shell.clone(), target.clone());
            let (pattern_submit_shell, pattern_submit_target) = (shell.clone(), target.clone());
            let (pattern_ime_shell, pattern_ime_target) = (shell.clone(), target.clone());
            let (replacement_shell, replacement_target) = (shell.clone(), target.clone());
            let (replacement_submit_shell, replacement_submit_target) =
                (shell.clone(), target.clone());
            let (replacement_ime_shell, replacement_ime_target) = (shell.clone(), target.clone());
            view()
                .gap(px(5.0))
                .child(
                    form_input()
                        .label(crate::i18n::text("transform.pattern"))
                        .placeholder(crate::i18n::text("transform.pattern"))
                        .submit_behavior(SubmitBehavior::Submit)
                        .value(move || form.with(|f| f.regex.pattern.clone()))
                        .on_change(move |value: &str| {
                            update_form(&pattern_shell, &pattern_target, |f| {
                                f.regex.pattern = value.into()
                            })
                        })
                        .on_submit(move |_: &str| {
                            begin(
                                &pattern_submit_shell,
                                &pattern_submit_target,
                                texzi_search::MAX_PREVIEWS,
                            )
                        })
                        .on_composition_change(move |event: &Composition| {
                            if visible(&pattern_ime_shell, &pattern_ime_target) {
                                pattern_composing.set(event.composing);
                            }
                        }),
                )
                .child(
                    form_input()
                        .label(crate::i18n::text("transform.replacement"))
                        .placeholder(crate::i18n::text("transform.replaceHint"))
                        .submit_behavior(SubmitBehavior::Submit)
                        .value(move || form.with(|f| f.regex.replacement.clone()))
                        .on_change(move |value: &str| {
                            update_form(&replacement_shell, &replacement_target, |f| {
                                f.regex.replacement = value.into()
                            })
                        })
                        .on_submit(move |_: &str| {
                            begin(
                                &replacement_submit_shell,
                                &replacement_submit_target,
                                texzi_search::MAX_PREVIEWS,
                            )
                        })
                        .on_composition_change(move |event: &Composition| {
                            if visible(&replacement_ime_shell, &replacement_ime_target) {
                                replacement_composing.set(event.composing);
                            }
                        }),
                )
                .child(
                    option_row()
                        .child(option(
                            &shell,
                            &target,
                            crate::i18n::text("transform.case"),
                            |f| f.regex.case_sensitive,
                            |f| f.regex.case_sensitive = !f.regex.case_sensitive,
                        ))
                        .child(option(
                            &shell,
                            &target,
                            crate::i18n::text("transform.wholeWord"),
                            |f| f.regex.whole_word,
                            |f| f.regex.whole_word = !f.regex.whole_word,
                        )),
                )
        }
    };
    options.into_element()
}

fn diff_row(row: &Row) -> View {
    let caption = if row.line == row.last_line {
        crate::i18n::format("transform.line", &[("line", &row.line)])
    } else {
        crate::i18n::format(
            "transform.lines",
            &[("start", &row.line), ("end", &row.last_line)],
        )
    };
    view()
        .gap(px(2.0))
        .px(px(5.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .bg(recessed_surface)
        .child(
            text(caption)
                .text_size(px(10.0))
                .text_color(|| color("ink-2")),
        )
        .child(
            text(format!("− {}", row.before))
                .number_of_lines(3)
                .text_color(|| color("error-fg"))
                .text_size(px(11.0)),
        )
        .child(
            text(match &row.after {
                Some(after) => format!("+ {after}"),
                None => crate::i18n::text("transform.deleted").into(),
            })
            .number_of_lines(3)
            .text_color(|| color("success-fg"))
            .text_size(px(11.0)),
        )
        .child(row.hidden_changes.then(|| {
            text(crate::i18n::text("transform.omitted"))
                .text_size(px(11.0))
                .text_color(|| color("ink-2"))
        }))
}

fn results(shell: &Rc<Shell>, target: &Rc<Target>, display: &Display) -> View {
    let stats = display.stats;
    let status = if stats.affected_lines == 0 {
        if stats.matches == 0 {
            crate::i18n::text("transform.unchanged").into()
        } else {
            crate::i18n::format("transform.noChange", &[("count", &stats.matches)])
        }
    } else if stats.matches > 0 {
        crate::i18n::format(
            "transform.changes",
            &[
                ("lines", &stats.affected_lines),
                ("matches", &stats.matches),
                ("edits", &stats.replacements),
            ],
        )
    } else {
        crate::i18n::format(
            "transform.removed",
            &[
                ("lines", &stats.affected_lines),
                ("count", &stats.deleted_lines),
            ],
        )
    };
    let mut result = view()
        .gap(px(6.0))
        .child(text(status).accessibility_live_region(|| LiveRegion::Polite));
    if !display.rows.is_empty() {
        result = result.child(
            scroll().max_h(px(200.0)).min_h(px(0.0)).child(
                view()
                    .gap(px(4.0))
                    .children(display.rows.iter().map(diff_row)),
            ),
        );
    }
    if display.rows_truncated {
        let shown_lines: usize = display
            .rows
            .iter()
            .map(|row| row.last_line - row.line + 1)
            .sum();
        let remaining = stats.affected_lines.saturating_sub(shown_lines);
        result = result.child(text(crate::i18n::format(
            "transform.moreLines",
            &[("shown", &display.rows.len()), ("remaining", &remaining)],
        )));
        if display.limit < MORE_PREVIEW_ROWS {
            let (more, origin) = (shell.clone(), target.clone());
            result = result.child(
                button(crate::i18n::text("transform.more"))
                    .on_press(move |_: &()| begin(&more, &origin, MORE_PREVIEW_ROWS)),
            );
        }
    }
    result
}

fn editable_panel(shell: Rc<Shell>, target: Rc<Target>) -> View {
    let state = &shell.text_transform;
    let form = state.form;
    let kind = computed(move || form.with(|f| f.kind));
    let options_shell = shell.clone();
    let options_target = target.clone();
    let results_shell = shell.clone();
    let results_target = target.clone();
    let display = state.display;
    let busy = state.busy;
    let (scope_shell, scope_target) = (shell.clone(), target.clone());
    let preview = {
        let (shell, target) = (shell.clone(), target.clone());
        button(crate::i18n::text("transform.preview"))
            .element_ref(&state.initial_focus)
            .disabled({
                let shell = shell.clone();
                move || busy.get() || shell.text_transform.composing()
            })
            .on_press(move |_: &()| begin(&shell, &target, texzi_search::MAX_PREVIEWS))
    };
    let accept = {
        let (shell, target) = (shell.clone(), target.clone());
        button(crate::i18n::text("transform.apply"))
            .disabled({
                let shell = shell.clone();
                move || {
                    busy.get()
                        || shell.text_transform.composing()
                        || !display.with(|result| {
                            result
                                .as_ref()
                                .is_some_and(|result| result.stats.affected_lines > 0)
                        })
                }
            })
            .on_press(move |_: &()| apply(&shell, &target))
    };
    let stamp = target.stamp;
    view()
        .gap(px(7.0))
        .child(target.format.is_none().then(|| {
            option_row()
                .child(option(
                    &shell,
                    &target,
                    crate::i18n::text("transform.sortLines"),
                    |f| f.kind == Kind::Sort,
                    |f| f.kind = Kind::Sort,
                ))
                .child(option(
                    &shell,
                    &target,
                    crate::i18n::text("transform.dedup"),
                    |f| f.kind == Kind::Deduplicate,
                    |f| f.kind = Kind::Deduplicate,
                ))
                .child(option(
                    &shell,
                    &target,
                    crate::i18n::text("transform.whitespace"),
                    |f| f.kind == Kind::Whitespace,
                    |f| f.kind = Kind::Whitespace,
                ))
                .child(option(
                    &shell,
                    &target,
                    crate::i18n::text("transform.replace"),
                    |f| f.kind == Kind::Regex,
                    |f| f.kind = Kind::Regex,
                ))
        }))
        .child(target.format.is_none().then(|| {
            option_row()
                .child(option(
                    &shell,
                    &target,
                    crate::i18n::text("transform.entire"),
                    |f| !f.selected_only,
                    |f| f.selected_only = false,
                ))
                .child(
                    option(
                        &shell,
                        &target,
                        crate::i18n::text("transform.selection"),
                        |f| f.selected_only,
                        |f| f.selected_only = true,
                    )
                    .disabled(move || !stamp.with(Stamp::has_selection)),
                )
        }))
        .child(when(
            move || form.with(|f| f.selected_only) && kind.get() != Kind::Regex,
            || text(crate::i18n::text("transform.lineScope")).text_size(px(11.0)),
        ))
        .child(
            text(move || form.with(|form| scope_caption(&scope_shell, &scope_target, form)))
                .text_size(px(11.0))
                .text_color(|| color("ink-2")),
        )
        .child(dynamic(move || {
            settings(options_shell.clone(), options_target.clone(), kind.get())
        }))
        .child(option_row().child(preview).child(accept))
        .child(when(
            move || busy.get(),
            || {
                text(crate::i18n::text("transform.preparing"))
                    .accessibility_live_region(|| LiveRegion::Polite)
            },
        ))
        .child(dynamic(move || {
            display
                .get()
                .map(|display| results(&results_shell, &results_target, &display))
        }))
}

fn panel(shell: Rc<Shell>, target: Rc<Target>) -> AnyElement {
    let state = &shell.text_transform;
    let stale = state.stale;
    let error = state.error;
    let rich = target.stamp;
    let caption = crate::i18n::format(
        "transform.group",
        &[
            ("index", &if target.second { 2 } else { 1 }),
            ("name", &target.name),
        ],
    );
    let (cancel_shell, cancel_target) = (shell.clone(), target.clone());
    let (body_shell, body_target) = (shell.clone(), target.clone());
    view()
        .absolute()
        .top(px(36.0))
        .bottom(px(8.0))
        .left(px(8.0))
        .right(px(8.0))
        .items_center()
        .z_index(4)
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .relative()
                .w(px(520.0))
                .max_w(relative(1.0))
                .max_h(relative(1.0))
                .min_h(px(0.0))
                .role(AccessibilityRole::Group)
                .label(crate::i18n::text("transform.previewLabel"))
                .child(local_glass_surface(px(13.0)))
                .child(
                    scroll().min_h(px(0.0)).max_h(relative(1.0)).child(
                        view()
                            .p(px(10.0))
                            .gap(px(7.0))
                            .child(
                                option_row()
                                    .justify_between()
                                    .child(
                                        text(crate::i18n::text("transform.title"))
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .child(button(crate::i18n::text("common.cancel")).on_press(
                                        move |_: &()| close(&cancel_shell, &cancel_target),
                                    )),
                            )
                            .child(
                                text(caption)
                                    .number_of_lines(1)
                                    .text_color(|| color("ink-2")),
                            )
                            .child(dynamic(move || {
                                if stale.get() {
                                    let (refresh_shell, refresh_target) =
                                        (body_shell.clone(), body_target.clone());
                                    let disabled =
                                        refresh_target.document(&refresh_shell).is_none();
                                    view()
                                        .gap(px(6.0))
                                        .child(
                                            text(crate::i18n::registry_text(
                                                "transform.expired",
                                                STALE,
                                            ))
                                            .text_color(|| color("error-fg"))
                                            .accessibility_live_region(|| LiveRegion::Polite),
                                        )
                                        .child(
                                            button(crate::i18n::text("transform.refresh"))
                                                .disabled(disabled)
                                                .on_press(move |_: &()| {
                                                    refresh(&refresh_shell, &refresh_target)
                                                }),
                                        )
                                } else if rich.with(|stamp| stamp.rich) {
                                    let (source_shell, source_target) =
                                        (body_shell.clone(), body_target.clone());
                                    view()
                                        .gap(px(6.0))
                                        .child(text(crate::i18n::text("transform.useSource")))
                                        .child(
                                            button(crate::i18n::text("transform.showSource"))
                                                .element_ref(
                                                    &source_shell.text_transform.initial_focus,
                                                )
                                                .on_press(move |_: &()| {
                                                    switch_to_source(&source_shell, &source_target)
                                                }),
                                        )
                                } else {
                                    editable_panel(body_shell.clone(), body_target.clone())
                                }
                            }))
                            .child(when(
                                move || error.with(Option::is_some),
                                move || {
                                    text(move || error.get().unwrap_or_default())
                                        .text_color(|| color("error-fg"))
                                        .accessibility_live_region(|| LiveRegion::Polite)
                                },
                            )),
                    ),
                ),
        )
        .into_element()
}
