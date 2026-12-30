//! Quiet decides the edit on a block-local UTF-8 model. The host applies it
//! through its existing checked source patch and Store history dispatcher.
use nsh_base::rich_editor::{
    commands::{lift_list_item, set_block_type, wrap_range_in_list},
    model::Attrs,
    state::{EditorState, KeyEvent, Plugin, PluginSpec, Transaction, TransactionOrigin},
    transform::{can_join, find_wrapping},
};
use quiet_core::{
    editor::core::{Core, Pos, Selection},
    model::{Block, BlockKind, Document, RichText},
};
use std::sync::Arc;
mod caret;
mod inline;
mod list;
pub(crate) use list::list_indentation;
#[cfg(all(test, windows))]
mod outline_fold_tests;
mod select_all;
mod table_align;
#[cfg(all(test, windows))]
mod tests;
pub(super) mod todo;
mod typed_spacing;
pub(super) use inline::inherit_selected_code;
#[cfg(all(test, windows))]
mod visual_navigation_tests;

struct QuietInput(u64);

pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(QuietInput(owner))
}

/// Preserve the input key when a host-only rule cannot be represented.
/// Manual mark commands, composition and non-collapsed replacements do
/// not enter this path. The literal still goes through normal verification.
pub(super) fn unrepresentable_trigger(
    owner: &super::RichOwner,
    state: &EditorState,
    tr: &Transaction,
) -> Option<Transaction> {
    use nsh_base::rich_editor::transform::AddMarkStep;
    let meta = tr.get_meta("inputRule$")?;
    let caret = state.selection().head();
    if meta["alreadyInserted"] != false
        || !state.selection().empty()
        || state.selection().as_text().is_none()
        || meta["from"] != caret
        || meta["to"] != caret
    {
        return None;
    }
    let key = meta["text"].as_str()?;
    match key {
        // Neither the Markdown importer nor Quiet's vocabulary has the
        // starter kit's ==highlight== mark.
        "=" if tr.steps.iter().any(|step| {
            step.as_any()
                .downcast_ref::<AddMarkStep>()
                .is_some_and(|s| s.mark.ty.name() == "highlight")
        }) =>
        {
            ()
        }
        // A trailing space entity would display as five literal characters
        // in a code span. Neither consume the entity nor change the body.
        "`" if meta["quietDelimiter"][3] == "`" => {
            let p = owner.projection.borrow();
            let byte = p.source_position(caret)?;
            if !p.source[..byte].ends_with("&#32;") || p.rule_edits(tr.doc(), meta, false).is_some()
            {
                return None;
            }
        }
        _ => return None,
    }
    let at = state.doc().resolve(caret).ok()?;
    if at.depth != 1 || at.parent().ty().name() != "paragraph" {
        return None;
    }
    let mut literal = state.tr();
    literal.insert_text(key, Some(caret), Some(caret));
    literal.set_origin(TransactionOrigin::Input);
    Some(literal)
}

fn session(kind: BlockKind, text: &str, caret: usize) -> Core {
    let block = Block::new(kind, RichText::plain(text));
    let pos = Pos::new(block.id, caret);
    let mut core = Core::new(Document {
        blocks: vec![block],
        ..Default::default()
    });
    core.sel = Selection::caret(pos);
    core
}

impl QuietInput {
    fn composing(&self) -> bool {
        super::owner(self.0).is_some_and(|o| o.session.composing() || o.native.is_composing())
    }
}

impl PluginSpec for QuietInput {
    fn is_outline_callout_emoji(&self, marker: &str) -> bool {
        // Match Quiet’s Markdown reader exactly. The same immutable column
        // serves every pane; ordinary text and ASCII quotes skip the lookup.
        static EMOJI: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
        let table = EMOJI.get_or_init(|| {
            let mut column: Vec<_> = quiet_core::emoji::TSV
                .lines()
                .filter_map(|line| line.split('\t').nth(2))
                .collect();
            column.sort_unstable();
            column
        });
        table.binary_search(&marker).is_ok()
    }

    fn handle_text_input(
        &self,
        state: &EditorState,
        from: usize,
        to: usize,
        text: &str,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if self.composing() {
            return false;
        }
        if from == to
            && let Some(owner) = super::owner(self.0)
            && let Some(tr) = super::equations::typed::on_input(&owner, state, from, text)
        {
            dispatch(tr);
            return true;
        }
        if super::owner(self.0).is_some_and(|o| o.auto_cjk_spacing.get())
            && let Some(tr) = typed_spacing::transaction(state, from, text)
        {
            dispatch(tr);
            return true;
        }
        if from != to {
            return select_all::replace(state, text, dispatch);
        }
        let block = (text == " ")
            .then(|| block_shortcut(state, from, false))
            .flatten();
        if let Some(tr) = block.or_else(|| inline::shortcut(self.0, state, from, text)) {
            let mut tr = tr;
            if text == " "
                && let Some(owner) = super::owner(self.0)
            {
                owner
                    .projection
                    .borrow()
                    .join_neighbor_bullets(from, &mut tr);
            }
            dispatch(tr);
            return true;
        }
        false
    }

