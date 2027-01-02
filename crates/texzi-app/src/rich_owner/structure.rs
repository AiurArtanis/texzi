//! Structural keys act on the source. The engine decides from the Store's own
//! text and selection; this module commits its plan once and shows the result.
use super::{
    EditorState, ExternalDocument, ExternalSelections, ExternalSnapshot, Projection, RichOwner,
    mode_selection,
    prepared::{self, Unfinished},
};
use crate::{
    editor_owner::{Rewrite, Rewritten},
    rich_projection::Block,
};
use nsh_base::rich_editor::{
    extensions::clear_document::PREVENT_CLEAR_DOCUMENT,
    model::{Fragment, Mark, Node, Slice, marks_kept_on_split},
    state::{KeyEvent, Selection, Transaction},
    transform::{ReplaceStep, Transform},
};
use std::ops::Range;
use texzi_markdown::edit::{
    self, Caret, Command, Decline, Outcome, Plan, Settings,
    tree::{Document, line_end, line_start},
};

impl RichOwner {
    pub(super) fn settings<'a>(&self, rows: &'a [usize]) -> Settings<'a> {
        Settings {
            tab_width: self.tab_width.get(),
            rows,
            open_line: false,
        }
    }

    /// Whether a structural key was used up, successfully or with a reason.
    pub(super) fn structural_key(&self, state: &EditorState, event: &KeyEvent) -> bool {
        if event.ctrl || event.mod_key || event.alt || event.meta {
            return false;
        }
        let command = match (event.key.as_str(), event.shift) {
            ("Enter", false) => Command::Enter,
            ("Enter", true) if self.live_source() && !state.selection().empty() => {
                Command::SoftBreak
            }
            ("Backspace", false) => Command::Backspace,
            ("Delete", false) => Command::Delete,
            ("Tab", false) => Command::Indent,
            ("Tab", true) => Command::Outdent,
            _ => return false,
        };
        let done = self.run_structural(state, command);
        if done && command == Command::SoftBreak {
            self.keep_line_open();
        }
        done
    }

    pub(super) fn run_structural(&self, state: &EditorState, command: Command) -> bool {
        match self.try_structural(state, command) {
            Ok(done) => done,
            Err(reason) => {
                self.status.set(reason);
                true
            }
        }
    }

    pub(super) fn try_structural(
        &self,
        state: &EditorState,
        command: Command,
    ) -> Result<bool, String> {
        let current = self.native.snapshot()?;
        if current.revision != self.revision.get_untracked()
            || current.view_epoch != self.epoch.get()
            || !self.shows(state, &current.selections)
        {
            return Ok(false);
        }
        let [(anchor, head)] = *current.selections.ranges.as_slice() else {
            return Ok(false);
        };
        let caret = Caret { anchor, head };
        let outcome = {
            let p = self.projection.borrow();
            if p.pending_break.is_some() {
                // The break at the end of the text belongs to this view.
                return Ok(false);
            }
            if command == Command::Backspace && caret.empty() && behind_blanks(&p, state, head) {
                // The last of them is what stands before the caret.
                Ok(Outcome::Edit(Plan {
                    edits: vec![(head - 1..head, String::new())],
                    caret: Caret::at(head - 1),
                }))
            } else {
                let rows = p.rows_around(head);
                edit::run(&p.source, caret, command, self.settings(&rows))
            }
        };
        match outcome {
            Ok(Outcome::Edit(plan)) if self.takes_protected(&plan) => Ok(false),
            Ok(Outcome::Edit(plan)) => {
                self.commit_plan(&current, plan, texzi_document::InputKind::Structural)?;
                Ok(true)
            }
            Ok(Outcome::Select(caret)) => {
                self.select_source(&current, caret)?;
                Ok(true)
            }
            Err(Decline::NotMine) => Ok(false),
            Err(Decline::Refused(reason)) => Err(reason.into()),
        }
    }

    /// Whether an edit would take along what its user may not see or know as
    /// text: something folded, or a whole block that is only shown as source.
    /// The rendered text protects both, and says so.
    pub(super) fn takes_protected(&self, plan: &Plan) -> bool {
        let folded = self.session.folded();
        let p = self.projection.borrow();
        plan.edits
            .iter()
            .any(|(range, _)| p.reaches(range, &folded) || p.takes_raw_block(range))
    }

    /// The source of literal text that a transaction only deletes.
    pub(super) fn erased_text(&self, tr: &Transaction) -> Option<Range<usize>> {
        let [step] = tr.steps.as_slice() else {
            return None;
        };
        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
        if step.slice.size() != 0 || step.structure || tr.get_meta("composition").is_some() {
            return None;
        }
        let p = self.projection.borrow();
        let (from, to) = (p.doc.resolve(step.from).ok()?, p.doc.resolve(step.to).ok()?);
        if step.from == step.to || !from.same_parent(&to) || !from.parent().is_textblock() {
            return None;
        }
        let range = p.source_position(step.from)?..p.source_position(step.to)?;
        if p.is_opaque_at(range.start) {
            return None;
        }
        let shown = p
            .doc
            .text_between(step.from, step.to, None, Some("\u{fffc}"));
        (p.source.get(range.clone())? == shown).then_some(range)
    }

    /// Deletes text where only the source says what that does to its line.
    /// `None` if there is no such way.
    pub(super) fn erase_source(&self, range: Range<usize>) -> Option<Result<(), Unfinished>> {
        let current = self.current()?;
        let outcome = edit::erase(&self.projection.borrow().source, range);
        let Ok(Outcome::Edit(plan)) = outcome else {
            return None;
        };
        Some(self.commit_plan(&current, plan, texzi_document::InputKind::Typing))
    }

    /// Deletes the selected text of several blocks after the rendered text had
    /// no way to do it. `tr` is what it tried.
    pub(super) fn erase_across(
        &self,
        state: &EditorState,
        tr: &Transform,
    ) -> Option<Result<(), Unfinished>> {
        let (from, to) = (state.selection().from(), state.selection().to());
        let text = |node: &Node, from, to| node.text_between(from, to, None, Some("\u{fffc}"));
        let (old, end) = (state.doc(), state.doc().content().size());
        let rest = text(old, 0, from) + &text(old, to, end);
        if rest != text(tr.doc(), 0, tr.doc().content().size()) {
            return None;
        }
        let current = self.current().filter(|_| tr.doc_changed())?;
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return None;
        };
        if !self.shows(state, &current.selections) {
            return None;
        }
        let range = Caret { anchor, head }.range();
        let outcome = edit::erase_across(&self.projection.borrow().source, range);
        self.commit_outcome(&current, outcome)
    }

    /// Makes the text at the caret one with that beside it after the rendered
    /// text had no way to do it, as in a quote, an item or beside further lines.
    pub(super) fn join_texts(&self, backward: bool) -> Option<Result<(), Unfinished>> {
        let current = self.current()?;
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return None;
        };
        if anchor != head || !self.shows(&self.session.state(), &current.selections) {
            return None;
        }
        let outcome = edit::join(&self.projection.borrow().source, head, backward);
        self.commit_outcome(&current, outcome)
    }

    /// Deletes whole blocks that are selected with their markers, as one object.
    /// False if nothing like that is selected.
    pub(super) fn erase_blocks(&self) -> bool {
        let Some(current) = self.current() else {
            return false;
        };
        let outcome = {
            let p = self.projection.borrow();
            let &[(anchor, head)] = current.selections.ranges.as_slice() else {
                return false;
            };
            if !whole_blocks(&p, &current.selections) {
                return false;
            }
            let caret = Caret { anchor, head };
            edit::run(&p.source, caret, Command::Delete, self.settings(&[]))
        };
        match self.commit_outcome(&current, outcome) {
            None => false,
            Some(end) => {
                if let Err(reason) = end {
                    self.status.set(reason.into());
                }
                true
            }
        }
    }

    fn commit_outcome(
        &self,
        current: &ExternalSnapshot,
        outcome: edit::Reply,
    ) -> Option<Result<(), Unfinished>> {
        match outcome {
            Ok(Outcome::Edit(plan)) if !self.takes_protected(&plan) => {
                Some(self.commit_plan(current, plan, texzi_document::InputKind::Structural))
            }
            _ => None,
        }
    }

    /// In the ordinary display a new line goes on in the style of the text
    /// before it. Where the source shows, its delimiters say so.
    fn marks_for_new_text(&self, state: &EditorState) -> Option<Vec<Mark>> {
        if self.projection.borrow().focused().is_some() && self.live_source() {
            return None;
        }
        let selection = state.selection();
        let marks = state.stored_marks().map(<[_]>::to_vec).or_else(|| {
            (selection.resolved_to().parent_offset > 0).then(|| selection.resolved_from().marks())
        })?;
        Some(marks_kept_on_split(&marks))
    }

    /// The rich selection is the display of exactly this source selection. A
    /// caret behind blanks that are not drawn counts as well.
    pub(super) fn shows(&self, state: &EditorState, source: &ExternalSelections) -> bool {
        self.shows_exactly(state, source)
            || state.selection().empty()
                && matches!(source.ranges.as_slice(), &[(a, h)]
                    if a == h && behind_blanks(&self.projection.borrow(), state, h))
    }

    /// Without the exception: rich transactions need the caret that they see.
    pub(super) fn shows_exactly(&self, state: &EditorState, source: &ExternalSelections) -> bool {
        let p = self.projection.borrow();
        super::selection_matches(&p, state, source)
            || whole_blocks(&p, source)
                && mode_selection(&p, source).as_ref() == Some(state.selection())
    }

    /// Keep the exact range in the Store. The view highlights its visible text.
    pub(super) fn select_source(
        &self,
        current: &ExternalSnapshot,
        caret: Caret,
    ) -> Result<(), String> {
        let ranges = ExternalSelections {
            primary: 0,
            ranges: vec![(caret.anchor, caret.head)],
        };
        let selection = mode_selection(&self.projection.borrow(), &ranges)
            .ok_or("选区暂不能保真映射，已保留原选区")?;
        let session = self.session.clone();
        let mut tr = session.state().tr();
        tr.set_selection(selection);
        tr.scroll_into_view();
        let (next, applied) = session
            .state()
            .apply_transaction(tr)
            .map_err(|e| e.to_string())?;
        nsh_core::prelude::batch(|| {
            let selected = self
                .native
                .select(current.revision, current.view_epoch, ranges)?;
            self.epoch.set(selected.view_epoch);
            session.commit(next, &applied);
            self.status.set(String::new());
            Ok(())
        })
    }

    /// One Store transaction for one plan. All that can fail comes before the
    /// write: a source this view cannot show is never committed from here. Only
    /// a receipt that does not fit is left to go wrong behind it.
    pub(super) fn commit_plan(
        &self,
        current: &ExternalSnapshot,
        plan: Plan,
        kind: texzi_document::InputKind,
    ) -> Result<(), Unfinished> {
        let session = self.session.clone();
        let old = session.state();
        let after = ExternalSelections {
            primary: 0,
            ranges: vec![(plan.caret.anchor, plan.caret.head)],
        };
        let (projected, update) = {
            let p = self.projection.borrow();
            let source = plan.apply(&p.source);
            let notes = moved_notes(&p.literal_footnotes, &plan.edits);
            let mut projected = p.follow(source, notes, None)?;
            let steps = [Rewrite::new(&p.source, &plan.edits, &current.selections)];
            projected.keep_places(
                &p,
                Some(Rewritten {
                    steps: &steps,
                    own: true,
                }),
            );
            projected.carry_generated_spaces(&p, &plan.edits);
            let marks = (kind == texzi_document::InputKind::Structural)
                .then(|| self.marks_for_new_text(&old))
                .flatten();
            let rows = p.rows_around(head_of(&current.selections));
            self.record_rows(&rows);
            let rows: Vec<_> = rows
                .iter()
                .filter_map(|&row| plan.line_after(row))
                .collect();
            self.place(&mut projected, plan.caret.anchor, plan.caret.head, &rows);
            let mut tr = shown(&old, &mut projected)?;
            let caret = mode_selection(&projected, &after)
                .filter(|caret| shows_its_text(&projected, caret, plan.caret.head));
            tr.set_selection(caret.ok_or("更新后的正文位置不能映射，原文未变")?);
            if let Some(marks) = marks
                && plan.caret.anchor == plan.caret.head
            {
                tr.ensure_marks(marks);
            }
            tr.scroll_into_view();
            let (next, applied) = old.apply_transaction(tr).map_err(|e| e.to_string())?;
            let scope = plan.edits.iter().map(|edit| edit.0.clone()).collect();
            let previous = self.selection_checkpoint(old.selection());
            let binding = self.change_base(current)?;
            let update = match self.commit_projected(
                binding,
                current,
                &p,
                &projected,
                Some(scope),
                plan.edits,
                after,
                kind,
            ) {
                Ok(update) => update,
                Err(prepared::Failure::NotTaken(error)) => {
                    return Err(Unfinished::NotTaken(error));
                }
                Err(prepared::Failure::Rejected(error)) => {
                    return Err(Unfinished::Rejected(error));
                }
                Err(prepared::Failure::Accepted) => {
                    drop(p);
                    let error = self.recover_accepted("正文已提交，回执与预期不符");
                    return Err(Unfinished::Written(error));
                }
            };
            if let Some((token, witness)) = previous {
                self.record_selection(token, witness);
            }
            ((projected, next, applied), update)
        };
        let (projected, next, applied) = projected;
        self.native
            .record_heading_spaces(update.snapshot.revision, &projected.generated_spaces);
        self.record_literal_notes(&projected.literal_footnotes);
        self.record_rows(&projected.rows_around(head_of(&update.snapshot.selections)));
        if kind == texzi_document::InputKind::Structural {
            self.reset_slash();
        }
        let shown = *next.doc() == projected.doc;
        self.publish_edit(&session, &update.snapshot, projected, next, &applied, None);
        if !shown {
            // A plugin of the editor added a change of its own.
            self.redraw(&session.state(), &update.snapshot.selections, None);
        }
        let state = session.state();
        // Without a caret position for that exact byte the Store takes the one
        // that is shown, or the shown one stands for its own.
        if self.shows(&state, &update.snapshot.selections) || self.activate().is_err() {
            self.lend_caret(&state, &update.snapshot.selections);
        }
        self.pending_equation.set(None);
        self.equation_prefix.set(None);
        self.pending_code_tick.set(None);
        self.pending_tag.set(None);
        self.status.set(String::new());
        Ok(())
    }
}

