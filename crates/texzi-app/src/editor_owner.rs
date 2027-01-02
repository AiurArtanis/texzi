//! Native view adapter: one Store owns the body/history, NSH caches snapshots.
use nsh_base::editor::*;
use nsh_core::prelude::*;
use std::{cell::RefCell, ops::Range, rc::Rc, sync::Arc, time::Instant};
use texzi_document as doc;
use texzi_markdown::analysis::AnalysisSnapshot;
use texzi_search::Rope;
use unicode_segmentation::UnicodeSegmentation;

mod cold_history;
mod commands;
mod files;
mod heading_spaces;
#[cfg(test)]
mod markdown_analysis_tests;
mod reorder;
mod search;
mod terminal_break;
mod tools;
pub(crate) use files::SaveError;
pub(crate) use files::{
    MAX_EDIT_BYTES, MAX_RECOVERY_TEXT_BYTES, PrepareError, PreparedFile, RecoveryText,
    SourcePreparation, check_recovery_text_size, line_limit_message,
};
pub(crate) use search::SearchScope;
pub(crate) use tools::{enclosed, paragraph_at};

// Only the latest notification on this Store can describe an insertion.
// The receiving view reads the byte from its own committed snapshot.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RichInsert {
    doc: doc::DocId,
    origin: doc::ViewId,
    revision: u64,
    at: usize,
}

