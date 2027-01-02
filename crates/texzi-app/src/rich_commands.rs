//! Shared command entry points. Forms reuse the existing view controllers;
//! document actions use the same session, source bridge and Store as typing.
mod marks;
mod spacing;
pub(crate) use marks::{
    key_name as mark_key_name, transaction as selected_mark, verified_edits as mark_edits,
};
pub(crate) use spacing::verified_edits as spacing_edits;

use crate::{
    editor_owner::NativeView,
    rich_owner::ModeGate,
    rich_projection::Projection,
    table_controls::{TableAction, action_transaction, cell_position},
};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::{
        commands::toggle_mark,
        state::{EditorState, TextSelection, Transaction, TransactionOrigin},
        tables::{cell_around, selected_rect},
    },
};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormRequest {
    Link,
    CodeLanguage,
    TableAlignment,
    Table,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Applied { body_changed: bool },
    Form(FormRequest),
}

/// One command per Markdown heading level. No default shortcut.
pub(crate) const HEADINGS: [&str; 6] = [
    "texzi.markdown.heading1",
    "texzi.markdown.heading2",
    "texzi.markdown.heading3",
    "texzi.markdown.heading4",
    "texzi.markdown.heading5",
    "texzi.markdown.heading6",
];

pub(crate) fn heading_level(id: &str) -> Option<u8> {
    HEADINGS
        .iter()
        .position(|heading| *heading == id)
        .map(|at| at as u8 + 1)
}

const COMMAND_IDS: &[&str] = &[
    crate::rich_owner::COPY_MARKDOWN,
    INDENT_LIST,
    OUTDENT_LIST,
    "texzi.markdown.spaceCjk",
    "texzi.markdown.moveBlockUp",
    "texzi.markdown.moveBlockDown",
    "texzi.markdown.bold",
    "texzi.markdown.italic",
    "texzi.markdown.strikethrough",
    "texzi.markdown.inlineCode",
    "texzi.markdown.toggleTask",
    "texzi.markdown.exitCodeBlock",
    "texzi.markdown.insertLink",
    "texzi.markdown.setCodeLanguage",
    "texzi.markdown.table.insertRow",
    "texzi.markdown.table.deleteRow",
    "texzi.markdown.table.insertColumn",
    "texzi.markdown.table.deleteColumn",
    "texzi.markdown.table.alignColumn",
];
pub(crate) fn handles(id: &str) -> bool {
    COMMAND_IDS.contains(&id) || heading_level(id).is_some()
}

pub(crate) const INDENT_LIST: &str = "texzi.edit.indent";
pub(crate) const OUTDENT_LIST: &str = "texzi.edit.outdent";

pub(crate) fn list_indent_direction(id: &str) -> Option<bool> {
    match id {
        INDENT_LIST => Some(false),
        OUTDENT_LIST => Some(true),
        _ => None,
    }
}

fn mark_name(id: &str) -> Option<&'static str> {
    match id {
        "texzi.markdown.bold" => Some("bold"),
        "texzi.markdown.italic" => Some("italic"),
        "texzi.markdown.strikethrough" => Some("strike"),
        "texzi.markdown.inlineCode" => Some("code"),
        _ => None,
    }
}
fn current(
    gate: &ModeGate,
    source: &NativeView,
    id: &str,
    writable: bool,
) -> Result<(EditorState, Projection), String> {
    if !handles(id) {
        return Err(
            crate::i18n::text("richCommand.markdownCommandUnavailableDocumentUnchanged").into(),
        );
    }
    current_context(gate, source, writable)
}
fn current_context(
    gate: &ModeGate,
    source: &NativeView,
    writable: bool,
) -> Result<(EditorState, Projection), String> {
    let state = current_state(gate, writable)?;
    let snapshot = source.snapshot()?;
    let projection = Projection::parse(state.schema(), snapshot.rope.to_string())?;
    if state.doc() != &projection.doc {
        return Err(crate::i18n::text("richCommand.textChangedRunTheCommandAgain").into());
    }
    Ok((state, projection))
}

fn current_state(gate: &ModeGate, writable: bool) -> Result<EditorState, String> {
    if gate.busy() {
        return Err(crate::i18n::text(
            "richCommand.finishOrCancelCompositionBeforeMarkdownCommand",
        )
        .into());
    }
    if !gate.rich_mode.get() {
        return Err(crate::i18n::text("richCommand.switchToRichTextToThisCommand").into());
    }
    if !writable {
        return Err(crate::i18n::text("richCommand.cannotEditAReadOnlyDocument").into());
    }
    let session = gate.session();
    if session.composing() {
        return Err(crate::i18n::text(
            "richCommand.finishOrCancelCompositionBeforeMarkdownCommand",
        )
        .into());
    }
    Ok(session.state())
}