/// Whether a caret is shown in the text that it is in. Beside another one it
/// would take the next letter along. A line without text can have no row, and
/// its caret is lent to a neighbour.
fn shows_its_text(p: &Projection, caret: &Selection, head: usize) -> bool {
    let line = line_start(&p.source, head)..line_end(&p.source, head);
    let Some(at) = p.source_position(caret.head()) else {
        return true;
    };
    if p.focused().is_some()
        || is_blank(&p.source[line.clone()])
        || line.start <= at && at <= line.end
    {
        return true;
    }
    // The line below a heading and the last fence of code belong to theirs.
    let (low, high) = (at.min(head), at.max(head));
    let holds = |block: &&Block| block.source.start <= low && high <= block.source.end;
    p.blocks.iter().find(holds).is_some_and(|block| {
        let start = line_start(&p.source, block.source.start);
        let doc = Document::fragment(&p.source[start..block.source.end]);
        doc.is_ok_and(|doc| doc.spot(low - start) == doc.spot(high - start))
    })
}

fn is_blank(text: &str) -> bool {
    text.trim_matches([' ', '\t']).is_empty()
}

/// Delimiters that can close a style in front of a caret.
const CLOSERS: [char; 4] = ['`', '*', '_', '~'];

fn at_visible_end(state: &EditorState) -> bool {
    let caret = state.selection().resolved_head();
    caret.parent().is_textblock() && caret.parent_offset == caret.parent().content().size()
}