pub struct Owner {
    loading_history: std::cell::Cell<bool>,
    analysis: RefCell<Option<(doc::DocId, Arc<AnalysisSnapshot>)>>,
    search_scopes: search::ScopeRegistry,
    edit_trail: RefCell<tools::EditTrail>,
    heading_spaces: heading_spaces::History,
    pending_breaks: terminal_break::History,
    store: RefCell<doc::Store>,
    changed: Signal<(u64, Option<RichInsert>)>,
    clock: Instant,
    files: RefCell<files::FileState>,
}
pub struct NativeView {
    history_target: RefCell<Option<Rc<cold_history::Target>>>,
    owner: Rc<Owner>,
    view: doc::ViewId,
    added: RefCell<tools::AddedCarets>,
    composing: Signal<bool>,
    selection_changed: Signal<u64>,
    // Scrolling can advance a Store view epoch without changing the selection.
    pointer_selection_revision: Signal<Option<u64>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CursorPosition {
    LineColumn { line: usize, column: usize },
    Multiple(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CursorFeedback {
    position: CursorPosition,
    selected: usize,
}

impl CursorFeedback {
    pub(crate) fn caption(self, compact: bool) -> String {
        let selected = self.selected;
        match self.position {
            CursorPosition::LineColumn { line, column } if selected == 0 => {
                crate::i18n::format("cursor.position", &[("line", &line), ("column", &column)])
            }
            CursorPosition::LineColumn { line, column } if compact => crate::i18n::format(
                "cursor.compact",
                &[
                    ("line", &line),
                    ("column", &column),
                    ("selected", &selected),
                ],
            ),
            CursorPosition::LineColumn { line, column } => crate::i18n::format(
                "cursor.selection",
                &[
                    ("line", &line),
                    ("column", &column),
                    ("selected", &selected),
                ],
            ),
            CursorPosition::Multiple(count) if compact && selected == 0 => {
                crate::i18n::format("cursor.multiCompact", &[("count", &count)])
            }
            CursorPosition::Multiple(count) if compact => crate::i18n::format(
                "cursor.multiCompactSelected",
                &[("count", &count), ("selected", &selected)],
            ),
            CursorPosition::Multiple(count) if selected == 0 => {
                crate::i18n::format("cursor.multi", &[("count", &count)])
            }
            CursorPosition::Multiple(count) => crate::i18n::format(
                "cursor.multiSelected",
                &[("count", &count), ("selected", &selected)],
            ),
        }
    }

    pub(crate) fn accessibility_label(self) -> String {
        let selected = self.selected;
        match self.position {
            CursorPosition::LineColumn { line, column } if selected == 0 => crate::i18n::format(
                "cursor.positionLabel",
                &[("line", &line), ("column", &column)],
            ),
            CursorPosition::LineColumn { line, column } => crate::i18n::format(
                "cursor.selectionLabel",
                &[
                    ("line", &line),
                    ("column", &column),
                    ("selected", &selected),
                ],
            ),
            CursorPosition::Multiple(count) if selected == 0 => {
                crate::i18n::format("cursor.multiLabel", &[("count", &count)])
            }
            CursorPosition::Multiple(count) => crate::i18n::format(
                "cursor.multiSelectionLabel",
                &[("count", &count), ("selected", &selected)],
            ),
        }
    }
}

fn grapheme_count(rope: &Rope, range: Range<usize>) -> usize {
    let selected = rope.byte_slice(range);
    // Store normalizes all line endings to LF, so every ASCII byte is a grapheme.
    if selected.chunks().all(str::is_ascii) {
        return selected.len_bytes();
    }
    // LF has a Unicode grapheme boundary on both sides. Keep each line
    // intact across Rope leaves so its RI, ZWJ and Indic context is preserved.
    selected
        .lines()
        .map(|line| {
            if line.chunks().all(str::is_ascii) {
                return line.len_bytes();
            }
            line.as_str().map_or_else(
                || line.to_string().graphemes(true).count(),
                |text| text.graphemes(true).count(),
            )
        })
        .sum()
}

#[cfg(windows)]
fn synthetic_caret(store: &doc::Store, view: doc::ViewId) -> Option<usize> {
    let set = &store.view(view).ok()?.selection;
    let [one] = set.selections.as_slice() else {
        return None;
    };
    (!set.rectangular && one.range().is_empty()).then_some(one.head.position.offset)
}

impl NativeView {
    pub(crate) fn change_serial(&self) -> u64 {
        self.owner.changed.get_untracked().0
    }

    pub(crate) fn publish_rich_change(
        &self,
        serial: u64,
        after: &ExternalSnapshot,
        at: Option<usize>,
    ) {
        #[cfg(windows)]
        nsh_platform_windows::synthetic_edits::flow::published(
            std::ptr::from_ref(self).addr(),
            after.revision,
            false,
        );
        // A synchronous session subscriber may already have edited or saved.
        let hint = at.and_then(|at| {
            if serial != self.change_serial() {
                return None;
            }
            self.inspect(|store, origin| {
                let view = store.view(origin).ok()?;
                let current = store.snapshot(view.doc).ok()?;
                (current.revision.0 == after.revision && view.epoch == after.view_epoch).then_some(
                    RichInsert {
                        doc: view.doc,
                        origin,
                        revision: after.revision,
                        at,
                    },
                )
            })
        });
        self.changed(hint);
        #[cfg(windows)]
        nsh_platform_windows::synthetic_edits::flow::published(
            std::ptr::from_ref(self).addr(),
            after.revision,
            true,
        );
    }

    fn changed(&self, hint: Option<RichInsert>) {
        self.owner.changed.update(|(seq, latest)| {
            *seq = seq.wrapping_add(1);
            *latest = hint;
        });
    }

    pub(crate) fn following_offset(&self, previous: u64, current: u64) -> Option<usize> {
        let hint = self.owner.changed.get_untracked().1?;
        if hint.origin == self.view
            || hint.revision != current
            || previous.checked_add(1)? != current
        {
            return None;
        }
        self.inspect(|store, view| (store.view(view).ok()?.doc == hint.doc).then_some(hint.at))
    }

    pub(crate) fn edit_scoped(
        &self,
        revision: u64,
        epoch: u64,
        edits: Vec<(Range<usize>, String)>,
        after: ExternalSelections,
        kind: doc::InputKind,
    ) -> Result<ExternalUpdate, String> {
        let mut store = self.owner.store.borrow_mut();
        let tick = self.owner.clock.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let plan = store
            .plan_view_edits(
                self.view,
                doc::Revision(revision),
                epoch,
                edits,
                after.ranges,
                after.primary,
                kind,
                tick,
            )
            .map_err(err)?;
        let previous_spaces = self.heading_spaces_in(&store, revision);
        #[cfg(windows)]
        let observed = {
            let owner = std::ptr::from_ref(self).addr();
            nsh_platform_windows::synthetic_edits::active()
                .filter(|case| case.awaiting(owner))
                .map(|case| (case, owner, synthetic_caret(&store, self.view)))
        };
        let r = store.submit_view(plan).map_err(err)?;
        #[cfg(windows)]
        if let Some((case, owner, before)) = observed {
            if let (Some(from), [delta], Some(to)) = (
                before,
                r.forward.as_slice(),
                synthetic_caret(&store, self.view),
            ) && r.changed
                && !r.is_bulk()
                && delta.eols.is_empty()
            {
                case.committed(
                    owner,
                    r.previous.0,
                    r.snapshot.revision.0,
                    from,
                    delta.range.clone(),
                    &delta.text,
                    to,
                    r.snapshot.body.len_bytes(),
                );
            } else {
                case.invalidate()
            }
        }
        if r.changed && !previous_spaces.is_empty() && !r.forward.is_empty() {
            let surviving = previous_spaces.after_source_edit(&r);
            self.record_spaces_at(&store, &r.snapshot, &surviving);
        }
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
            log::info!(
                "TX04_IME_OWNER action=submit kind={:?} previous={} revision={} bytes={}",
                kind,
                r.previous.0,
                r.snapshot.revision.0,
                r.snapshot.body.len_bytes()
            );
        }
        self.update(&store, r)
    }

    pub(crate) fn accept_page_save(&self, saved: &doc::Snapshot) -> Result<(), String> {
        self.owner
            .store
            .borrow_mut()
            .record_disk_save(saved)
            .map_err(err)?;
        self.changed(None);
        Ok(())
    }

    #[cfg(test)]
    pub fn from_text(raw: &str) -> Rc<Self> {
        let mut store = doc::Store::new(doc::HistoryBudget::default());
        let s = store
            .open_utf8(raw, doc::Profile::default(), false)
            .expect("new document");
        Self::from_store(store, s, files::FileState::default()).expect("new logical view")
    }
    fn from_store(
        mut store: doc::Store,
        s: doc::Snapshot,
        file_state: files::FileState,
    ) -> Result<Rc<Self>, String> {
        let set = doc::SelectionSet::caret(&s, 0);
        let v = store
            .open_view(
                s.doc,
                doc::ModeTag::Source,
                set.clone(),
                set.selections[0].head,
                0,
            )
            .map_err(err)?;
        Ok(Rc::new(Self {
            owner: Rc::new(Owner {
                loading_history: std::cell::Cell::new(false),
                analysis: RefCell::default(),
                search_scopes: RefCell::default(),
                edit_trail: RefCell::default(),
                heading_spaces: RefCell::default(),
                pending_breaks: RefCell::default(),
                store: RefCell::new(store),
                changed: signal((0, None)),
                clock: Instant::now(),
                files: RefCell::new(file_state),
            }),
            view: v.id,
            added: RefCell::default(),
            history_target: RefCell::default(),
            composing: signal(false),
            selection_changed: signal(0),
            pointer_selection_revision: signal(None),
        }))
    }
    pub fn buffer(self: &Rc<Self>) -> ExternalBuffer {
        ExternalBuffer(self.clone())
    }
    pub(crate) fn current_body(&self) -> Option<std::sync::Arc<doc::Body>> {
        self.body_snapshot().map(|snapshot| snapshot.body)
    }
    /// Sibling views share this Store owner. Read the current revision here so
    /// a caller finishing older work cannot reinstall an obsolete snapshot.
    pub(crate) fn markdown_analysis(&self) -> Result<Arc<AnalysisSnapshot>, String> {
        let (snapshot, _) = self.search_snapshot()?;
        let mut slot = self.owner.analysis.borrow_mut();
        if let Some((doc, analysis)) = slot.as_ref()
            && *doc == snapshot.doc
            && analysis.revision() == snapshot.revision.0
        {
            return Ok(analysis.clone());
        }
        let analysis = Arc::new(AnalysisSnapshot::new(
            snapshot.revision.0,
            snapshot.body.source().clone(),
        ));
        *slot = Some((snapshot.doc, analysis.clone()));
        Ok(analysis)
    }
    pub(crate) fn body_snapshot(&self) -> Option<doc::Snapshot> {
        self.track();
        let store = self.owner.store.borrow();
        let view = store.view(self.view).ok()?;
        store.snapshot(view.doc).ok()
    }
    pub fn is_composing(&self) -> bool {
        self.composing.get()
    }
    pub fn set_composing(&self, active: bool) {
        self.composing.set(active);
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
            log::info!("TX05_COMPOSITION view={:?} active={}", self.view, active);
        }
    }
    #[cfg(test)]
    pub fn fixture(raw: &str) -> Rc<Self> {
        Self::from_text(raw)
    }
    pub(crate) fn inspect<R>(&self, f: impl FnOnce(&doc::Store, doc::ViewId) -> R) -> R {
        f(&self.owner.store.borrow(), self.view)
    }
    pub(crate) fn has_single_caret(&self) -> bool {
        self.track();
        self.selection_changed.get();
        self.owner.store.borrow().view(self.view).is_ok_and(|view| {
            matches!(
                view.selection.selections.as_slice(),
                [selection] if selection.anchor.position.offset == selection.head.position.offset
            )
        })
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.track();
        self.selection_changed.get();
        self.owner.store.borrow().view(self.view).is_ok_and(|view| {
            view.selection
                .selections
                .iter()
                .any(|selection| !selection.range().is_empty())
        })
    }

    pub(crate) fn cursor_status(&self) -> Option<String> {
        Some(self.cursor_feedback(Some(0))?.caption(false))
    }

    /// Rich selections supply a count from the displayed document because
    /// their mapped source spans can include hidden Markdown punctuation.
    pub(crate) fn cursor_feedback(
        &self,
        visible_selected: Option<usize>,
    ) -> Option<CursorFeedback> {
        self.track();
        self.selection_changed.get();
        let store = self.owner.store.borrow();
        let view = store.view(self.view).ok()?;
        let selection = &view.selection;
        let snapshot = store.snapshot(view.doc).ok()?;
        let body = &snapshot.body;
        let selected = visible_selected.unwrap_or_else(|| {
            selection
                .selections
                .iter()
                .map(doc::Selection::range)
                .filter(|range| !range.is_empty())
                .map(|range| grapheme_count(body.source(), range))
                .sum()
        });
        if selection.selections.len() > 1 {
            return Some(CursorFeedback {
                position: CursorPosition::Multiple(selection.selections.len()),
                selected,
            });
        }
        let head = selection
            .selections
            .get(selection.primary)?
            .head
            .position
            .offset;
        let (line, scalar_column) = body.line_column(head).ok()?;
        let start = body.logical_line_bytes(line - 1)?.start;
        let column = if head - start == scalar_column - 1 {
            scalar_column
        } else {
            grapheme_count(body.source(), start..head) + 1
        };
        Some(CursorFeedback {
            position: CursorPosition::LineColumn { line, column },
            selected,
        })
    }

    pub(crate) fn notify_cursor_selection(&self) {
        batch(|| {
            self.clear_pointer_selection();
            self.selection_changed
                .update(|value| *value = value.wrapping_add(1));
        });
    }

    pub(crate) fn note_pointer_selection(&self, revision: u64) {
        self.pointer_selection_revision.set(Some(revision));
    }

    pub(crate) fn selection_from_pointer(&self, revision: u64) -> bool {
        self.pointer_selection_revision.get() == Some(revision)
    }

    pub(crate) fn clear_pointer_selection(&self) {
        self.pointer_selection_revision.set(None);
    }
    pub fn trace_state(&self, action: &str) {
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() != Some(std::ffi::OsStr::new("1")) {
            return;
        }
        let store = self.owner.store.borrow();
        if let Ok(v) = store.view(self.view) {
            if let (Ok(s), Ok((undo, redo)), Ok(dirty)) = (
                store.snapshot(v.doc),
                store.history_depth(v.doc),
                store.dirty(v.doc),
            ) {
                log::info!(
                    "TX05_VIEW action={} revision={} token={:?} bytes={} undo={} redo={} dirty={}",
                    action,
                    s.revision.0,
                    s.token,
                    s.body.len_bytes(),
                    undo,
                    redo,
                    dirty
                );
            }
        }
    }
    pub fn sibling(&self) -> Result<Rc<Self>, String> {
        self.sibling_mode(doc::ModeTag::Rich)
    }
    pub fn sibling_source(&self) -> Result<Rc<Self>, String> {
        self.sibling_mode(doc::ModeTag::Source)
    }
    fn sibling_mode(&self, mode: doc::ModeTag) -> Result<Rc<Self>, String> {
        let mut store = self.owner.store.borrow_mut();
        let source = store.view(self.view).map_err(err)?;
        let v = store
            .open_view(
                source.doc,
                mode,
                source.selection,
                source.scroll,
                source.pixel_bias,
            )
            .map_err(err)?;
        Ok(Rc::new(Self {
            owner: self.owner.clone(),
            view: v.id,
            added: RefCell::default(),
            history_target: RefCell::default(),
            composing: signal(false),
            selection_changed: signal(0),
            pointer_selection_revision: signal(None),
        }))
    }
    fn read(&self, store: &doc::Store) -> Result<ExternalSnapshot, String> {
        let v = store.view(self.view).map_err(err)?;
        let s = store.snapshot(v.doc).map_err(err)?;
        Ok(ExternalSnapshot {
            revision: s.revision.0,
            view_epoch: v.epoch,
            rope: s.body.source().clone(),
            rectangular: v.selection.rectangular,
            wrap_ends: if v.selection.rectangular {
                v.selection
                    .selections
                    .iter()
                    .map(|s| s.ends_at_wrap)
                    .collect()
            } else {
                Vec::new()
            },
            selections: ExternalSelections {
                primary: v.selection.primary,
                ranges: v
                    .selection
                    .selections
                    .iter()
                    .map(|s| (s.anchor.position.offset, s.head.position.offset))
                    .collect(),
            },
        })
    }
    fn update(&self, store: &doc::Store, r: doc::Receipt) -> Result<ExternalUpdate, String> {
        self.advance_search_scopes(&r);
        if r.is_bulk() {
            return Ok(ExternalUpdate {
                snapshot: self.read(store)?,
                edits: None,
            });
        }
        // Document deltas use the same old version; descending order is sequential.
        let edits = r
            .forward
            .into_iter()
            .rev()
            .map(|d| (d.range, d.text))
            .collect();
        Ok(ExternalUpdate {
            snapshot: self.read(store)?,
            edits: Some(edits),
        })
    }
    fn history_update(
        &self,
        store: &doc::Store,
        r: doc::Receipt,
        undo: bool,
    ) -> Result<ExternalUpdate, String> {
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
            log::info!(
                "TX04_IME_OWNER action={} previous={} revision={} bytes={}",
                if undo { "undo" } else { "redo" },
                r.previous.0,
                r.snapshot.revision.0,
                r.snapshot.body.len_bytes()
            );
        }
        self.update(store, r)
    }
}
fn err(e: doc::Error) -> String {
    format!("{e:?}")
}
impl ExternalDocument for NativeView {
    fn request_history(
        self: Rc<Self>,
        revision: u64,
        epoch: u64,
        undo: bool,
    ) -> Result<Option<ExternalUpdate>, String> {
        self.request_owned_history(revision, epoch, undo)
    }
    fn composition_changed(&self, active: bool) {
        self.set_composing(active)
    }
    fn snapshot(&self) -> Result<ExternalSnapshot, String> {
        self.read(&self.owner.store.borrow())
    }
    fn edit(
        &self,
        revision: u64,
        epoch: u64,
        edits: Vec<(Range<usize>, String)>,
        after: ExternalSelections,
        kind: ExternalEditKind,
    ) -> Result<ExternalUpdate, String> {
        let kind = match kind {
            ExternalEditKind::Typing => doc::InputKind::Typing,
            ExternalEditKind::ImeCommit => doc::InputKind::ImeCommit,
            _ => doc::InputKind::Structural,
        };
        self.edit_scoped(revision, epoch, edits, after, kind)
    }
    fn history(&self, revision: u64, epoch: u64, undo: bool) -> Result<ExternalUpdate, String> {
        let mut store = self.owner.store.borrow_mut();
        let v = store.view(self.view).map_err(err)?;
        if store.snapshot(v.doc).map_err(err)?.revision.0 != revision {
            return Err("StaleRevision".into());
        }
        let r = if undo {
            store.undo_view(self.view, epoch)
        } else {
            store.redo_view(self.view, epoch)
        }
        .map_err(err)?;
        self.history_update(&store, r, undo)
    }
    fn select(
        &self,
        revision: u64,
        epoch: u64,
        selections: ExternalSelections,
    ) -> Result<ExternalSnapshot, String> {
        self.apply_selection(revision, epoch, selections, false, None)
    }
    fn select_from_pointer(
        &self,
        revision: u64,
        epoch: u64,
        selections: ExternalSelections,
    ) -> Result<ExternalSnapshot, String> {
        self.apply_selection(revision, epoch, selections, true, None)
    }
    fn select_rectangle(
        &self,
        revision: u64,
        epoch: u64,
        selections: ExternalSelections,
        pointer: bool,
    ) -> Result<ExternalSnapshot, String> {
        self.apply_selection(revision, epoch, selections, pointer, Some(&[]))
    }
    fn select_rectangle_with_wraps(
        &self,
        revision: u64,
        epoch: u64,
        selections: ExternalSelections,
        pointer: bool,
        wrap_ends: &[bool],
    ) -> Result<ExternalSnapshot, String> {
        self.apply_selection(revision, epoch, selections, pointer, Some(wrap_ends))
    }
    fn can_history(&self) -> (bool, bool) {
        let s = self.owner.store.borrow();
        s.view(self.view)
            .and_then(|v| s.history_depth(v.doc))
            .map(|(u, r)| (u > 0, r > 0))
            .unwrap_or_default()
    }
    fn fence(&self) {
        let mut s = self.owner.store.borrow_mut();
        if let Ok(v) = s.view(self.view) {
            let _ = s.fence(v.doc, doc::FenceReason::Navigation);
        }
    }
    fn track(&self) {
        self.owner.changed.get();
    }
    fn notify(&self) {
        self.changed(None);
    }
}

