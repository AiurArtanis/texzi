//! What the view draws around the caret. A blank line gets a place of its own,
//! and in live mode the leaf at the caret appears as its source. Switching the
//! place only redraws: the Store, its revision and its history stay the same.
use super::{
    EditorState, EditorStateConfig, ExternalDocument, ExternalSelections, ExternalSnapshot,
    ModeGate, NodeSelection, Projection, RichOwner, Selection, TextSelection, Transaction,
    mode_selection, parallel,
    quiet_clipboard::Selected,
    restored_selection, slash,
    structure::{before_blanks, behind_blanks, shown, whole_blocks},
};
use crate::rich_projection::{
    equations,
    focus::{Opened, Outside, Place},
};
use nsh_base::rich_editor::{
    model::{Mark, Schema},
    state::KeyEvent,
    tables::CellSelection,
    transform::{MapResult, Mappable, StepMap},
    view::InputEvent,
};
use nsh_core::{
    element::Answer,
    prelude::{ClipboardWrite, set_clipboard, spawn},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
};
use texzi_document::{InputKind, StateToken};
use texzi_markdown::edit::{
    self, Caret, Command, Decline, Outcome, Plan, cell,
    tree::{Kind, line_end, line_start},
};
use unicode_segmentation::UnicodeSegmentation;

#[cfg(test)]
mod tests;

/// The caret is in markup that only this display has.
pub(super) const NOTHING_HERE: &str = "此处没有可以这样修改的文字；原文未变";

/// Why the shell offers the source of the row at the caret, and the revision
/// that this is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowOffer {
    /// A paste wrote its bars as text. The other reading takes it back first.
    Escaped(u64),
    /// A cell could not take an edit without moving its border, and where the
    /// caret was in it.
    Refused(u64, Caret),
}

impl RowOffer {
    fn revision(self) -> u64 {
        let (Self::Escaped(revision) | Self::Refused(revision, _)) = self;
        revision
    }
}

/// The display state of one view. Nothing here is saved or undone.
#[derive(Default)]
pub(super) struct Live {
    /// Show the leaf at the caret as its source.
    source: Cell<bool>,
    /// The user works in this view: since the first input or a switch from the
    /// source at their caret, until Escape.
    engaged: Cell<bool>,
    /// The pointer is down; nothing may move below it.
    pub(super) pressed: Cell<bool>,
    /// The marks of a long paragraph are not around the caret because of that.
    pub(super) marks_wait: Cell<bool>,
    /// The last press changed what is drawn below the pointer.
    moved: Cell<bool>,
    /// An input is being handled. The display settles when it is complete.
    busy: Cell<bool>,
    /// The visible caret is only the closest place to the Store's own.
    lent: Cell<bool>,
    /// The revision and the epoch at which the ordinary display was put back. A
    /// caret that is still the same one did not come in from elsewhere.
    rest: Cell<Option<(u64, u64)>>,
    /// The marker of an item that was typed just now, by the state of the text
    /// and its end. Until a space follows it can still become other text.
    marker: Cell<Option<(StateToken, usize)>>,
    /// A line without text that still belongs to a paragraph, by the state and
    /// the caret: Shift+Enter began it, or its last character went.
    open_line: Cell<Option<(StateToken, usize)>>,
    /// A key is being handled.
    pub(super) keyed: Cell<bool>,
    /// The key that is being handled deletes backwards or forwards from a
    /// caret. At the edge of a text it joins two of them.
    pub(super) joins: Cell<Option<bool>>,
    /// Text with bars is being pasted into a cell: the revision before it, and
    /// how many bars were text in this row.
    pub(super) pasted: Cell<Option<(u64, usize)>>,
    /// What the last cut put on the clipboard, until that has it. What only the
    /// shown source has comes with a number: no other cut answers for it.
    cut: RefCell<Option<(Option<u64>, Selected)>>,
    cuts: Cell<u64>,
    /// Which blank lines had a row, for undo and redo to the same state.
    rows: RefCell<HashMap<StateToken, Vec<usize>>>,
}

impl RichOwner {
    /// Each input of the mounted view, before the view reads the state.
    pub(super) fn input(&self, event: InputEvent<'_>) -> bool {
        let live = &self.live;
        match event {
            InputEvent::PointerDown { clicks } => {
                live.pressed.set(true);
                clicks > 1 && live.moved.get()
            }
            InputEvent::PointerUp => {
                live.pressed.set(false);
                live.engaged.set(true);
                let settled = self.settle();
                let marked = live.marks_wait.take();
                if marked {
                    // The view asks for them once more.
                    self.session.update_state(self.session.state());
                }
                live.moved.set(settled || marked);
                false
            }
            InputEvent::Done => {
                live.keyed.set(false);
                live.joins.set(None);
                live.busy.set(false);
                self.offer_row_of_paste();
                self.settle();
                false
            }
            InputEvent::Cut => {
                *live.cut.borrow_mut() = Selected::of(self).map(|cut| (None, cut));
                true
            }
            InputEvent::CutWritten(written) => self.gives_up_cut(None, written),
            _ if self.composing() => false,
            InputEvent::Key(event) => {
                // Escape only leaves. Once nothing is open here, it is for the
                // selection and for the window around the view.
                let shows = event.key != "Escape";
                if shows && !(event.ctrl || event.mod_key || event.alt || event.meta) {
                    self.engage();
                }
                live.busy.set(true);
                live.keyed.set(true);
                self.key(event)
            }
            InputEvent::Text { text, composed } => {
                live.pressed.set(false);
                self.engage();
                live.busy.set(true);
                self.typed(text, composed)
            }
            InputEvent::Paste { text, html } => {
                self.engage();
                live.busy.set(true);
                self.expect_bars();
                if self.paste(text, html) {
                    return true;
                }
                // The other ways read the text, if there are bars in it.
                if text.contains('|') {
                    self.knows_bars(text);
                }
                self.plain();
                false
            }
            _ => false,
        }
    }

    pub(super) fn engaged(&self) -> bool {
        self.live.engaged.get()
    }