fn table_target(state: &EditorState) -> Result<(usize, usize, usize), String> {
    let selection = state.selection();
    if selection.as_text().is_none() {
        return Err(crate::i18n::text("richCommand.placeTheTextCaretInCellFirst").into());
    }
    let anchor = cell_around(selection.resolved_anchor())
        .ok_or(crate::i18n::text("richCommand.placeTheCaretInACellFirst"))?;
    let head = cell_around(selection.resolved_head())
        .ok_or(crate::i18n::text("richCommand.placeTheCaretInACellFirst"))?;
    if anchor.pos != head.pos {
        return Err(crate::i18n::text("richCommand.selectTextInASingleTableAction").into());
    }
    let rect =
        selected_rect(state).ok_or(crate::i18n::text("richCommand.placeTheCaretInACellFirst"))?;
    if !rect.map.problems.is_empty()
        || rect.rect.right != rect.rect.left + 1
        || rect.rect.bottom != rect.rect.top + 1
    {
        return Err(crate::i18n::text("richCommand.thisCommandRequiresASimpleMergedCells").into());
    }
    let mut base = 0;
    let block = (0..state.doc().child_count())
        .find(|i| {
            let at = base;
            base += state.doc().child(*i).node_size();
            at + 1 == rect.table_start
        })
        .ok_or(crate::i18n::text("richCommand.editNestedTablesInSource"))?;
    Ok((block, rect.rect.top, rect.rect.left))
}

fn move_direction(id: &str) -> Option<bool> {
    match id {
        "texzi.markdown.moveBlockUp" => Some(false),
        "texzi.markdown.moveBlockDown" => Some(true),
        _ => None,
    }
}

fn check_context(
    gate: &ModeGate,
    state: &EditorState,
    projection: &Projection,
    id: &str,
) -> Result<(), String> {
    if let Some(outdent) = list_indent_direction(id) {
        gate.selection_view().track_selection();
        if !gate.session().is_editable() {
            return Err(
                crate::i18n::text("richCommand.cannotChangeListIndentationInOnlyDocument").into(),
            );
        }
        return crate::rich_owner::list_indentation(state, outdent, None);
    }
    if let Some(down) = move_direction(id)
        && !gate.can_move_quiet_blocks(down)
    {
        return Err(crate::i18n::text("richCommand.noAdjacentBlockInThatSameLevel").into());
    }
    if let Some(name) = mark_name(id) {
        let mark = state
            .schema()
            .mark_type(name)
            .ok_or(crate::i18n::text("richCommand.thisFormatIsUnavailable"))?;
        if !marks::available(state, &mark) {
            return Err(crate::i18n::text("richCommand.noEligibleTextInThisSelection").into());
        }
    } else if heading_level(id).is_some() {
        crate::block_controls::target(state, projection)?;
    } else if id == "texzi.markdown.toggleTask" {
        if !crate::rich_owner::can_toggle_tasks(state) {
            return Err(crate::i18n::text("richCommand.placeTheCaretOrSelectionTaskFirst").into());
        }
    } else if id == "texzi.markdown.table.alignColumn" {
        crate::rich_projection::table_alignment::columns(state)
            .ok_or(crate::i18n::text("richCommand.selectATableColumnFirst"))?;
    } else if id.starts_with("texzi.markdown.table.") {
        table_target(state)?;
    } else if id == "texzi.markdown.exitCodeBlock" || id == "texzi.markdown.setCodeLanguage" {
        let target = projection.current_code_target(state)?;
        if id == "texzi.markdown.setCodeLanguage" && !target.fenced {
            return Err(crate::i18n::text("richCommand.indentedCodeHasNoLanguageInSource").into());
        }
    } else if id == "texzi.markdown.insertLink" {
        projection.link_target(state)?;
    }
    Ok(())
}

// Borrow only for the selected-text Bold check. Execution still rebuilds
// its context, and a stale or noncanonical view takes the original path.
fn selected_bold_availability(
    gate: &ModeGate,
    source: &NativeView,
    state: &EditorState,
) -> Option<Result<(), String>> {
    if !gate.owns_source_view(source)
        || state.selection().as_text().is_none()
        || state.selection().empty()
    {
        return None;
    }
    let snapshot = source.snapshot().ok()?;
    gate.with_visible_projection(snapshot.revision, |projection| {
        if !projection.literal_footnotes.is_empty()
            || !projection.generated_spaces.is_empty()
            || snapshot.rope != projection.source.as_str()
            || state.doc() != &projection.doc
        {
            return None;
        }
        Some(check_context(
            gate,
            state,
            projection,
            "texzi.markdown.bold",
        ))
    })?
}

/// Read-only context availability: no command is dispatched or run as a probe.
pub(crate) fn availability(
    gate: &ModeGate,
    source: &NativeView,
    id: &str,
    writable: bool,
) -> Result<(), String> {
    if id == crate::rich_owner::COPY_MARKDOWN {
        return copy_ready(gate, source);
    }
    if let Some(down) = move_direction(id) {
        return check_move(gate, source, down, writable);
    }
    if id == "texzi.markdown.bold"
        && let Some(result) =
            selected_bold_availability(gate, source, &current_state(gate, writable)?)
    {
        return result;
    }
    let (state, projection) = current(gate, source, id, writable)?;
    check_context(gate, &state, &projection, id)
}