fn normalize_ranges(
    s: &doc::Snapshot,
    selections: ExternalSelections,
    wrap_ends: Option<&[bool]>,
) -> Result<doc::SelectionSet, String> {
    doc::normalize_selections(
        s,
        doc::SelectionSet {
            primary: selections.primary,
            rectangular: wrap_ends.is_some(),
            selections: selections
                .ranges
                .into_iter()
                .enumerate()
                .map(|(i, (a, h))| doc::Selection {
                    ends_at_wrap: wrap_ends.and_then(|w| w.get(i)) == Some(&true),
                    anchor: doc::Anchor {
                        position: doc::SourceByte::at(s, a),
                        affinity: doc::Affinity::After,
                    },
                    head: doc::Anchor {
                        position: doc::SourceByte::at(s, h),
                        affinity: doc::Affinity::After,
                    },
                })
                .collect(),
        },
    )
    .map_err(err)
}

impl NativeView {
    /// Preview the Store's overlap and direction rules before projecting
    /// multiple text ranges. No view epoch or history changes during planning.
    pub(crate) fn normalized_text_selection(
        &self,
        selections: ExternalSelections,
    ) -> Result<ExternalSelections, String> {
        let snapshot = self.body_snapshot().ok_or("未能读取原稿")?;
        let set = normalize_ranges(&snapshot, selections, None)?;
        Ok(ExternalSelections {
            primary: set.primary,
            ranges: set
                .selections
                .into_iter()
                .map(|s| (s.anchor.position.offset, s.head.position.offset))
                .collect(),
        })
    }