/// The Store's caret stands behind blanks at the end of a line, which the
/// ordinary display leaves out.
pub(super) fn behind_blanks(p: &Projection, state: &EditorState, head: usize) -> bool {
    p.focused().is_none()
        && at_visible_end(state)
        && p.source_position(state.selection().head())
            .and_then(|shown| p.source.get(shown..head))
            .map(|text| text.trim_start_matches(CLOSERS))
            .is_some_and(|text| !text.is_empty() && is_blank(text))
        && is_blank(&p.source[head..line_end(&p.source, head)])
}

/// Where text typed at the visible end of a line goes, if blanks follow there
/// that the ordinary display leaves out. That is behind the delimiters that
/// only close the shown text, unless the new text belongs inside of them.
pub(super) fn before_blanks(
    p: &Projection,
    state: &EditorState,
    head: usize,
    text: &str,
) -> Option<usize> {
    let caret = state.selection().resolved_head();
    if p.focused().is_some()
        || p.is_opaque_at(head)
        || caret.parent().ty().spec().code
        || caret.parent_offset == 0
        || !at_visible_end(state)
    {
        return None;
    }
    let rest = &p.source[head..line_end(&p.source, head)];
    // A blank at the end of a style would keep it from closing.
    let outside = is_blank(text)
        || match state.stored_marks() {
            Some(marks) => marks.is_empty(),
            None => caret.marks().is_empty(),
        };
    let blanks = if outside {
        rest.trim_start_matches(CLOSERS)
    } else {
        rest
    };
    let at = head + rest.len() - blanks.len();
    (!blanks.is_empty()
        && is_blank(blanks)
        && (is_blank(text) || p.source_end(caret.pos).is_some_and(|end| end < at)))
    .then_some(at)
}