fn copy_ready(gate: &ModeGate, source: &NativeView) -> Result<(), String> {
    if !gate.owns_source_view(source) {
        return Err(crate::i18n::text("richCommand.theTextIsInAnotherEditorGroup").into());
    }
    gate.markdown_copy_ready()
}
fn check_move(
    gate: &ModeGate,
    source: &NativeView,
    down: bool,
    writable: bool,
) -> Result<(), String> {
    current_state(gate, writable)?;
    if !gate.owns_source_view(source) || !gate.can_move_quiet_blocks(down) {
        return Err(crate::i18n::text("richCommand.noAdjacentBlockInThatSameLevel").into());
    }
    Ok(())
}

/// Only visible palette rows use the mounted projection for their current revision.
/// A command still revalidates the live source when invoked.
pub(crate) fn availability_all<'a>(
    gate: &ModeGate,
    source: &NativeView,
    writable: bool,
    ids: &[&'a str],
) -> BTreeMap<&'a str, Result<(), String>> {
    let stale = crate::i18n::text("richCommand.textChangedRunTheCommandAgain");
    let results = current_state(gate, writable).and_then(|state| {
        let snapshot = source.body_snapshot().ok_or(stale)?;
        gate.with_visible_projection(snapshot.revision.0, |projection| {
            if state.doc() != &projection.doc {
                return Err(stale.to_owned());
            }
            Ok(ids
                .iter()
                .map(|&id| {
                    let ready = if id == "texzi.markdown.insertLink" {
                        projection.link_available(&state)
                    } else {
                        check_context(gate, &state, projection, id)
                    };
                    (id, ready)
                })
                .collect())
        })
        .ok_or_else(|| stale.to_owned())?
    });
    let mut available: BTreeMap<_, _> =
        results.unwrap_or_else(|error| ids.iter().map(|&id| (id, Err(error.clone()))).collect());
    if ids.contains(&crate::rich_owner::COPY_MARKDOWN) {
        available.insert(crate::rich_owner::COPY_MARKDOWN, copy_ready(gate, source));
    }
    available
}

fn parameter<'a>(args: &'a Value, name: &str, choices: &[&str]) -> Result<&'a str, String> {
    let object = args.as_object().ok_or(crate::i18n::text(
        "richCommand.commandParametersMustBeAnAnObject",
    ))?;
    if object.len() != 1 || !object.contains_key(name) {
        return Err(crate::i18n::format(
            "richCommand.requires",
            &[("name", &name)],
        ));
    }
    let value = object[name]
        .as_str()
        .ok_or_else(|| crate::i18n::format("richCommand.string", &[("name", &name)]))?;
    if !choices.contains(&value) {
        return Err(crate::i18n::format(
            "richCommand.invalid",
            &[("name", &name), ("value", &value)],
        ));
    }
    Ok(value)
}