    /// How many bars are text in the row of the cell that holds the caret. Those
    /// that are selected go when something is written there.
    fn bars_as_text(&self) -> Option<usize> {
        let current = self.current()?;
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return None;
        };
        let p = self.projection.borrow();
        let row = p.row_lines(head)?.row;
        let text = p.source.get(row.clone())?;
        let (bars, over) = (cell::bars(text), Caret { anchor, head }.range());
        let stays = |&(at, _): &(usize, &str)| {
            bars.binary_search(&at).is_err() && !over.contains(&(row.start + at))
        };
        Some(text.match_indices('|').filter(stays).count())
    }

    /// Before a paste into a cell: bars in what it brings can be read in two
    /// ways. In the source of a row they are what they are.
    pub(super) fn expect_bars(&self) {
        let bars = self.bars_as_text().filter(|_| !self.in_row());
        let revision = self.revision.get_untracked();
        self.live.pasted.set(bars.map(|bars| (revision, bars)));
    }

    /// What is pasted there. Bars that have their escape where they come from
    /// are text, whoever reads them.
    pub(super) fn knows_bars(&self, markdown: &str) {
        if cell::escape_bars("", markdown) == markdown {
            self.live.pasted.set(None);
        }
    }

    /// Whichever way a paste took, the reader hears of bars that it wrote as
    /// text, and can have them as bars instead.
    pub(super) fn offer_row_of_paste(&self) {
        let revision = self.revision.get_untracked();
        if let Some((before, bars)) = self.live.pasted.take()
            && before.checked_add(1) == Some(revision)
            && self.bars_as_text().is_some_and(|now| now > bars)
        {
            self.row_offer.set(Some(RowOffer::Escaped(revision)));
        }
    }

    /// An edit of the text in one cell. The other cells of the row stay as they
    /// are, or nothing is written and the reader can edit the row instead.
    pub(super) fn in_cell(&self, range: Range<usize>, text: &str) -> Result<Plan, &'static str> {
        let p = self.projection.borrow();
        let lines = p.row_lines(range.start);
        let plan = lines.and_then(|lines| cell::write(&p.source, &lines, range, text));
        plan.ok_or_else(|| {
            let ranges = self.current().map(|current| current.selections.ranges);
            if let Some(&[(anchor, head)]) = ranges.as_deref() {
                let revision = self.revision.get_untracked();
                let refused = RowOffer::Refused(revision, Caret { anchor, head });
                self.row_offer.set(Some(refused));
            }
            crate::i18n::text("table.cellBordersWouldMove")
        })
    }

    /// From now on the caret's place shows. The input that starts it finds the
    /// place already there.
    pub(super) fn engage(&self) {
        if !self.live.engaged.replace(true) {
            self.settle();
        }
    }

    /// After a switch from the source view its caret keeps the exact place,
    /// which only a display with the source at the caret can show.
    pub(super) fn adopt(&self, source: &ExternalSelections) -> Result<(), String> {
        let &[(anchor, head)] = source.ranges.as_slice() else {
            return Ok(());
        };
        // A list selected as one object keeps the markers it owns.
        if whole_blocks(&self.projection.borrow(), source)
            && self.shows_exactly(&self.session.state(), source)
        {
            return self.select_exactly(source);
        }
        if !self.live.source.get() {
            return Ok(());
        }
        // A new document opens at its start, unless a blank line is there.
        let start = (anchor, head) == (0, 0)
            && !self
                .projection
                .borrow()
                .source
                .trim_start_matches([' ', '\t'])
                .starts_with('\n');
        if start || self.session.state().selection().as_node().is_some() {
            return Ok(());
        }
        self.live.engaged.set(true);
        let rows = self.recorded_rows();
        if !self.place(&mut self.projection.borrow_mut(), anchor, head, &rows) {
            return Ok(());
        }
        self.select_exactly(source)?;
        self.redraw(&self.session.state(), source, None);
        Ok(())
    }

    /// The Store gets exactly this selection, and the view one beside it until
    /// the source of that place shows.
    fn select_nearby(&self, anchor: usize, head: usize) -> Result<(), String> {
        let source = ExternalSelections {
            primary: 0,
            ranges: vec![(anchor, head)],
        };
        let state = self.session.state();
        let selection = restored_selection(&self.projection.borrow(), &source);
        let mut tr = state.tr();
        tr.set_selection(selection.ok_or("选区暂不能保真映射，已保留原选区")?);
        let applied = state.apply_transaction(tr).map_err(|e| e.to_string())?;
        self.select_exactly(&source)?;
        self.session.commit(applied.0, &applied.1);
        Ok(())
    }

    fn select_exactly(&self, source: &ExternalSelections) -> Result<(), String> {
        let current = self.native.snapshot()?;
        let selected = self
            .native
            .select(current.revision, current.view_epoch, source.clone())?;
        self.epoch.set(selected.view_epoch);
        Ok(())
    }

    pub(super) fn composing(&self) -> bool {
        self.session.composing() || self.native.is_composing()
    }

    pub(super) fn current(&self) -> Option<ExternalSnapshot> {
        self.native.snapshot().ok().filter(|current| {
            current.revision == self.revision.get_untracked()
                && current.view_epoch == self.epoch.get()
        })
    }

    /// Shows the place of the Store's caret. True if the display changed.
    pub(super) fn settle(&self) -> bool {
        let live = &self.live;
        if !live.engaged.get() || live.pressed.get() || live.busy.get() || self.composing() {
            return false;
        }
        let Some(current) = self.current() else {
            return false;
        };
        let state = self.session.state();
        let Ok(mut projection) = self.projection.try_borrow_mut() else {
            return false;
        };
        let text = self.session.is_editable()
            && (state.selection().as_text().is_some() || state.selection().is_gap_cursor());
        let place = match current.selections.ranges.as_slice() {
            &[(anchor, head)] if text && !self.enters_formula(&state) => Some((anchor, head)),
            _ => None,
        };
        if projection.doc != *state.doc()
            || place.is_some_and(|(anchor, head)| projection.holds_focus(anchor, head))
        {
            return false;
        }
        let outside = projection.focused().map(|focus| focus.outside);
        let rows = projection
            .focused()
            .map_or(Vec::new(), |focus| focus.rows.clone());
        let shown =
            place.is_some_and(|(anchor, head)| self.place(&mut projection, anchor, head, &rows));
        if !shown {
            if place.is_none() || outside.is_some() {
                projection.opened = Opened::Nothing;
            }
            if outside.is_none() {
                return false;
            }
            projection.unfocus();
        }
        let stayed = live.rest.take() == Some((current.revision, current.view_epoch));
        let mut selections = current.selections;
        // At either end of a leaf the caret comes in outside its markup.
        let end = place.filter(|_| !stayed).and_then(|_| end_of_text(&state));
        if shown
            && let Some(end) = end
            && let Some(at) = projection.beyond_markup(selections.ranges[0].1, end)
        {
            let beyond = ExternalSelections {
                ranges: vec![(at, at)],
                ..selections.clone()
            };
            if self.select_exactly(&beyond).is_ok() {
                selections = beyond;
            }
        }
        drop(projection);
        self.redraw(&state, &selections, outside.as_ref());
        true
    }

    /// `$$` at the start of a paragraph waits for its closing pair, escaped in
    /// the source. It becomes a formula, which has an editor of its own.
    fn enters_formula(&self, state: &EditorState) -> bool {
        let head = state.selection().resolved_head();
        head.depth > 0
            && self.equation_prefix.get()
                == Some((self.revision.get_untracked(), head.start(head.depth)))
    }

    /// Focuses the projection where this view shows more than the ordinary
    /// display does. What was opened closes once the caret is elsewhere.
    pub(super) fn place(
        &self,
        p: &mut Projection,
        anchor: usize,
        head: usize,
        rows: &[usize],
    ) -> bool {
        if !self.live.engaged.get() {
            return false;
        }
        if let Opened::Row(start) = p.opened {
            if p.show_row_at(anchor, head, start) {
                return true;
            }
            // With another number of bars than the line below it, a header row
            // is a paragraph for a while. It opens again with its last bar.
            let line = line_start(&p.source, head);
            if line != line_start(&p.source, start) && line != line_end(&p.source, start) + 1 {
                p.opened = Opened::Nothing;
            }
        }
        let shown = if self.live.source.get() {
            p.show_source_at(anchor, head, rows)
        } else {
            anchor == head && p.show_blank_line_at(head, rows)
        };
        if let Opened::Image(at) = p.opened {
            let place = p.focused().map(|focus| &focus.place);
            let there = place.is_some_and(|place| {
                matches!(place, Place::Leaf { .. }) && place.extent().contains(&at)
            });
            if !there {
                p.opened = Opened::Nothing;
            }
        }
        shown
    }

    /// The current Store state keeps these rows for undo and redo.
    pub(super) fn record_rows(&self, rows: &[usize]) {
        let Some(token) = self.state_token() else {
            return;
        };
        let mut recorded = self.live.rows.borrow_mut();
        if rows.is_empty() {
            recorded.remove(&token);
        } else if recorded.insert(token, rows.to_vec()).is_none()
            && recorded.len().is_multiple_of(64)
        {
            self.native.inspect(|store, view| {
                if let Ok(view) = store.view(view)
                    && let Ok(live) = store.retained_state_tokens(view.doc)
                {
                    *recorded = live
                        .filter_map(|key| recorded.remove(&key).map(|rows| (key, rows)))
                        .collect();
                }
            });
        }
    }

    pub(super) fn recorded_rows(&self) -> Vec<usize> {
        self.state_token()
            .and_then(|token| self.live.rows.borrow().get(&token).cloned())
            .unwrap_or_default()
    }

    /// Returns to the ordinary display, for commands that work on it. The
    /// Store's caret stays; the next `settle` shows its place again.
    pub(super) fn plain(&self) {
        let outside = self
            .projection
            .borrow()
            .focused()
            .map(|focus| focus.outside);
        let Some(outside) = outside else { return };
        let Some(current) = self.current() else {
            return;
        };
        self.projection.borrow_mut().unfocus();
        self.live
            .rest
            .set(Some((current.revision, current.view_epoch)));
        self.redraw(&self.session.state(), &current.selections, Some(&outside));
    }

    /// The ordinary display, until the next input to the view.
    pub(super) fn show_plainly(&self) {
        self.live.engaged.set(false);
        self.close_opened();
        self.plain();
    }

    fn close_opened(&self) {
        self.projection.borrow_mut().opened = Opened::Nothing;
    }

    /// The state that commands work on: the ordinary display with the same
    /// selection. The view itself does not change.
    pub(super) fn plain_context<T>(
        &self,
        read: impl FnOnce(&EditorState, &Projection) -> T,
    ) -> Option<T> {
        let state = self.session.state();
        {
            let p = self.projection.try_borrow().ok()?;
            if p.focused().is_none() {
                return Some(read(&state, &p));
            }
        }
        let mut p = self.projection.try_borrow_mut().ok()?;
        let current = self.current()?;
        p.plainly(|p| {
            let mut config = EditorStateConfig::new(state.schema().clone())
                .doc_like(p.doc.clone(), &state)
                .plugins(state.plugins().to_vec());
            if let Some(selection) = mode_selection(p, &current.selections) {
                config = config.selection(selection);
            }
            let state = EditorState::create(config).ok()?;
            Some(read(&state, p))
        })
    }

    /// Returns to the ordinary display for a key or a command that works there.
    /// Refused if the caret's place exists in this view only: the caret would
    /// be lent to a neighbour, and the edit would change that one.
    pub(super) fn plain_in_place(&self) -> Result<(), String> {
        let place = {
            let p = self.projection.borrow();
            p.focused().map(|focus| {
                (
                    focus.place.extent(),
                    matches!(focus.place, Place::Blank { .. }),
                )
            })
        };
        self.plain();
        let Some((extent, blank)) = place else {
            return Ok(());
        };
        let head = self.session.state().selection().head();
        let p = self.projection.borrow();
        let lines = line_start(&p.source, extent.start)..=line_end(&p.source, extent.end);
        // A cell without text has no byte to go by.
        if p.source_position(head).is_none_or(|at| lines.contains(&at)) {
            return Ok(());
        }
        Err(if blank {
            "光标在两段之间的空行上，请先输入文字再使用此命令；原文未变"
        } else {
            NOTHING_HERE
        }
        .into())
    }

    /// The caret's blank line, if only this view gives it a row.
    pub(super) fn blank_without_row(&self) -> Option<usize> {
        let mut p = self.projection.try_borrow_mut().ok()?;
        let Place::Blank { line } = &p.focused()?.place else {
            return None;
        };
        let at = line.start;
        p.plainly(|p| p.rich_position(at).is_none()).then_some(at)
    }

    /// Before a command: the ordinary display, which has every place that a
    /// command can change. `finish_command` shows the caret's place again.
    pub(super) fn begin_command(&self) -> Result<(), String> {
        let busy = self.live.busy.replace(true);
        let ready = self.plain_in_place();
        if ready.is_err() {
            self.live.busy.set(busy);
            self.settle();
        }
        ready
    }

    /// Runs an insertion that puts the ordinary display back by itself.
    pub(super) fn finishing<T>(&self, run: impl FnOnce() -> T) -> T {
        self.live.busy.set(true);
        let result = run();
        self.finish_command();
        result
    }

    pub(super) fn finish_command(&self) {
        self.live.busy.set(false);
        if self.live.source.get() {
            self.live.engaged.set(true);
        }
        self.settle();
    }

    /// Markdown at the caret's blank line. The caret goes `back` bytes in
    /// front of the end of what is written.
    pub(super) fn write_on_blank(&self, markdown: &str, back: usize) -> Result<(), String> {
        const STALE: &str = "光标位置已变化，请重试；原文未变";
        let current = self.current().ok_or(STALE)?;
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return Err(STALE.into());
        };
        let reply = {
            let p = self.projection.borrow();
            if markdown.contains('\n') {
                edit::paste(&p.source, Caret { anchor, head }, markdown)
            } else {
                edit::type_on_blank(&p.source, head, markdown)
            }
        };
        match reply {
            Ok(Outcome::Edit(mut plan)) => {
                plan.caret = Caret::at(plan.caret.head - back);
                Ok(self.commit_plan(&current, plan, InputKind::Structural)?)
            }
            Err(Decline::Refused(reason)) => Err(reason.into()),
            _ => Err("此处不能保真插入该内容，原文未变".into()),
        }
    }

    /// Publishes the projection's display. No source is written.
    pub(super) fn redraw(
        &self,
        old: &EditorState,
        source: &ExternalSelections,
        outside: Option<&Outside>,
    ) {
        let mut projection = self.projection.borrow_mut();
        let changed = shown(old, &mut projection).map(|mut tr| {
            // The projection has the tree of the transaction now. A selection
            // in an equal one would make each look at it compare both.
            let selection = kept(&projection, old.selection(), outside)
                .or_else(|| parallel::restore(&projection, source))
                .or_else(|| mode_selection(&projection, source));
            if let Some(selection) = selection {
                tr.set_selection(selection);
            }
            tr
        });
        let doc = projection.doc.clone();
        drop(projection);
        nsh_core::prelude::batch(|| self.publish_display(old, changed, doc));
        self.lend_caret(&self.session.state(), source);
    }

    fn publish_display(
        &self,
        old: &EditorState,
        changed: Result<Transaction, String>,
        doc: nsh_base::rich_editor::model::Node,
    ) {
        self.display.update(|shown| *shown = shown.wrapping_add(1));
        match changed.and_then(|tr| old.apply_transaction(tr).map_err(|error| error.to_string())) {
            Ok((next, applied)) if *next.doc() == doc => self.session.commit(next, &applied),
            result => {
                if let Err(error) = result {
                    log::warn!("rich display rebuilt: {error}");
                }
                let config = EditorStateConfig::new(old.schema().clone())
                    .doc(doc)
                    .plugins(old.plugins().to_vec());
                match EditorState::create(config) {
                    Ok(next) => self.session.update_state(next),
                    Err(error) => log::error!("rich display lost: {error}"),
                }
            }
        }
    }

    /// Notes whether the visible caret stands for another one in the Store.
    pub(super) fn lend_caret(&self, state: &EditorState, source: &ExternalSelections) {
        self.live.lent.set(!self.shows_exactly(state, source));
    }

    /// Before a change of the ordinary display: the Store's caret moves to
    /// where the visible one was put.
    pub(super) fn return_lent_caret(&self) -> Result<(), String> {
        if self.live.lent.replace(false) {
            self.activate()?;
        }
        Ok(())
    }

    /// Moves a change that was made beside the shown place to the ordinary
    /// display. A change of the place itself has no counterpart there.
    pub(super) fn carry(&self, tr: Transaction) -> Result<Transaction, String> {
        let outside = self
            .projection
            .borrow()
            .focused()
            .map(|focus| focus.outside);
        let Some(outside) = outside else {
            return Ok(tr);
        };
        self.plain();
        carried(&tr, &self.session.state(), outside)
            .ok_or_else(|| "此处正显示源码，不能直接套用这个操作；原文未变".into())
    }

    fn key(&self, event: &KeyEvent) -> bool {
        let modified = event.ctrl || event.mod_key || event.alt || event.meta;
        match event.key.as_str() {
            "Shift" | "Control" | "Alt" | "Meta" | "CapsLock" | "Process" | "Dead"
            | "Unidentified" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" | "Home"
            | "End" | "PageUp" | "PageDown" => return false,
            // History belongs to the Store and restores its own caret.
            "z" | "Z" | "y" | "Y" if modified => return false,
            // The text itself arrives as text.
            key if !modified && key.chars().count() == 1 => return false,
            _ => {}
        }
        self.live.pressed.set(false);
        self.live.joins.set(match event.key.as_str() {
            "Backspace" => Some(true),
            "Delete" if !event.shift => Some(false),
            _ => None,
        });
        if event.key == "Enter"
            && !modified
            && !event.shift
            && (self.open_image() || self.open_formula() || self.open_diagram())
        {
            return true;
        }
        if self.projection.borrow().focused().is_none() {
            let hidden = matches!(event.key.as_str(), "Backspace" | "Delete" | "Enter")
                && self.hides_selection();
            if hidden {
                let reason = "选区的一端在此处没有位置，请重新选择；原文未变";
                self.status.set(reason.into());
            }
            return hidden;
        }
        if !modified && self.leave(event) {
            return true;
        }
        // What the ordinary display cannot copy or cut is taken as it is shown.
        let (copy, cut) = (["c", "C"], ["x", "X"]);
        let cuts = cut.contains(&event.key.as_str());
        if (cuts || copy.contains(&event.key.as_str()))
            && event.mod_key
            && !(event.alt || event.shift)
            && let Some(text) = self.only_in_source()
        {
            let written = set_clipboard(text);
            if cuts {
                self.cut_shown_source(written);
            }
            return true;
        }
        let command = match (event.key.as_str(), event.shift) {
            ("Enter", false) => Some(Command::Enter),
            ("Enter", true) => Some(Command::SoftBreak),
            ("Backspace", _) => Some(Command::Backspace),
            ("Delete", false) => Some(Command::Delete),
            ("Tab", false) => Some(Command::Indent),
            ("Tab", true) => Some(Command::Outdent),
            _ => None,
        };
        let erases = matches!(command, Some(Command::Backspace | Command::Delete));
        if let Some(command) = command
            && self.slash.get_untracked().is_none()
            && !(event.alt || event.meta)
            && (!modified || erases)
        {
            match self.edit_source(command, modified) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(reason) => {
                    self.status.set(reason);
                    return true;
                }
            }
            // At either end of the document there is nothing to delete.
            let edge = {
                let p = self.projection.borrow();
                let extent = p.focused().map(|focus| focus.place.extent());
                extent.is_some_and(|extent| match command {
                    Command::Backspace => extent.start == 0,
                    Command::Delete => extent.end == p.source.len(),
                    _ => false,
                })
            };
            let ready = self.plain_in_place();
            if let Err(reason) = ready {
                if !edge {
                    self.status.set(reason);
                }
                return true;
            }
            return false;
        }
        self.plain();
        false
    }

    /// Whether the Store has a selection that this view shows as less. Its
    /// caret would then stand beside text that nobody selected.
    fn hides_selection(&self) -> bool {
        let state = self.session.state();
        self.live.source.get()
            && state.selection().empty()
            && self.current().is_some_and(
                |current| matches!(current.selections.ranges.as_slice(), &[(a, h)] if a != h),
            )
    }

    /// Escape shows the caret's block as the others are shown, until the next
    /// input. In a row that is open as source, Enter goes back to the cell.
    fn leave(&self, event: &KeyEvent) -> bool {
        let row = self.in_row();
        match event.key.as_str() {
            "Enter" if row && !event.shift => {}
            "Escape" if self.slash.get_untracked().is_none() => {
                // Every block at the caret has its bar, with markup or without.
                // The row of a blank line is only a place for the caret.
                let open = self.live.source.get()
                    && self
                        .projection
                        .borrow()
                        .focused()
                        .is_some_and(|focus| matches!(focus.place, Place::Leaf { .. }));
                if !open && !row {
                    return false;
                }
                self.live.engaged.set(row);
            }
            _ => return false,
        }
        self.close_opened();
        self.plain();
        true
    }

    /// Shows the source of the selected image in its place, with the caret
    /// behind it. The picture stays in view below.
    pub(super) fn open_image(&self) -> bool {
        let state = self.session.state();
        let selection = state.selection();
        let image = selection.as_node().map(|node| node.node());
        if !self.live.source.get()
            || !self.session.is_editable()
            || self.composing()
            || image.is_none_or(|node| node.ty().name() != "image")
        {
            return false;
        }
        let range = {
            let p = self.projection.borrow();
            p.source_position(selection.from())
                .zip(p.source_end(selection.to()))
        };
        let Some((start, end)) = range.filter(|(start, end)| start < end) else {
            return false;
        };
        let caret = ExternalSelections {
            primary: 0,
            ranges: vec![(end, end)],
        };
        self.live.engaged.set(true);
        self.projection.borrow_mut().opened = Opened::Image(start);
        let rows = self.recorded_rows();
        let shown = self.place(&mut self.projection.borrow_mut(), end, end, &rows);
        if !shown {
            self.close_opened();
            return false;
        }
        if let Err(reason) = self.select_exactly(&caret) {
            self.status.set(reason);
        }
        self.redraw(&state, &caret, None);
        self.status.set(String::new());
        true
    }

    /// A selected formula opens the editor that a press on it opens.
    fn open_formula(&self) -> bool {
        let state = self.session.state();
        let selection = state.selection();
        let node = selection.as_node().map(|node| node.node());
        if !self.live.source.get() || node.is_none_or(|node| node.ty().name() != equations::NODE) {
            return false;
        }
        if let Err(reason) = self.open_equation(selection.from()) {
            self.status.set(reason);
        }
        true
    }

    /// Whether a table row is shown with its bars.
    pub(super) fn in_row(&self) -> bool {
        matches!(
            self.projection.borrow().focused().map(|focus| &focus.place),
            Some(Place::Row { .. })
        )
    }

    /// A structural key, or the deletion of shown source text.
    fn edit_source(&self, command: Command, word: bool) -> Result<bool, String> {
        let Some(current) = self.current() else {
            return Ok(false);
        };
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return Ok(false);
        };
        let caret = Caret { anchor, head };
        let row = self.in_row();
        // With no text on that side of the caret, a word key is the plain one.
        let word = word && {
            let backward = matches!(command, Command::Backspace);
            erased(&self.projection.borrow(), caret, backward, true).is_some()
        };
        if !word && !row {
            let mut text = false;
            let outcome = {
                let p = self.projection.borrow();
                let rows = p.rows_around(head);
                match p.focused().map(|focus| &focus.place) {
                    Some(Place::Leaf {
                        kind: Kind::Code { .. } | Kind::Html,
                        lines,
                    }) => {
                        let settings = self.settings(&[]);
                        edit::run_verbatim(&p.source, lines, caret, command, settings)
                    }
                    place => {
                        let settings = edit::Settings {
                            open_line: self.in_open_line(caret),
                            ..self.settings(&rows)
                        };
                        text = !matches!(place, Some(Place::Blank { .. }));
                        edit::run(&p.source, caret, command, settings)
                    }
                }
            };
            match outcome {
                Ok(Outcome::Edit(plan)) if self.takes_protected(&plan) => return Ok(false),
                Ok(Outcome::Edit(plan)) => {
                    self.commit_plan(&current, plan, InputKind::Structural)?;
                    if command == Command::SoftBreak && text {
                        self.keep_line_open();
                    }
                    return Ok(true);
                }
                Ok(Outcome::Select(caret)) => {
                    self.select_source(&current, caret)?;
                    return Ok(true);
                }
                Err(Decline::NotMine) => {}
                Err(Decline::Refused(reason)) => return Err(reason.into()),
            }
        }
        let backward = match command {
            Command::Backspace => true,
            Command::Delete => false,
            _ => return Ok(false),
        };
        let range = {
            let p = self.projection.borrow();
            erased(&p, caret, backward, word)
        };
        let Some(range) = range else {
            return Ok(row);
        };
        if row && self.projection.borrow().source[range.clone()].contains('\n') {
            return Err(crate::i18n::text("table.headerKeepsItsAlignmentLine").into());
        }
        let wrapped = matches!(
            self.projection.borrow().focused().map(|focus| &focus.place),
            Some(Place::Leaf { kind: Kind::Paragraph, lines }) if lines.len() > 1
        );
        let in_cell = matches!(
            self.projection.borrow().focused().map(|focus| &focus.place),
            Some(Place::Leaf {
                kind: Kind::Table,
                ..
            })
        );
        let plan = if in_cell {
            let range = if caret.empty() {
                cell::erased(&self.projection.borrow().source, range, head)
            } else {
                range
            };
            self.in_cell(range, "")?
        } else {
            Plan {
                caret: Caret::at(range.start),
                edits: vec![(range, String::new())],
            }
        };
        self.commit_plan(&current, plan, InputKind::Typing)?;
        if wrapped {
            self.keep_line_open();
        }
        Ok(true)
    }

    /// What only the shown source can express goes when the clipboard has it, as
    /// `Rv::cut` does with the rest.
    fn cut_shown_source(&self, written: Answer<ClipboardWrite>) {
        let (owner, number) = (self.id, self.live.cuts.get() + 1);
        self.live.cuts.set(number);
        *self.live.cut.borrow_mut() = Selected::of(self).map(|cut| (Some(number), cut));
        spawn(async move {
            let written = written.await != ClipboardWrite::Failed;
            if let Some(owner) = super::owner(owner)
                && owner.gives_up_cut(Some(number), written)
            {
                owner.erase_shown_source();
            }
        });
    }

    /// Whether what was cut may go, now that the clipboard answered. Everything
    /// stays if that took nothing, if something else is selected by now, or if a
    /// later cut still waits for an answer of its own.
    fn gives_up_cut(&self, number: Option<u64>, written: bool) -> bool {
        let last = self.live.cut.borrow_mut().take_if(|cut| cut.0 == number);
        let Some((_, cut)) = last else { return false };
        if Some(cut) != Selected::of(self) || !self.session.is_editable() {
            return false;
        }
        if !written {
            let reason = crate::i18n::text("richCommand.clipboardTookNothing");
            self.status.set(reason.into());
        }
        written
    }

    /// The second half of a cut, behind the copy that needed the ordinary
    /// display: what is selected in the source at the caret goes like with the
    /// Delete key. False leaves it to the ordinary display.
    pub(super) fn erase_shown_source(&self) -> bool {
        if !self.live.source.get() {
            return false;
        }
        let busy = self.live.busy.replace(false);
        self.live.engaged.set(true);
        self.settle();
        self.live.busy.set(busy);
        if self.projection.borrow().focused().is_none() {
            return false;
        }
        if let Err(reason) = self.edit_source(Command::Delete, false) {
            self.status.set(reason);
        }
        true
    }

    /// Whether something was noted for exactly this state and caret.
    fn is_now(&self, noted: &Cell<Option<(StateToken, usize)>>, head: usize) -> bool {
        let noted = noted.get();
        noted.is_some() && noted == self.state_token().map(|token| (token, head))
    }

    /// Notes that the caret's line belongs to a paragraph although it has no
    /// text. An older note stays for an undo that returns to its state.
    pub(super) fn keep_line_open(&self) {
        let blank = matches!(
            self.projection.borrow().focused().map(|focus| &focus.place),
            Some(Place::Blank { .. })
        );
        if let Some(current) = self.current().filter(|_| blank)
            && let &[(_, head)] = current.selections.ranges.as_slice()
            && let Some(token) = self.state_token()
        {
            self.live.open_line.set(Some((token, head)));
        }
    }

    pub(super) fn in_open_line(&self, caret: Caret) -> bool {
        caret.empty() && self.is_now(&self.live.open_line, caret.head)
    }

    /// Text that belongs to a place only this display has, or that replaces a
    /// list selected as one object. Other text takes the ordinary way.
    fn typed(&self, text: &str, composed: bool) -> bool {
        if self.selected_diagram().is_some() {
            // A letter in place of the whole diagram is a mistake.
            let reason = crate::i18n::text("viewer.diagramSelected");
            self.status.set(reason.into());
            return true;
        }
        let Some(current) = self.current() else {
            return false;
        };
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return false;
        };
        let caret = Caret { anchor, head };
        let place = self
            .projection
            .borrow()
            .focused()
            .map(|focus| focus.place.clone());
        if text == " "
            && let Some(plan) = self.leader(&place, caret)
        {
            if let Err(error) = self.commit_plan(&current, plan, InputKind::Structural) {
                self.status.set(error.into());
            }
            return true;
        }
        let shown = text;
        let spaced = self.spaced(&place, caret, text);
        let text = spaced.as_deref().unwrap_or(text);
        let open = self.in_open_line(caret);
        let reply = {
            let p = self.projection.borrow();
            match &place {
                Some(Place::Blank { .. }) if open => {
                    Ok(typed_in_leaf(&p.source, &Kind::Paragraph, caret, text))
                }
                Some(Place::Blank { .. }) if caret.empty() => {
                    if self.live.source.get() {
                        edit::type_on_blank(&p.source, head, text)
                    } else {
                        let state = self.session.state();
                        let marks = state.stored_marks().unwrap_or_default();
                        let (written, behind) = ordinary_spelling(p.doc.ty().schema(), text, marks);
                        type_behind(&p.source, head, &written, behind)
                    }
                }
                Some(Place::Blank { .. }) => edit::type_over(&p.source, caret, text),
                // The bars are in view here, and mean what they are.
                Some(Place::Row { .. }) => {
                    if p.source[caret.range()].contains('\n') {
                        let reason = crate::i18n::text("table.headerKeepsItsAlignmentLine");
                        Err(Decline::Refused(reason))
                    } else {
                        Ok(typed_in_leaf(&p.source, &Kind::Html, caret, text))
                    }
                }
                Some(Place::Leaf {
                    kind: Kind::Table, ..
                }) => {
                    let plan = self.in_cell(caret.range(), text);
                    plan.map(Outcome::Edit).map_err(Decline::Refused)
                }
                Some(Place::Leaf { kind, .. }) => {
                    let opened = if caret.empty() && matches!(kind, Kind::Paragraph) {
                        edit::open_block(&p.source, head, text)
                    } else {
                        Err(Decline::NotMine)
                    };
                    match opened {
                        // A formula has an editor of its own.
                        Ok(_) if text == "$" => Err(Decline::NotMine),
                        Ok(opened) => Ok(opened),
                        // The start of `---` or `**bold**` below a list.
                        Err(_) if self.is_now(&self.live.marker, head) => {
                            Ok(typed_in_leaf(&p.source, &Kind::Paragraph, caret, text))
                        }
                        Err(_) => Ok(typed_in_leaf(&p.source, kind, caret, text)),
                    }
                }
                // A list as one object, or text of several blocks.
                None if whole_blocks(&p, &current.selections)
                    || !caret.empty()
                        && self.shows_exactly(&self.session.state(), &current.selections) =>
                {
                    edit::type_over(&p.source, caret, text)
                }
                // A row that touches other text needs a separator first.
                None if caret.empty() && p.crowded_row(head) => {
                    let state = self.session.state();
                    let marks = state.stored_marks().unwrap_or_default();
                    let (written, behind) = ordinary_spelling(p.doc.ty().schema(), text, marks);
                    type_behind(&p.source, head, &written, behind)
                }
                None if caret.empty() => {
                    let state = self.session.state();
                    let beside = beside_object(&state).filter(|_| self.live.source.get());
                    if beside == Some(Kind::Table) {
                        let plan = self.in_cell(caret.range(), text);
                        plan.map(Outcome::Edit).map_err(Decline::Refused)
                    } else if let Some(kind) = beside {
                        Ok(typed_in_leaf(&p.source, &kind, caret, text))
                    } else {
                        let at = if behind_blanks(&p, &state, head) {
                            Some(head)
                        } else {
                            before_blanks(&p, &state, head, text)
                        };
                        at.ok_or(Decline::NotMine).map(|at| {
                            Outcome::Edit(Plan {
                                caret: Caret::at(at + text.len()),
                                edits: vec![(at..at, text.to_owned())],
                            })
                        })
                    }
                }
                _ => Err(Decline::NotMine),
            }
        };
        let plan = match reply {
            Ok(Outcome::Edit(plan)) if !self.takes_protected(&plan) => plan,
            Ok(_) | Err(Decline::NotMine) => {
                self.plain();
                return false;
            }
            Err(Decline::Refused(reason)) => {
                self.status.set(reason.into());
                return true;
            }
        };
        let literal_tag = matches!(plan.edits.as_slice(), [(_, text)] if text.ends_with("\\#"));
        let kind = if composed {
            InputKind::ImeCommit
        } else {
            InputKind::Typing
        };
        let head = plan.caret.head;
        if let Err(error) = self.commit_plan(&current, plan, kind) {
            self.status.set(error.into());
            return true;
        }
        if open {
            self.keep_line_open();
        }
        let marker = {
            let p = self.projection.borrow();
            let place = p.focused().map(|focus| &focus.place);
            matches!(
                place,
                Some(Place::Leaf {
                    kind: Kind::Item,
                    ..
                })
            ) && !p.source[..head].ends_with([' ', '\t'])
        };
        let token = marker.then(|| self.state_token()).flatten();
        self.live.marker.set(token.map(|token| (token, head)));
        if literal_tag && text == "#" && !self.live.source.get() {
            let head = self.session.state().selection().head();
            self.pending_tag
                .set(Some((self.revision.get_untracked(), head)));
        }
        slash::follow_typed(self, shown);
        true
    }

    /// Typed text with its spaces between Chinese and Latin, if the reader
    /// wants them. The ordinary display has a rule of its own.
    fn spaced(&self, place: &Option<Place>, caret: Caret, text: &str) -> Option<String> {
        let wanted = self.auto_cjk_spacing.get() && self.live.source.get();
        let words = match place {
            Some(Place::Leaf { kind, .. }) => matches!(
                kind,
                Kind::Paragraph | Kind::Heading { .. } | Kind::Item | Kind::Table
            ),
            Some(Place::Row { .. }) => false,
            Some(Place::Blank { .. }) | None => true,
        };
        if !wanted || !words || text.contains('\n') {
            return None;
        }
        let p = self.projection.borrow();
        let range = caret.range();
        let start = p.source[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let end = p.source[range.end..]
            .find('\n')
            .map_or(p.source.len(), |at| range.end + at);
        // Only the ends of the lines count if the selection has more of them.
        let line = [&p.source[start..range.start], &p.source[range.end..end]].concat();
        let at = range.start - start;
        texzi_markdown::spacing::typed(&line, at..at, text)
    }

    /// A blank behind a sign that an input method wrote in full width, or
    /// behind a short one, at the start of a paragraph.
    fn leader(&self, place: &Option<Place>, caret: Caret) -> Option<Plan> {
        let Some(Place::Leaf {
            kind: Kind::Paragraph,
            lines,
        }) = place
        else {
            return None;
        };
        if !self.live.source.get() || !caret.empty() {
            return None;
        }
        let p = self.projection.borrow();
        let line = lines.first()?;
        let sign = line.start..caret.head;
        let mut written = texzi_markdown::typing::spelled(p.source.get(sign.clone())?)?;
        let front = &p.source[..line.start];
        let front = &front[front.rfind('\n').map_or(0, |at| at + 1)..];
        let marker = front.trim_end().rsplit([' ', '\t', '>']).next();
        let in_item = marker.is_some_and(|sign| {
            let number = sign.strip_suffix(['.', ')']).unwrap_or_default();
            matches!(sign, "-" | "*" | "+")
                || !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        });
        if in_item && let Some(rest) = written.strip_prefix("- [") {
            // The item has a marker and only needs the box.
            written = format!("[{rest}");
        }
        written.push(' ');
        Some(Plan {
            caret: Caret::at(sign.start + written.len()),
            edits: vec![(sign, written)],
        })
    }
}

