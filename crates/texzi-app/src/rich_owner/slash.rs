//! A slash menu belongs to one mounted owner and starts only on committed input.
use super::{
    EditorSession, EditorState, ExternalDocument, ModeGate, RichOwner, Transaction, owner,
};
use crate::settings::DOT_OR_BACKTICK;
use nsh_base::rich_editor::{
    model::ResolvedPos,
    state::{KeyEvent, Plugin, PluginSpec, TransactionOrigin},
};
use std::sync::Arc;
mod catalog;
mod insert;
pub(crate) use insert::verified_edits;
pub(super) use insert::{add_below, insert_at_empty, mark_edits, paste_images};
#[cfg(all(test, windows))]
pub(crate) mod tests;
const START: &str = "texzi.slash.start";
const CLOSE: &str = "texzi.slash.close";
const STALE: &str = "输入位置已变化，请重新打开正文命令";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SlashTrigger {
    #[default]
    Slash,
    DotOrBacktick,
}

impl SlashTrigger {
    pub(crate) fn from_setting(value: &str) -> Self {
        match value {
            DOT_OR_BACKTICK => Self::DotOrBacktick,
            _ => Self::Slash,
        }
    }

    fn accepts(self, character: char) -> bool {
        match self {
            Self::Slash => character == '/',
            Self::DotOrBacktick => matches!(character, '·' | '`'),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlashKind {
    Text,
    Heading(u8),
    Ordered,
    Bullet,
    Todo,
    Code,
    Quote,
    Divider,
    Table,
    Image,
    Link,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlashItem {
    pub kind: SlashKind,
    pub label: &'static str,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlashMenu {
    pub anchor: usize,
    pub query: String,
    pub items: Vec<SlashItem>,
    pub selected: usize,
    pub request: Option<u64>,
    pub choose_table_size: bool,
    opener: char,
    target: SlashTarget,
    token: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlashTarget {
    owner: u64,
    revision: u64,
    epoch: u64,
    caret: usize,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SlashOutcome {
    Applied,
    Table(SlashTarget),
    Image(SlashTarget),
    Link,
}
struct Input(u64);
struct BacktickInput(u64);
pub(super) fn plugin(id: u64) -> Plugin {
    Arc::new(Input(id))
}
pub(super) fn backtick_plugin(id: u64) -> Plugin {
    Arc::new(BacktickInput(id))
}
impl PluginSpec for BacktickInput {
    fn handle_text_input(
        &self,
        state: &EditorState,
        from: usize,
        to: usize,
        text: &str,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        text == "`" && open(self.0, state, from, to, text, dispatch)
    }
}

fn open(
    id: u64,
    state: &EditorState,
    from: usize,
    to: usize,
    text: &str,
    dispatch: &mut dyn FnMut(Transaction),
) -> bool {
    if from != to || from != state.selection().head() {
        return false;
    }
    let Some(o) = owner(id) else { return false };
    let trigger = o.slash_trigger.get();
    let mut typed = text.chars();
    if !typed.next().is_some_and(|ch| trigger.accepts(ch))
        || typed.next().is_some()
        || o.native.is_composing()
        || o.session.composing()
    {
        return false;
    }
    if trigger == SlashTrigger::DotOrBacktick
        && o.slash
            .get_untracked()
            .is_some_and(|m| m.target.current(&o))
    {
        return false;
    }
    let at = state.selection().resolved_head();
    let marks = at.marks();
    if !starts_word(&o, at)
        || state
            .stored_marks()
            .unwrap_or(&marks)
            .iter()
            .any(|m| matches!(m.ty().name(), "code" | "link"))
    {
        return false;
    }
    let mut tr = state.tr();
    tr.insert_text(text, Some(from), Some(to));
    tr.set_meta(START, from.into())
        .set_origin(TransactionOrigin::Input);
    dispatch(tr);
    true
}

/// A command name can start in ordinary text, at its start or behind a space.
fn starts_word(o: &RichOwner, at: &ResolvedPos) -> bool {
    if !matches!(at.parent().ty().name(), "paragraph" | "heading")
        || o.projection
            .borrow()
            .blocks
            .get(at.index(0))
            .is_none_or(|b| b.opaque)
    {
        return false;
    }
    let before = at.parent_offset;
    before == 0
        || at
            .parent()
            .text_between(before - 1, before, None, Some("▫"))
            .chars()
            .all(char::is_whitespace)
}

/// Opens, updates or closes the menu for text the source engine committed.
pub(super) fn follow_typed(o: &RichOwner, text: &str) {
    let state = o.session.state();
    let mut tr = state.tr();
    let mut typed = text.chars();
    let head = state.selection().head();
    if let (Some(ch), None) = (typed.next(), typed.next())
        && o.slash_trigger.get().accepts(ch)
        && state.selection().empty()
        && let Some(from) = head.checked_sub(ch.len_utf16())
        && let Ok(at) = state.doc().resolve(from)
        && at.start(at.depth) <= from
        && starts_word(o, &at)
        && !at
            .marks()
            .iter()
            .any(|m| matches!(m.ty().name(), "code" | "link"))
    {
        tr.set_meta(START, from.into());
    }
    tr.set_origin(TransactionOrigin::Input);
    o.update_slash(&o.session, &[tr]);
}

impl PluginSpec for Input {
    fn handle_text_input(
        &self,
        state: &EditorState,
        from: usize,
        to: usize,
        text: &str,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        matches!(text, "/" | "·") && open(self.0, state, from, to, text, dispatch)
    }
    fn handle_key_down(
        &self,
        _state: &EditorState,
        key: &KeyEvent,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        if key.ctrl || key.alt || key.meta || key.mod_key || key.shift {
            return false;
        }
        let Some(o) = owner(self.0) else { return false };
        let Some(mut menu) = o.slash.get_untracked() else {
            return false;
        };
        if o.native.is_composing() || o.session.composing() || !menu.target.current(&o) {
            return false;
        }
        let count = menu.items.len();
        match key.key.as_str() {
            "Escape" => {
                o.reset_slash();
                return true;
            }
            "ArrowUp" | "ArrowDown" if count == 0 => return true,
            "ArrowUp" => {
                menu.selected = if menu.selected == 0 {
                    count - 1
                } else {
                    menu.selected - 1
                }
            }
            "ArrowDown" => menu.selected = (menu.selected + 1) % count,
            "Enter" if count == 0 => {
                o.reset_slash();
                return false;
            }
            "Enter" => menu.choose_table_size = false,
            "ArrowRight"
                if menu
                    .items
                    .get(menu.selected)
                    .is_some_and(|i| i.kind == SlashKind::Table) =>
            {
                menu.choose_table_size = true
            }
            "ArrowLeft" | "ArrowRight" if !menu.query.is_empty() => {
                o.reset_slash();
                return true;
            }
            _ => return false,
        }
        menu.token = o.next_slash_token();
        menu.request = matches!(key.key.as_str(), "Enter" | "ArrowRight").then_some(menu.token);
        o.slash.set(Some(menu));
        true
    }
}
impl SlashTarget {
    fn capture(o: &RichOwner) -> Self {
        Self {
            owner: o.id,
            revision: o.revision.get_untracked(),
            epoch: o.epoch.get(),
            caret: o.session.state().selection().head(),
        }
    }
    fn current(&self, o: &RichOwner) -> bool {
        let state = o.session.state();
        self.owner == o.id
            && self.revision == o.revision.get_untracked()
            && self.epoch == o.epoch.get()
            && state.selection().empty()
            && state.selection().head() == self.caret
            && o.native
                .snapshot()
                .is_ok_and(|s| s.revision == self.revision && s.view_epoch == self.epoch)
    }
}
impl RichOwner {
    fn next_slash_token(&self) -> u64 {
        let t = self.slash_serial.get().wrapping_add(1);
        self.slash_serial.set(t);
        t
    }
    pub(super) fn reset_slash(&self) {
        if self.slash.get_untracked().is_some() {
            self.slash.set(None);
        }
    }
    pub(super) fn update_slash(&self, session: &EditorSession, applied: &[Transaction]) {
        let started = applied
            .iter()
            .find_map(|tr| tr.get_meta(START)?.as_u64()?.try_into().ok());
        let old = self.slash.get_untracked();
        if started.is_none() && old.is_none() {
            return;
        }
        let found = (|| {
            if applied.iter().any(|tr| {
                tr.get_meta(CLOSE).is_some()
                    || matches!(
                        tr.origin(),
                        Some(
                            TransactionOrigin::Paste
                                | TransactionOrigin::Drop
                                | TransactionOrigin::History
                                | TransactionOrigin::Remote(_)
                        )
                    )
            }) {
                return None;
            }
            let state = session.state();
            let sel = state.selection();
            let at = sel.resolved_head();
            let anchor = started.or_else(|| Some(old.as_ref()?.anchor))?;
            let end = sel.head();
            if !sel.empty()
                || at.depth == 0
                || !(at.start(at.depth)..end).contains(&anchor)
                || end - anchor > 256
            {
                return None;
            }
            let value = state.doc().text_between(anchor, end, None, Some("▫"));
            let trigger = self.slash_trigger.get();
            let opener = if started.is_some() {
                value.chars().next().filter(|&ch| trigger.accepts(ch))?
            } else {
                old.as_ref()?.opener
            };
            let query = value.strip_prefix(opener)?;
            if query
                .contains(|ch| trigger.accepts(ch) || matches!(ch, '/' | '\\' | '\n' | '\r' | '▫'))
                || query.ends_with("  ")
            {
                return None;
            }
            let empty = at.parent().ty().name() == "paragraph"
                && at.parent().content().size() == end - anchor;
            let items = catalog::items(query, empty);
            let selected = old
                .as_ref()
                .filter(|m| m.query == query)
                .map_or(0, |m| m.selected.min(items.len().saturating_sub(1)));
            Some(SlashMenu {
                anchor,
                query: query.into(),
                items,
                selected,
                request: None,
                choose_table_size: false,
                opener,
                target: SlashTarget::capture(self),
                token: self.next_slash_token(),
            })
        })();
        self.slash.set(found);
    }
}
impl ModeGate {
    pub(crate) fn set_slash_trigger(&self, trigger: SlashTrigger) {
        if self.slash_trigger.replace(trigger) != trigger
            && let Some(owner) = self.active.borrow().as_ref()
        {
            owner.slash_trigger.set(trigger);
            owner.reset_slash();
        }
    }

    pub(crate) fn slash_menu(&self) -> Option<SlashMenu> {
        if !self.rich_mode.get() || self.busy() {
            return None;
        }
        let o = self.active.borrow().clone()?;
        let menu = o.slash.get()?;
        menu.target.current(&o).then_some(menu)
    }
    pub(crate) fn dismiss_slash(&self, menu: &SlashMenu) {
        if let Some(o) = self.active.borrow().clone()
            && o.slash
                .get_untracked()
                .as_ref()
                .is_some_and(|m| m.token == menu.token && m.target.owner == menu.target.owner)
        {
            o.reset_slash();
        }
    }
    pub(crate) fn accept_slash(
        &self,
        menu: &SlashMenu,
        kind: SlashKind,
    ) -> Result<SlashOutcome, String> {
        let o = self.checked_slash_target(&menu.target)?;
        if o.slash.get_untracked().as_ref() != Some(menu)
            || !menu.items.iter().any(|item| item.kind == kind)
        {
            return Err(STALE.into());
        }
        o.finishing(|| insert::accept(&o, menu, kind))
    }
    fn checked_slash_target(&self, target: &SlashTarget) -> Result<std::rc::Rc<RichOwner>, String> {
        if !self.rich_mode.get_untracked() || self.busy() {
            return Err(STALE.into());
        }
        self.active
            .borrow()
            .clone()
            .filter(|o| target.current(o))
            .ok_or(STALE.into())
    }
    pub(crate) fn insert_slash_table(
        &self,
        target: &SlashTarget,
        rows: usize,
        columns: usize,
    ) -> Result<(), String> {
        let o = self.checked_slash_target(target)?;
        o.finishing(|| insert::table(&o, rows, columns))
    }

    pub(crate) fn insert_toolbox_table(&self) -> Result<(), String> {
        if !self.rich_mode.get_untracked() || self.busy() {
            return Err("请先完成当前操作，再插入表格".into());
        }
        let owner = self.active.borrow().clone().ok_or(STALE)?;
        if !owner.session.is_editable() {
            return Err("当前文档仅供阅读".into());
        }
        if nsh_base::rich_editor::tables::selected_rect(&owner.session.state()).is_some() {
            return Err("请先将光标移出当前表格".into());
        }
        owner.finishing(|| insert::insert_table(&owner, 3, 3, true))
    }
    pub(crate) fn insert_slash_image(
        &self,
        target: &SlashTarget,
        url: &str,
        alt: &str,
        title: Option<&str>,
    ) -> Result<(), String> {
        let o = self.checked_slash_target(target)?;
        o.finishing(|| insert::image(&o, url, alt, title))
    }
}