fn head_of(selections: &ExternalSelections) -> usize {
    selections
        .ranges
        .get(selections.primary)
        .map_or(0, |range| range.1)
}

/// References that stay text because their definition is missing.
pub(super) fn moved_notes(
    notes: &[usize],
    edits: &[(std::ops::Range<usize>, String)],
) -> Vec<usize> {
    notes
        .iter()
        .filter_map(|&note| {
            let mut at = note;
            for (range, text) in edits {
                if range.start <= note && note < range.end {
                    return None;
                }
                if range.end <= note {
                    at = at + text.len() - range.len();
                }
            }
            Some(at)
        })
        .collect()
}

/// Whether text of more than one block is selected.
pub(super) fn across_blocks(state: &EditorState) -> bool {
    let selection = state.selection();
    let (from, to) = (selection.resolved_from(), selection.resolved_to());
    selection.as_text().is_some() && !from.same_parent(to)
}

/// The transaction from one display to another. It names only the stretch
/// that differs, so folds, decorations and views of the rest stay in place.
/// The projection adopts the resulting tree, which positions of the next
/// selection resolve against.
pub(super) fn shown(old: &EditorState, next: &mut Projection) -> Result<Transaction, String> {
    let mut tr = old.tr();
    if let Some((from, to, end)) = difference(old.doc(), &next.doc) {
        let narrow = next
            .doc
            .slice(from, end, false)
            .is_ok_and(|slice| tr.replace(from, to, slice).is_ok());
        if !narrow || *tr.doc() != next.doc {
            tr = old.tr();
            let all = Slice::new(next.doc.content().clone(), 0, 0);
            tr.replace(0, old.doc().content().size(), all)
                .map_err(|e| e.to_string())?;
        }
    }
    if *tr.doc() != next.doc {
        return Err("显示内容与原文不一致，原文未变".into());
    }
    // The source says what an emptied document still is.
    tr.set_meta(PREVENT_CLEAR_DOCUMENT, true.into());
    next.doc = tr.doc().clone();
    Ok(tr)
}