impl ModeGate {
    /// The document without the caret's own display, as a fresh import has it.
    #[cfg(all(test, windows))]
    pub(crate) fn plain_model(&self) -> nsh_base::rich_editor::model::Node {
        let active = self.active.borrow();
        let owner = active.as_ref().expect("a rich view");
        let state = owner.session.state();
        let projection = owner.projection.borrow();
        assert_eq!(
            &projection.doc,
            state.doc(),
            "the view shows its projection"
        );
        // An equal copy would be compared node by node, for each row of a table
        // that moves.
        let head = state.selection().resolved_head().node(0).clone();
        assert!(
            head.ptr_eq(state.doc())
                && (projection.focused().is_none() || projection.doc.ptr_eq(state.doc())),
            "the place at the caret and the selection are in the tree of the view"
        );
        projection.plain_doc().clone()
    }

    /// The selection in that document.
    #[cfg(all(test, windows))]
    pub(crate) fn plain_selection(&self) -> (usize, usize) {
        let owner = self.active.borrow().as_ref().expect("a rich view").clone();
        owner
            .plain_context(|state, _| (state.selection().anchor(), state.selection().head()))
            .expect("a current rich view")
    }

    /// Runs a command on the ordinary display. The place at the caret shows
    /// its source again when the command is complete.
    pub(crate) fn command<T>(&self, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let owner = self.active.borrow().as_ref().cloned();
        let Some(owner) = owner.filter(|_| self.rich_mode.get_untracked()) else {
            return run();
        };
        owner.begin_command()?;
        let result = run();
        owner.finish_command();
        result
    }