    fn handle_key_down(
        &self,
        state: &EditorState,
        event: &KeyEvent,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if !state.selection().empty()
            && let Some(name) = crate::rich_commands::mark_key_name(event)
        {
            if !self.composing() {
                match crate::rich_commands::selected_mark(state, name) {
                    Ok(tr) => dispatch(tr),
                    Err(error) => {
                        if let Some(owner) = super::owner(self.0) {
                            owner.status.set(error);
                        }
                    }
                }
            }
            return true;
        }
        if crate::rich_projection::table_clear::handles(state, event) {
            if !self.composing() {
                match crate::rich_projection::table_clear::transaction(state) {
                    Ok(tr) if tr.doc_changed() => dispatch(tr),
                    Err(error) => {
                        if let Some(owner) = super::owner(self.0) {
                            owner.status.set(error);
                        }
                    }
                    _ => {}
                }
            }
            return true;
        }
        if let Some(value) = table_align::key(event) {
            if !self.composing()
                && let Err(error) = table_align::command(state, value, dispatch)
                && let Some(owner) = super::owner(self.0)
            {
                owner.status.set(error);
            }
            return true;
        }
        if event.key == "Tab"
            && !(event.ctrl || event.mod_key || event.alt || event.meta)
            && let Some(tr) = crate::table_navigation::adjacent_end(state, event.shift)
        {
            if !self.composing() {
                dispatch(tr);
            }
            return true;
        }
        if event.alt || event.meta || self.composing() {
            return false;
        }
        if select_all::command(state, event, dispatch) {
            return true;
        }
        if (event.ctrl || event.mod_key)
            && !event.shift
            && event.key == "Enter"
            && let Some(tr) = todo::toggle_selected(state)
        {
            dispatch(tr);
            return true;
        }
        if matches!(event.key.as_str(), "Delete" | "Backspace")
            && !event.ctrl
            && !event.mod_key
            && !event.shift
            && let Some(tr) = list::delete_items(state)
        {
            dispatch(tr);
            return true;
        }
        if caret::command(state, event, dispatch) {
            return true;
        }
        // The source engine owns list and paragraph structure. Leaders such as
        // ``` still open their own block, and other nodes keep their handlers.
        if !(event.key == "Enter"
            && block_shortcut(state, state.selection().head(), true).is_some())
            && super::owner(self.0).is_some_and(|owner| owner.structural_key(state, event))
        {
            return true;
        }
        if list::command(state, event, dispatch) {
            return true;
        }
        if event.ctrl || event.mod_key || event.shift || !state.selection().empty() {
            return false;
        }
        let Ok(at) = state.doc().resolve(state.selection().head()) else {
            return false;
        };
        if event.key == "Enter" {
            if at.parent().ty().name() == "codeBlock" {
                // Quiet 0.2.1 Editor::on_enter retains the current code line's
                // indentation. The Store sees a separate structural command.
                let text = at.parent().text_content();
                let Some(byte) = inline::byte_offset(&text, at.parent_offset) else {
                    return false;
                };
                let line = text[..byte].rsplit('\n').next().unwrap_or_default();
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                let mut tr = state.tr();
                tr.insert_text(&format!("\n{}", &line[..indent]), None, None);
                tr.scroll_into_view();
                dispatch(tr);
                return true;
            }
            if let Some(tr) = block_shortcut(state, state.selection().head(), true) {
                dispatch(tr);
                return true;
            }
        }
        if event.key != "Backspace" {
            return false;
        }
        if let Some(tr) = list::nested_backspace(state) {
            dispatch(tr);
            return true;
        }
        if at.parent_offset != 0 || at.parent().content().size() != 0 {
            return false;
        }
        let parent = at.parent().ty().name();
        let item = at.depth.checked_sub(1).map(|d| at.node(d).ty().name());
        let kind = match (parent, item) {
            ("codeBlock", _) => BlockKind::Code {
                lang: String::new(),
                caption: None,
                wrap: false,
                show_code: false,
            },
            ("paragraph", Some("listItem" | "taskItem")) if at.index(at.depth - 1) == 0 => {
                match at.node(at.depth - 2).ty().name() {
                    "bulletList" => BlockKind::Bullet,
                    "orderedList" => BlockKind::Ordered { seq: None },
                    "taskList" => BlockKind::Todo { done: false },
                    _ => return false,
                }
            }
            _ => return false,
        };
        let mut core = session(kind, "", 0);
        core.backspace();
        if !matches!(
            core.doc.blocks.first().map(|b| &b.kind),
            Some(BlockKind::Text)
        ) {
            return false;
        }
        let command = if parent == "codeBlock" {
            state
                .schema()
                .node_type("paragraph")
                .map(|ty| set_block_type(ty, None))
        } else {
            item.and_then(|name| state.schema().node_type(name))
                .map(lift_list_item)
        };
        command.is_some_and(|run| {
            run(
                state,
                Some(&mut |mut tr| {
                    tr.set_meta("texziQuietEmptyExit", at.index(0).into());
                    dispatch(tr);
                }),
            )
        })
    }
}