fn build(
    state: &EditorState,
    projection: &Projection,
    id: &str,
    args: Option<&Value>,
) -> Result<Result<Transaction, FormRequest>, String> {
    if args.is_some()
        && !matches!(
            id,
            "texzi.markdown.table.insertRow"
                | "texzi.markdown.table.insertColumn"
                | "texzi.markdown.table.alignColumn"
        )
    {
        return Err(
            crate::i18n::text("richCommand.thisCommandDoesNotAcceptPropertiesPanel").into(),
        );
    }
    if let Some(outdent) = list_indent_direction(id) {
        let mut made = None;
        crate::rich_owner::list_indentation(state, outdent, Some(&mut |tr| made = Some(tr)))?;
        return Ok(Ok(made.ok_or(crate::i18n::text(
            "richCommand.noListIndentationChangeWasApplied",
        ))?));
    }
    if let Some(name) = mark_name(id) {
        if !state.selection().empty() {
            return marks::transaction(state, name).map(Ok);
        }
        let mark = state
            .schema()
            .mark_type(name)
            .ok_or(crate::i18n::text("richCommand.thisFormatIsUnavailable"))?;
        let mut made = None;
        if !toggle_mark(mark, None, true)(state, Some(&mut |tr| made = Some(tr))) {
            return Err(
                crate::i18n::text("richCommand.cannotToggleThisFormatInCurrentSelection").into(),
            );
        }
        return Ok(Ok(made.ok_or(crate::i18n::text(
            "richCommand.noFormattingChangeWasApplied",
        ))?));
    }
    if let Some(level) = heading_level(id) {
        let position = crate::block_controls::target(state, projection)?;
        return crate::block_controls::transaction(state, position, Some(level)).map(Ok);
    }
    if id == "texzi.markdown.spaceCjk" {
        return spacing::transaction(state, projection).map(Ok);
    }
    if id == "texzi.markdown.toggleTask" {
        return crate::rich_owner::toggle_quiet_tasks(state)
            .map(Ok)
            .ok_or_else(|| {
                crate::i18n::text("richCommand.noTaskToToggleInCurrentSelection").into()
            });
    }
    if id == "texzi.markdown.exitCodeBlock" {
        return Ok(Ok(projection.code_exit_transaction(state)?));
    }
    if id == "texzi.markdown.insertLink" {
        return Ok(Err(FormRequest::Link));
    }
    if id == "texzi.markdown.setCodeLanguage" {
        return Ok(Err(FormRequest::CodeLanguage));
    }
    if id == "texzi.markdown.table.alignColumn" {
        let Some(args) = args else {
            return Ok(Err(FormRequest::TableAlignment));
        };
        let value = parameter(args, "alignment", &["none", "left", "center", "right"])?;
        return crate::rich_projection::table_alignment::transaction(
            state,
            (value != "none").then_some(value),
        )
        .map(Ok);
    }
    let (block, row, column) = table_target(state)?;
    let action = match id {
        "texzi.markdown.table.insertRow" | "texzi.markdown.table.insertColumn" => {
            // The approved registry explicitly defines position=after when
            // omitted. Explicit parameters still pass the strict validator.
            let before = match args {
                Some(args) => parameter(args, "position", &["before", "after"])? == "before",
                None => false,
            };
            match (id.ends_with("insertRow"), before) {
                (true, true) if row == 0 => {
                    return Err(crate::i18n::text("richCommand.selectARowAfterTheBodyRow").into());
                }
                (true, true) => TableAction::RowBefore,
                (true, false) => TableAction::RowAfter,
                (false, true) => TableAction::ColumnBefore,
                (false, false) => TableAction::ColumnAfter,
            }
        }
        "texzi.markdown.table.deleteRow" => TableAction::DeleteRow,
        "texzi.markdown.table.deleteColumn" => TableAction::DeleteColumn,
        _ => return Err(crate::i18n::text("richCommand.thisMarkdownCommandIsUnavailable").into()),
    };
    let mut tr = action_transaction(state, block, row, column, action)?;
    // The command registry promises focus in the newly inserted row/column.
    // The common table source action and META remain unchanged.
    let inserted = match action {
        TableAction::RowBefore => Some((row, column)),
        TableAction::RowAfter => Some((row + 1, column)),
        TableAction::ColumnBefore => Some((row, column)),
        TableAction::ColumnAfter => Some((row, column + 1)),
        _ => None,
    };
    if let Some((row, column)) = inserted {
        let at = cell_position(tr.doc(), block, row, column)
            .ok_or(crate::i18n::text("richCommand.cannotMapTheNewCellPosition"))?;
        tr.set_selection(TextSelection::create(tr.doc(), at, None));
    }
    Ok(Ok(tr))
}

fn preflight(projection: &Projection, tr: &Transaction) -> Result<Projection, String> {
    tr.doc().check().map_err(|e| e.to_string())?;
    let (edits, verified) =
        projection.transaction_edits_with_projection(tr.doc(), std::slice::from_ref(tr))?;
    if edits.is_empty() && &projection.doc != tr.doc() {
        return Err(crate::i18n::text("richCommand.cannotMapThisChangeToOriginalUnchanged").into());
    }
    let next = if let Some(verified) = verified {
        verified
    } else {
        let mut raw = projection.source.clone();
        for (range, text) in edits.iter().rev() {
            raw.replace_range(range.clone(), text);
        }
        Projection::parse(tr.schema(), raw)?
    };
    if &next.doc != tr.doc() {
        return Err(crate::i18n::text(
            "richCommand.cannotPreserveTheOriginalSourceOriginalUnchanged",
        )
        .into());
    }
    let selection = tr.selection();
    if crate::rich_owner::source_selection(&next, &selection, |pos| next.source_position(pos))
        .is_none()
    {
        return Err(crate::i18n::text(
            "richCommand.cannotMapTheResultingSelectionOriginalUnchanged",
        )
        .into());
    }
    Ok(next)
}