    /// Before a panel opens: the ordinary display stays until the next input,
    /// so that the positions the panel remembers keep their meaning.
    pub(crate) fn show_plain(&self) -> Result<(), String> {
        let owner = self.active.borrow().as_ref().cloned();
        let Some(owner) = owner.filter(|_| self.rich_mode.get_untracked()) else {
            return Ok(());
        };
        owner.begin_command()?;
        owner.live.busy.set(false);
        owner.show_plainly();
        Ok(())
    }

    /// Shows the table row at the caret as source, with its bars. The header
    /// row comes with the line of the alignments. It stays open until the
    /// caret leaves the row, or until Enter or Escape. Writes nothing.
    pub(crate) fn edit_row_source(&self) -> Result<(), String> {
        self.open_row_source(None)
    }

    /// The same for the row of `caret`, wherever the caret is now.
    fn open_row_source(&self, caret: Option<Caret>) -> Result<(), String> {
        const STALE: &str = "table.tablePositionExpired";
        if self.busy() {
            return Err(crate::i18n::text("table.finishOrCancelCompositionBeforeATable").into());
        }
        let owner = self.active.borrow().as_ref().cloned();
        let owner = owner
            .filter(|_| self.rich_mode.get_untracked())
            .ok_or(crate::i18n::text("paragraph.switchToRichTextFirst"))?;
        let current = owner.current().ok_or(crate::i18n::text(STALE))?;
        let (anchor, head) = match caret {
            Some(caret) => (caret.anchor, caret.head),
            None => current.selections.ranges[current.selections.primary],
        };
        let row = owner.projection.borrow().table_row_at(head);
        let (_, lines) = row.ok_or(crate::i18n::text("table.placeTheCaretInACellFirst"))?;
        let start = lines[0].start;
        let inside = start..=lines[lines.len() - 1].end;
        owner.live.busy.set(false);
        owner.live.pressed.set(false);
        owner.live.engaged.set(true);
        owner.close_opened();
        owner.plain();
        if caret.is_some() {
            owner.select_nearby(anchor, head)?;
        } else if current.selections.ranges.len() > 1 || !inside.contains(&anchor) {
            owner.select_source(&current, Caret::at(head))?;
        }
        owner.projection.borrow_mut().opened = Opened::Row(start);
        owner.settle();
        if !owner.in_row() {
            return Err(crate::i18n::text(STALE).into());
        }
        self.status.set(String::new());
        Ok(())
    }

