//! Availability and execution of the text toolbox commands. The toolbox,
//! palette and shortcuts share both, so a reason never depends on the entry.
use super::*;
use crate::text_transforms::{Case, convert_case, formatter::Format};
use crate::toolbox_catalog::{Needs, TOOLS, Tool, View as Support, tool_by_id};

pub(super) const PASTE_PLAIN: &str = "texzi.edit.pastePlain";

mod rich;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) reason: String,
    /// The command works after switching this document to plain text.
    pub(super) switch: bool,
}

/// What the checks read from the active document. One value serves every
/// visible command, so a caret move does not inspect the text 90 times.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Context {
    /// Applies to every command, for example a read-only document.
    closed: Option<&'static str>,
    rich: bool,
    markdown: bool,
    format: Option<Format>,
    find: bool,
    selected: bool,
    carets: usize,
    block: rich::Block,
    /// Reasons from the Markdown commands that inspect the block structure.
    structure: Vec<(&'static str, String)>,
}

#[cfg(test)]
thread_local! {
    pub(super) static CONTEXT_READS: Cell<usize> = const { Cell::new(0) };
}

impl Context {
    /// Serves every command. A list of commands reads it once, not per row.
    pub(super) fn read(shell: &Shell) -> Self {
        Self::read_for(shell, TOOLS)
    }

    /// Checks the block structure only for the given commands.
    pub(super) fn read_for(shell: &Shell, tools: &[Tool]) -> Self {
        #[cfg(test)]
        CONTEXT_READS.set(CONTEXT_READS.get() + 1);
        let closed = |key| Self {
            closed: Some(crate::i18n::text(key)),
            ..Self::default()
        };
        if shell.settings_active() || shell.viewer.active.get() || shell.viewer.expanded() {
            return closed("shell.switchBackToADocumentFirst");
        }
        let Some(doc) = shell.current() else {
            return closed("shell.noActiveDocument");
        };
        if !doc.editable_body_ready() {
            return closed("tool.readOnly");
        }
        if doc.pending_mode.get().is_some() {
            return closed("transform.waitForTheEditorToSwitchModes");
        }
        if doc.gate.busy() {
            return closed("draftclose.finishOrCancelCompositionFirst");
        }
        let rich = doc.displayed_rich();
        let view = doc.gate.selection_view();
        view.track();
        view.track_selection();
        let ranges = view
            .snapshot()
            .map(|snapshot| snapshot.selections.ranges)
            .unwrap_or_default();
        Self {
            closed: None,
            rich,
            markdown: doc.is_markdown(),
            format: text_transform_panel::document_format(&doc),
            find: find_panel::is_open(&shell.panel.get()),
            selected: ranges.iter().any(|(a, b)| a != b),
            carets: ranges.len(),
            block: if rich {
                rich::Block::read(&doc)
            } else {
                rich::Block::default()
            },
            structure: if rich {
                rich::structure(&doc, tools)
            } else {
                Vec::new()
            },
        }
    }

    fn refusal(&self, id: &str) -> Option<&str> {
        let (_, reason) = self.structure.iter().find(|(other, _)| *other == id)?;
        Some(reason)
    }
}

/// Commands added by the toolbox. The others keep their existing routes and
/// checks, including the ones that already switch the view by themselves.
pub(super) fn handles(id: &str) -> bool {
    tool_by_id(id).is_some_and(Tool::registered)
        && source_command(id).is_none()
        && !crate::rich_commands::handles(id)
        && find_panel::Toggle::command(id).is_none()
        && !matches!(
            id,
            "texzi.find.open"
                | "texzi.find.selectAllMatches"
                | "texzi.compare.open"
                | text_transform_panel::FORMAT
        )
}