fn execute(
    gate: &ModeGate,
    source: &NativeView,
    id: &str,
    args: Option<&Value>,
    writable: bool,
) -> Result<Outcome, String> {
    if id == crate::rich_owner::COPY_MARKDOWN {
        copy_ready(gate, source)?;
        gate.copy_as_markdown()?;
        return Ok(Outcome::Applied {
            body_changed: false,
        });
    }
    if let Some(down) = move_direction(id) {
        check_move(gate, source, down, writable)?;
        return gate
            .move_quiet_blocks(down)
            .map(|body_changed| Outcome::Applied { body_changed });
    }
    let (state, projection) = current(gate, source, id, writable)?;
    check_context(gate, &state, &projection, id)?;
    let mut tr = match build(&state, &projection, id, args)? {
        Ok(tr) => tr,
        Err(form) => return Ok(Outcome::Form(form)),
    };
    tr.set_origin(TransactionOrigin::User);
    let verified = preflight(&projection, &tr)?;
    // Only this synchronous dispatch may borrow the already checked parse.
    let preview = if id == "texzi.markdown.bold" && gate.owns_source_view(source) {
        gate.prepare_bold_preview(&state, &projection, &mut tr, verified)
    } else {
        drop(verified);
        None
    };
    let expected = tr.doc().clone();
    let expected_selection = tr.selection().to_json();
    let expected_marks = tr
        .stored_marks_set()
        .then(|| tr.stored_marks().map(<[_]>::to_vec));
    let body_changed = state.doc() != &expected;
    let revision = source.snapshot()?.revision;
    gate.status.set(String::new());
    let session = gate.session();
    session.dispatch(tr).map_err(|e| e.to_string())?;
    drop(preview);
    let status = gate.status.get();
    if !status.is_empty() {
        return Err(status);
    }
    let accepted = session.state();
    if accepted.doc() != &expected
        || accepted.selection().to_json() != expected_selection
        || expected_marks.is_some_and(|marks| accepted.stored_marks() != marks.as_deref())
    {
        return Err(crate::i18n::text("richCommand.theEditorCouldNotConfirmAndStatus").into());
    }
    let committed = source.snapshot()?;
    if body_changed
        && committed.revision
            != revision.checked_add(1).ok_or(crate::i18n::text(
                "richCommand.documentRevisionLimitReached",
            ))?
        || !body_changed && committed.revision != revision
    {
        return Err(
            crate::i18n::text("richCommand.sharedDocumentRevisionDoesNotExpectedResult").into(),
        );
    }
    Ok(Outcome::Applied { body_changed })
}

pub(crate) fn run(
    gate: &ModeGate,
    source: &NativeView,
    id: &str,
    writable: bool,
) -> Result<Outcome, String> {
    execute(gate, source, id, None, writable)
}