    /// Whether `edit_row_source` has a row at this place.
    pub(crate) fn row_source_ready(p: &Projection, head: usize) -> bool {
        p.table_row_at(head).is_some()
    }

    /// Read once by the shell, which then offers the source of the row.
    pub(crate) fn take_row_offer(&self) -> Option<RowOffer> {
        if !self.rich_mode.get() {
            return None;
        }
        let owner = self.active.borrow().as_ref()?.clone();
        let offer = owner.row_offer.get()?;
        owner.row_offer.set(None);
        (owner.revision.get_untracked() == offer.revision()).then_some(offer)
    }

    /// Opens the row that `offer` is about as source, for a paste after taking
    /// it back. Refused after any other change: undo would take back the wrong
    /// one, and the row can be another one or none.
    pub(crate) fn accept_row_offer(&self, offer: RowOffer) -> Result<(), String> {
        let current = self
            .active
            .borrow()
            .as_ref()
            .and_then(|owner| owner.current());
        let changed = current.is_none_or(|current| current.revision != offer.revision());
        // What would stop the second step has to stop the first one too.
        if self.busy() {
            let composing = "table.finishOrCancelCompositionBeforeATable";
            return Err(crate::i18n::text(composing).into());
        }
        if !self.rich_mode.get_untracked() {
            return Err(crate::i18n::text("paragraph.switchToRichTextFirst").into());
        }
        match offer {
            RowOffer::Escaped(_) if changed => {
                Err(crate::i18n::text("table.changedSinceThePaste").into())
            }
            RowOffer::Refused(..) if changed => {
                Err(crate::i18n::text("table.changedSinceTheRefusal").into())
            }
            RowOffer::Escaped(_) => {
                self.shell_history(true)?;
                self.edit_row_source()
            }
            RowOffer::Refused(_, caret) => self.open_row_source(Some(caret)),
        }
    }