    fn apply_selection(
        &self,
        revision: u64,
        epoch: u64,
        selections: ExternalSelections,
        pointer: bool,
        wrap_ends: Option<&[bool]>,
    ) -> Result<ExternalSnapshot, String> {
        let mut store = self.owner.store.borrow_mut();
        let v = store.view(self.view).map_err(err)?;
        let s = store.snapshot(v.doc).map_err(err)?;
        if s.revision.0 != revision {
            return Err("StaleRevision".into());
        }
        if v.epoch != epoch {
            return Err("StaleView".into());
        }
        let set = normalize_ranges(&s, selections, wrap_ends)?;
        let changed = set != v.selection;
        if changed {
            self.note_added_carets(revision, &v.selection, &set);
            store.set_selection(v.id, v.epoch, set).map_err(err)?;
        }
        let snapshot = self.read(&store)?;
        drop(store);
        batch(|| {
            if changed {
                self.notify_cursor_selection();
            }
            if pointer {
                self.note_pointer_selection(snapshot.revision);
            }
        });
        Ok(snapshot)
    }
}

#[cfg(test)]
mod cursor_feedback_tests {
    use super::*;

    #[test]
    fn cursor_feedback_counts_disjoint_selections_and_restores_the_total_on_undo() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let source = NativeView::fixture("river\r\nriver\nriver\n折光云母e\u{301}👩🏽‍💻");
        let select = |ranges| {
            let now = source.snapshot().unwrap();
            source
                .select(
                    now.revision,
                    now.view_epoch,
                    ExternalSelections { ranges, primary: 0 },
                )
                .unwrap()
        };
        let status = || source.cursor_feedback(None).unwrap();
        assert!(!source.has_selection());
        select(vec![(0, 5), (6, 11), (12, 17)]);
        assert!(source.has_selection());
        assert_eq!(status().caption(false), "3 个光标（已选 15）");
        assert_eq!(status().caption(true), "3 光标·选15");