pub(crate) fn run_with(
    gate: &ModeGate,
    source: &NativeView,
    id: &str,
    args: &Value,
    writable: bool,
) -> Result<Outcome, String> {
    if args.as_object().is_none_or(|object| object.is_empty()) {
        return Err(crate::i18n::text(
            "richCommand.provideExplicitCommandParametersDocumentUnchanged",
        )
        .into());
    }
    execute(gate, source, id, Some(args), writable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_core::prelude::*;
    use serde_json::json;
    use std::rc::Rc;

    fn runtime(f: impl FnOnce()) {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        f();
    }
    fn setup(raw: &str) -> (Rc<NativeView>, Rc<ModeGate>) {
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        (source, gate)
    }
    fn bytes(source: &NativeView) -> Vec<u8> {
        source.inspect(|store, id| {
            store
                .snapshot(store.view(id).unwrap().doc)
                .unwrap()
                .body
                .to_utf8()
        })
    }
    fn audit(source: &NativeView) -> String {
        source.inspect(|store, id| {
            let doc = store.view(id).unwrap().doc;
            let s = store.snapshot(doc).unwrap();
            format!(
                "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                s.revision,
                s.token,
                s.body.to_utf8(),
                s.body.eols(),
                s.body.origins(),
                store.history_depth(doc),
                store.dirty(doc)
            )
        })
    }
    fn select(source: &NativeView, gate: &ModeGate, needle: &str, whole: bool) {
        let state = gate.session().state();
        let p =
            Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string()).unwrap();
        let start = p.source.find(needle).unwrap();
        let a = p.rich_position(start).unwrap();
        let h = if whole {
            p.rich_position(start + needle.len()).unwrap()
        } else {
            a
        };
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), a, Some(h)));
        gate.session().dispatch(tr).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    }
    #[test]
    fn heading_commands_cover_h1_to_h6_and_change_only_the_marker() {
        runtime(|| {
            for (at, id) in HEADINGS.into_iter().enumerate() {
                let marker = "#".repeat(at + 1);
                for raw in ["正文 **粗**\n\n尾段\n", "### 正文 **粗**\n\n尾段\n"] {
                    let (source, gate) = setup(raw);
                    select(&source, &gate, "正文", false);
                    assert_eq!(availability(&gate, &source, id, true), Ok(()));
                    let expected = format!("{marker} 正文 **粗**\n\n尾段\n");
                    assert_eq!(
                        run(&gate, &source, id, true),
                        Ok(Outcome::Applied {
                            body_changed: raw != expected
                        })
                    );
                    assert_eq!(bytes(&source), expected.as_bytes());
                    if raw != expected {
                        assert!(source.inspect(|store, id| {
                            store.history_depth(store.view(id).unwrap().doc).unwrap().0 == 1
                        }));
                    }
                }
            }
            for id in ["texzi.markdown.heading0", "texzi.markdown.heading7"] {
                assert!(!handles(id));
            }
            // Seven marks are body text. No command turns them into a level.
            let raw = "####### 七个井号\n\n```\n###### 代码\n```\n";
            let (source, gate) = setup(raw);
            assert_eq!(
                gate.session().state().doc().child(0).ty().name(),
                "paragraph"
            );
            select(&source, &gate, "代码", false);
            assert!(availability(&gate, &source, HEADINGS[5], true).is_err());
            assert!(run(&gate, &source, HEADINGS[5], true).is_err());
            assert_eq!(bytes(&source), raw.as_bytes());
        });
    }

    #[test]
    fn selected_bold_checks_only_a_current_owned_projection_and_preserves_diagnostics() {
        runtime(|| {
            let id = "texzi.markdown.bold";
            let (source, gate) = setup("apple");
            select(&source, &gate, "apple", true);
            let state = gate.session().state();
            let original = audit(&source);
            let full = |view: &NativeView, writable| {
                current(&gate, view, id, writable)
                    .and_then(|(state, p)| check_context(&gate, &state, &p, id))
            };
            assert_eq!(
                selected_bold_availability(&gate, &source, &state),
                Some(Ok(()))
            );
            for writable in [true, false] {
                assert_eq!(
                    availability(&gate, &source, id, writable),
                    full(&source, writable)
                );
            }
            assert!(availability(&gate, &source, id, false).is_err());
            for text in ["apple", "other"] {
                let (other, other_gate) = setup(text);
                select(&other, &other_gate, text, true);
                assert!(selected_bold_availability(&gate, &other, &state).is_none());
                assert_eq!(availability(&gate, &other, id, true), full(&other, true));
            }
            assert_eq!(audit(&source), original);
            select(&source, &gate, "apple", false);
            assert!(selected_bold_availability(&gate, &source, &gate.session().state()).is_none());
            select(&source, &gate, "apple", true);
            let sibling = source.sibling_source().unwrap();
            let old = sibling.snapshot().unwrap();
            sibling
                .edit(
                    old.revision,
                    old.view_epoch,
                    vec![(0..5, "other".into())],
                    old.selections,
                    nsh_base::editor::ExternalEditKind::Other,
                )
                .unwrap();
            // Store has advanced, but the Rich owner has not been notified yet.
            assert!(selected_bold_availability(&gate, &source, &gate.session().state()).is_none());
            assert_eq!(availability(&gate, &source, id, true), full(&source, true));
            assert_eq!(
                availability(&gate, &source, id, true).unwrap_err(),
                "正文版本已变化，请重新执行命令"
            );
            sibling.notify();
        });
    }

    #[test]
    fn batch_link_checks_skip_both_asts_after_typing_selection_and_bold() {
        runtime(|| {
            let (source, gate) = setup("# Start87\n\nRECOVERY87ACTIVE\n");
            let id = "texzi.markdown.insertLink";
            let check = |selected: bool, cold: bool| {
                let before = audit(&source);
                let (resources, widen) = Projection::link_parse_counts();
                let state = gate.session().state();
                assert_eq!(!state.selection().empty(), selected);
                assert_eq!(availability_all(&gate, &source, true, &[id])[id], Ok(()));
                assert_eq!(Projection::link_parse_counts(), (resources, widen));
                // Replay the old batch check on the very same projection.
                let revision = source.snapshot().unwrap().revision;
                gate.with_visible_projection(revision, |p| check_context(&gate, &state, p, id))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    Projection::link_parse_counts(),
                    (resources + usize::from(cold), widen + usize::from(selected))
                );
                assert_eq!(audit(&source), before);
            };

            select(&source, &gate, "87ACTIVE", false);
            let session = gate.session();
            let mut tr = session.state().tr();
            tr.insert_text("X", None, None);
            tr.set_origin(TransactionOrigin::Input);
            session.dispatch(tr).unwrap();
            assert_eq!(bytes(&source), b"# Start87\n\nRECOVERYX87ACTIVE\n");
            check(false, true);
            select(&source, &gate, "RECOVERYX87ACTIVE", true);
            check(true, false);
            run(&gate, &source, "texzi.markdown.bold", true).unwrap();
            let bold = b"# Start87\n\n**RECOVERYX87ACTIVE**\n";
            assert_eq!(bytes(&source), bold);
            check(true, true);

            let controls =
                crate::rich_controls::ResourceControls::new(gate.clone(), source.clone());
            let (resources, widen) = Projection::link_parse_counts();
            controls
                .begin(crate::rich_projection::ResourceKind::Link)
                .unwrap();
            assert_eq!(Projection::link_parse_counts(), (resources + 1, widen + 1));
            assert!(controls.creating.get());
            assert_eq!(controls.text.get(), "RECOVERYX87ACTIVE");
            controls.url.set("./new".into());
            controls.apply().unwrap();
            let linked = b"# Start87\n\n[**RECOVERYX87ACTIVE**](<./new>)\n";
            assert_eq!(bytes(&source), linked);
            gate.shell_history(true).unwrap();
            assert_eq!(bytes(&source), bold);
            gate.shell_history(false).unwrap();
            assert_eq!(bytes(&source), linked);
        });
    }

    #[test]
    fn dispatcher_formats_share_owner_history_and_preserve_unknown_neighbor_and_eols() {
        runtime(|| {
            let raw = "apple\r\n\r\n<keep data-a='1'>raw</keep>\n";
            for (id, value) in [
                ("bold", "**apple**"),
                ("italic", "*apple*"),
                ("strikethrough", "~~apple~~"),
                ("inlineCode", "`apple`"),
            ] {
                let (source, gate) = setup(raw);
                select(&source, &gate, "apple", true);
                let id = format!("texzi.markdown.{id}");
                let before = audit(&source);
                availability(&gate, &source, &id, true).unwrap();
                assert_eq!(audit(&source), before);
                assert_eq!(
                    run(&gate, &source, &id, true).unwrap(),
                    Outcome::Applied { body_changed: true }
                );
                assert_eq!(
                    bytes(&source),
                    raw.replacen("apple", value, 1).as_bytes(),
                    "{id}"
                );
                gate.to_source();
                gate.shell_history(true).unwrap();
                assert_eq!(bytes(&source), raw.as_bytes());
                gate.shell_history(false).unwrap();
                assert_eq!(bytes(&source), raw.replacen("apple", value, 1).as_bytes());
            }
        });
    }
    #[test]
    fn dispatcher_cursor_format_changes_only_future_style_until_text_is_typed() {
        runtime(|| {
            let raw = "apple\r\n\r\n<keep>raw</keep>\n";
            let (source, gate) = setup(raw);
            select(&source, &gate, "apple", false);
            let before = audit(&source);
            assert_eq!(
                run(&gate, &source, "texzi.markdown.bold", true).unwrap(),
                Outcome::Applied {
                    body_changed: false
                }
            );
            assert_eq!(audit(&source), before);
            let state = gate.session().state();
            assert!(
                state
                    .stored_marks()
                    .unwrap()
                    .iter()
                    .any(|mark| mark.ty.name() == "bold")
            );
            let mut tr = state.tr();
            tr.insert_text("X", None, None);
            gate.session().dispatch(tr).unwrap();
            assert!(gate.status.get().is_empty(), "{}", gate.status.get());
            assert_eq!(
                bytes(&source),
                raw.replacen("apple", "**X**apple", 1).as_bytes()
            );
            gate.shell_history(true).unwrap();
            assert_eq!(bytes(&source), raw.as_bytes());
        });
    }
    #[test]
    fn dispatcher_task_and_code_exit_reuse_existing_source_transactions() {
        runtime(|| {
            let raw = "+ [ ] apple\r\n+ [X] pear\n\n<keep>raw</keep>\r\n";
            let (source, gate) = setup(raw);
            select(&source, &gate, "apple", false);
            assert_eq!(
                run(&gate, &source, "texzi.markdown.toggleTask", true).unwrap(),
                Outcome::Applied { body_changed: true }
            );
            assert_eq!(bytes(&source), raw.replacen("[ ]", "[x]", 1).as_bytes());
            gate.shell_history(true).unwrap();
            assert_eq!(bytes(&source), raw.as_bytes());
            let (source, gate) =
                setup("~~~rust extra\r\nbody\r\n~~~\r\n\r\n<keep>raw</keep>\n\nafter\r\n");
            select(&source, &gate, "body", false);
            let before = audit(&source);
            assert_eq!(
                run(&gate, &source, "texzi.markdown.exitCodeBlock", true).unwrap(),
                Outcome::Applied {
                    body_changed: false
                }
            );
            assert_eq!(audit(&source), before);
            let state = gate.session().state();
            let p = Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string())
                .unwrap();
            assert_eq!(
                p.source_position(state.selection().head()),
                p.source.find("after")
            );
        });
    }
    #[test]
    fn dispatcher_table_entries_default_to_after_focus_new_cells_and_keep_source_undo() {
        runtime(|| {
            let raw = "| h | v |\r\n| --- | --- |\r\n| a | b |\r\n\r\n<keep>raw</keep>\n";
            let cases = [
                (
                    "insertRow",
                    "| h | v |\r\n| --- | --- |\r\n| a | b |\r\n|  |  |\r\n\r\n<keep>raw</keep>\n",
                ),
                (
                    "insertColumn",
                    "| h |  | v |\r\n| --- | --- | --- |\r\n| a |  | b |\r\n\r\n<keep>raw</keep>\n",
                ),
                (
                    "deleteRow",
                    "| h | v |\r\n| --- | --- |\r\n\r\n<keep>raw</keep>\n",
                ),
                (
                    "deleteColumn",
                    "| v |\r\n| --- |\r\n| b |\r\n\r\n<keep>raw</keep>\n",
                ),
            ];
            for (name, expected) in cases {
                let (source, gate) = setup(raw);
                select(&source, &gate, "a", false);
                let id = format!("texzi.markdown.table.{name}");
                let before = audit(&source);
                availability(&gate, &source, &id, true).unwrap();
                assert_eq!(audit(&source), before);
                let outcome = run(&gate, &source, &id, true).unwrap();
                assert_eq!(outcome, Outcome::Applied { body_changed: true });
                assert_eq!(bytes(&source), expected.as_bytes(), "{id}");
                assert_eq!(
                    source.inspect(|store, view| store
                        .history_depth(store.view(view).unwrap().doc)
                        .unwrap()),
                    (1, 0),
                    "one transaction for {id}"
                );
                let inserted = match name {
                    "insertRow" => Some((2, 0)),
                    "insertColumn" => Some((1, 1)),
                    _ => None,
                };
                let source_caret = inserted.map(|(row, column)| {
                    let state = gate.session().state();
                    let target = cell_position(state.doc(), 0, row, column).unwrap();
                    assert_eq!(
                        (state.selection().anchor(), state.selection().head()),
                        (target, target),
                        "focus new cell for {id}"
                    );
                    let projected = Projection::parse(
                        state.schema(),
                        source.snapshot().unwrap().rope.to_string(),
                    )
                    .unwrap();
                    projected.source_position(target).unwrap()
                });
                gate.to_source();
                if let Some(at) = source_caret {
                    assert_eq!(
                        source.snapshot().unwrap().selections.ranges,
                        vec![(at, at)],
                        "new-cell Source mapping for {id}"
                    );
                }
                gate.shell_history(true).unwrap();
                assert_eq!(bytes(&source), raw.as_bytes());
                gate.shell_history(false).unwrap();
                assert_eq!(bytes(&source), expected.as_bytes());
            }
        });
    }
    #[test]
    fn dispatcher_forms_and_invalid_contexts_never_publish_partial_changes() {
        runtime(|| {
            let (source, gate) = setup("plain\r\n\r\n<keep>raw</keep>\n");
            let before = audit(&source);
            for writable in [true, false] {
                let all = availability_all(&gate, &source, writable, COMMAND_IDS);
                assert_eq!(all.len(), COMMAND_IDS.len());
                for id in COMMAND_IDS {
                    assert_eq!(
                        all.get(*id).unwrap(),
                        &availability(&gate, &source, id, writable),
                        "batch/single availability for {id}"
                    );
                }
                assert_eq!(
                    audit(&source),
                    before,
                    "batch availability must never write to Store"
                );
            }
            for id in [
                "texzi.markdown.toggleTask",
                "texzi.markdown.exitCodeBlock",
                "texzi.markdown.table.deleteRow",
                "texzi.markdown.setCodeLanguage",
            ] {
                assert!(availability(&gate, &source, id, true).is_err(), "{id}");
                assert!(run(&gate, &source, id, true).is_err(), "{id}");
                assert_eq!(audit(&source), before);
            }
            assert!(availability(&gate, &source, "texzi.markdown.insertLink", true).is_ok());
            assert_eq!(
                run(&gate, &source, "texzi.markdown.insertLink", true).unwrap(),
                Outcome::Form(FormRequest::Link)
            );
            assert_eq!(audit(&source), before, "new-link form routing is read-only");
            assert!(run(&gate, &source, "texzi.markdown.bold", false).is_err());
            source.set_composing(true);
            assert!(availability(&gate, &source, "texzi.markdown.bold", true).is_err());
            source.set_composing(false);
            gate.to_source();
            assert!(run(&gate, &source, "texzi.markdown.bold", true).is_err());
            assert_eq!(audit(&source), before);
            for id in [
                "texzi.markdown.pasteMarkdown",
                "texzi.markdown.toggleSyncScroll",
            ] {
                assert!(!handles(id));
                assert!(run(&gate, &source, id, true).is_err());
            }
            let (source, gate) = setup(
                "[label](target)\r\n\r\n~~~rust\r\nbody\r\n~~~\r\n\r\n| h | v |\r\n| --- | --- |\r\n| a | b |\r\n",
            );
            select(&source, &gate, "label", false);
            let before = audit(&source);
            assert_eq!(
                run(&gate, &source, "texzi.markdown.insertLink", true).unwrap(),
                Outcome::Form(FormRequest::Link)
            );
            assert_eq!(audit(&source), before);
            select(&source, &gate, "body", false);
            let before = audit(&source);
            assert_eq!(
                run(&gate, &source, "texzi.markdown.setCodeLanguage", true).unwrap(),
                Outcome::Form(FormRequest::CodeLanguage)
            );
            assert_eq!(audit(&source), before);
            select(&source, &gate, "a | b", false);
            let before = audit(&source);
            assert_eq!(
                run(&gate, &source, "texzi.markdown.table.alignColumn", true).unwrap(),
                Outcome::Form(FormRequest::TableAlignment)
            );
            for args in [
                Value::Null,
                json!({}),
                json!({"position":"unknown"}),
                json!({"position":"after","extra":1}),
            ] {
                assert!(
                    run_with(
                        &gate,
                        &source,
                        "texzi.markdown.table.insertRow",
                        &args,
                        true
                    )
                    .is_err()
                );
                assert_eq!(audit(&source), before);
            }
            assert!(
                run_with(
                    &gate,
                    &source,
                    "texzi.markdown.table.alignColumn",
                    &json!({"alignment":"unknown"}),
                    true
                )
                .is_err()
            );
            assert_eq!(audit(&source), before);
        });
    }
}