    /// The state and projection that a command would work on.
    pub(crate) fn plain_context<T>(
        &self,
        revision: u64,
        read: impl FnOnce(&EditorState, &Projection) -> T,
    ) -> Option<T> {
        let owner = self.active.borrow().as_ref().cloned()?;
        (owner.track() == revision)
            .then(|| owner.plain_context(read))
            .flatten()
    }

    /// Tab and Shift+Tab of the toolbar. `None` if the caret is not in a list
    /// that the source engine knows.
    pub(crate) fn move_items(&self, outdent: bool) -> Result<Option<bool>, String> {
        let owner = self.active.borrow().as_ref().cloned();
        let Some(owner) = owner else {
            return Ok(None);
        };
        let command = if outdent {
            Command::Outdent
        } else {
            Command::Indent
        };
        let revision = owner.revision.get_untracked();
        let done = if owner.projection.borrow().focused().is_some() {
            owner.edit_source(command, false)?
        } else {
            owner.try_structural(&owner.session.state(), command)?
        };
        owner.settle();
        Ok(done.then(|| owner.revision.get_untracked() != revision))
    }

    /// Whether the leaf at the caret is shown as its source.
    pub(crate) fn set_live_source(&self, on: bool) {
        self.live_source.set(on);
        if let Some(owner) = self.active.borrow().as_ref() {
            owner.set_live_source(on);
        }
    }
}