fn block_shortcut(state: &EditorState, from: usize, enter: bool) -> Option<Transaction> {
    let at = state.doc().resolve(from).ok()?;
    // Paragraph leaders are short. Ordinary Space in a long paragraph must
    // neither copy its contents nor build an engine document.
    if at.depth != 1
        || at.parent().ty().name() != "paragraph"
        || !(1..=128).contains(&at.parent_offset)
    {
        return None;
    }
    let first = at.parent().maybe_child(0)?;
    if !first.marks().is_empty() || !first.is_text() {
        return None;
    }
    let prefix = at
        .parent()
        .content()
        .text_between(0, at.parent_offset, None, Some("\u{fffc}"));
    if prefix.starts_with(char::is_alphabetic) || prefix.starts_with(char::is_whitespace) {
        return None;
    }
    let mut core = session(BlockKind::Text, &prefix, prefix.len());
    let recognized = if enter {
        core.markdown_enter_shortcut()
    } else {
        core.insert_text(" ");
        core.markdown_block_shortcut()
    };
    if !recognized {
        return None;
    }
    let start = at.start(at.depth);
    let mut tr = state.tr();
    tr.delete(start, from).ok()?;
    let schema = state.schema();
    let mut attrs = Attrs::new();
    match &core.doc.blocks.first()?.kind {
        BlockKind::Ordered { seq } => {
            attrs.insert("start".into(), seq.unwrap_or(1).into());
            let list = schema.node_type("orderedList")?;
            let at = tr.doc().resolve(start).ok()?;
            let range = at.block_range(&at, None)?;
            if !wrap_range_in_list(Some(&mut tr), &range, &list, Some(attrs)) {
                return None;
            }
            let seam = start.checked_sub(1)?;
            if let Some(previous) = tr.doc().resolve(seam).ok()?.node_before()
                && previous.ty() == &list
                && previous
                    .attrs()
                    .get("start")?
                    .as_u64()?
                    .checked_add(previous.child_count() as u64)
                    == Some(u64::from(seq.unwrap_or(1)))
                && can_join(tr.doc(), seam)
            {
                tr.join(seam, 1).ok()?;
            }
        }
        BlockKind::Bullet | BlockKind::Todo { .. } => {
            let name = if matches!(core.doc.blocks[0].kind, BlockKind::Bullet) {
                "bulletList"
            } else {
                "taskList"
            };
            let list = schema.node_type(name)?;
            let at = tr.doc().resolve(start).ok()?;
            let range = at.block_range(&at, None)?;
            if !wrap_range_in_list(Some(&mut tr), &range, &list, None) {
                return None;
            }
        }
        BlockKind::Heading { level: 1..=6, .. } => {
            let BlockKind::Heading { level, .. } = core.doc.blocks[0].kind else {
                return None;
            };
            attrs.insert("level".into(), level.into());
            tr.set_block_type(start, start, &schema.node_type("heading")?, Some(attrs))
                .ok()?;
        }
        BlockKind::Code { .. } => {
            // Keep the author's exact Markdown language identifier even when
            // Quiet maps aliases for highlighting in its view.
            let lang = prefix.strip_prefix("```")?;
            if !lang.is_empty() {
                attrs.insert("language".into(), lang.into());
            }
            tr.set_block_type(start, start, &schema.node_type("codeBlock")?, Some(attrs))
                .ok()?;
        }
        BlockKind::Quote => {
            let at = tr.doc().resolve(start).ok()?;
            let range = at.block_range(&at, None)?;
            let wrapping = find_wrapping(&range, &schema.node_type("blockquote")?, None, None)?;
            tr.wrap(&range, &wrapping).ok()?;
        }
        _ => return None,
    }
    tr.set_meta("inputRule$", serde_json::json!({
        "key": "inputRules", "from": from, "to": from, "text": if enter { "" } else { " " }, "alreadyInserted": false
    }));
    tr.set_origin(TransactionOrigin::Input);
    Some(tr)
}