/// First unmet requirement: page, read-only, view, file type, find panel,
/// selection, then carets.
pub(super) fn block(tool: &Tool, context: &Context) -> Option<Block> {
    let refused = |reason: &str| {
        Some(Block {
            reason: reason.into(),
            switch: false,
        })
    };
    let plain = |key| refused(crate::i18n::text(key));
    let switch = |key| {
        Some(Block {
            reason: crate::i18n::text(key).into(),
            switch: true,
        })
    };
    if let Some(reason) = context.closed {
        return refused(reason);
    }
    if !tool.registered() {
        return plain("shell.thisCommandIsUnavailableYourNotChanged");
    }
    // `rich_commands` alone decides about the commands it runs, so the toolbox
    // and the palette give one reason.
    let owned = crate::rich_commands::handles(tool.id);
    match (tool.view, context.rich) {
        (Support::Plain, true) if tool.waits_for_rich_text() => {
            return switch("tool.waitsForRichText");
        }
        (Support::Plain, true) => return switch("tool.physicalLines"),
        (Support::Rich, false) if owned => {
            return plain("richCommand.switchToRichTextToThisCommand");
        }
        (Support::Rich, false) if context.markdown => return plain("tool.needsRich"),
        (Support::Rich, false) => return plain("tool.markdownOnly"),
        (Support::Leaf, true) if !context.block.single => return switch("tool.oneBlock"),
        (Support::Rich | Support::Semantic, true) if owned => {
            if let Some(reason) = context.refusal(tool.id) {
                return refused(reason);
            }
        }
        (Support::Rich | Support::Semantic, true) => {
            let outdent = context.refusal(crate::rich_commands::OUTDENT_LIST);
            if let Some(reason) = rich::style_block(tool.id, context.block, outdent) {
                return refused(&reason);
            }
        }
        _ => {}
    }
    match tool.needs {
        Needs::DataFile if context.format.is_none() => plain("transform.unsupported"),
        Needs::Json if !matches!(context.format, Some(Format::Json(_))) => plain("tool.jsonOnly"),
        Needs::Find if !context.find => plain("tool.openFind"),
        Needs::Selection if !context.selected => plain("tool.selectFirst"),
        Needs::Cursors if context.carets < 2 => plain("tool.oneCaret"),
        _ if context.rich && context.block.mixed && case(tool.id).is_some_and(joins_words) => {
            switch("tool.mixedFormat")
        }
        _ => None,
    }
}

/// What an available command does beyond its name.
pub(super) fn note(tool: &Tool, context: &Context) -> Option<&'static str> {
    (context.rich && tool.id == "texzi.selection.line")
        .then(|| crate::i18n::text("tool.lineSwitches"))
}

fn case(id: &str) -> Option<Case> {
    Some(match id {
        "texzi.text.upper" => Case::Upper,
        "texzi.text.lower" => Case::Lower,
        "texzi.text.title" => Case::Title,
        "texzi.text.snake" => Case::Snake,
        "texzi.text.camel" => Case::Camel,
        "texzi.text.pascal" => Case::Pascal,
        "texzi.text.kebab" => Case::Kebab,
        "texzi.text.upperSnake" => Case::UpperSnake,
        _ => return None,
    })
}

/// These depend on the neighboring letters, not on each letter alone.
fn joins_words(case: Case) -> bool {
    !matches!(case, Case::Upper | Case::Lower)
}

fn inserted(id: &str) -> Option<Result<String, String>> {
    match id {
        "texzi.text.insertDate" => Some(Ok(crate::local_time::date_and_time())),
        "texzi.text.insertUuid" => Some(uuid()),
        _ => None,
    }
}