impl ModeGate {
    /// Whether a code block keeps empty rows where its fences would show, so
    /// that nothing moves when they do.
    pub(crate) fn reserves_fences(&self, code: &nsh_base::rich_editor::model::Node) -> bool {
        self.live_source.get()
            && self.active.borrow().as_ref().is_some_and(|owner| {
                owner
                    .projection
                    .try_borrow()
                    .is_ok_and(|p| p.hides_fences(code))
            })
    }

    pub(crate) fn live_source(&self) -> bool {
        self.live_source.get()
    }
}

impl RichOwner {
    pub(super) fn live_source(&self) -> bool {
        self.live.source.get()
    }

    pub(super) fn set_live_source(&self, on: bool) {
        if self.live.source.replace(on) != on {
            self.plain();
            self.settle();
        }
    }
}

/// Whether a caret is at the end of the text of its block, or at its start.
fn end_of_text(state: &EditorState) -> Option<bool> {
    let selection = state.selection();
    let head = selection.resolved_head();
    let size = head.parent().content().size();
    let edge = head.parent().is_textblock() && size > 0 && selection.empty();
    match head.parent_offset {
        0 if edge => Some(false),
        offset if edge && offset == size => Some(true),
        _ => None,
    }
}

/// A second press on an image opens its source like Enter does.
pub(crate) fn open_selected_image(owner: u64) -> bool {
    super::owner(owner).is_some_and(|owner| owner.open_image())
}