        let mixed = select(vec![(5, 0), (6, 11), (12, 12)]);
        assert_eq!(status().accessibility_label(), "3 个光标，共选中 10 个字符");
        source
            .edit(
                mixed.revision,
                mixed.view_epoch,
                vec![(0..5, "R".into()), (6..11, "R".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(1, 1), (3, 3), (4, 4)],
                },
                ExternalEditKind::Other,
            )
            .unwrap();
        assert!(!source.has_selection());
        assert_eq!(status().caption(true), "3 光标");
        assert_eq!(status().accessibility_label(), "3 个光标（无选中字符）");
        source.undo_redo(true).unwrap();
        assert_eq!(status().selected, 10);
        assert_eq!(source.snapshot().unwrap().selections, mixed.selections);

        select(vec![(0, 6)]);
        assert_eq!(status().caption(false), "行 2，列 1（已选 6）");
        select(vec![(11, 12)]);
        assert_eq!(status().selected, 1);
        let last = "river\nriver\nriver\n".len();
        select(vec![(last, mixed.rope.len_bytes())]);
        assert_eq!(status().selected, 6);
    }

    #[test]
    fn rope_selection_graphemes_match_contiguous_unicode_across_leaves() {
        let sample = "A河e\u{301}👩🏽‍💻🇨🇳🇵🇱क्\u{0937}\n".repeat(320);
        let rope = Rope::from_str(&sample);
        assert!(rope.chunks().count() > 1);
        for range in [0..sample.len(), 1..sample.len() - 1] {
            assert_eq!(
                grapheme_count(&rope, range.clone()),
                sample[range].graphemes(true).count()
            );
        }
    }
}