/// A version 4 UUID from the system random number generator.
fn uuid() -> Result<String, String> {
    let token = crate::tab_transfer::Token::random().map_err(|error| error.to_string())?;
    let hex = token.as_str();
    let variant = match hex.as_bytes()[16] % 4 {
        0 => '8',
        1 => '9',
        2 => 'a',
        _ => 'b',
    };
    Ok(format!(
        "{}-{}-4{}-{variant}{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    ))
}

pub(super) fn run(shell: &Rc<Shell>, id: &str) {
    let Some((tool, doc)) = tool_by_id(id).zip(shell.current()) else {
        return;
    };
    match id {
        "texzi.find.copyMatches" => return find_panel::copy(shell, false),
        "texzi.find.copyMatchingLines" => return find_panel::copy(shell, true),
        _ => {}
    }
    if text_transform_panel::open_tool(shell, tool) {
        return;
    }
    let result = if doc.displayed_rich() {
        rich::run(&doc, id)
    } else {
        run_source(&doc, id)
    };
    match result {
        Ok(()) => shell.restore_editor_focus(),
        Err(error) => shell.notice.set(error),
    }
}

/// Pastes the clipboard's text into rich text without its formatting.
pub(super) fn paste_plain(shell: &Rc<Shell>, doc: Rc<Document>) {
    let selection = doc.gate.capture_focus_selection();
    let weak = Rc::downgrade(shell);
    shell.owner.run(|| {
        spawn(async move {
            let text = nsh_core::element::clipboard_string().await;
            let Some(shell) = weak.upgrade() else { return };
            if text.is_empty()
                || shell.modal.get()
                || shell
                    .current()
                    .is_none_or(|current| !Rc::ptr_eq(&current, &doc))
                || !doc.displayed_rich()
                || !doc.editable_body_ready()
                || doc.gate.busy()
                || doc.gate.capture_focus_selection() != selection
            {
                return;
            }
            doc.gate.status.set(String::new());
            doc.gate.session().paste_text(&text);
            let status = doc.gate.status.get();
            if !status.is_empty() {
                shell.notice.set(status);
            }
            shell.restore_editor_focus();
        })
    });
}

fn run_source(doc: &Rc<Document>, id: &str) -> Result<(), String> {
    let api = doc
        .reference
        .api::<EditorApi>()
        .ok_or(crate::i18n::text("shell.sourceEditorIsNotReady"))?;
    let source = &doc.source;
    if let Some(command) = editor_command(id) {
        api.run(command);
        return Ok(());
    }
    if let Some(case) = case(id) {
        source.transform_selections(|text| convert_case(text, case))?;
    } else if let Some(text) = inserted(id) {
        source.insert_at_carets(&text?)?;
    } else {
        match id {
            "texzi.selection.paragraph" => source.select_paragraph()?,
            "texzi.selection.brackets" => source.select_enclosed()?,
            "texzi.selection.column" => source.select_column()?,
            "texzi.multicursor.removeLast" => source.remove_last_caret()?,
            "texzi.text.moveParagraphUp" => source.move_paragraph(false)?,
            "texzi.text.moveParagraphDown" => source.move_paragraph(true)?,
            "texzi.text.copyParagraph" => source.copy_paragraph()?,
            "texzi.navigation.lastEdit" => {
                let (_, at) = source
                    .previous_edit()
                    .ok_or(crate::i18n::text("tool.noEdit"))?;
                source.select_byte(at)?;
            }
            _ => return Err(crate::i18n::text("shell.actionUnavailable").into()),
        }
    }
    api.reveal_primary_caret(None);
    Ok(())
}

fn editor_command(id: &str) -> Option<EditorCommand> {
    Some(match id {
        "texzi.selection.word" => EditorCommand::SelectWord,
        "texzi.selection.expand" => EditorCommand::ExpandSelection,
        "texzi.selection.shrink" => EditorCommand::ShrinkSelection,
        "texzi.multicursor.addPrevious" => EditorCommand::SelectPreviousOccurrence,
        "texzi.multicursor.lineEnds" => EditorCommand::SplitSelectionIntoLines,
        _ => return None,
    })
}

/// Runs a command that rich text cannot. The undo history and the selection
/// carry over, and the command waits for the source editor to mount.
pub(super) fn switch_and_run(shell: &Rc<Shell>, id: &'static str) {
    let Some(doc) = shell.current().filter(|doc| doc.displayed_rich()) else {
        return;
    };
    if shell.modal.get() || doc.gate.busy() {
        return;
    }
    doc.gate.to_source();
    if doc.displayed_rich() {
        shell.notice.set(doc.gate.status.get());
        return;
    }
    let selection = doc.gate.capture_focus_selection();
    shell.focus_active_page();
    let weak = Rc::downgrade(shell);
    shell.owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            let Some(shell) = weak.upgrade() else { return };
            if shell
                .current()
                .is_none_or(|current| !Rc::ptr_eq(&current, &doc))
                || doc.displayed_rich()
                || doc.gate.capture_focus_selection() != selection
            {
                return;
            }
            if let Some(api) = doc.reference.api::<EditorApi>() {
                api.reveal_primary_caret(None);
            }
            shell.run(id);
        })
    });
}