/// The kind of leaf around a caret beside an image or a formula that has the
/// leaf for itself. It is shown as an object, and text beside it ends that.
pub(super) fn beside_object(state: &EditorState) -> Option<Kind> {
    let head = state.selection().resolved_head();
    let text = head.parent();
    let alone = text.is_textblock()
        && text.child_count() == 1
        && matches!(text.child(0).ty().name(), "image" | equations::NODE);
    let cell = (0..head.depth).any(|depth| head.node(depth).ty().name().starts_with("table"));
    alone.then_some(if cell { Kind::Table } else { Kind::Paragraph })
}

/// A selection of nodes keeps its nodes when only the place changed.
fn kept(p: &Projection, selection: &Selection, outside: Option<&Outside>) -> Option<Selection> {
    let outside = outside?;
    if selection.as_node().is_some() {
        let at = outside.plain(selection.from())?;
        let node = p.doc.node_at(at)?;
        return (node == *selection.as_node()?.node()).then(|| NodeSelection::create(&p.doc, at));
    }
    if let Some(cells) = selection.as_custom::<CellSelection>() {
        return CellSelection::create(
            &p.doc,
            outside.plain(cells.anchor_cell().pos)?,
            Some(outside.plain(cells.head_cell().pos)?),
        );
    }
    None
}

struct Carry<'a> {
    outside: &'a Outside,
    lost: Cell<bool>,
}

impl Mappable for Carry<'_> {
    fn map(&self, pos: usize, _: i8) -> usize {
        self.outside.plain(pos).unwrap_or_else(|| {
            self.lost.set(true);
            self.outside.before
        })
    }

    fn map_result(&self, pos: usize, assoc: i8) -> MapResult {
        StepMap::empty().map_result(self.map(pos, assoc), assoc)
    }
}

fn carried(tr: &Transaction, plain: &EditorState, mut outside: Outside) -> Option<Transaction> {
    let mut next = plain.tr();
    for step in &tr.steps {
        let carry = Carry {
            outside: &outside,
            lost: Cell::new(false),
        };
        let moved = step.map(&carry)?;
        if carry.lost.get() {
            return None;
        }
        let (shown, plain) = (step.get_map(), moved.get_map());
        next.step(moved).ok()?;
        if outside.before != usize::MAX {
            outside = Outside {
                before: shown.map(outside.before, -1),
                shown: shown.map(outside.shown, 1),
                plain: plain.map(outside.plain, 1),
            };
        }
    }
    if tr.selection_set() {
        let selection = tr.selection();
        let (anchor, head) = (
            outside.plain(selection.anchor())?,
            outside.plain(selection.head())?,
        );
        let selection = if selection.as_node().is_some() {
            NodeSelection::create(next.doc(), outside.plain(selection.from())?)
        } else if let Some(cells) = selection.as_custom::<CellSelection>() {
            CellSelection::create(
                next.doc(),
                outside.plain(cells.anchor_cell().pos)?,
                Some(outside.plain(cells.head_cell().pos)?),
            )?
        } else {
            TextSelection::create(next.doc(), anchor, Some(head))
        };
        next.set_selection(selection);
    }
    for (key, value) in tr.meta_entries() {
        next.set_meta(key, value.clone());
    }
    if let Some(origin) = tr.origin() {
        next.set_origin(origin.clone());
    }
    if tr.scrolled_into_view() {
        next.scroll_into_view();
    }
    Some(next)
}

/// What a deletion key removes from the shown source: the selection, one
/// character, or a word. Between two lines it removes the break, together
/// with the container markers of the second line.
fn erased(p: &Projection, caret: Caret, backward: bool, word: bool) -> Option<Range<usize>> {
    let (Place::Leaf { lines, .. } | Place::Row { lines }) = &p.focused()?.place else {
        return None;
    };
    if !caret.empty() {
        return Some(caret.range());
    }
    let at = caret.head;
    let i = lines
        .iter()
        .position(|line| line.start <= at && at <= line.end)?;
    let line = lines[i].clone();
    if backward {
        if at == line.start {
            return Some(lines.get(i.checked_sub(1)?)?.end..at);
        }
        let text = p.source.get(line.start..at)?;
        let kept = if word {
            text.trim_end()
                .split_word_bound_indices()
                .next_back()
                .map_or(0, |(start, _)| start)
        } else {
            text.grapheme_indices(true).next_back()?.0
        };
        Some(line.start + kept..at)
    } else {
        if at == line.end {
            return Some(at..lines.get(i + 1)?.start);
        }
        let text = p.source.get(at..line.end)?;
        let gone = if word {
            let lead = text.len() - text.trim_start().len();
            lead + text[lead..].split_word_bounds().next().map_or(0, str::len)
        } else {
            text.graphemes(true).next()?.len()
        };
        Some(at..at + gone)
    }
}

/// Text typed into source that is shown as source.
fn typed_in_leaf(source: &str, kind: &Kind, caret: Caret, text: &str) -> Outcome {
    let range = caret.range();
    let mut written = String::with_capacity(text.len() + 1);
    match kind {
        // Text right behind a marker needs the blank that ends the marker.
        Kind::Item
            if !source[..range.start].ends_with([' ', '\t']) && !text.starts_with([' ', '\t']) =>
        {
            written.push(' ');
            written.push_str(text);
        }
        _ => written.push_str(text),
    }
    Outcome::Edit(Plan {
        caret: Caret::at(range.start + written.len()),
        edits: vec![(range, written)],
    })
}

/// Writes on a blank line, with the caret in front of the last bytes.
fn type_behind(source: &str, at: usize, written: &str, behind: usize) -> edit::Reply {
    edit::type_on_blank(source, at, written).map(|reply| match reply {
        Outcome::Edit(mut plan) => {
            plan.caret = Caret::at(plan.caret.head - behind);
            Outcome::Edit(plan)
        }
        select => select,
    })
}

/// How ordinary typing writes this text at the start of a paragraph: what
/// would read as markup there is escaped, and stored marks get delimiters.
/// Also returns how many of the last bytes only close such a mark.
pub(super) fn ordinary_spelling(schema: &Schema, text: &str, marks: &[Mark]) -> (String, usize) {
    let spell = || {
        let p = Projection::parse_session(schema, String::new(), Vec::new(), None).ok()?;
        let config = EditorStateConfig::new(schema.clone()).doc(p.doc.clone());
        let state = EditorState::create(config).ok()?;
        let mut tr = state.tr();
        tr.ensure_marks(marks.to_vec());
        tr.insert_text(text, Some(1), Some(1));
        let (next, applied) = state.apply_transaction(tr).ok()?;
        let edits = p.transaction_edits(next.doc(), &applied).ok()?;
        let mut written = String::new();
        for (range, text) in edits.iter().rev() {
            written.replace_range(range.clone(), text);
        }
        let behind = if marks.is_empty() {
            0
        } else {
            let shown = Projection::parse_live(next.doc(), written.clone()).ok()?;
            let end = 1 + text.chars().map(char::len_utf16).sum::<usize>();
            written.len() - shown.source_position(end)?
        };
        Some((written, behind))
    };
    let plain = marks.is_empty() && text.chars().all(char::is_alphabetic);
    if plain || text.trim().is_empty() {
        return (text.to_owned(), 0);
    }
    spell().unwrap_or_else(|| (text.to_owned(), 0))
}