/// Where two documents differ: the start, and the end in each.
fn difference(old: &Node, new: &Node) -> Option<(usize, usize, usize)> {
    let start = old.content().find_diff_start(new.content(), 0)?;
    let sizes = (old.content().size(), new.content().size());
    let (to, end) = difference_end(old.content(), new.content(), sizes)?;
    // A repeated text can match from both sides at once.
    let shared = start.saturating_sub(to.min(end));
    Some((start, to + shared, end + shared))
}

fn difference_end(
    old: &Fragment,
    new: &Fragment,
    (mut a, mut b): (usize, usize),
) -> Option<(usize, usize)> {
    let (mut i, mut j) = (old.child_count(), new.child_count());
    while i > 0 && j > 0 {
        let (x, y) = (old.child(i - 1), new.child(j - 1));
        if x != y {
            if !x.same_markup(y) {
                return Some((a, b));
            }
            if let (Some(x), Some(y)) = (x.text(), y.text()) {
                let same: usize = x
                    .chars()
                    .rev()
                    .zip(y.chars().rev())
                    .take_while(|(x, y)| x == y)
                    .map(|(x, _)| x.len_utf16())
                    .sum();
                return Some((a - same, b - same));
            }
            if let Some(inner) = difference_end(x.content(), y.content(), (a - 1, b - 1)) {
                return Some(inner);
            }
        }
        a -= x.node_size();
        b -= y.node_size();
        i -= 1;
        j -= 1;
    }
    (i != j).then_some((a, b))
}

/// A source range that owns the markers of what it covers, such as a list
/// selected as one object. No text position can express its ends.
pub(super) fn whole_blocks(p: &Projection, source: &ExternalSelections) -> bool {
    matches!(source.ranges.as_slice(), &[(a, h)]
        if a != h && edit::covers_blocks(&p.source, a.min(h)..a.max(h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_projection::manager;
    use nsh_base::rich_editor::state::TextSelection;

    /// A caret without a place shows at the closest one. Beside another text it
    /// would take the next letter along, so an edit that ends like that is not
    /// written.
    #[test]
    fn a_caret_is_shown_in_its_own_text_or_not_at_all() {
        let manager = manager();
        let text = "- 甲\n- 乙 \n\n丙\n\n丁\n===\n\n~~~\n戊\n~~~";
        let p = Projection::parse(manager.schema(), text.into()).unwrap();
        let at = |text: &str| p.source.find(text).unwrap();
        let shown = |text| TextSelection::create(&p.doc, p.rich_position(at(text)).unwrap(), None);
        for (visible, head) in [
            ("乙", at("乙")),
            ("乙", at("乙 ") + "乙 ".len()),
            ("丁", at("===") + 3),
            ("戊", p.source.len()),
            // The blank line may have no row.
            ("乙", at("丙") - 1),
        ] {
            assert!(shows_its_text(&p, &shown(visible), head), "{visible}");
        }
        for (visible, head) in [("甲", at("乙")), ("丙", at("乙")), ("丙", at("===") + 3)] {
            assert!(!shows_its_text(&p, &shown(visible), head), "{visible}");
        }
    }
}
