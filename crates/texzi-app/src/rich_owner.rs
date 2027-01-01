//! UI-thread dispatcher: rich states are projections, never a second history.
mod block_actions;
pub(crate) use block_actions::RichBlockAction;
mod copy_markdown;
mod diagrams;
pub(crate) use copy_markdown::ID as COPY_MARKDOWN;
mod equations;
mod find;
#[cfg(all(test, windows))]
pub(crate) use equations::tests::action as test_equation_action;
pub(crate) use equations::{EquationEditor, EquationToken};
mod footnotes;
#[cfg(all(test, windows))]
pub(crate) use footnotes::activate_test_reference;
mod live;
pub(crate) use diagrams::is_diagram;
pub(crate) use live::RowOffer;
mod live_marks;
mod paragraph_drop;
mod parallel;
mod paste;
#[cfg(windows)]
mod pasted_images;
pub(crate) use pasted_images::relative_href;
mod prepared;
#[cfg(test)]
pub(crate) use prepared::LOSE_RECEIPT;
mod quiet_clipboard;
mod quiet_edit;
pub(crate) use quiet_edit::list_indentation;
pub(crate) use quiet_edit::todo::{can_toggle_tasks, toggle_selected as toggle_quiet_tasks};
mod quiet_move;
pub(crate) use quiet_move::blocks_can_move;
mod wiki;
pub(crate) use live::open_selected_image;
pub(crate) use wiki::{WikiActivation, WikiDestination, WikiError, WikiLink, open_embed_link};
pub(crate) mod mark_preview;
mod reading_marks;
mod selection_history;
mod slash;
mod source_handoff;
mod structure;
mod tags;
use crate::{
    editor_owner::{CursorFeedback, NativeView, Rewrite, Rewritten},
    markdown_adapter::InputBasis,
    rich_links::{self, LinkTarget},
    rich_projection::{FrontmatterField, Projection, manager},
};
pub(crate) use find::rendered_text;
use nsh_base::{
    editor::{ExternalDocument, ExternalSelections, ExternalSnapshot},
    rich_editor::{
        commands::BoxCommand,
        extensions::{ExtensionManager, keymap::keymap},
        model::Node,
        state::{
            EditorState, EditorStateConfig, NodeSelection, Selection, TextSelection, Transaction,
            TransactionOrigin,
        },
        view::{EditorSession, NodeViews},
    },
};
use nsh_core::prelude::*;
use prepared::Unfinished;
#[cfg(all(test, windows))]
pub(crate) use slash::tests::test_slash_action;
pub(crate) use slash::verified_edits as slash_edits;
pub(crate) use slash::{SlashItem, SlashKind, SlashMenu, SlashOutcome, SlashTarget, SlashTrigger};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use texzi_markdown::edit::tree::{line_end, line_start};

thread_local! {static OWNERS:RefCell<HashMap<u64,Weak<RichOwner>>>=RefCell::new(HashMap::new());}
static NEXT: AtomicU64 = AtomicU64::new(1);
pub struct RichOwner {
    id: u64,
    pdf_document_path: Cell<Option<Signal<Option<std::path::PathBuf>>>>,
    equation: Signal<Option<equations::Form>>,
    equation_serial: Cell<u64>,
    pending_equation: Cell<Option<(u64, usize)>>,
    // Revision, typed tick end and current caret. Never infer an active
    // double delimiter from an authored single tick or an entity on disk.
    pending_code_tick: Cell<Option<(u64, usize, usize)>>,
    pending_tag: Cell<Option<(u64, usize)>>,
    equation_prefix: Cell<Option<(u64, usize)>>,
    auto_cjk_spacing: Cell<bool>,
    tab_width: Cell<usize>,
    live: live::Live,
    /// What the shell has to offer for the table row at the caret, once.
    row_offer: Signal<Option<RowOffer>>,
    /// Pictures of diagrams are drawn, and make objects of them.
    diagrams: Cell<bool>,
    slash_trigger: Cell<SlashTrigger>,
    native: Rc<NativeView>,
    projection: RefCell<Projection>,
    source_rule: Cell<Option<(texzi_document::StateToken, usize)>>,
    selection_history: RefCell<HashMap<texzi_document::StateToken, selection_history::Witness>>,
    note_history: RefCell<HashMap<texzi_document::StateToken, Vec<usize>>>,
    slash: Signal<Option<SlashMenu>>,
    slash_serial: Cell<u64>,
    wiki: wiki::WikiState,
    revision: Signal<u64>,
    /// Counts displays of one revision: the caret's place changes positions
    /// in the view without a change of the source.
    display: Signal<u64>,
    epoch: Cell<u64>,
    session: EditorSession,
    pub status: Signal<String>,
    #[cfg(test)]
    input_rule_checkpoint: RefCell<Option<Box<dyn Fn(&NativeView)>>>,
}
impl Drop for RichOwner {
    fn drop(&mut self) {
        OWNERS.with(|x| {
            x.borrow_mut().remove(&self.id);
        });
    }
}
pub(crate) mod image_resize;
fn owner(id: u64) -> Option<Rc<RichOwner>> {
    OWNERS.with(|x| x.borrow().get(&id).and_then(Weak::upgrade))
}
impl RichOwner {
    pub fn new(native: Rc<NativeView>, status: Signal<String>) -> Result<Rc<Self>, String> {
        Self::with_images(native, status, Arc::default())
    }
    fn with_images(
        native: Rc<NativeView>,
        status: Signal<String>,
        images: Arc<crate::rich_projection::wiki_images::Scope>,
    ) -> Result<Rc<Self>, String> {
        let m = manager();
        crate::rich_projection::wiki_images::bind(m.schema(), images);
        let s = native.snapshot()?;
        let p = Projection::parse_for_view(
            m.schema(),
            s.rope.to_string(),
            native.pending_break(s.revision),
        )?;
        Self::from_projection(native, status, s, m, p)
    }

    fn from_projection(
        native: Rc<NativeView>,
        status: Signal<String>,
        s: ExternalSnapshot,
        m: ExtensionManager,
        mut p: Projection,
    ) -> Result<Rc<Self>, String> {
        p.generated_spaces = native.generated_heading_spaces(s.revision);
        if std::env::var_os("TEXZI_T05_FAIL_PREPARE").as_deref() == Some(std::ffi::OsStr::new("1"))
        {
            return Err("测试故障：富文本投影准备失败，已保留纯文本视图".into());
        }
        let id = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "富文本视图标识已耗尽")?;
        let undo: BoxCommand = Arc::new(move |_, dispatch| {
            if dispatch.is_some() {
                if let Some(o) = owner(id) {
                    o.history(true)
                }
            }
            true
        });
        let redo: BoxCommand = Arc::new(move |_, dispatch| {
            if dispatch.is_some() {
                if let Some(o) = owner(id) {
                    o.history(false)
                }
            }
            true
        });
        let enter_table = crate::table_navigation::enter(move || {
            if let Some(owner) = owner(id) {
                owner
                    .status
                    .set("表格已到最后一行；末格 Tab 可新增一行".into());
            }
        });
        let table_enter: BoxCommand = Arc::new(move |state, dispatch| {
            if matches!(
                crate::table_navigation::target(state),
                crate::table_navigation::EnterTarget::OutsideTable
            ) {
                return false;
            }
            if let Some(owner) = owner(id) {
                if owner.native.is_composing() || owner.session.composing() {
                    return true;
                }
            }
            enter_table(state, dispatch)
        });
        let table_tab: BoxCommand = Arc::new(move |state, dispatch| {
            let Some(target) = crate::table_navigation::last_cell(state) else {
                return false;
            };
            let Some(owner) = owner(id) else {
                return false;
            };
            if !owner.session.is_editable() {
                return false;
            }
            if owner.native.is_composing() || owner.session.composing() {
                return true;
            }
            if let Some(dispatch) = dispatch {
                match target.append(state) {
                    Ok(tr) => dispatch(tr),
                    Err(error) => owner.status.set(error),
                }
            }
            true
        });
        let mut plugins = vec![
            rich_links::plugin(
                move |link| {
                    owner(id).is_some_and(|owner| match owner.open_link(link) {
                        Ok(()) => true,
                        Err(message) => {
                            owner.status.set(message);
                            false
                        }
                    })
                },
                move |link| owner(id).is_some_and(|owner| owner.link_address(link).is_ok()),
                move |doc, pos, target| owner(id)?.link_from_source(doc, pos, target),
            ),
            keymap(vec![
                ("Enter".into(), table_enter),
                ("Tab".into(), table_tab),
                ("Mod-z".into(), undo),
                ("Mod-y".into(), redo.clone()),
                ("Mod-Shift-z".into(), redo),
            ]),
        ];
        plugins.insert(0, slash::plugin(id));
        plugins.insert(0, equations::plugin(id));
        plugins.insert(0, parallel::plugin(id));
        plugins.push(footnotes::plugin(id));
        plugins.push(wiki::plugin(id));
        plugins.push(tags::plugin(id));
        plugins.push(live_marks::plugin(id));
        plugins.push(diagrams::plugin(id));
        plugins.push(quiet_edit::plugin(id));
        plugins.push(quiet_clipboard::plugin(id));
        plugins.extend(m.plugins_for_external_history());
        // A literal backtick becomes a command only after Markdown input rules decline it.
        plugins.push(slash::backtick_plugin(id));
        plugins.push(crate::code_highlight::plugin(move |state| {
            let owner = owner(id)?;
            let p = owner.projection.try_borrow().ok()?;
            p.doc
                .ptr_eq(state.doc())
                .then(|| p.code_in_focus())
                .flatten()
        }));
        let mut config = EditorStateConfig::new(m.schema().clone())
            .doc(p.doc.clone())
            .plugins(plugins);
        if let Some(selection) = restored_selection(&p, &s.selections) {
            config = config.selection(selection);
        }
        let state = EditorState::create(config).map_err(|e| e.to_string())?;
        let session = EditorSession::new(state, NodeViews::new());
        let this = Rc::new(Self {
            id,
            pdf_document_path: Cell::new(None),
            equation: signal(None),
            equation_serial: Cell::new(0),
            pending_equation: Cell::new(None),
            pending_code_tick: Cell::new(None),
            pending_tag: Cell::new(None),
            equation_prefix: Cell::new(None),
            auto_cjk_spacing: Cell::new(false),
            tab_width: Cell::new(2),
            live: live::Live::default(),
            row_offer: signal(None),
            diagrams: Cell::new(false),
            slash_trigger: Cell::new(SlashTrigger::default()),
            native,
            projection: RefCell::new(p),
            selection_history: Default::default(),
            source_rule: Cell::new(None),
            note_history: Default::default(),
            slash: signal(None),
            slash_serial: Cell::new(0),
            wiki: wiki::WikiState::new(),
            revision: signal(s.revision),
            display: signal(0),
            epoch: Cell::new(s.view_epoch),
            session: session.clone(),
            status,
            #[cfg(test)]
            input_rule_checkpoint: RefCell::new(None),
        });
        OWNERS.with(|x| {
            x.borrow_mut().insert(id, Rc::downgrade(&this));
        });
        session.set_composition_listener(Some(Arc::new(move |active| {
            if let Some(o) = owner(id) {
                o.native.set_composing(active);
            }
        })));
        // Only the numeric ID crosses the Send+Sync callback contract. All Store
        // access stays in its UI thread's weak registry; no unsafe Send/Sync.
        session.set_dispatch_transaction(Some(Arc::new(move |session, tr| {
            if let Some(o) = owner(id) {
                if let Err(e) = o.dispatch(session, tr) {
                    o.status.set(e.clone());
                    log::warn!("rich transaction rejected: {e}");
                }
            } else {
                log::error!("rich dispatch outside its owning UI thread or after disposal");
            }
        })));
        session.set_input_guard(Some(Arc::new(move |_, event| {
            owner(id).is_some_and(|owner| owner.input(event))
        })));
        let seen = Cell::new(this.native.change_serial());
        let weak = Rc::downgrade(&this);
        effect(move || {
            let Some(owner) = weak.upgrade() else { return };
            owner.native.track();
            // Effects can coalesce notifications or resume after composition.
            let serial = owner.native.change_serial();
            let adjacent = seen.replace(serial).checked_add(1) == Some(serial);
            if owner.native.is_composing() {
                return;
            }
            let result = owner.refresh_from_store(false, adjacent && !owner.session.composing());
            if let Err(error) = result {
                owner.status.set(error);
            }
            owner.settle();
        });
        Ok(this)
    }
    /// Other logical views publish through the same Store. Refresh the derived
    /// tree only, keeping the one body/history and the mapped view selection.
    fn refresh_external(&self) -> Result<(), String> {
        self.refresh_projection(false)
    }
    fn refresh_projection(&self, changed_image_base: bool) -> Result<(), String> {
        self.refresh_from_store(changed_image_base, false)
    }
    fn refresh_from_store(&self, changed_image_base: bool, can_follow: bool) -> Result<(), String> {
        let current = self.native.snapshot()?;
        if !changed_image_base
            && current.revision == self.revision.get_untracked()
            && current.view_epoch == self.epoch.get()
        {
            return Ok(());
        }
        self.reset_slash();
        if !changed_image_base && self.keep_projection(&current) {
            return Ok(());
        }
        let previous = self.session.state();
        let source = current.rope.to_string();
        let notes = self.history_literal_notes();
        let pending = self.native.pending_break(current.revision);
        let spaces = self.native.generated_heading_spaces(current.revision);
        let mapped = |p: &Projection| {
            // A peer can rebase all positions without changing which view
            // owns them. Do not publish a primary-only preview as a new
            // selection over the Store's rebased secondary positions.
            if previous
                .selection()
                .as_custom::<parallel::Multi>()
                .is_some()
                && current.selections.ranges.len() > 1
            {
                return parallel::restore(p, &current.selections);
            }
            crate::rich_projection::table_alignment::restore(
                p,
                previous.selection(),
                &current.selections,
            )
            .or_else(|| mode_selection(p, &current.selections))
        };
        let local = if can_follow
            && !changed_image_base
            && self.projection.borrow().focused().is_none()
            && notes.is_empty()
            && spaces.is_empty()
            && pending.is_none()
        {
            self.native
                .following_offset(self.revision.get_untracked(), current.revision)
                .and_then(|at| {
                    self.projection
                        .borrow()
                        .follow_word_insert(previous.doc(), &source, at)
                })
                .and_then(|p| mapped(&p).map(|selection| (p, selection)))
        } else {
            None
        };
        // What another view wrote. Without its edits nothing stays open here.
        let steps = self
            .native
            .rewrites(self.revision.get_untracked(), current.revision);
        let by = steps
            .as_deref()
            .map(|steps| Rewritten { steps, own: false });
        let (projected, selection) = if let Some((mut p, selection)) = local {
            p.keep_places(&self.projection.borrow(), by);
            (p, selection)
        } else {
            let mut p = self.projection.borrow().follow(source, notes, pending)?;
            p.keep_places(&self.projection.borrow(), by);
            p.generated_spaces = spaces;
            if let &[(anchor, head)] = current.selections.ranges.as_slice() {
                self.place(&mut p, anchor, head, &[]);
            }
            let selection =
                mapped(&p).ok_or("更新后的正文位置不能映射，仍可在纯文本视图查看原文")?;
            (p, selection)
        };
        let next = EditorState::create(
            EditorStateConfig::new(previous.schema().clone())
                .doc(projected.doc.clone())
                .plugins(previous.plugins().to_vec())
                .selection(selection),
        )
        .map_err(|e| e.to_string())?;
        self.session.update_state(next);
        *self.projection.borrow_mut() = projected;
        self.revision.set(current.revision);
        self.epoch.set(current.view_epoch);
        if !self.shows(&self.session.state(), &current.selections) {
            self.activate()?;
        }
        self.status.set(String::new());
        Ok(())
    }
    // A serialization revision can change without moving a single logical byte.
    // Retain the current rich selection, including positions sharing a source anchor.
    fn keep_projection(&self, current: &nsh_base::editor::ExternalSnapshot) -> bool {
        let projection = self.projection.borrow();
        if current.rope != projection.source.as_str()
            || self.native.pending_break(current.revision) != projection.pending_break
            || !self.shows(&self.session.state(), &current.selections)
        {
            return false;
        }
        let shown = self.revision.get_untracked();
        if shown != current.revision {
            // Edits can also lead back to the same text, with another row or block
            // where the old one was.
            let steps = self.native.rewrites(shown, current.revision);
            let by = steps.as_deref();
            let by = by.map(|steps| Rewritten { steps, own: false });
            if !projection.places_stay(by) {
                return false;
            }
        }
        drop(projection);
        if shown != current.revision {
            self.projection.borrow_mut().generated_spaces =
                self.native.generated_heading_spaces(current.revision);
        }
        self.epoch.set(current.view_epoch);
        self.revision.set(current.revision);
        self.status.set(String::new());
        true
    }
    pub fn session(&self) -> EditorSession {
        self.session.clone()
    }

    fn link_address<'a>(
        &self,
        target: &'a LinkTarget,
    ) -> Result<rich_links::LinkAddress<'a>, String> {
        let address = target.address().map_err(|error| error.to_string())?;
        if matches!(address, rich_links::LinkAddress::Pdf(_)) && self.pdf_source().is_none() {
            return Err("请先保存当前文档，再打开相对 PDF。".into());
        }
        Ok(address)
    }

    fn pdf_source(&self) -> Option<std::path::PathBuf> {
        self.pdf_document_path.get()?.get_untracked()
    }

    fn link_from_source(&self, doc: &Node, pos: usize, target: LinkTarget) -> Option<LinkTarget> {
        self.projection
            .try_borrow()
            .ok()?
            .link_from_source(doc, pos, target)
    }

    fn open_link(&self, target: &LinkTarget) -> Result<(), String> {
        if self.native.is_composing() || self.session.composing() {
            return Err("请先完成或取消中文组合".into());
        }
        let id = self.id;
        let previous = self.status.get_untracked();
        let url = match self.link_address(target)? {
            rich_links::LinkAddress::Web(url) => url,
            rich_links::LinkAddress::Markdown(href) => {
                return self
                    .request_markdown(href.to_owned())
                    .then_some(())
                    .ok_or_else(|| {
                        crate::i18n::text("wiki.theDestinationTextIsNotAvailableYet").to_owned()
                    });
            }
            rich_links::LinkAddress::Pdf(name) => {
                let snapshot = self.native.snapshot()?;
                if snapshot.revision != self.revision.get_untracked()
                    || snapshot.view_epoch != self.epoch.get()
                {
                    return Err("链接所在文档或选区已经变化。".into());
                }
                let source = self.pdf_source();
                let path = crate::rich_projection::markdown_wiki::resolve_relative_pdf(
                    source.as_deref(),
                    &name,
                )
                .map_err(|error| {
                    match error {
                        WikiError::FileUnavailable => "无法读取目标 PDF 文件。",
                        WikiError::UnsavedDocument => "请先保存当前文档，再打开相对 PDF。",
                        WikiError::UnsupportedTarget => "仅支持本文档文件夹内的普通本地 PDF 文件。",
                    }
                    .to_owned()
                })?;
                let answer = nsh_core::element::open_path(path);
                let revision = snapshot.revision;
                spawn(async move {
                    if answer.await.is_err()
                        && let Some(owner) = owner(id)
                        && owner.status.get_untracked() == previous
                        && owner.revision.get_untracked() == revision
                        && owner.pdf_source() == source
                    {
                        owner.status.set("系统无法打开此 PDF 文件。".into());
                    }
                });
                return Ok(());
            }
        };
        let answer = nsh_core::element::open_url(url);
        spawn(async move {
            if !answer.await
                && let Some(owner) = owner(id)
                && owner.status.get_untracked() == previous
            {
                owner.status.set("未能在默认浏览器中打开链接".into());
            }
        });
        Ok(())
    }
    fn activate(&self) -> Result<(), String> {
        let current = self.native.snapshot()?;
        if current.revision != self.revision.get_untracked()
            || current.view_epoch != self.epoch.get()
        {
            return Err("准备期间原文已变化，已保留当前模式".into());
        }
        let state = self.session.state();
        let p = self.projection.borrow();
        let selection = state.selection();
        let ranges = source_selection(&p, selection, |pos| {
            selection_source_point(&p, pos, selection.empty())
        })
        .ok_or("该段初始位置暂不能映射，请在纯文本视图继续编辑")?;
        let selected = self
            .native
            .select(current.revision, current.view_epoch, ranges)?;
        self.epoch.set(selected.view_epoch);
        Ok(())
    }
    fn publish_edit(
        &self,
        session: &EditorSession,
        snapshot: &ExternalSnapshot,
        projection: Projection,
        next: EditorState,
        applied: &[Transaction],
        insert: Option<usize>,
    ) {
        self.epoch.set(snapshot.view_epoch);
        *self.projection.borrow_mut() = projection;
        // Reactive commands read both the projection and the session's current document.
        batch(|| {
            self.revision.set(snapshot.revision);
            let serial = self.native.change_serial();
            session.commit(next, applied);
            self.native.publish_rich_change(serial, snapshot, insert);
        });
    }

    fn dispatch(&self, session: &EditorSession, tr: Transaction) -> Result<(), String> {
        Ok(self.dispatch_once(session, tr)?)
    }

    /// One change of the text at most. The other ways to delete are for what
    /// the Store did not take, and the first that reaches it is the last one.
    fn dispatch_once(&self, session: &EditorSession, tr: Transaction) -> Result<(), Unfinished> {
        let erased = self.erased_text(&tr);
        let across = structure::across_blocks(&session.state()).then(|| tr.clone());
        let joins = tr.doc_changed().then(|| self.live.joins.take()).flatten();
        let mut result = self.dispatch_unsettled(session, tr);
        let ways: [&dyn Fn() -> Option<Result<(), Unfinished>>; 3] = [
            &|| self.erase_source(erased.clone()?),
            &|| self.erase_across(&session.state(), across.as_ref()?),
            &|| self.join_texts(joins?),
        ];
        for way in ways {
            if !matches!(result, Err(Unfinished::NotTaken(_))) {
                break;
            }
            match way() {
                None | Some(Err(Unfinished::NotTaken(_))) => {}
                Some(end) => result = end,
            }
        }
        self.settle();
        result
    }

    fn dispatch_unsettled(
        &self,
        session: &EditorSession,
        tr: Transaction,
    ) -> Result<(), Unfinished> {
        // Read ProseMirror's pointer metadata before a selection can trigger a
        // transaction rewrite, such as finalizing an inline equation.
        let pointer = tr
            .get_meta("pointer")
            .is_some_and(|value| value.as_bool() == Some(true));
        let tr = self.select_diagram_first(tr, pointer);
        if pointer {
            if session.composing() {
                // The composed text belongs to the place where it was begun.
                return Ok(());
            }
            return batch(|| {
                self.apply_transaction(session, tr)?;
                self.native
                    .note_pointer_selection(self.revision.get_untracked());
                Ok(())
            });
        }
        self.apply_transaction(session, tr)
    }

    fn apply_transaction(
        &self,
        session: &EditorSession,
        mut tr: Transaction,
    ) -> Result<(), Unfinished> {
        let mut current = self.native.snapshot()?;
        if current.revision != self.revision.get_untracked()
            || current.view_epoch != self.epoch.get()
        {
            return Err("富文本视图版本已过期，请切换到纯文本，再重新打开富文本".into());
        }
        if tr.doc_changed() {
            tr = self.carry(tr)?;
            self.return_lent_caret()?;
            current = self.native.snapshot()?;
        }
        let old = session.state();
        if let Some(conversion) = equations::typed::on_leave(self, &old, &tr) {
            tr = conversion;
        }
        if let Some(literal) = quiet_edit::unrepresentable_trigger(self, &old, &tr) {
            tr = literal;
        }
        let arm = tr
            .get_meta(equations::typed::ARM)
            .and_then(|v| usize::try_from(v.as_u64()?).ok());
        let prefix = tr
            .get_meta(equations::typed::PREFIX)
            .and_then(|v| usize::try_from(v.as_u64()?).ok());
        let finish = tr.get_meta(equations::typed::FINISH).is_some();
        quiet_edit::inherit_selected_code(&old, &mut tr)?;
        self.projection.borrow().inherit_replacement_link(&mut tr)?;
        let rule_input = tr.get_meta("inputRule$").cloned();
        let code_tick = tr.get_meta("texziCodeTick").is_some();
        let empty_exit = tr
            .get_meta("texziQuietEmptyExit")
            .and_then(|v| usize::try_from(v.as_u64()?).ok());
        let soft_join = if tr.steps.len() == 2 && old.selection().empty() {
            self.native.current_body().and_then(|body| {
                self.projection
                    .borrow()
                    .preserve_setext_soft_line(&mut tr, &body)
            })
        } else {
            None
        };
        let erased_rule = self.erase_source_rule(&old, &mut tr)?;
        let selected_body = self.projection.borrow().selected_body(&old, &mut tr);
        let (mut next, mut applied) = old.apply_transaction(tr).map_err(|e| e.to_string())?;
        if self.commit_paragraph_drop(&current, &old, &next, &applied)? {
            return Ok(());
        }
        let p = self.projection.borrow();
        if old.doc() != &p.doc {
            return Err("富文本视图已过期，请切换到纯文本，再重新打开富文本".into());
        }
        if !p.verified_resource_transaction(next.doc(), &applied)? {
            protect_raw_blocks(&p, &applied)?;
        }
        let mut multi_scope = None;
        let (mut edits, verified_projection) =
            if old.selection().as_custom::<parallel::Multi>().is_some()
                && applied.iter().any(|tr| tr.doc_changed())
            {
                let plan = parallel::prepare(&p, &old, &next, &applied)?;
                multi_scope = Some(plan.scopes);
                (plan.edits, Some(plan.projection))
            } else if let Some((range, verified)) = erased_rule {
                multi_scope = Some(vec![range.clone()]);
                (vec![(range, String::new())], Some(verified))
            } else if self.pending_tag.get() == Some((current.revision, old.selection().head()))
                && old.selection().empty()
                && rule_input.is_none()
                && let Some((edit, verified)) =
                    p.finish_tag_start(old.selection().head(), next.doc(), &applied)
            {
                multi_scope = Some(vec![edit.0.clone()]);
                (vec![edit], Some(verified))
            } else if rule_input.is_none()
                && let Some((aligned, normalization)) = p.ordered_remainder(&old, &next, &applied)
            {
                // Verify through the same structural and whole-tree guards.
                // No replacement is authorized for the following marker.
                let verified = p.transaction_edits_with_projection(aligned.doc(), &applied)?;
                next = aligned;
                applied.push(normalization);
                verified
            } else if rule_input.is_none()
                && let Some((edit, verified)) = p.terminal_edit(&old, &next, &applied)
            {
                multi_scope = Some(vec![edit.0.clone()]);
                (vec![edit], Some(verified))
            } else if let Some(range) = selected_body
                && let Some((edit, verified)) = p.clear_body(&next, range)
            {
                multi_scope = Some(vec![edit.0.clone()]);
                (vec![edit], Some(verified))
            } else if rule_input.is_none()
                && let Some((edits, verified, aligned, normalization)) =
                    p.selected_soft_edge(&old, &next, &applied)
            {
                // The second transaction is projection-only. Authorize the
                // exact deletion and, for lazy quotes, the prefix insertion.
                multi_scope = Some(edits.iter().map(|edit| edit.0.clone()).collect());
                next = aligned;
                applied.push(normalization);
                (edits, Some(verified))
            } else {
                match soft_join
                    .filter(|(_, verified)| applied.len() == 1 && &verified.doc == next.doc())
                    .or_else(|| empty_exit.and_then(|i| p.empty_exit(next.doc(), i)))
                    .or_else(|| {
                        rule_input
                            .as_ref()
                            .and_then(|meta| p.rule_edits(next.doc(), meta, false))
                    }) {
                    Some((edits, verified)) => (edits, Some(verified)),
                    None => p.transaction_edits_with_projection(next.doc(), &applied)?,
                }
            };
        if edits.is_empty() && old.doc() != next.doc() {
            return Err("该结构变更不能映射到原文，已保留原状态".into());
        }
        let mut refresh_mapped_cursor = false;
        if !edits.is_empty() {
            if !selection_matches(&p, &old, &current.selections) {
                return Err("当前选区尚未同步到原文，请切换到纯文本后编辑；原文未变".into());
            }
            let plain_candidate = verified_projection.is_some()
                && rule_input.is_none()
                && empty_exit.is_none()
                && arm.is_none()
                && prefix.is_none()
                && !finish;
            let mut projected = if let Some(verified) = verified_projection {
                verified
            } else {
                let mut raw = p.source.clone();
                for (range, text) in edits.iter().rev() {
                    raw.replace_range(range.clone(), text);
                }
                Projection::parse_live(next.doc(), raw)?
            };
            if &projected.doc != next.doc() {
                return Err("该富文本操作不能保真往返；请在纯文本视图编辑此结构".into());
            }
            // Establish write authority from the input, before resolving
            // a completed footnote to its one-position display object.
            let mut scope = multi_scope.or_else(|| {
                crate::markdown_adapter::intent_scope(
                    &p,
                    next.doc(),
                    &applied,
                    InputBasis::Selection(old.selection()),
                )
            });
            if !projected.literal_footnotes.is_empty()
                && rule_input.is_none()
                && let Some((resolved, state, conversion)) =
                    footnotes::complete_reference(&p, &projected, &next, &applied, &edits)
            {
                projected = resolved;
                next = state;
                applied.push(conversion);
            }
            if !projected.unbound_atoms.is_empty() {
                let (literal, state, conversion) = footnotes::release_unbound(&projected, &next)
                    .ok_or_else(|| {
                        "该富文本操作不能保真往返；请在纯文本视图编辑此结构".to_owned()
                    })?;
                projected = literal;
                next = state;
                applied.push(conversion);
            }
            projected.carry_generated_spaces(&p, &edits);
            let steps = [Rewrite::new(&p.source, &edits, &current.selections)];
            projected.keep_places(
                &p,
                Some(Rewritten {
                    steps: &steps,
                    own: true,
                }),
            );
            let input_caret = edited_caret(&projected, &next, &edits, self.engaged());
            let mut after = source_selection(&projected, next.selection(), |pos| {
                input_caret.or_else(|| projected.source_position(pos))
            })
            .ok_or("选区暂不能保真映射，请切换到纯文本后编辑此范围")?;
            let kind = if projected.pending_break.is_some() && p.pending_break.is_none() {
                texzi_document::InputKind::Structural
            } else if applied.iter().any(|t| t.get_meta("composition").is_some()) {
                texzi_document::InputKind::ImeCommit
            } else if applied
                .iter()
                .all(|t| matches!(t.origin(), Some(TransactionOrigin::Input)))
            {
                texzi_document::InputKind::Typing
            } else {
                texzi_document::InputKind::Structural
            };
            // A text input and its automatic formatting are distinct commands.
            // Publish the typed spelling first so one Undo of the conversion
            // restores it (including the trigger space), using the same Store.
            // Validate both source projections before the first mutation.
            let previous_selection = self.selection_checkpoint(old.selection());
            let mut binding = self.change_base(&current)?;
            let mut typed_fallback = None;
            'input_format: {
                let Some(meta) =
                    rule_input.filter(|m| m["text"].as_str().is_some_and(|t| !t.is_empty()))
                else {
                    break 'input_format;
                };
                let from = meta["from"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("无效输入规则起点")?;
                let to = meta["to"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("无效输入规则终点")?;
                let text = meta["text"].as_str().ok_or("无效输入规则正文")?;
                let mut typed = old.tr();
                typed.insert_text(text, Some(from), Some(to));
                let (typed_state, typed_applied) =
                    old.apply_transaction(typed).map_err(|e| e.to_string())?;
                if typed_state.doc() != next.doc() {
                    let (input_edits, mut typed_projection) = if text == "`"
                        && from == to
                        && let Some(literal) = p.literal_code_close(typed_state.doc(), &meta, from)
                    {
                        literal
                    } else {
                        let input_edits = p.transaction_edits(typed_state.doc(), &typed_applied)?;
                        let mut typed_raw = p.source.clone();
                        for (range, text) in input_edits.iter().rev() {
                            typed_raw.replace_range(range.clone(), text);
                        }
                        (
                            input_edits,
                            Projection::parse_live(typed_state.doc(), typed_raw)?,
                        )
                    };
                    typed_projection.carry_generated_spaces(&p, &input_edits);
                    // Typing the closing backtick can already produce the final
                    // code span on disk. Only persist the typed edit in that case.
                    if text == "`"
                        && self.slash_trigger.get() == SlashTrigger::DotOrBacktick
                        && &typed_projection.doc == next.doc()
                    {
                        let caret = edited_caret(&typed_projection, &next, &input_edits, false);
                        after = source_selection(&typed_projection, next.selection(), |pos| {
                            caret.or_else(|| typed_projection.source_position(pos))
                        })
                        .ok_or("格式位置不能映射")?;
                        scope = crate::markdown_adapter::intent_scope(
                            &p,
                            typed_state.doc(),
                            &typed_applied,
                            InputBasis::Rule(from..to),
                        );
                        edits = input_edits;
                        projected = typed_projection;
                        break 'input_format;
                    }
                    let (format_edits, mut final_projection) =
                        match typed_projection.rule_edits(next.doc(), &meta, true) {
                            Some(verified) => {
                                scope = Some(
                                    typed_projection
                                        .rule_scope(
                                            next.doc(),
                                            &meta,
                                            typed_state.selection().head(),
                                        )
                                        .ok_or("输入规则的原文范围无法确认，原文未变")?,
                                );
                                verified
                            }
                            None => {
                                scope = None;
                                let (range, text) = typed_projection
                                    .patch(next.doc())?
                                    .ok_or("输入规则没有可提交的格式变化")?;
                                let mut final_raw = typed_projection.source.clone();
                                final_raw.replace_range(range.clone(), &text);
                                (
                                    vec![(range, text)],
                                    Projection::parse_live(next.doc(), final_raw)?,
                                )
                            }
                        };
                    if final_projection.doc != *next.doc() {
                        return Err("输入规则不能保真往返，原文未变".into());
                    }
                    let typed_a = typed_projection
                        .source_position(typed_state.selection().anchor())
                        .ok_or("输入位置不能映射")?;
                    let typed_h = typed_projection
                        .source_position(typed_state.selection().head())
                        .ok_or("输入位置不能映射")?;
                    let a = final_projection
                        .source_position(next.selection().anchor())
                        .ok_or("格式位置不能映射")?;
                    let h = final_projection
                        .source_position(next.selection().head())
                        .ok_or("格式位置不能映射")?;
                    if current.revision > u64::MAX - 2 || current.view_epoch > u64::MAX - 2 {
                        return Err("输入版本计数耗尽".into());
                    }
                    after = ExternalSelections {
                        primary: 0,
                        ranges: vec![(a, h)],
                    };
                    let accepted = match self.commit_projected(
                        binding,
                        &current,
                        &p,
                        &typed_projection,
                        crate::markdown_adapter::intent_scope(
                            &p,
                            typed_state.doc(),
                            &typed_applied,
                            InputBasis::Rule(from..to),
                        ),
                        input_edits,
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(typed_a, typed_h)],
                        },
                        texzi_document::InputKind::Typing,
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
                            return Err(Unfinished::Written(self.recover_accepted(
                                "文字输入已提交，回执与预期不符；自动格式未执行",
                            )));
                        }
                    };
                    current = accepted.snapshot;
                    binding.revision = current.revision;
                    binding.view_epoch = current.view_epoch;
                    self.record_literal_notes(&typed_projection.literal_footnotes);
                    self.native.record_heading_spaces(
                        current.revision,
                        &typed_projection.generated_spaces,
                    );
                    self.native.fence();
                    // Test-only observation of the actual accepted typing
                    // state, before the separate formatting transaction.
                    #[cfg(test)]
                    if let Some(observe) = self.input_rule_checkpoint.borrow().as_ref() {
                        observe(&self.native);
                    }
                    edits = format_edits;
                    final_projection.carry_generated_spaces(&typed_projection, &edits);
                    projected = final_projection;
                    typed_fallback = Some((typed_state, typed_applied, typed_projection));
                }
            }
            let field = self.field_session(&applied);
            let ordinary = plain_candidate
                && field.is_none()
                && matches!(kind, texzi_document::InputKind::Typing)
                && !session.composing()
                && !self.native.is_composing();
            let before = typed_fallback.as_ref().map_or(&*p, |(_, _, typed)| typed);
            let new_tag = kind == texzi_document::InputKind::Typing
                && matches!(edits.as_slice(), [(range, text)] if range.is_empty() && text == "\\#")
                && old.selection().empty()
                && old.selection().resolved_head().parent().content().size() == 0;
            let update_result = self.commit_projected(
                binding,
                &current,
                before,
                &projected,
                scope,
                edits,
                after,
                field.map_or(kind, texzi_document::InputKind::ObjectField),
            );
            let update = match update_result {
                Ok(update) => update,
                Err(prepared::Failure::Accepted) => {
                    drop(p);
                    let error = self.recover_accepted("正文已提交，回执与预期不符");
                    return Err(Unfinished::Written(error));
                }
                Err(prepared::Failure::NotTaken(error)) if typed_fallback.is_none() => {
                    return Err(Unfinished::NotTaken(error));
                }
                Err(prepared::Failure::NotTaken(error) | prepared::Failure::Rejected(error)) => {
                    if let Some((typed_state, typed_applied, typed_projection)) = typed_fallback {
                        drop(p);
                        let live = self.native.snapshot().map_err(Unfinished::Written)?;
                        if live.revision != current.revision
                            || live.view_epoch != current.view_epoch
                        {
                            return Err(Unfinished::Written(self.recover_accepted(&format!(
                                "文字输入已提交，原文或选区随后已变化；自动格式未执行：{error}"
                            ))));
                        }
                        self.publish_edit(
                            session,
                            &current,
                            typed_projection,
                            typed_state,
                            &typed_applied,
                            None,
                        );
                        return Err(Unfinished::Written(format!(
                            "已保留文字输入；自动格式未执行：{error}"
                        )));
                    }
                    return Err(Unfinished::Rejected(error));
                }
            };
            if let Some((token, witness)) = previous_selection {
                self.record_selection(token, witness);
            }
            // Redo can have a different structural selection than Undo.
            if let Some((token, witness)) = self.selection_checkpoint(next.selection()) {
                self.record_selection(token, witness);
            }
            self.record_literal_notes(&projected.literal_footnotes);
            if let Some(edge) = projected.pending_break {
                self.native.remember_break(update.snapshot.revision, edge);
            }
            self.native
                .record_heading_spaces(update.snapshot.revision, &projected.generated_spaces);
            self.pending_tag
                .set(new_tag.then(|| (update.snapshot.revision, next.selection().head())));
            let head = next.selection().head();
            let tick = if code_tick {
                Some(head)
            } else {
                self.pending_code_tick
                    .get()
                    .and_then(|(revision, tick, cursor)| {
                        use nsh_base::rich_editor::transform::ReplaceStep;
                        let [tr] = applied.as_slice() else {
                            return None;
                        };
                        let [step] = tr.steps.as_slice() else {
                            return None;
                        };
                        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
                        (ordinary
                            && revision == current.revision
                            && old.selection().empty()
                            && old.selection().head() == cursor
                            && next.selection().empty()
                            && head > cursor
                            && step.from == cursor
                            && step.to == cursor
                            && !step.structure
                            && step.slice.content.child_count() == 1
                            && step.slice.content.child(0).is_text())
                        .then_some(tick)
                    })
            };
            self.pending_code_tick
                .set(tick.map(|tick| (update.snapshot.revision, tick, head)));
            let insert = if ordinary {
                committed_word_insert(&current, &update, &old, &applied)
            } else {
                None
            };
            drop(p);
            self.publish_edit(session, &update.snapshot, projected, next, &applied, insert);
        } else if !selection_matches(&p, &next, &current.selections) {
            let selection = next.selection();
            let ranges = source_selection(&p, selection, |pos| {
                selection_source_point(&p, pos, selection.empty())
            })
            .ok_or("选区暂不能保真映射，已保留原选区")?;
            drop(p);
            batch(|| -> Result<(), String> {
                let selected = self
                    .native
                    .select(current.revision, current.view_epoch, ranges)?;
                self.epoch.set(selected.view_epoch);
                session.commit(next, &applied);
                Ok(())
            })?;
        } else {
            // A rich boundary can change without moving the mapped source
            // selection. Publish the visible selection after the session commit.
            refresh_mapped_cursor = old.selection() != next.selection();
            drop(p);
            session.commit(next, &applied);
        }
        if let Some(start) = prefix {
            self.equation_prefix
                .set(Some((self.revision.get_untracked(), start)));
        } else if applied.iter().any(|t| t.doc_changed()) {
            self.equation_prefix.set(None);
        }
        if let Some(at) = arm {
            self.pending_equation
                .set(Some((self.revision.get_untracked(), at)));
        } else if applied.iter().any(|t| t.doc_changed()) {
            self.pending_equation.set(None);
        }
        self.update_slash(session, &applied);
        if refresh_mapped_cursor {
            self.native.notify_cursor_selection();
        }
        self.status.set(String::new());
        if finish
            && let Some(at) = arm
            && let Some(tr) = equations::typed::finish(self, &session.state(), at)
        {
            let end = self.dispatch_once(session, tr);
            return end.map_err(Unfinished::after_an_edit);
        }
        Ok(())
    }
    fn history(&self, undo: bool) {
        self.reset_slash();
        // The Store keeps the text and its carets. A caret that this display
        // can only draw nearby never holds up undo.
        match self.native.clone().request_history(
            self.revision.get_untracked(),
            self.epoch.get(),
            undo,
        ) {
            Ok(None) => {}
            Ok(Some(u)) => {
                if self.keep_projection(&u.snapshot) {
                    self.native.notify();
                    return;
                }
                let state = self.session.state();
                let steps = self
                    .native
                    .rewrites(self.revision.get_untracked(), u.snapshot.revision);
                let by = steps.as_deref().map(|steps| Rewritten { steps, own: true });
                let followed = self.projection.borrow().follow(
                    u.snapshot.rope.to_string(),
                    self.history_literal_notes(),
                    self.native.pending_break(u.snapshot.revision),
                );
                match followed.and_then(|mut p| {
                    p.keep_places(&self.projection.borrow(), by);
                    p.generated_spaces = self.native.generated_heading_spaces(u.snapshot.revision);
                    if let &[(anchor, head)] = u.snapshot.selections.ranges.as_slice() {
                        self.place(&mut p, anchor, head, &self.recorded_rows());
                    }
                    let mut config = EditorStateConfig::new(state.schema().clone())
                        .doc(p.doc.clone())
                        .plugins(state.plugins().to_vec());
                    if let Some(selection) = crate::rich_projection::table_alignment::restore(
                        &p,
                        state.selection(),
                        &u.snapshot.selections,
                    )
                    .or_else(|| self.history_selection(&p, &u.snapshot.selections))
                    .or_else(|| restored_selection(&p, &u.snapshot.selections))
                    .or_else(|| {
                        // A raw divider edge has no text leaf. Use the same
                        // neighboring caret as a mode switch, not document start.
                        let [(a, h)] = u.snapshot.selections.ranges.as_slice() else {
                            return None;
                        };
                        (a == h).then(|| p.divider_caret(*a)).flatten()
                    }) {
                        config = config.selection(selection);
                    }
                    let new = EditorState::create(config).map_err(|e| e.to_string())?;
                    Ok((p, new))
                }) {
                    Ok((p, new)) => batch(|| {
                        self.epoch.set(u.snapshot.view_epoch);
                        *self.projection.borrow_mut() = p;
                        self.revision.set(u.snapshot.revision);
                        self.session.update_state(new);
                        // Source history can restore a fence-syntax position.
                        // Also synchronize this logical view to the nearest
                        // visible position already chosen for its projection.
                        // Without one the Store keeps its caret, and the visible
                        // one stands for it.
                        if !self.shows(&self.session.state(), &u.snapshot.selections)
                            && self.activate().is_err()
                        {
                            self.lend_caret(&self.session.state(), &u.snapshot.selections);
                        }
                        self.native.notify();
                        self.status.set(String::new());
                    }),
                    Err(e) => {
                        self.status.set(e.clone());
                        log::error!("rich refresh after history: {e}");
                    }
                }
            }
            Err(e) => self.status.set(e),
        }
    }
}

fn restored_selection(p: &Projection, s: &ExternalSelections) -> Option<Selection> {
    if let Some(multi) = parallel::restore(p, s) {
        return Some(multi);
    }
    if p.blocks
        .first()
        .is_some_and(|block| block.frontmatter.is_some())
    {
        return mode_selection(p, s);
    }
    let (a, h) = *s.ranges.get(s.primary)?;
    Some(TextSelection::create(
        &p.doc,
        p.nearest_rich_position(a)?,
        Some(p.nearest_rich_position(h)?),
    ))
}

// Only the Store receipt specifies which byte moved in a repeated word.
fn committed_word_insert(
    before: &ExternalSnapshot,
    update: &nsh_base::editor::ExternalUpdate,
    old: &EditorState,
    applied: &[Transaction],
) -> Option<usize> {
    use nsh_base::rich_editor::transform::ReplaceStep;
    let [tr] = applied else { return None };
    let [step] = tr.steps.as_slice() else {
        return None;
    };
    let step = step.as_any().downcast_ref::<ReplaceStep>()?;
    let [(range, text)] = update.edits.as_deref()? else {
        return None;
    };
    let at = range.start;
    if !range.is_empty()
        || text.len() != 1
        || !(text == " " || text.as_bytes()[0].is_ascii_alphanumeric())
        || before.revision.checked_add(1)? != update.snapshot.revision
        || before.rectangular
        || update.snapshot.rectangular
        || before.selections.ranges.as_slice() != [(at, at)]
        || update.snapshot.selections.ranges.as_slice() != [(at + 1, at + 1)]
        || tr.get_meta("paste").is_some()
        || !old.selection().empty()
        || old.selection().head() != step.from
        || step.from != step.to
        || step.structure
        || step.slice.open_start != 0
        || step.slice.open_end != 0
        || step.slice.content.child_count() != 1
    {
        return None;
    }
    let leaf = step.slice.content.child(0);
    (leaf.marks().is_empty() && leaf.text() == Some(text.as_str())).then_some(at)
}

fn mode_selection(p: &Projection, source: &ExternalSelections) -> Option<Selection> {
    let (anchor, head) = *source.ranges.get(source.primary)?;
    if !p.source.is_char_boundary(anchor) || !p.source.is_char_boundary(head) {
        return None;
    }
    let frontmatter = p.blocks.first().filter(|block| block.frontmatter.is_some());
    let on_card = |byte| {
        frontmatter.is_some_and(|block| (block.source.start..=block.source.end).contains(&byte))
    };
    if on_card(head) {
        return Some(NodeSelection::create(&p.doc, 0));
    }
    let caret_at = |byte| {
        let mapped = p
            .nearest_rich_position(byte)
            .map(|pos| TextSelection::create(&p.doc, pos, None));
        if mapped
            .as_ref()
            .is_some_and(|caret| caret.resolved_head().parent().is_textblock())
        {
            return mapped;
        }
        p.divider_caret(byte).or(mapped)
    };
    let head_caret = caret_at(head).or_else(|| {
        let card = frontmatter?;
        // A YAML-only document can end with an unmapped line ending. Keep its
        // source offset on the normal pristine roundtrip via the same card.
        let tail = p.source.get(card.source.end..)?;
        tail.bytes()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
            .then(|| NodeSelection::create(&p.doc, 0))
    })?;
    if anchor == head || on_card(anchor) || head_caret.as_node().is_some() {
        return Some(head_caret);
    }
    let anchor_caret = caret_at(anchor)?;
    let anchor = anchor_caret.resolved_anchor();
    let head = head_caret.resolved_head();
    Some(
        match (anchor_caret.is_gap_cursor(), head_caret.is_gap_cursor()) {
            (true, true) => head_caret,
            (true, false) | (false, true) => TextSelection::between(anchor, head, None),
            (false, false) => TextSelection::new(anchor.clone(), head.clone()).into(),
        },
    )
}
// An exact source edit disambiguates a collapsed caret at an inline boundary.
// For example, after typing before a link, the inserted end is outside `[`,
// while the same visible position also maps inside its label. Prefer that end
// only when it maps exactly to the actual next selection; never use a nearest
// position or infer a source endpoint from multiple edits.
fn edited_caret(
    p: &Projection,
    state: &EditorState,
    edits: &[(std::ops::Range<usize>, String)],
    engaged: bool,
) -> Option<usize> {
    let [(range, text)] = edits else { return None };
    if state.selection().anchor() != state.selection().head() {
        return None;
    }
    let at = range.start.checked_add(text.len())?;
    let line = line_start(&p.source, at)..line_end(&p.source, at);
    // An emptied line keeps its blanks, and the caret its place among them.
    let emptied = engaged
        && text.is_empty()
        && state.selection().resolved_head().parent().content().size() == 0
        && p.source[line].trim_matches([' ', '\t']).is_empty();
    (emptied || p.rich_position(at) == Some(state.selection().head())).then_some(at)
}
// Whole-block NodeSelection owns the authored extent, including delimiters.
fn block_node_range(p: &Projection, selection: &Selection) -> Option<ExternalSelections> {
    let selected = selection.as_node()?.node();
    let at = selection.resolved_from();
    let path: Vec<_> = (0..at.depth).map(|d| at.index(d)).collect();
    let i = at.index(at.depth);
    let range = if path.is_empty() {
        let b = p.blocks.get(i)?;
        if b.node != *selected
            || !matches!(
                selected.ty().name(),
                "paragraph" | "heading" | "blockquote" | "codeBlock" | "horizontalRule" | "table"
            )
        {
            return None;
        }
        p.handle_root_span(i)?
    } else {
        p.handle_sibling_spans(&path)?.get(i)?.clone()
    };
    (!range.is_empty()).then(|| ExternalSelections {
        primary: 0,
        ranges: vec![(range.start, range.end)],
    })
}

fn selection_matches(p: &Projection, state: &EditorState, s: &ExternalSelections) -> bool {
    if let Some(multi) = state.selection().as_custom::<parallel::Multi>() {
        return multi.external(p).as_ref() == Some(s);
    }
    if let Some(exact) = block_node_range(p, state.selection()) {
        return &exact == s;
    }
    if state
        .selection()
        .as_custom::<nsh_base::rich_editor::tables::CellSelection>()
        .is_some()
    {
        return crate::rich_projection::table_alignment::source_selection(p, state.selection())
            .as_ref()
            == Some(s);
    }
    let [(a, h)] = s.ranges.as_slice() else {
        return false;
    };
    // Distinct raw delimiter boundaries can map to one visible position.
    // Selecting only `[` must not grant a collapsed-caret edit permission.
    if (*a == *h) != (state.selection().anchor() == state.selection().head()) {
        return false;
    }
    let exact = |byte, pos| {
        selection_source_point(p, pos, state.selection().empty()) == Some(byte)
            || p.rich_position(byte) == Some(pos)
    };
    s.primary == 0 && exact(*a, state.selection().anchor()) && exact(*h, state.selection().head())
}

pub(crate) fn source_selection(
    p: &Projection,
    selection: &Selection,
    point: impl Fn(usize) -> Option<usize>,
) -> Option<ExternalSelections> {
    if let Some(multi) = selection.as_custom::<parallel::Multi>() {
        return multi.external(p);
    }
    if let Some(exact) = block_node_range(p, selection) {
        return Some(exact);
    }
    if selection
        .as_custom::<nsh_base::rich_editor::tables::CellSelection>()
        .is_some()
    {
        return crate::rich_projection::table_alignment::source_selection(p, selection);
    }
    let (anchor, head) = (selection.anchor(), selection.head());
    let mut range = (point(anchor)?, point(head)?);
    // Selected text ends with its last character. The marks, link targets
    // and delimiters behind it are not selected.
    if anchor != head
        && let Some(end) = p.source_end(anchor.max(head))
    {
        if anchor < head {
            range.1 = end;
        } else {
            range.0 = end;
        }
    }
    Some(ExternalSelections {
        primary: 0,
        ranges: vec![range],
    })
}

fn selection_source_point(p: &Projection, pos: usize, collapsed: bool) -> Option<usize> {
    // Padded cells share one real row boundary for a collapsed rich caret.
    // Strict source/search/editing coordinates never claim synthetic columns.
    p.source_position(pos)
        .or_else(|| collapsed.then(|| p.implicit_table_boundary(pos)).flatten())
}

/// Guard the actual steps, including appended plugin steps, before Store gets
/// any edit. Mapping each protected span avoids mistaking a preceding edit for
/// a change to an opaque block. Selection-only transactions have no steps.
fn protect_raw_blocks(p: &Projection, transactions: &[Transaction]) -> Result<(), String> {
    use nsh_base::rich_editor::transform::{Mappable, ReplaceStep};
    if p.opaque_free.get().is_some() {
        return Ok(());
    }
    let mut offset = 0;
    let mut protected = Vec::new();
    for block in &p.blocks {
        let end = offset + block.node.node_size();
        if block.opaque {
            protected.push((offset..end, block));
        }
        offset = end;
    }
    if protected.is_empty() {
        p.opaque_free.get_or_init(|| ());
        return Ok(());
    }
    for transaction in transactions {
        for (step_index, step) in transaction.steps.iter().enumerate() {
            let map = step.get_map();
            let after = step
                .apply(&transaction.docs[step_index])
                .map_err(|e| e.to_string())?;
            let mut removed = Vec::new();
            for (index, (span, block)) in protected.iter_mut().enumerate() {
                if block.frontmatter.is_none()
                    && step
                        .as_any()
                        .downcast_ref::<ReplaceStep>()
                        .is_some_and(|step| {
                            let before = &transaction.docs[step_index];
                            let empty_document = before.child_count() == 1
                                && span.start == 0
                                && span.end == before.content().size()
                                && step.slice.content.child_count() == 1
                                && before
                                    .ty()
                                    .schema()
                                    .node(
                                        "paragraph",
                                        None,
                                        nsh_base::rich_editor::model::Fragment::empty(),
                                        vec![],
                                    )
                                    .is_ok_and(|empty| step.slice.content.child(0) == &empty)
                                && after.child_count() == 1
                                && after.child(0) == step.slice.content.child(0);
                            step.from == span.start
                                && step.to == span.end
                                && (step.slice.content.size() == 0 || empty_document)
                                && step.slice.open_start == 0
                                && step.slice.open_end == 0
                        })
                {
                    removed.push(index);
                    continue;
                }
                let mut touches = false;
                map.for_each(|a, z, _, _| {
                    touches |= if a == z {
                        a > span.start && a < span.end
                    } else {
                        a < span.end && z > span.start
                    };
                });
                let mapped = map.map(span.start, 1)..map.map(span.end, -1);
                if touches
                    || after.node_at(mapped.start).as_ref() != Some(&block.node)
                    || mapped.len() != block.node.node_size()
                {
                    let line = p.source[..block.source.start]
                        .bytes()
                        .filter(|b| *b == b'\n')
                        .count()
                        + 1;
                    return Err(format!(
                        "第 {line} 行的原样块请使用该块的“编辑源码”；原文未变"
                    ));
                }
                *span = mapped;
            }
            for index in removed.into_iter().rev() {
                protected.remove(index);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawBlockAction {
    pub revision: u64,
    pub source: std::ops::Range<usize>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrontmatterCard {
    pub raw: String,
    pub fields: Vec<FrontmatterField>,
    pub raw_only: bool,
    pub source: RawBlockAction,
}

/// The visible mode changes only after a complete destination was prepared.
struct SourceRoundtrip {
    revision: u64,
    source_epoch: u64,
    rich_epoch: u64,
    selections: ExternalSelections,
}

struct ImplicitTableRoundtrip {
    revision: u64,
    source_epoch: u64,
    source_byte: usize,
    rich_cell: usize,
}

/// A panel can restore a selection only in the view and revision that supplied it.
/// Source bytes alone do not distinguish a text caret, a block or a cell rectangle.
#[derive(PartialEq)]
pub(crate) struct FocusSelection {
    revision: u64,
    view_epoch: u64,
    source: ExternalSelections,
    rich: Option<(u64, Selection)>,
}

pub struct ModeGate {
    // A command may outlive the menu or button that initiated it. The
    // projected editor's signals and Store subscription belong to this gate.
    reactive_owner: Owner,
    wiki_images: RefCell<Arc<crate::rich_projection::wiki_images::Scope>>,
    auto_cjk_spacing: Cell<bool>,
    tab_width: Cell<usize>,
    live_source: Cell<bool>,
    diagrams: Cell<bool>,
    slash_trigger: Cell<SlashTrigger>,
    pdf_document_path: Cell<Option<Signal<Option<std::path::PathBuf>>>>,
    source: Rc<NativeView>,
    rich: Rc<NativeView>,
    active: RefCell<Option<Rc<RichOwner>>>,
    source_roundtrip: RefCell<Option<SourceRoundtrip>>,
    implicit_table_roundtrip: RefCell<Option<ImplicitTableRoundtrip>>,
    pub rich_mode: Signal<bool>,
    pub status: Signal<String>,
}
impl RichOwner {
    /// The revision, for readers of positions in the current display.
    fn track(&self) -> u64 {
        self.display.get();
        self.revision.get()
    }
}
impl ModeGate {
    pub(crate) fn bind_pdf_document_path(&self, path: Signal<Option<std::path::PathBuf>>) {
        self.pdf_document_path.set(Some(path));
        if let Some(owner) = self.active.borrow().as_ref() {
            owner.pdf_document_path.set(Some(path));
        }
    }

    pub(crate) fn set_auto_cjk_spacing(&self, enabled: bool) {
        self.auto_cjk_spacing.set(enabled);
        if let Some(owner) = self.active.borrow().as_ref() {
            owner.auto_cjk_spacing.set(enabled);
        }
    }

    /// The width that new list nesting uses from now on. Existing text and
    /// its history stay as they are.
    #[allow(dead_code)]
    pub(crate) fn set_tab_width(&self, width: usize) {
        self.tab_width.set(width);
        if let Some(owner) = self.active.borrow().as_ref() {
            owner.tab_width.set(width);
        }
    }

    pub(crate) fn owns_source_view(&self, source: &NativeView) -> bool {
        std::ptr::eq(self.source.as_ref(), source)
    }

    pub(crate) fn can_move_quiet_blocks(&self, down: bool) -> bool {
        self.active
            .borrow()
            .as_ref()
            .is_some_and(|owner| owner.can_move_quiet_blocks(down))
    }

    pub(crate) fn move_quiet_blocks(&self, down: bool) -> Result<bool, String> {
        let owner = self
            .active
            .borrow()
            .clone()
            .ok_or("当前编辑组没有可移动的富文本块")?;
        owner.move_quiet_blocks(down)
    }

    pub(crate) fn bind_history_pane(
        self: &Rc<Self>,
        shell: Owner,
        active: impl Fn() -> bool + 'static,
    ) {
        let active = Rc::new(active);
        for (view, rich) in [(&self.source, false), (&self.rich, true)] {
            let gate = Rc::downgrade(self);
            let active = active.clone();
            view.bind_history_target(shell, self.status, move || {
                active()
                    && gate
                        .upgrade()
                        .is_some_and(|g| g.rich_mode.get() == rich && !g.busy())
            });
        }
    }
    pub fn new(source: Rc<NativeView>, rich: Rc<NativeView>) -> Rc<Self> {
        Rc::new(Self {
            reactive_owner: Owner::current(),
            wiki_images: RefCell::default(),
            pdf_document_path: Cell::new(None),
            auto_cjk_spacing: Cell::new(false),
            tab_width: Cell::new(2),
            live_source: Cell::new(false),
            diagrams: Cell::new(false),
            slash_trigger: Cell::new(SlashTrigger::default()),
            source,
            rich,
            active: RefCell::new(None),
            source_roundtrip: RefCell::new(None),
            implicit_table_roundtrip: RefCell::new(None),
            rich_mode: signal(false),
            status: signal(String::new()),
        })
    }
    pub(crate) fn new_with_document_path(
        source: Rc<NativeView>,
        rich: Rc<NativeView>,
        path: Signal<Option<PathBuf>>,
    ) -> Rc<Self> {
        use crate::rich_projection::wiki_images::{Scope, bind};
        let gate = Self::new(source, rich);
        gate.bind_pdf_document_path(path);
        *gate.wiki_images.borrow_mut() = Arc::new(Scope::for_document(path.get_untracked()));
        let weak = Rc::downgrade(&gate);
        effect(move || {
            let prepared = Scope::for_document(path.get());
            let Some(g) = weak.upgrade() else { return };
            if g.wiki_images.borrow().document() != prepared.document() {
                *g.wiki_images.borrow_mut() = Arc::new(prepared);
            }
            if !g.rich_mode.get() || g.rich.is_composing() {
                return;
            }
            let owner = g.active.borrow().clone();
            if let Some(owner) = owner
                && bind(
                    owner.session.state().schema(),
                    g.wiki_images.borrow().clone(),
                )
                && {
                    let has_images = owner.projection.borrow().source.contains("![[");
                    has_images
                }
                && let Err(error) = owner.refresh_projection(true)
            {
                owner.status.set(error);
            }
        });
        gate
    }
    pub(crate) fn rich_cursor_status(&self) -> Option<String> {
        self.rich.cursor_status()
    }
    pub(crate) fn rich_cursor_feedback(&self) -> Option<CursorFeedback> {
        use unicode_segmentation::UnicodeSegmentation;

        let active = self.active.borrow();
        let owner = active.as_ref()?;
        owner.revision.get();
        let state = owner.session.state();
        let selected = state
            .selection()
            .ranges()
            .iter()
            .filter(|range| range.from.pos < range.to.pos)
            .map(|range| {
                state
                    .doc()
                    .text_between(range.from.pos, range.to.pos, Some("\n"), None)
                    .graphemes(true)
                    .count()
            })
            .sum();
        self.rich.cursor_feedback(Some(selected))
    }
    pub(crate) fn visible_text_root(
        &self,
        revision: u64,
    ) -> Option<nsh_base::rich_editor::model::Node> {
        self.with_visible_projection(revision, |projection| projection.plain_doc().clone())
    }
    pub(crate) fn with_visible_projection<T>(
        &self,
        revision: u64,
        inspect: impl FnOnce(&Projection) -> T,
    ) -> Option<T> {
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        (owner.track() == revision).then(|| inspect(&owner.projection.borrow()))
    }
    pub(crate) fn selection_view(&self) -> &NativeView {
        if self.rich_mode.get() {
            &self.rich
        } else {
            &self.source
        }
    }
    pub(crate) fn can_project_draft(&self, text: &str, after: &ExternalSelections) -> bool {
        if !self.rich_mode.get() {
            return true;
        }
        let active = self.active.borrow();
        let Some(owner) = active.as_ref() else {
            return false;
        };
        let state = owner.session.state();
        let Some(sel) = state.selection().as_text() else {
            return false;
        };
        let p = owner.projection.borrow();
        if p.source_position(sel.head().pos)
            .is_none_or(|at| p.blocks.iter().any(|b| b.opaque && b.source.contains(&at)))
        {
            return false;
        }
        let Ok(next) = Projection::parse_with_literal_notes(
            state.schema(),
            text.to_owned(),
            owner.history_literal_notes(),
        ) else {
            return false;
        };
        mode_selection(&next, after).is_some_and(|s| {
            s.as_text().is_some() && next.source_position(s.head()) == Some(after.ranges[0].1)
        })
    }
    pub(crate) fn capture_focus_selection(&self) -> Option<FocusSelection> {
        if self.busy() {
            return None;
        }
        let current = self.selection_view().snapshot().ok()?;
        let rich = if self.rich_mode.get() {
            let active = self.active.borrow();
            let owner = active.as_ref()?;
            let state = owner.session.state();
            if current.revision != owner.revision.get_untracked()
                || current.view_epoch != owner.epoch.get()
                || !selection_matches(&owner.projection.borrow(), &state, &current.selections)
            {
                return None;
            }
            Some((owner.id, state.selection().clone()))
        } else {
            None
        };
        Some(FocusSelection {
            revision: current.revision,
            view_epoch: current.view_epoch,
            source: current.selections,
            rich,
        })
    }
    pub(crate) fn restore_focus_selection(&self, saved: FocusSelection) {
        if self.busy() || self.rich_mode.get() != saved.rich.is_some() {
            return;
        }
        let view = self.selection_view();
        let Ok(current) = view.snapshot() else { return };
        if current.revision != saved.revision {
            return;
        }
        let Some((id, selection)) = saved.rich else {
            let _ = view.select(current.revision, current.view_epoch, saved.source);
            return;
        };
        let Some(owner) = self.active.borrow().clone() else {
            return;
        };
        let state = owner.session.state();
        if owner.id != id
            || current.revision != owner.revision.get_untracked()
            || current.view_epoch != owner.epoch.get()
            || !state.doc().ptr_eq(selection.resolved_head().doc())
            || !selection_matches(&owner.projection.borrow(), &state, &current.selections)
        {
            return;
        }
        if state.selection() == &selection && current.selections == saved.source {
            return;
        }
        // A passive focus return cannot publish text or run an input conversion.
        let mut tr = state.tr();
        tr.set_selection(selection.clone());
        let Ok((next, applied)) = state.apply_transaction(tr) else {
            return;
        };
        if applied.iter().any(|tr| tr.doc_changed())
            || next.selection() != &selection
            || !selection_matches(&owner.projection.borrow(), &next, &saved.source)
        {
            return;
        }
        let same_source = current.selections == saved.source;
        let Ok(selected) = view.select(current.revision, current.view_epoch, saved.source) else {
            return;
        };
        owner.epoch.set(selected.view_epoch);
        owner.session.commit(next, &applied);
        owner.update_slash(&owner.session, &applied);
        if same_source {
            view.notify_cursor_selection();
        }
    }
    pub(crate) fn recovery_selection(&self) -> Option<ExternalSelections> {
        self.selection_view().snapshot().ok().map(|s| s.selections)
    }
    pub fn busy(&self) -> bool {
        self.source.is_composing() || self.rich.is_composing()
    }
    pub(crate) fn invalidate_implicit_table_roundtrip(&self) {
        self.implicit_table_roundtrip.borrow_mut().take();
    }
    fn raw_action(
        owner: &RichOwner,
        block: &crate::rich_projection::Block,
    ) -> Option<RawBlockAction> {
        let revision = owner.revision.get_untracked();
        let snapshot = owner.native.body_snapshot()?;
        if snapshot.revision.0 != revision {
            return None;
        }
        let (line, _) = snapshot.body.line_column(block.source.start).ok()?;
        Some(RawBlockAction {
            revision,
            source: block.source.clone(),
            line,
        })
    }

    pub(crate) fn raw_block_at(&self, position: usize) -> Option<RawBlockAction> {
        if !self.rich_mode.get() {
            return None;
        }
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        owner.native.track();
        let p = owner.projection.borrow();
        let at = p.doc.resolve(position).ok()?;
        let block = p.blocks.get(at.index(0))?;
        if at.depth == 0 && block.has_source_action() {
            Self::raw_action(owner, block)
        } else {
            None
        }
    }

    pub(crate) fn frontmatter_raw_only(&self) -> Option<bool> {
        if !self.rich_mode.get() {
            return None;
        }
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        owner.native.track();
        owner.revision.get();
        let projection = owner.projection.borrow();
        Some(projection.blocks.first()?.frontmatter.as_ref()?.raw_only)
    }

    pub(crate) fn frontmatter_search_data(
        &self,
        fields: bool,
    ) -> Option<(std::ops::Range<usize>, Vec<FrontmatterField>)> {
        if !self.rich_mode.get() {
            return None;
        }
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        let projection = owner.projection.borrow();
        let block = projection.blocks.first()?;
        let props = block.frontmatter.as_ref()?;
        let source = Self::raw_action(owner, block)?.source;
        Some((
            source,
            if fields {
                props.fields.clone()
            } else {
                Vec::new()
            },
        ))
    }

    pub(crate) fn frontmatter_at(&self, position: usize) -> Option<FrontmatterCard> {
        if position != 0 || !self.rich_mode.get() {
            return None;
        }
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        owner.native.track();
        owner.revision.get();
        let projection = owner.projection.borrow();
        let block = projection.blocks.first()?;
        let properties = block.frontmatter.as_ref()?;
        Some(FrontmatterCard {
            raw: projection.source.get(block.source.clone())?.to_owned(),
            fields: properties.fields.clone(),
            raw_only: properties.raw_only,
            source: Self::raw_action(owner, block)?,
        })
    }

    #[cfg(test)]
    pub fn raw_blocks(&self) -> Vec<RawBlockAction> {
        if !self.rich_mode.get() {
            return vec![];
        }
        let active = self.active.borrow();
        let Some(owner) = active.as_ref() else {
            return vec![];
        };
        owner.native.track();
        let p = owner.projection.borrow();
        p.blocks
            .iter()
            .filter(|block| block.has_source_action())
            .filter_map(|block| Self::raw_action(owner, block))
            .collect()
    }
    /// A local source entry is view state only. Its captured revision and exact
    /// opaque span must still match; a stale control never selects newer text.
    pub fn select_raw_block(&self, action: &RawBlockAction) -> Result<(), String> {
        if self.busy() {
            return Err("请先完成或取消中文组合，再选择原样块".into());
        }
        if !self.rich_mode.get() {
            return Err("该原样块入口已过期，请重新打开富文本".into());
        }
        let owner = self
            .active
            .borrow()
            .as_ref()
            .cloned()
            .ok_or("正文视图尚未准备完成")?;
        let rich = self.rich.snapshot()?;
        let source = self.source.snapshot()?;
        if action.revision != owner.revision.get_untracked()
            || action.revision != rich.revision
            || action.revision != source.revision
        {
            return Err("该原样块入口已过期，请重新选择".into());
        }
        let mut base = 0;
        let projection = owner.projection.borrow();
        let position = projection
            .blocks
            .iter()
            .find_map(|block| {
                let at = base;
                base += block.node.node_size();
                (block.has_source_action() && block.source == action.source).then_some(at)
            })
            .ok_or("该原样块入口已过期，请重新选择")?;
        drop(projection);
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.set_selection(nsh_base::rich_editor::state::NodeSelection::create(
            state.doc(),
            position,
        ));
        self.status.set(String::new());
        owner.session.dispatch(tr).map_err(|e| e.to_string())?;
        if self.status.get().is_empty() {
            Ok(())
        } else {
            Err(self.status.get())
        }
    }
    pub fn edit_raw_block(&self, action: &RawBlockAction) -> Result<(), String> {
        self.view_of_block(action.revision, &action.source, |b| b.has_source_action())?;
        self.edit_block_in_source(action.revision, action.source.clone())
    }
    /// The view that shows this very block, and where the block begins in it.
    /// Refused for a control that is older than the text or for another block.
    fn view_of_block(
        &self,
        revision: u64,
        range: &std::ops::Range<usize>,
        permitted: impl Fn(&crate::rich_projection::Block) -> bool,
    ) -> Result<(Rc<RichOwner>, usize), String> {
        if self.busy() {
            return Err("请先完成或取消中文组合，再编辑此块源码".into());
        }
        if !self.rich_mode.get() {
            return Err("该原样块入口已过期，请重新打开富文本".into());
        }
        let owner = self.active.borrow().as_ref().cloned();
        let owner = owner.ok_or("正文视图尚未准备完成")?;
        let rich = self.rich.snapshot()?;
        let source = self.source.snapshot()?;
        let mut at = 0;
        let found = owner.projection.borrow().blocks.iter().find_map(|block| {
            let start = at;
            at += block.node.node_size();
            (block.source == *range && permitted(block)).then_some(start)
        });
        let current = revision == owner.revision.get_untracked()
            && revision == rich.revision
            && revision == source.revision;
        match found.filter(|_| current) {
            Some(at) => Ok((owner, at)),
            None => Err("该原样块入口已过期，请使用更新后的“编辑源码”".into()),
        }
    }
    /// The whole view changes to the source, with this block selected.
    fn edit_block_in_source(
        &self,
        revision: u64,
        range: std::ops::Range<usize>,
    ) -> Result<(), String> {
        let source = self.source.snapshot()?;
        if source.revision != revision {
            return Err("该原样块入口已过期，请使用更新后的“编辑源码”".into());
        }
        self.source.select(
            source.revision,
            source.view_epoch,
            ExternalSelections {
                primary: 0,
                ranges: vec![(range.start, range.end)],
            },
        )?;
        self.source.fence();
        self.source.trace_state("raw_block_source");
        self.source_roundtrip.borrow_mut().take();
        self.invalidate_implicit_table_roundtrip();
        self.rich_mode.set(false);
        self.status.set(String::new());
        Ok(())
    }
    fn prepare_and_switch(
        &self,
        prepare: impl FnOnce() -> Result<Rc<RichOwner>, String>,
    ) -> Result<(), String> {
        if self.busy() {
            return Err("请先完成或取消中文组合，再切换模式".into());
        }
        if self.rich_mode.get() {
            return Ok(());
        }
        let next = self.reactive_owner.run(prepare)?;
        next.pdf_document_path.set(self.pdf_document_path.get());
        next.auto_cjk_spacing.set(self.auto_cjk_spacing.get());
        next.tab_width.set(self.tab_width.get());
        next.set_live_source(self.live_source.get());
        next.diagrams.set(self.diagrams.get());
        next.slash_trigger.set(self.slash_trigger.get());
        let origin = self.source.snapshot()?;
        let state = next.session.state();
        let rule = source_handoff::selected_rule(&next.projection.borrow(), &origin.selections)?;
        let destination = if let Some(at) = rule {
            NodeSelection::create(state.doc(), at)
        } else {
            let projection = next.projection.borrow();
            let pending = self.implicit_table_roundtrip.borrow();
            let cell = pending.as_ref().filter(|saved| {
                saved.revision == origin.revision
                    && saved.source_epoch == origin.view_epoch
                    && origin.selections.primary == 0
                    && origin.selections.ranges == [(saved.source_byte, saved.source_byte)]
                    && projection.implicit_table_boundary(saved.rich_cell)
                        == Some(saved.source_byte)
            });
            cell.map(|saved| TextSelection::create(state.doc(), saved.rich_cell, None))
                // A multi-range from this rich view can survive a roundtrip.
                // Unrelated source ranges (including rectangles) keep their
                // primary-only preview and the unchanged source checkpoint.
                .or_else(|| {
                    let saved = self.rich.snapshot().ok()?;
                    (saved.revision == origin.revision
                        && !origin.rectangular
                        && saved.selections == origin.selections)
                        .then(|| parallel::restore(&projection, &origin.selections))
                        .flatten()
                })
                .or_else(|| mode_selection(&projection, &origin.selections))
                .ok_or("当前源码位置不能映射到正文，已保留纯文本视图")?
        };
        let selection = (destination.anchor(), destination.head());
        let mut tr = state.tr();
        tr.set_selection(destination);
        let restored = state.apply(tr).map_err(|e| e.to_string())?;
        source_handoff::check_cells(
            &next.projection.borrow(),
            &origin.selections,
            restored.selection(),
        )?;
        if let Some(at) = rule {
            next.source_rule.set(
                next.selection_checkpoint(restored.selection())
                    .map(|(token, _)| (token, at)),
            );
        }
        next.session.update_state(restored);
        next.activate()?;
        if !origin.rectangular {
            next.adopt(&origin.selections)?;
        }
        self.source.fence();
        self.source.trace_state("mode_rich");
        // Revision equality is necessary but not sufficient: real navigation
        // in either logical view invalidates the saved source selection, even
        // if the user later returns to the same coordinates. Freeze actual
        // epochs after successful activation/fencing; pure rendering and
        // selecting the same position do not change those epochs.
        let source = self.source.snapshot()?;
        let rich = self.rich.snapshot()?;
        if std::env::var_os("TEXZI_TRACE_PROJECTION").as_deref() == Some(std::ffi::OsStr::new("1"))
        {
            log::info!(
                "RICH_PROJECTION action=mode_selection source={:?} rich={:?} mapped={:?}",
                origin.selections.ranges,
                selection,
                rich.selections.ranges
            );
        }
        let multiple = source.selections.ranges.len() > 1 && source.selections != rich.selections;
        *self.source_roundtrip.borrow_mut() =
            (source.selections != rich.selections).then_some(SourceRoundtrip {
                revision: source.revision,
                source_epoch: source.view_epoch,
                rich_epoch: rich.view_epoch,
                selections: source.selections,
            });
        *self.active.borrow_mut() = Some(next);
        self.invalidate_implicit_table_roundtrip();
        self.rich_mode.set(true);
        self.status.set(if multiple {
            "排版视图使用主选区".into()
        } else {
            String::new()
        });
        Ok(())
    }
    pub fn to_rich(&self) {
        if let Err(e) = self.prepare_and_switch(|| {
            RichOwner::with_images(
                self.rich.clone(),
                self.status,
                self.wiki_images.borrow().clone(),
            )
        }) {
            self.status.set(e);
        }
    }
    pub async fn to_rich_in_background(&self, still_open: impl Fn() -> bool) {
        let result: Result<(), String> = async {
            if self.rich_mode.get() || !still_open() {
                return Ok(());
            }
            if self.busy() {
                return Err("请先完成或取消中文组合，再切换模式".into());
            }
            let snapshot = self.rich.snapshot()?;
            let revision = snapshot.revision;
            let pending = self.rich.pending_break(revision);
            let rope = snapshot.rope;
            let images = self.wiki_images.borrow().clone();
            let expected_images = images.clone();
            let prepared = blocking(move || {
                let manager = manager();
                crate::rich_projection::wiki_images::bind(manager.schema(), images);
                let projection =
                    Projection::parse_for_view(manager.schema(), rope.to_string(), pending)?;
                Ok::<_, String>((manager, projection))
            })
            .await;
            if !still_open() {
                return Ok(());
            }
            let (manager, projection) = prepared.map_err(|e| format!("富文本准备失败：{e}"))??;
            self.prepare_and_switch(|| {
                let current = self.rich.snapshot()?;
                if current.revision != revision
                    || !Arc::ptr_eq(&expected_images, &self.wiki_images.borrow())
                {
                    return Err("切换期间正文已修改，请重试。".into());
                }
                RichOwner::from_projection(
                    self.rich.clone(),
                    self.status,
                    current,
                    manager,
                    projection,
                )
            })
        }
        .await;
        if let Err(error) = result {
            self.status.set(error);
        }
    }
    pub fn to_source(&self) {
        if self.busy() {
            self.status.set("请先完成或取消中文组合，再切换模式".into());
            return;
        }
        if !self.rich_mode.get() {
            return;
        }
        let transferred = (|| {
            let rich = self.rich.snapshot()?;
            let source = self.source.snapshot()?;
            if rich.revision != source.revision {
                return Err("视图版本不一致，已保留正文模式".into());
            }
            let implicit = self.active.borrow().as_ref().and_then(|owner| {
                let state = owner.session.state();
                let position = state.selection().cursor()?.pos;
                let byte = owner
                    .projection
                    .borrow()
                    .implicit_table_boundary(position)?;
                (rich.selections.primary == 0 && rich.selections.ranges == [(byte, byte)])
                    .then_some((position, byte))
            });
            let saved = self.source_roundtrip.borrow();
            let restore = saved.as_ref().filter(|saved| {
                implicit.is_none()
                    && saved.revision == source.revision
                    && saved.source_epoch == source.view_epoch
                    && saved.rich_epoch == rich.view_epoch
                    && saved.selections == source.selections
            });
            let invalidated = saved
                .as_ref()
                .is_some_and(|s| s.selections.ranges.len() > 1)
                && restore.is_none();
            // The Source view still owns its original anchors when the visible
            // selection used only a primary range or a nearby text boundary.
            let selected = if restore.is_none() {
                self.source
                    .select(source.revision, source.view_epoch, rich.selections)?
            } else {
                source
            };
            let hint = implicit.map(|(rich_cell, source_byte)| ImplicitTableRoundtrip {
                revision: selected.revision,
                source_epoch: selected.view_epoch,
                source_byte,
                rich_cell,
            });
            Ok::<_, String>((invalidated, hint))
        })();
        let (invalidated, hint) = match transferred {
            Ok(transfer) => transfer,
            Err(e) => {
                self.status.set(e);
                return;
            }
        };
        self.source.fence();
        self.source.trace_state("mode_source");
        self.source_roundtrip.borrow_mut().take();
        *self.implicit_table_roundtrip.borrow_mut() = hint;
        self.rich_mode.set(false);
        self.status.set(if invalidated {
            "原多选已因正文或光标变化失效，已按当前选区返回纯文本视图".into()
        } else {
            String::new()
        });
    }
    pub fn session(&self) -> EditorSession {
        self.active
            .borrow()
            .as_ref()
            .expect("mode published only after successful preparation")
            .session()
    }
    pub(crate) fn visible_session(&self) -> Option<EditorSession> {
        if !self.rich_mode.get() {
            return None;
        }
        self.active.borrow().as_ref().map(|owner| owner.session())
    }
    pub fn shell_history(&self, undo: bool) -> Result<(), String> {
        if self.busy() {
            return Err("请先完成或取消中文组合，再撤销或重做".into());
        }
        if self.rich_mode.get() {
            let active = self.active.borrow();
            let owner = active.as_ref().ok_or("正文视图尚未准备完成")?;
            owner.history(undo);
            let status = owner.status.get();
            if !status.is_empty() && !owner.native.loading_history_status(&status) {
                return Err(status);
            }
        } else {
            self.source.undo_redo(undo)?;
        }
        Ok(())
    }

    fn selected_link(&self) -> Result<(Rc<RichOwner>, LinkTarget), String> {
        self.rich.track_selection();
        let active = self.active.borrow().as_ref().cloned();
        let owner = active
            .filter(|_| self.rich_mode.get())
            .ok_or("请先切换到富文本")?;
        let state = owner.session.state();
        let cursor = state.selection().cursor().ok_or("请将光标放在链接内")?;
        let target = rich_links::resolved_target(state.doc(), cursor.pos, &|doc, pos, target| {
            owner.link_from_source(doc, pos, target)
        })
        .ok_or("请将光标放在链接内")?;
        Ok((owner, target))
    }

    pub(crate) fn current_link_block_reason(&self) -> Option<String> {
        if self.current_wiki_link().is_some() {
            return None;
        }
        self.selected_link()
            .and_then(|(owner, target)| owner.link_address(&target).map(drop))
            .err()
    }

    pub(crate) fn current_link_hint(&self) -> Option<String> {
        let (owner, target) = self.selected_link().ok()?;
        if owner.native.is_composing() || owner.session.composing() {
            return None;
        }
        owner.link_address(&target).ok()?;
        Some(target.accessible_name())
    }

    pub(crate) fn open_current_link(&self) -> Result<(), String> {
        if let Some((owner, link)) = self.current_wiki_link() {
            return owner
                .request_wiki(link)
                .then_some(())
                .ok_or_else(|| "链接所在的编辑视图已变化，请重试".into());
        }
        let (owner, target) = self.selected_link()?;
        owner.open_link(&target)
    }
    pub fn source_mounted(&self) {
        if self.rich_mode.get_untracked() {
            return;
        }
        self.active.borrow_mut().take();
        self.source_roundtrip.borrow_mut().take();
    }
}

#[cfg(test)]
#[path = "mode_selection_tests.rs"]
mod mode_selection_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::editor::ExternalEditKind;
    use nsh_base::rich_editor::state::TextSelection;
    mod opaque_proof;
    mod tag_lifetime;
    mod terminal_break;
    fn run(f: impl FnOnce()) {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        f();
    }
    fn audit(n: &NativeView) -> String {
        n.inspect(|s, id| {
            let v = s.view(id).unwrap();
            let p = s.snapshot(v.doc).unwrap();
            format!(
                "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                v,
                p.token,
                p.body.to_utf8(),
                p.body.eols(),
                p.body.origins(),
                s.history_depth(v.doc),
                s.dirty(v.doc),
                s.last_fence(v.doc)
            )
        })
    }
    fn bytes(n: &NativeView) -> Vec<u8> {
        n.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().body.to_utf8())
    }
    #[test]
    fn tags_are_source_bound_across_modes_and_do_not_dispatch() {
        run(|| {
            let raw = "# 标题\r\n\r\n😀 #项目、#项目/子项 #𠀀\r\n\r\n\\#项目 &#35;项目 `#项目` [#项目](#here)\n\n~~~\n#代码\n~~~\n";
            let source = NativeView::fixture(raw);
            let before = exact_body(&source);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            for _ in 0..2 {
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                let state = gate.session().state();
                let plugin = state
                    .plugins()
                    .iter()
                    .find(|p| p.key().name() == "texzi.tags")
                    .unwrap();
                let set = plugin.decorations(&state).unwrap();
                let visible: Vec<_> = set
                    .find(None, None)
                    .iter()
                    .map(|d| state.doc().text_between(d.from, d.to, None, None))
                    .collect();
                assert_eq!(visible, ["#项目", "#项目/子项", "#𠀀"]);
                gate.to_source();
                assert!(!gate.rich_mode.get());
                assert_eq!(before, exact_body(&source));
            }
        });
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ExactBodyState {
        bytes: Vec<u8>,
        token: texzi_document::StateToken,
        profile: texzi_document::Profile,
        eols: Vec<texzi_document::Eol>,
        origins: String,
        dirty: bool,
    }
    fn exact_body(n: &NativeView) -> ExactBodyState {
        n.inspect(|store, id| {
            let doc = store.view(id).unwrap().doc;
            let snapshot = store.snapshot(doc).unwrap();
            ExactBodyState {
                bytes: snapshot.body.to_utf8(),
                token: snapshot.token,
                profile: snapshot.body.profile,
                eols: snapshot.body.eols(),
                origins: format!("{:?}", snapshot.body.origins()),
                dirty: store.dirty(doc).unwrap(),
            }
        })
    }
    #[test]
    fn literal_insert_and_each_undo_keep_full_projection_and_source_selection() {
        run(|| {
            let source = NativeView::fixture("正文😀\r\n\r\n下一段🙂\n");
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            let original = exact_body(&source);
            let verify = || {
                let snapshot = owner.native.snapshot().unwrap();
                let state = owner.session.state();
                let full = Projection::parse(state.schema(), snapshot.rope.to_string()).unwrap();
                let projected = owner.projection.borrow();
                assert_eq!(projected.source, full.source);
                assert_eq!(projected.doc, full.doc);
                for pos in 0..=full.doc.content().size() {
                    assert_eq!(projected.source_position(pos), full.source_position(pos));
                }
                let selection = state.selection();
                let head = full.nearest_rich_position(snapshot.selections.ranges[0].1);
                assert_eq!(head, Some(selection.head()));
            };
            for inserted in ["甲", "🙂", "尾"] {
                let end = owner.session.state().doc().child(0).node_size() - 1;
                select(&owner, end);
                type_text(&owner, inserted);
                owner.native.fence();
                verify();
            }
            for expected in ["正文😀甲🙂", "正文😀甲", "正文😀"] {
                owner.history(true);
                assert_eq!(
                    owner.session.state().doc().child(0).text_content(),
                    expected
                );
                verify();
            }
            assert_eq!(exact_body(&source), original);
        });
    }
    #[test]
    fn follower_maps_both_reverse_endpoints_in_a_later_paragraph_through_history() {
        run(|| {
            let source = NativeView::fixture("word\n\nnext");
            let active = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            let follower =
                RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            active.activate().unwrap();
            follower.activate().unwrap();
            select(&active, 3);
            let state = follower.session.state();
            let mut selection = state.tr();
            selection.set_selection(TextSelection::create(state.doc(), 10, Some(8)));
            follower.session.dispatch(selection).unwrap();

            let verify = |text: &str, anchor: usize, head: usize| {
                assert_eq!(bytes(&source), text.as_bytes());
                let view = follower.native.snapshot().unwrap();
                assert_eq!(view.selections.ranges, [(anchor, head)]);
                let state = follower.session.state();
                let full = Projection::parse(state.schema(), text.to_owned()).unwrap();
                assert_eq!(state.doc(), &full.doc);
                let selection = state.selection();
                assert_eq!(
                    (selection.anchor(), selection.head()),
                    (anchor + 1, head + 1)
                );
                let p = follower.projection.borrow();
                for (pos, byte) in [(selection.anchor(), anchor), (selection.head(), head)] {
                    assert_eq!(p.source_position(pos), Some(byte));
                    assert_eq!(p.rich_position(byte), full.rich_position(byte));
                    assert_eq!(full.rich_position(byte), Some(pos));
                }
            };
            verify("word\n\nnext", 9, 7);
            let mut tr = active.session.state().tr();
            tr.insert_text("X", None, None);
            tr.set_origin(TransactionOrigin::Input);
            active.session.dispatch(tr).unwrap();
            verify("woXrd\n\nnext", 10, 8);
            active.history(true);
            verify("word\n\nnext", 9, 7);
            active.history(false);
            verify("woXrd\n\nnext", 10, 8);
        });
    }

    #[test]
    fn word_receipt_uses_the_committed_offset_only_for_siblings_of_this_store() {
        run(|| {
            let source = NativeView::fixture("aaaa");
            let active = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            active.activate().unwrap();
            let other = NativeView::fixture("aaaa");
            let _other_origin = other.sibling().unwrap();
            let foreign = other.sibling().unwrap();
            let left = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            let right = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            left.activate().unwrap();
            right.activate().unwrap();
            select(&left, 2);
            select(&right, 4);
            select(&active, 3);
            let before = source.snapshot().unwrap().revision;
            let mut tr = active.session.state().tr();
            tr.insert_text("a", None, None);
            tr.set_origin(TransactionOrigin::Input);
            batch(|| active.session.dispatch(tr).unwrap());
            let after = source.snapshot().unwrap();
            assert_eq!(after.revision, before + 1);
            assert_eq!(bytes(&source), b"aaaaa");
            for (owner, pos) in [(&left, 2), (&right, 5)] {
                assert_eq!(
                    owner.native.following_offset(before, after.revision),
                    Some(2)
                );
                assert_eq!(
                    owner.native.following_offset(before, after.revision + 1),
                    None
                );
                let state = owner.session.state();
                assert_eq!(state.doc().text_content(), "aaaaa");
                assert_eq!(state.selection().head(), pos);
                assert_eq!(
                    owner.native.snapshot().unwrap().selections.ranges,
                    [(pos - 1, pos - 1)]
                );
            }
            assert_eq!(active.native.following_offset(before, after.revision), None);
            assert_eq!(foreign.following_offset(before, after.revision), None);
            assert_eq!(
                source.inspect(|s, id| s.history_depth(s.view(id).unwrap().doc).unwrap()),
                (1, 0)
            );
            let serial = active.native.change_serial();
            source.notify();
            assert_eq!(left.native.following_offset(before, after.revision), None);
            // Simulate the end of a superseded publish after a nested notification.
            active
                .native
                .publish_rich_change(serial, &active.native.snapshot().unwrap(), Some(2));
            assert_eq!(right.native.following_offset(before, after.revision), None);
            active.history(true);
            assert_eq!(bytes(&source), b"aaaa");
            assert_eq!(left.session.state().doc().text_content(), "aaaa");
            assert_eq!(right.session.state().doc().text_content(), "aaaa");
        });
    }

    #[test]
    fn deferred_follower_reconciles_missed_revisions_and_source_edits() {
        run(|| {
            let source = NativeView::fixture("word");
            let active = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            let follower =
                RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            active.activate().unwrap();
            follower.activate().unwrap();
            select(&active, 3);
            let before = source.snapshot().unwrap().revision;
            follower.native.set_composing(true);
            for text in ["X", "Y"] {
                let mut tr = active.session.state().tr();
                tr.insert_text(text, None, None);
                tr.set_origin(TransactionOrigin::Input);
                active.session.dispatch(tr).unwrap();
            }
            let after = source.snapshot().unwrap();
            assert_eq!(after.revision, before + 2);
            assert_eq!(
                follower.native.following_offset(before, after.revision),
                None
            );
            assert_eq!(follower.session.state().doc().text_content(), "word");
            follower.native.set_composing(false);
            assert_eq!(follower.session.state().doc().text_content(), "woXYrd");
            let update = source
                .edit(
                    after.revision,
                    after.view_epoch,
                    vec![(2..2, "X".into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(3, 3)],
                    },
                    ExternalEditKind::Typing,
                )
                .unwrap();
            source.notify();
            assert_eq!(
                follower
                    .native
                    .following_offset(after.revision, update.snapshot.revision),
                None
            );
            assert_eq!(follower.session.state().doc().text_content(), "woXXYrd");
        });
    }

    #[test]
    fn external_source_view_updates_live_rich_projection_without_a_second_history() {
        run(|| {
            let source = NativeView::fixture("apple\r\n\n<custom>keep</custom>\n");
            let other = source.sibling_source().unwrap();
            let rich = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            rich.activate().unwrap();
            let before = other.snapshot().unwrap();
            batch(|| {
                other
                    .edit(
                        before.revision,
                        before.view_epoch,
                        vec![(0..5, "pear".into())],
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(4, 4)],
                        },
                        ExternalEditKind::Other,
                    )
                    .unwrap();
                other.notify();
            });
            assert_eq!(
                rich.session.state().doc().text_content(),
                "pear<custom>keep</custom>"
            );
            assert_eq!(rich.revision.get(), source.snapshot().unwrap().revision);
            assert_eq!(bytes(&source), b"pear\r\n\n<custom>keep</custom>\n");
            assert_eq!(
                source.inspect(|s, id| s.history_depth(s.view(id).unwrap().doc).unwrap()),
                (1, 0)
            );
            other.undo_redo(true).unwrap();
            assert_eq!(bytes(&source), b"apple\r\n\n<custom>keep</custom>\n");
            assert_eq!(rich.revision.get(), source.snapshot().unwrap().revision);
        });
    }
    #[test]
    fn rich_find_uses_visible_text_without_mode_edits_or_url_matches() {
        run(|| {
            let raw =
                "\u{feff}**apple**\r\n\r\npear\n\n[label](https://example.invalid/hidden)\r\n";
            let source = NativeView::fixture(raw);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            let before = source.inspect(|store, id| {
                let doc = store.view(id).unwrap().doc;
                (
                    store.snapshot(doc).unwrap().token,
                    store.history_depth(doc).unwrap(),
                    store.dirty(doc).unwrap(),
                )
            });
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            assert_eq!(
                crate::app_shell::find_panel::fixtures::find_rich(&gate, &source, "apple\npear")
                    .unwrap(),
                (1, 1)
            );
            assert_eq!(
                crate::app_shell::find_panel::fixtures::find_rich(
                    &gate,
                    &source,
                    "example.invalid"
                )
                .unwrap(),
                (0, 0)
            );
            assert_eq!(
                crate::app_shell::find_panel::fixtures::find_rich(&gate, &source, "label").unwrap(),
                (1, 1)
            );
            assert!(gate.rich_mode.get());
            assert_eq!(bytes(&source), raw.as_bytes());
            assert_eq!(
                before,
                source.inspect(|store, id| {
                    let doc = store.view(id).unwrap().doc;
                    (
                        store.snapshot(doc).unwrap().token,
                        store.history_depth(doc).unwrap(),
                        store.dirty(doc).unwrap(),
                    )
                })
            );
        });
    }
    #[test]
    fn known_structure_text_edits_preserve_original_syntax_eols_and_neighbor() {
        run(|| {
            for raw in [
                "+ apple\r\n+ pear\n\n<custom>keep</custom>\r\n",
                "7) apple\r\n8) pear\n\n<custom>keep</custom>\r\n",
                "- [ ] apple\r\n- [x] pear\n\n<custom>keep</custom>\r\n",
                "| headA | headB |\r\n| :--- | ---: |\n| apple | pear |\r\n\r\n<custom>keep</custom>\n",
                "~~~ rust\r\napple\npear\r\n~~~\n\n<custom>keep</custom>\r\n",
                "[apple](<https://example.invalid/path> \"keep title\")\r\n\r\n<custom>keep</custom>\n",
                "apple\r\n=====\n\n<custom>keep</custom>\r\n",
            ] {
                let source = NativeView::fixture(raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                let pos = owner
                    .projection
                    .borrow()
                    .rich_position(
                        source
                            .snapshot()
                            .unwrap()
                            .rope
                            .to_string()
                            .find("apple")
                            .unwrap(),
                    )
                    .unwrap();
                select(&owner, pos);
                let mut tr = owner.session.state().tr();
                tr.insert_text("A", Some(pos), Some(pos + 1));
                owner.session.dispatch(tr).unwrap();
                assert!(
                    owner.status.get().is_empty(),
                    "fixture {raw:?}: {}",
                    owner.status.get()
                );
                assert_eq!(bytes(&source), raw.replacen("apple", "Apple", 1).as_bytes());
                owner.history(true);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), raw.as_bytes());
                owner.history(false);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), raw.replacen("apple", "Apple", 1).as_bytes());
            }
        });
    }
    #[test]
    fn code_newline_uses_step_range_preserving_existing_mixed_eol_identity() {
        run(|| {
            let raw = "~~~ rust\r\nalpha\nbeta\r\n~~~\r\n\r\n<custom>keep</custom>\r\n";
            let source = NativeView::fixture(raw);
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            let at = source
                .snapshot()
                .unwrap()
                .rope
                .to_string()
                .find("alpha")
                .unwrap()
                + 5;
            let pos = owner.projection.borrow().rich_position(at).unwrap();
            select(&owner, pos);
            let mut tr = owner.session.state().tr();
            tr.insert_text("\n", Some(pos), Some(pos));
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            let expected = raw.replacen("alpha", "alpha\r\n", 1);
            assert_eq!(bytes(&source), expected.as_bytes());
            source.inspect(|s, id| {
                let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                let kept: usize = p
                    .body
                    .origins()
                    .into_iter()
                    .filter_map(|(_, o)| {
                        o.map(|o| {
                            assert_eq!(o.source.as_ref(), raw);
                            o.raw.len()
                        })
                    })
                    .sum();
                assert_eq!(kept, raw.len());
            });
            owner.history(true);
            assert_eq!(bytes(&source), raw.as_bytes());
            owner.history(false);
            assert_eq!(bytes(&source), expected.as_bytes());
        });
    }
    #[test]
    fn two_step_table_leaf_edit_keeps_alignment_padding_and_original_origins() {
        run(|| {
            let raw = "| H1  | H2 |\r\n| :------ | ---: |\n| apple   | pear |\r\n\r\n<custom>keep</custom>\n";
            let source = NativeView::fixture(raw);
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            let at = source
                .snapshot()
                .unwrap()
                .rope
                .to_string()
                .find("apple")
                .unwrap();
            let pos = owner.projection.borrow().rich_position(at).unwrap();
            select(&owner, pos);
            let mut tr = owner.session.state().tr();
            tr.delete(pos, pos + 1).unwrap();
            tr.insert_text("A", Some(pos), Some(pos));
            assert_eq!(tr.steps.len(), 2);
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), raw.replacen("apple", "Apple", 1).as_bytes());
            source.inspect(|s, id| {
                let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                let kept: usize = p
                    .body
                    .origins()
                    .into_iter()
                    .filter_map(|(_, o)| o.map(|o| o.raw.len()))
                    .sum();
                assert_eq!(kept, raw.len() - 1);
            });
            owner.history(true);
            assert_eq!(bytes(&source), raw.as_bytes());
            owner.history(false);
            assert_eq!(bytes(&source), raw.replacen("apple", "Apple", 1).as_bytes());
        });
    }
    #[test]
    fn table_last_cell_tab_adds_empty_row_through_installed_keymap() {
        run(|| {
            // Read-only reconstruction of round-table-01/trace.jsonl, driven
            // by its driver.ps1: the existing cell edit/redo precedes End+Tab.
            let raw = "| name | value |\n| --- | --- |\n| apple乙 | 10 |";
            assert_table_tab_source_roundtrip(
                raw,
                &format!("{raw}\n|  |  |"),
                &format!("{raw}\n| 甲 |  |"),
            );
        });
    }
    #[test]
    fn table_tab_empty_cells_accept_text_and_preserve_source_history_eols_and_origins() {
        run(|| {
            for eol in ["\n", "\r\n"] {
                let raw = format!("| name | value |{eol}| --- | --- |{eol}| apple乙 | 10 |{eol}");
                let after_tab = format!("{raw}|  |  |{eol}");
                let after_text = format!("{raw}| 甲 |  |{eol}");
                assert_table_tab_source_roundtrip(&raw, &after_tab, &after_text);
            }
            // CRLF dominates, while the last original row's LF must retain
            // its identity before the inserted row. Delimiter widths, cell
            // padding and the opaque neighbor are original bytes throughout.
            let raw = "| name   | value |\r\n| -------- | ----- |\r\n| apple乙  | 10 |\n\r\n<custom>keep</custom>\n";
            let after_tab = "| name   | value |\r\n| -------- | ----- |\r\n| apple乙  | 10 |\n|  |  |\r\n\r\n<custom>keep</custom>\n";
            let after_text = "| name   | value |\r\n| -------- | ----- |\r\n| apple乙  | 10 |\n| 甲 |  |\r\n\r\n<custom>keep</custom>\n";
            assert_table_tab_source_roundtrip(raw, after_tab, after_text);
        });
    }
    fn assert_table_tab_source_roundtrip(raw: &str, after_tab: &str, after_text: &str) {
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
        owner.activate().unwrap();
        let identity = || {
            source.inspect(|store, id| {
                let snapshot = store.snapshot(store.view(id).unwrap().doc).unwrap();
                (
                    snapshot.token,
                    snapshot.body.eols(),
                    format!("{:?}", snapshot.body.origins()),
                )
            })
        };
        let original_identity = identity();
        let normalized = source.snapshot().unwrap().rope.to_string();
        let end = owner
            .projection
            .borrow()
            .rich_position(normalized.find("10").unwrap() + 2)
            .unwrap();
        select(&owner, end);
        key(&owner, "Tab");
        assert_eq!(bytes(&source), after_tab.as_bytes(), "fixture {raw:?}");
        assert_eq!(bytes(&rich), after_tab.as_bytes());
        let tab_identity = identity();
        let state = owner.session.state();
        let table = state.doc().child(0);
        assert_eq!(table.ty().name(), "table");
        assert_eq!(table.child_count(), 3);
        let row = table.child(2);
        assert_eq!(row.child_count(), 2);
        for column in 0..2 {
            let cell = row.child(column);
            assert_eq!(cell.ty().name(), "tableCell");
            assert_eq!(cell.child_count(), 1);
            assert_eq!(cell.child(0).ty().name(), "paragraph");
            assert_eq!(cell.child(0).content().size(), 0);
        }
        let mut empty_cells = Vec::new();
        state.doc().descendants(&mut |node, pos, parent, _| {
            if node.ty().name() == "paragraph"
                && node.content().size() == 0
                && parent.is_some_and(|parent| parent.ty().name() == "tableCell")
            {
                empty_cells.push(pos + 1);
            }
            true
        });
        assert_eq!(empty_cells.len(), 2);
        let row_start = source
            .snapshot()
            .unwrap()
            .rope
            .to_string()
            .find("|  |  |")
            .unwrap();
        {
            let projection = owner.projection.borrow();
            for (rich_pos, source_pos) in empty_cells.iter().zip([row_start + 2, row_start + 5]) {
                assert_eq!(projection.source_position(*rich_pos), Some(source_pos));
                assert_eq!(projection.rich_position(source_pos), Some(*rich_pos));
            }
        }
        assert_eq!(state.selection().anchor(), empty_cells[0]);
        assert_eq!(state.selection().head(), empty_cells[0]);
        assert_eq!(
            rich.snapshot().unwrap().selections.ranges,
            vec![(row_start + 2, row_start + 2)]
        );
        // Move across both empty cells through the same installed Tab binding,
        // then return to the first cell without creating another history edit.
        key(&owner, "Tab");
        assert_eq!(owner.session.state().selection().anchor(), empty_cells[1]);
        assert_eq!(
            rich.snapshot().unwrap().selections.ranges,
            vec![(row_start + 5, row_start + 5)]
        );
        select(&owner, empty_cells[0]);
        let mut tr = owner.session.state().tr();
        tr.insert_text("甲", None, None);
        owner.session.dispatch(tr).unwrap();
        assert!(owner.status.get().is_empty(), "{}", owner.status.get());
        assert_eq!(bytes(&source), after_text.as_bytes());
        assert_eq!(bytes(&rich), after_text.as_bytes());
        let text_identity = identity();
        source.inspect(|store, id| {
            let snapshot = store.snapshot(store.view(id).unwrap().doc).unwrap();
            let mut kept_original = Vec::new();
            for (_, origin) in snapshot.body.origins() {
                if let Some(origin) = origin {
                    assert_eq!(origin.source.as_ref(), raw);
                    kept_original.extend_from_slice(&origin.source.as_bytes()[origin.raw]);
                }
            }
            assert_eq!(kept_original, raw.as_bytes());
            assert_eq!(store.history_depth(snapshot.doc).unwrap(), (2, 0));
            assert_eq!(
                snapshot.doc,
                rich.inspect(|other, id| other.view(id).unwrap().doc)
            );
        });
        assert!(
            nsh_base::rich_editor::extensions::history::history_state(&owner.session.state())
                .is_none()
        );
        let final_doc = owner.session.state().doc().clone();
        // Undo/redo through the Source view alone: the rich sibling sees the
        // same Store body, EOL provenance, token and two-entry history.
        for (undo, expected, expected_identity, depth) in [
            (true, after_tab, &tab_identity, (1, 1)),
            (true, raw, &original_identity, (0, 2)),
            (false, after_tab, &tab_identity, (1, 1)),
            (false, after_text, &text_identity, (2, 0)),
        ] {
            let snapshot = source.snapshot().unwrap();
            source
                .history(snapshot.revision, snapshot.view_epoch, undo)
                .unwrap();
            assert_eq!(bytes(&source), expected.as_bytes());
            assert_eq!(bytes(&rich), expected.as_bytes());
            assert_eq!(&identity(), expected_identity);
            source.inspect(|store, id| {
                assert_eq!(
                    store.history_depth(store.view(id).unwrap().doc).unwrap(),
                    depth
                );
            });
        }
        let reopened = RichOwner::new(rich, signal(String::new())).unwrap();
        reopened.activate().unwrap();
        // A reopened editor owns a fresh Schema/NodeType identity. Compare
        // complete serialized node types, attrs, marks and content instead.
        assert_eq!(
            reopened.session.state().doc().to_json(),
            final_doc.to_json()
        );
    }
    #[test]
    fn empty_container_input_escapes_locally_without_binding_another_code_leaf() {
        run(|| {
            for raw in [
                "| name   | value |\r\n| -------- | ----- |\r\n| `*a*` | 10 |\r\n|  |  |\r\n",
                "+ `*a*`\r\n+ \r\n",
            ] {
                let source = NativeView::fixture(raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                let normalized = source.snapshot().unwrap().rope.to_string();
                let at = if raw.starts_with('|') {
                    normalized.find("|  |  |").unwrap() + 2
                } else {
                    normalized.rfind("+ ").unwrap() + 2
                };
                let rich_pos = owner.projection.borrow().rich_position(at).unwrap();
                select(&owner, rich_pos);
                let mut tr = owner.session.state().tr();
                tr.insert_text("*a*", None, None);
                owner.session.dispatch(tr).unwrap();
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                let expected = if raw.starts_with('|') {
                    raw.replace("|  |  |", "| \\*a\\* |  |")
                } else {
                    raw.replacen("+ \r\n", "+ \\*a\\*\r\n", 1)
                };
                assert_eq!(bytes(&source), expected.as_bytes());
                assert_eq!(
                    owner
                        .session
                        .state()
                        .doc()
                        .text_content()
                        .matches("*a*")
                        .count(),
                    2
                );
                owner.history(true);
                assert!(owner.status.get().is_empty());
                assert_eq!(bytes(&source), raw.as_bytes());
            }
        });
    }
    #[test]
    fn adjacent_empty_fence_first_text_is_one_source_history_entry() {
        run(|| {
            // round-empty-code-01: two Source lines, no blank code-body line
            // and no final EOL; the failed Rich input must have its own undo.
            assert_empty_fence_input_source_roundtrip("~~~rust\r\n~~~", "~~~rust\r\n戊\r\n~~~");
        });
    }
    #[test]
    fn empty_fence_input_preserves_marker_eol_blank_body_and_terminal_eol_controls() {
        run(|| {
            for eol in ["\n", "\r\n"] {
                for fence in ["~~~", "```"] {
                    for body_separator in ["", eol] {
                        for ending in ["", eol] {
                            let raw = format!("{fence}rust{eol}{body_separator}{fence}{ending}");
                            let expected = format!("{fence}rust{eol}戊{eol}{fence}{ending}");
                            assert_empty_fence_input_source_roundtrip(&raw, &expected);
                        }
                    }
                }
            }
        });
    }
    fn assert_empty_fence_input_source_roundtrip(raw: &str, expected: &str) {
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
        owner.activate().unwrap();
        select(&owner, 1);
        let state = owner.session.state();
        assert_eq!(state.doc().child_count(), 1, "fixture {raw:?}");
        assert_eq!(state.doc().child(0).ty().name(), "codeBlock");
        assert_eq!(state.doc().child(0).text_content(), "");
        assert_eq!(state.selection().anchor(), 1);
        assert_eq!(state.selection().head(), 1);
        let body_at = source
            .snapshot()
            .unwrap()
            .rope
            .to_string()
            .find('\n')
            .unwrap()
            + 1;
        assert_eq!(owner.projection.borrow().source_position(1), Some(body_at));
        assert_eq!(
            rich.snapshot().unwrap().selections.ranges,
            vec![(body_at, body_at)]
        );
        // Start with an imported fixture, not Source typing history: one undo
        // below can only remove this first Rich input, never the old fences.
        assert_eq!(source.can_history(), (false, false));
        let identity = || {
            source.inspect(|store, id| {
                let snapshot = store.snapshot(store.view(id).unwrap().doc).unwrap();
                let origins = snapshot
                    .body
                    .origins()
                    .into_iter()
                    .map(|(range, origin)| {
                        (range, origin.map(|o| (o.source, o.raw, o.logical_len)))
                    })
                    .collect::<Vec<_>>();
                (snapshot.token, snapshot.body.eols(), origins)
            })
        };
        let original_identity = identity();
        let original_revision = source.snapshot().unwrap().revision;
        let mut tr = state.tr();
        // Match the native Text input transaction rather than an API-origin
        // edit, so the real Owner submits a single Typing edit to the Store.
        tr.insert_text("戊", None, None);
        tr.set_origin(TransactionOrigin::Input);
        tr.scroll_into_view();
        owner.session.dispatch(tr).unwrap();
        assert!(
            owner.status.get().is_empty(),
            "fixture {raw:?}: {}",
            owner.status.get()
        );
        assert_eq!(bytes(&source), expected.as_bytes(), "fixture {raw:?}");
        assert_eq!(bytes(&rich), expected.as_bytes());
        assert_eq!(source.snapshot().unwrap().revision, original_revision + 1);
        assert_eq!(owner.session.state().doc().child(0).text_content(), "戊");
        assert_eq!(owner.session.state().selection().anchor(), 2);
        assert_eq!(owner.session.state().selection().head(), 2);
        assert_eq!(
            rich.snapshot().unwrap().selections.ranges,
            vec![(body_at + "戊".len(), body_at + "戊".len())]
        );
        let text_identity = identity();
        assert_ne!(text_identity.0, original_identity.0);
        source.inspect(|store, id| {
            let snapshot = store.snapshot(store.view(id).unwrap().doc).unwrap();
            assert_eq!(store.history_depth(snapshot.doc).unwrap(), (1, 0));
            let mut kept_original = Vec::new();
            for (_, origin) in snapshot.body.origins() {
                if let Some(origin) = origin {
                    assert_eq!(origin.source.as_ref(), raw);
                    kept_original.extend_from_slice(&origin.source.as_bytes()[origin.raw]);
                }
            }
            assert_eq!(kept_original, raw.as_bytes());
        });
        assert!(
            nsh_base::rich_editor::extensions::history::history_state(&owner.session.state())
                .is_none()
        );
        let final_doc = owner.session.state().doc().to_json();
        // Source alone drives the same Store history; token, exact EOL vector
        // and every origin range must return with the corresponding bytes.
        for (undo, expected_bytes, expected_identity, depth) in [
            (true, raw, &original_identity, (0, 1)),
            (false, expected, &text_identity, (1, 0)),
        ] {
            let snapshot = source.snapshot().unwrap();
            source
                .history(snapshot.revision, snapshot.view_epoch, undo)
                .unwrap();
            assert_eq!(bytes(&source), expected_bytes.as_bytes());
            assert_eq!(bytes(&rich), expected_bytes.as_bytes());
            assert_eq!(&identity(), expected_identity);
            source.inspect(|store, id| {
                assert_eq!(
                    store.history_depth(store.view(id).unwrap().doc).unwrap(),
                    depth
                );
            });
        }
        let reopened = RichOwner::new(rich, signal(String::new())).unwrap();
        reopened.activate().unwrap();
        assert_eq!(reopened.session.state().doc().to_json(), final_doc);
    }
    #[test]
    fn empty_fenced_code_and_language_duplicate_map_to_body_not_fence() {
        run(|| {
            for raw in ["```\r\n\r\n```\r\n", "~~~ rust\r\nrust\r\n~~~\r\n"] {
                let source = NativeView::fixture(raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                select(&owner, 1);
                let mut tr = owner.session.state().tr();
                tr.insert_text("甲", None, None);
                owner.session.dispatch(tr).unwrap();
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                let at = raw.find('\n').unwrap() + 1;
                let mut expected = raw.to_owned();
                expected.insert_str(at, "甲");
                assert_eq!(bytes(&source), expected.as_bytes());
                owner.history(true);
                assert_eq!(bytes(&source), raw.as_bytes());
                owner.history(false);
                assert_eq!(bytes(&source), expected.as_bytes());
            }
        });
    }
    #[test]
    fn identical_text_replacement_is_zero_body_transaction() {
        run(|| {
            let source = NativeView::fixture("abc");
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            let before = source.inspect(|s, id| {
                let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                (
                    p.revision,
                    p.token,
                    s.history_depth(p.doc).unwrap(),
                    s.dirty(p.doc).unwrap(),
                )
            });
            let mut tr = owner.session.state().tr();
            tr.insert_text("a", Some(1), Some(2));
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(
                before,
                source.inspect(|s, id| {
                    let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                    (
                        p.revision,
                        p.token,
                        s.history_depth(p.doc).unwrap(),
                        s.dirty(p.doc).unwrap(),
                    )
                })
            );
        });
    }
    #[test]
    fn task_checkbox_changes_only_marker_and_undo_preserves_other_task_style() {
        run(|| {
            let raw = "+ [ ] apple\r\n+ [X] pear\n\n<custom>keep</custom>\r\n";
            let source = NativeView::fixture(raw);
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            let state = owner.session.state();
            let mut at = None;
            state.doc().descendants(&mut |n, p, _, _| {
                if at.is_none() && n.ty().name() == "taskItem" {
                    at = Some(p);
                }
                true
            });
            let mut tr = state.tr();
            tr.set_node_attribute(at.unwrap(), "checked", serde_json::json!(true))
                .unwrap();
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), raw.replacen("[ ]", "[x]", 1).as_bytes());
            owner.history(true);
            assert_eq!(bytes(&source), raw.as_bytes());
            owner.history(false);
            assert_eq!(bytes(&source), raw.replacen("[ ]", "[x]", 1).as_bytes());
        });
    }
    #[test]
    fn uncheck_task_prefix_does_not_match_lowercase_marker_in_body() {
        run(|| {
            for marker in ["X", "x"] {
                let raw = format!("+ [{marker}] apple [x]\r\n");
                let source = NativeView::fixture(&raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                let state = owner.session.state();
                let mut at = None;
                state.doc().descendants(&mut |n, p, _, _| {
                    if at.is_none() && n.ty().name() == "taskItem" {
                        at = Some(p);
                    }
                    true
                });
                let mut tr = state.tr();
                tr.set_node_attribute(at.unwrap(), "checked", serde_json::json!(false))
                    .unwrap();
                owner.session.dispatch(tr).unwrap();
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                let expected = "+ [ ] apple [x]\r\n";
                assert_eq!(bytes(&source), expected.as_bytes());
                owner.history(true);
                assert_eq!(bytes(&source), raw.as_bytes());
                owner.history(false);
                assert_eq!(bytes(&source), expected.as_bytes());
                let before = source.inspect(|s, id| {
                    let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                    (p.revision, p.token, s.history_depth(p.doc).unwrap())
                });
                let mut tr = owner.session.state().tr();
                tr.set_node_attribute(at.unwrap(), "checked", serde_json::json!(false))
                    .unwrap();
                owner.session.dispatch(tr).unwrap();
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(
                    before,
                    source.inspect(|s, id| {
                        let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                        (p.revision, p.token, s.history_depth(p.doc).unwrap())
                    })
                );
            }
        });
    }
    fn select(owner: &RichOwner, pos: usize) {
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), pos, None));
        owner.session.dispatch(tr).unwrap();
        assert!(owner.status.get().is_empty(), "{}", owner.status.get());
    }
    fn key(owner: &RichOwner, name: &str) {
        let state = owner.session.state();
        let event = nsh_base::rich_editor::state::KeyEvent::new(name);
        let handled = state.plugins().iter().any(|plugin| {
            plugin.handle_key_down(&state, &event, &mut |tr| {
                owner.session.dispatch(tr).unwrap();
            })
        });
        assert!(handled, "installed keymap did not handle {name}");
        assert!(
            owner.status.get().is_empty(),
            "{name}: {}",
            owner.status.get()
        );
    }
    fn split(owner: &RichOwner) {
        let state = owner.session.state();
        let mut dispatch = |tr| owner.session.dispatch(tr).unwrap();
        assert!(nsh_base::rich_editor::commands::split_block(
            &state,
            Some(&mut dispatch)
        ));
        assert!(owner.status.get().is_empty(), "{}", owner.status.get());
    }
    #[test]
    fn list_item_enter_at_end_accepts_text_and_source_undo_redo_with_terminal_eol() {
        run(|| {
            for eol in ["\n", "\r\n", ""] {
                let raw = format!("+ apple甲{eol}");
                // With no existing EOL, Store inserts CRLF but must not add a
                // terminal EOL that the original document did not contain.
                let separator = if eol.is_empty() { "\r\n" } else { eol };
                let after_enter = format!("+ apple甲{separator}+ {eol}");
                let after_text = format!("+ apple甲{separator}+ 乙{eol}");
                let source = NativeView::fixture(&raw);
                let rich = source.sibling().unwrap();
                let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                let end = owner
                    .projection
                    .borrow()
                    .rich_position("+ apple甲".len())
                    .unwrap();
                select(&owner, end);
                let original_token =
                    source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().token);
                let state = owner.session.state();
                // Use the exact command installed by NSH's listItem extension.
                let (_, enter) =
                    nsh_base::rich_editor::extensions::kit::list_item_keys(state.schema())
                        .into_iter()
                        .find(|(key, _)| key == "Enter")
                        .expect("listItem must bind Enter");
                let mut dispatch = |tr| owner.session.dispatch(tr).unwrap();
                assert!(enter(&state, Some(&mut dispatch)));
                assert!(
                    owner.status.get().is_empty(),
                    "Enter with {eol:?}: {}",
                    owner.status.get()
                );
                assert_eq!(bytes(&source), after_enter.as_bytes());
                let state = owner.session.state();
                let list = state.doc().child(0);
                assert_eq!(list.ty().name(), "bulletList");
                assert_eq!(list.child_count(), 2);
                assert_eq!(list.child(1).ty().name(), "listItem");
                assert_eq!(list.child(1).child(0).ty().name(), "paragraph");
                assert_eq!(list.child(1).child(0).content().size(), 0);
                let caret = "+ apple甲\n+ ".len();
                let projection = owner.projection.borrow();
                assert_eq!(
                    projection.source_position(state.selection().anchor()),
                    Some(caret)
                );
                assert_eq!(
                    projection.rich_position(caret),
                    Some(state.selection().anchor())
                );
                drop(projection);
                assert_eq!(
                    rich.snapshot().unwrap().selections.ranges,
                    vec![(caret, caret)]
                );
                let mut tr = state.tr();
                tr.insert_text("乙", None, None);
                owner.session.dispatch(tr).unwrap();
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), after_text.as_bytes());
                assert_eq!(bytes(&rich), after_text.as_bytes());
                assert!(
                    nsh_base::rich_editor::extensions::history::history_state(
                        &owner.session.state()
                    )
                    .is_none()
                );
                source.inspect(|s, id| {
                    assert_eq!(s.history_depth(s.view(id).unwrap().doc).unwrap(), (2, 0));
                });
                // Source history owns both edits; no rich-only undo stack exists.
                for (undo, expected) in [
                    (true, after_enter.as_str()),
                    (true, raw.as_str()),
                    (false, after_enter.as_str()),
                    (false, after_text.as_str()),
                ] {
                    let snapshot = source.snapshot().unwrap();
                    source
                        .history(snapshot.revision, snapshot.view_epoch, undo)
                        .unwrap();
                    assert_eq!(bytes(&source), expected.as_bytes());
                    assert_eq!(bytes(&rich), expected.as_bytes());
                    if undo && expected == raw {
                        source.inspect(|s, id| {
                            assert_eq!(
                                s.snapshot(s.view(id).unwrap().doc).unwrap().token,
                                original_token
                            );
                        });
                    }
                }
                source.inspect(|s, id| {
                    assert_eq!(s.history_depth(s.view(id).unwrap().doc).unwrap(), (2, 0));
                });
            }
        });
    }
    #[test]
    fn list_item_split_preserves_bullets_mixed_eols_origins_and_opaque_neighbor() {
        run(|| {
            for bullet in ["+", "-", "*"] {
                let raw = format!("{bullet} apple甲\r\n{bullet} pear\n\n<custom>keep</custom>\r\n");
                let expected = raw.replacen("apple", &format!("apple\r\n{bullet} "), 1);
                let source = NativeView::fixture(&raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                let at = owner
                    .projection
                    .borrow()
                    .rich_position(format!("{bullet} apple").len())
                    .unwrap();
                select(&owner, at);
                let state = owner.session.state();
                let (_, enter) =
                    nsh_base::rich_editor::extensions::kit::list_item_keys(state.schema())
                        .into_iter()
                        .find(|(key, _)| key == "Enter")
                        .unwrap();
                let mut dispatch = |tr| owner.session.dispatch(tr).unwrap();
                assert!(enter(&state, Some(&mut dispatch)));
                assert!(
                    owner.status.get().is_empty(),
                    "{bullet}: {}",
                    owner.status.get()
                );
                assert_eq!(bytes(&source), expected.as_bytes());
                source.inspect(|s, id| {
                    let snapshot = s.snapshot(s.view(id).unwrap().doc).unwrap();
                    let mut original_bytes = 0;
                    let mut inserted = 0;
                    for (logical, origin) in snapshot.body.origins() {
                        match origin {
                            Some(origin) => {
                                assert_eq!(origin.source.as_ref(), raw);
                                original_bytes += origin.raw.len();
                            }
                            None => inserted += logical.len(),
                        }
                    }
                    assert_eq!(original_bytes, raw.len());
                    assert_eq!(inserted, 3);
                    assert_eq!(s.history_depth(snapshot.doc).unwrap(), (1, 0));
                });
                owner.history(true);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), raw.as_bytes());
                owner.history(false);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), expected.as_bytes());
            }
        });
    }
    #[test]
    fn marker_only_bullet_does_not_gain_lossy_text_mapping() {
        run(|| {
            for raw in ["+", "-", "*"] {
                let source = NativeView::fixture(raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                // The old marker-only case has no source text insertion point.
                // Whether activation rejects or succeeds, typing must not rewrite its marker.
                let _activation = owner.activate();
                let before = audit(&source);
                let old = owner.session.state();
                let mut tr = old.tr();
                tr.insert_text("甲", None, None);
                owner.session.dispatch(tr).unwrap();
                assert_eq!(bytes(&source), raw.as_bytes(), "marker-only {raw}");
                assert!(!owner.status.get().is_empty());
                assert_eq!(audit(&source), before);
                assert_eq!(owner.session.state().doc(), old.doc());
            }
        });
    }
    #[test]
    fn paragraph_enter_start_middle_end_and_empty_roundtrip_through_owner() {
        run(|| {
            for (raw, pos, expected) in [
                ("abc", 1, "\n\nabc"),
                ("abc", 2, "a\n\nbc"),
                ("abc", 4, "abc\n\n"),
                ("", 1, "\n\n"),
                ("甲😀乙", 4, "甲😀\n\n乙"),
            ] {
                let source = NativeView::fixture(raw);
                // Newly inserted separators use Store's existing EOL policy;
                // a document without any EOL defaults to Windows CRLF.
                let expected = if raw.contains('\n') {
                    expected.to_owned()
                } else {
                    expected.replace('\n', "\r\n")
                };
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                select(&owner, pos);
                split(&owner);
                assert_eq!(bytes(&source), expected.as_bytes());
                let rebuilt = Projection::parse(
                    owner.session.state().schema(),
                    source.snapshot().unwrap().rope.to_string(),
                )
                .unwrap();
                assert_eq!(&rebuilt.doc, owner.session.state().doc());
                owner.history(true);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), raw.as_bytes());
                owner.history(false);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), expected.as_bytes());
            }
        });
    }
    #[test]
    fn consecutive_empty_paragraphs_accept_text_and_backspace_join() {
        run(|| {
            let source = NativeView::fixture("abc");
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            select(&owner, 4);
            split(&owner);
            split(&owner);
            assert_eq!(bytes(&source), b"abc\r\n\r\n\r\n\r\n");
            let mut tr = owner.session.state().tr();
            tr.insert_text("甲", None, None);
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), "abc\r\n\r\n\r\n\r\n甲".as_bytes());
            // Join the last paragraph into its empty predecessor, then abc.
            select(&owner, 8);
            let state = owner.session.state();
            let mut dispatch = |tr| owner.session.dispatch(tr).unwrap();
            assert!(nsh_base::rich_editor::commands::join_backward(
                &state,
                Some(&mut dispatch)
            ));
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), "abc\r\n\r\n甲".as_bytes());
            select(&owner, 6);
            let state = owner.session.state();
            assert!(nsh_base::rich_editor::commands::join_backward(
                &state,
                Some(&mut dispatch)
            ));
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), "abc甲".as_bytes());
        });
    }
    #[test]
    fn leading_empty_join_and_middle_empty_insert_use_one_separator_pair() {
        run(|| {
            let source = NativeView::fixture("\n\nabc");
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            select(&owner, 3);
            let state = owner.session.state();
            let mut dispatch = |tr| owner.session.dispatch(tr).unwrap();
            assert!(nsh_base::rich_editor::commands::join_backward(
                &state,
                Some(&mut dispatch)
            ));
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), b"abc");
            let source = NativeView::fixture("abc\n\ndef");
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            select(&owner, 4);
            split(&owner);
            assert_eq!(bytes(&source), b"abc\n\n\n\ndef");
        });
    }
    #[test]
    fn leading_split_join_has_its_own_undo_redo_and_preserves_terminal_eol() {
        run(|| {
            for (raw, split_first, before_join, after_join) in [
                ("abc", true, "\r\n\r\nabc", "abc"),
                ("\n\nabc\n", false, "\n\nabc\n", "abc\n"),
                ("\r\n\nabc\r\n", false, "\r\n\nabc\r\n", "abc\r\n"),
            ] {
                let source = NativeView::fixture(raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                if split_first {
                    select(&owner, 1);
                    split(&owner);
                }
                select(&owner, 3);
                assert_eq!(bytes(&source), before_join.as_bytes());
                let before =
                    source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().token);
                let state = owner.session.state();
                let mut dispatch = |tr| owner.session.dispatch(tr).unwrap();
                assert!(nsh_base::rich_editor::commands::join_backward(
                    &state,
                    Some(&mut dispatch)
                ));
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), after_join.as_bytes());
                let after =
                    source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().token);
                assert_ne!(before, after);
                owner.history(true);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), before_join.as_bytes());
                assert_eq!(
                    source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().token),
                    before
                );
                owner.history(false);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), after_join.as_bytes());
                assert_eq!(
                    source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().token),
                    after
                );
                source.inspect(|s, id| {
                    assert_eq!(
                        s.history_depth(s.view(id).unwrap().doc).unwrap(),
                        (if split_first { 2 } else { 1 }, 0)
                    )
                });
            }
        });
    }
    #[test]
    fn owner_opaque_single_letter_requires_local_source_entry_without_store_changes() {
        run(|| {
            // PRD8 upgrades the editable-opaque behavior covered at 8889bee:
            // raw syntax is retained here and edited only through Source.
            let raw = "<custom>\r\nalpha\nbeta\r\n</custom>\n";
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            let before = audit(&source);
            let rich_before = audit(&rich);
            let state = owner.session.state();
            let mut tr = state.tr();
            tr.insert_text("A", Some(10), Some(11));
            owner.session.dispatch(tr).unwrap();
            assert!(
                owner.status.get().contains("编辑源码"),
                "{}",
                owner.status.get()
            );
            assert_eq!(audit(&source), before);
            assert_eq!(audit(&rich), rich_before);
            assert_eq!(owner.session.state().doc(), state.doc());
            assert_eq!(bytes(&source), raw.as_bytes());
        });
    }
    #[test]
    fn local_raw_source_entry_preserves_body_and_source_undo_restores_bom_eols_and_origins() {
        run(|| {
            for block in [
                "<custom>\r\nalpha\nbeta\r\n</custom>",
                "<table>\r\n<tr><td>alpha</td></tr>\n</table>",
                "::: custom\r\nalpha\nbeta\r\n:::",
            ] {
                let raw = format!("\u{feff}anchor\r\n\r\n{block}\n\nend\r\n");
                let source = NativeView::fixture(&raw);
                let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
                let identity = || {
                    source.inspect(|store, id| {
                        let p = store.snapshot(store.view(id).unwrap().doc).unwrap();
                        format!(
                            "{:?}|{:?}|{:?}|{:?}|{:?}",
                            p.token,
                            p.body.to_utf8(),
                            p.body.profile,
                            p.body.eols(),
                            p.body.origins()
                        )
                    })
                };
                let before = identity();
                for _ in 0..2 {
                    gate.to_rich();
                    assert!(gate.rich_mode.get(), "{block:?}: {}", gate.status.get());
                    let normalized = source.snapshot().unwrap().rope.to_string();
                    let action = gate
                        .raw_blocks()
                        .into_iter()
                        .find(|action| normalized[action.source.clone()].contains("alpha"))
                        .expect("raw block must have a local source entry");
                    let owner = gate.active.borrow().as_ref().unwrap().clone();
                    let at = owner
                        .projection
                        .borrow()
                        .rich_position(normalized.find("alpha").unwrap())
                        .unwrap();
                    select(&owner, at);
                    let source_view = audit(&source);
                    let rich_view = audit(&gate.rich);
                    let mut tr = owner.session.state().tr();
                    tr.insert_text("A", Some(at), Some(at + 1));
                    owner.session.dispatch(tr).unwrap();
                    assert!(
                        gate.status.get().contains("编辑源码"),
                        "{block:?}: {}",
                        gate.status.get()
                    );
                    assert_eq!(audit(&source), source_view);
                    assert_eq!(audit(&gate.rich), rich_view);
                    gate.edit_raw_block(&action).unwrap();
                    assert!(!gate.rich_mode.get());
                    assert_eq!(
                        source.snapshot().unwrap().selections.ranges,
                        vec![(action.source.start, action.source.end)]
                    );
                    assert_eq!(identity(), before);
                    assert_eq!(
                        source.inspect(|s, id| s.history_depth(s.view(id).unwrap().doc).unwrap()),
                        (0, 0)
                    );
                    gate.source_mounted();
                }
                let current = source.snapshot().unwrap();
                let at = current.rope.to_string().find("alpha").unwrap();
                source
                    .edit(
                        current.revision,
                        current.view_epoch,
                        vec![(at..at + 1, "A".into())],
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(at + 1, at + 1)],
                        },
                        ExternalEditKind::Other,
                    )
                    .unwrap();
                source.notify();
                assert_eq!(bytes(&source), raw.replacen("alpha", "Alpha", 1).as_bytes());
                gate.shell_history(true).unwrap();
                assert_eq!(identity(), before);
                assert_eq!(bytes(&source), raw.as_bytes());
                assert!(!source.inspect(|s, id| s.dirty(s.view(id).unwrap().doc).unwrap()));
            }
        });
    }
    #[test]
    fn inline_raw_entry_uses_its_own_top_level_boundary_not_the_nearest_code_block() {
        run(|| {
            let raw = "<div>first</div>\n\n```rust\nfn plain() {}\n```\n\n<div>second</div>\n";
            let source = NativeView::fixture(raw);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get());
            let state = gate.session().state();
            let first = state.doc().child(0).node_size();
            let last = first + state.doc().child(1).node_size();
            let first_action = gate.raw_block_at(0).unwrap();
            assert_eq!(&raw[first_action.source], "<div>first</div>");
            assert!(gate.raw_block_at(first).is_none());
            assert!(gate.raw_block_at(last + 1).is_none());
            let last_action = gate.raw_block_at(last).unwrap();
            assert_eq!(&raw[last_action.source.clone()], "<div>second</div>");
            gate.select_raw_block(&last_action).unwrap();
            assert_eq!(gate.session().state().selection().from(), last);
            gate.edit_raw_block(&last_action).unwrap();
            assert_eq!(
                source.snapshot().unwrap().selections.ranges,
                vec![(last_action.source.start, last_action.source.end)]
            );
            assert_eq!(bytes(&source), raw.as_bytes());
        });
    }

    #[test]
    fn raw_source_control_rejects_stale_span_revision_and_composition_without_view_changes() {
        run(|| {
            let source = NativeView::fixture("anchor\r\n\r\n<custom>alpha</custom>\n");
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            let stale = gate.raw_blocks().remove(0);
            let external = source.sibling_source().unwrap();
            let current = external.snapshot().unwrap();
            external
                .edit(
                    current.revision,
                    current.view_epoch,
                    vec![(0..1, "A".into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(1, 1)],
                    },
                    ExternalEditKind::Other,
                )
                .unwrap();
            external.notify();
            let source_before = audit(&source);
            let rich_before = audit(&gate.rich);
            assert!(gate.edit_raw_block(&stale).unwrap_err().contains("过期"));
            let mut fresh = gate.raw_blocks().remove(0);
            assert_eq!(fresh.revision, source.snapshot().unwrap().revision);
            fresh.source.end -= 1;
            assert!(gate.edit_raw_block(&fresh).unwrap_err().contains("过期"));
            gate.rich.set_composing(true);
            assert!(
                gate.edit_raw_block(&gate.raw_blocks()[0])
                    .unwrap_err()
                    .contains("组合")
            );
            gate.rich.set_composing(false);
            assert!(gate.rich_mode.get());
            assert_eq!(audit(&source), source_before);
            assert_eq!(audit(&gate.rich), rich_before);
        });
    }
    #[test]
    fn opaque_guard_rejects_partial_crossing_and_mapped_multi_step_but_allows_adjacent_text() {
        run(|| {
            let raw = "before\r\n\r\n<custom>alpha</custom>\n\nend\r\n";
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            let p = owner.projection.borrow();
            let at = p.rich_position(p.source.find("alpha").unwrap()).unwrap();
            drop(p);
            select(&owner, at);
            let source_before = audit(&source);
            let rich_before = audit(&rich);
            let original_doc = owner.session.state().doc().clone();
            for multi_step in [false, true] {
                let mut tr = owner.session.state().tr();
                if multi_step {
                    tr.insert_text("X", Some(1), Some(1));
                    tr.insert_text("A", Some(at + 1), Some(at + 2));
                } else {
                    tr.delete(2, at + 1).unwrap();
                }
                owner.session.dispatch(tr).unwrap();
                assert!(
                    owner.status.get().contains("编辑源码"),
                    "{}",
                    owner.status.get()
                );
                assert_eq!(audit(&source), source_before);
                assert_eq!(audit(&rich), rich_before);
                assert_eq!(owner.session.state().doc(), &original_doc);
            }
            select(&owner, 1);
            let mut tr = owner.session.state().tr();
            tr.insert_text("X", Some(1), Some(1));
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), format!("X{raw}").as_bytes());
            owner.history(true);
            assert_eq!(bytes(&source), raw.as_bytes());
        });
    }
    #[test]
    fn owner_multiline_bold_preserves_original_newlines_and_text_origins() {
        run(|| {
            let raw = "alpha\r\nbeta\n";
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich, signal(String::new())).unwrap();
            let state = owner.session.state();
            let mut tr = state.tr();
            let mark = state.schema().mark("bold", None).unwrap();
            tr.add_mark(1, 1 + state.doc().child(0).content().size(), mark)
                .unwrap();
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(bytes(&source), b"**alpha\r\nbeta**\n");
            source.inspect(|s, id| {
                let p = s.snapshot(s.view(id).unwrap().doc).unwrap();
                let retained: usize = p
                    .body
                    .origins()
                    .into_iter()
                    .filter_map(|(_, o)| o.map(|o| o.raw.len()))
                    .sum();
                assert_eq!(retained, raw.len());
            });
            owner.history(true);
            assert_eq!(bytes(&source), raw.as_bytes());
            owner.history(false);
            assert_eq!(bytes(&source), b"**alpha\r\nbeta**\n");
        });
    }
    #[test]
    fn escaped_entity_and_duplicate_leaf_edits_use_exact_source_spans_and_shared_history() {
        run(|| {
            for (raw, find, offset, replacement, expected) in [
                ("a &amp; b\r\n", "&amp;", 0, "和", "a 和 b\r\n"),
                (
                    "a \\*b\\* &amp; end\r\n",
                    "b",
                    0,
                    "B",
                    "a \\*B\\* &amp; end\r\n",
                ),
                ("**foo** foo\n", "foo\n", 0, "F", "**foo** Foo\n"),
                (
                    "> + **foo &amp; 甲**\r\n>   + foo \\*字\\*\n",
                    "foo \\*",
                    0,
                    "F",
                    "> + **foo &amp; 甲**\r\n>   + Foo \\*字\\*\n",
                ),
                (
                    "[foo &amp; 甲][id]\r\n\r\n[id]: <https://example.invalid> \"原题\"\n",
                    "foo",
                    0,
                    "F",
                    "[Foo &amp; 甲][id]\r\n\r\n[id]: <https://example.invalid> \"原题\"\n",
                ),
            ] {
                let source = NativeView::fixture(raw);
                let rich = source.sibling().unwrap();
                let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                let logical = source.snapshot().unwrap().rope.to_string();
                let at = if find.ends_with('\n') {
                    logical.rfind(find.trim_end_matches('\n')).unwrap()
                } else {
                    logical.find(find).unwrap()
                } + offset;
                let pos = owner.projection.borrow().rich_position(at).unwrap();
                select(&owner, pos);
                let original_token =
                    source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().token);
                let mut tr = owner.session.state().tr();
                tr.insert_text(replacement, Some(pos), Some(pos + 1));
                owner.session.dispatch(tr).unwrap();
                assert!(
                    owner.status.get().is_empty(),
                    "{raw:?}: {}",
                    owner.status.get()
                );
                assert_eq!(bytes(&source), expected.as_bytes(), "{raw:?}");
                assert_eq!(bytes(&rich), expected.as_bytes());
                source.inspect(|s, id| {
                    assert!(s.dirty(s.view(id).unwrap().doc).unwrap());
                    assert_eq!(s.history_depth(s.view(id).unwrap().doc).unwrap(), (1, 0));
                });
                owner.history(true);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(bytes(&source), raw.as_bytes());
                source.inspect(|s, id| {
                    assert_eq!(
                        s.snapshot(s.view(id).unwrap().doc).unwrap().token,
                        original_token
                    );
                    assert!(!s.dirty(s.view(id).unwrap().doc).unwrap());
                });
                owner.history(false);
                assert!(owner.status.get().is_empty());
                assert_eq!(bytes(&source), expected.as_bytes());
            }
        });
    }
    const MD08_LINK_RAW: &str =
        "[普通](target.md) <https://example.invalid> [引用][id]\n\n[id]: target.md\n";

    fn md08_depth(source: &NativeView) -> (usize, usize) {
        source.inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap())
    }

    fn md08_assert_origins(
        source: &NativeView,
        raw: &str,
        removed: std::ops::Range<usize>,
        inserted: &str,
    ) {
        source.inspect(|store, id| {
            let body = &store.snapshot(store.view(id).unwrap().doc).unwrap().body;
            let logical = body.source().to_string();
            let mut retained = Vec::new();
            let mut owned = String::new();
            for (range, origin) in body.origins() {
                if let Some(origin) = origin {
                    assert_eq!(origin.source.as_ref(), raw);
                    assert_eq!(origin.logical_len, range.len());
                    retained.extend_from_slice(&origin.source.as_bytes()[origin.raw]);
                } else {
                    owned.push_str(&logical[range]);
                }
            }
            let mut expected_retained = raw.as_bytes().to_vec();
            drop(expected_retained.drain(removed));
            assert_eq!(
                retained, expected_retained,
                "all unedited original bytes retain provenance"
            );
            assert_eq!(owned, inserted, "only the entered text becomes owned");
        });
    }

    fn md08_type_and_verify_exact_patch(
        owner: &RichOwner,
        text: &str,
        range: std::ops::Range<usize>,
    ) {
        let old = owner.session.state();
        let mut input = old.tr();
        input.insert_text(text, None, None);
        input.set_origin(TransactionOrigin::Input);
        input.scroll_into_view();
        owner
            .projection
            .borrow()
            .inherit_replacement_link(&mut input)
            .unwrap();
        let (next, mut applied) = old.apply_transaction(input).unwrap();
        assert_eq!(
            applied.len(),
            1,
            "plain native input has no appended transaction"
        );
        assert!(matches!(
            applied[0].origin(),
            Some(TransactionOrigin::Input)
        ));
        assert_eq!(
            owner
                .projection
                .borrow()
                .transaction_edits(next.doc(), &applied)
                .unwrap(),
            vec![(range, text.to_owned())],
            "MD08 must use the exact insertion patch, not a whole-block rewrite",
        );
        // Apply the very same native Input transaction through the actual
        // Owner. apply_transaction above only derives a state; it publishes
        // nothing to the session, NativeViews or Store.
        owner.session.dispatch(applied.remove(0)).unwrap();
        assert!(owner.status.get().is_empty(), "{}", owner.status.get());
        assert_eq!(owner.session.state().doc(), next.doc());
    }

    fn md08_assert_source_undo_redo(
        gate: &ModeGate,
        source: &NativeView,
        rich: &NativeView,
        initial: &ExactBodyState,
        edited: &ExactBodyState,
    ) {
        assert!(!gate.rich_mode.get());
        assert_eq!(exact_body(source), *edited);
        assert_eq!(exact_body(rich), *edited);
        assert_eq!(md08_depth(source), (1, 0));
        for (undo, expected, depth) in [(true, initial, (0, 1)), (false, edited, (1, 0))] {
            let revision = source.snapshot().unwrap().revision;
            gate.shell_history(undo).unwrap();
            assert_eq!(source.snapshot().unwrap().revision, revision + 1);
            assert_eq!(rich.snapshot().unwrap().revision, revision + 1);
            assert_eq!(exact_body(source), *expected);
            assert_eq!(exact_body(rich), *expected);
            assert_eq!(md08_depth(source), depth);
        }
    }

    #[test]
    fn md08_home_typing_keeps_auto_reference_bytes_origins_and_continuous_source_caret() {
        run(|| {
            assert_eq!(MD08_LINK_RAW.len(), 76);
            for (raw, continuous) in [
                (MD08_LINK_RAW.to_owned(), false),
                (MD08_LINK_RAW.replace('\n', "\r\n"), false),
                (MD08_LINK_RAW.to_owned(), true),
            ] {
                let source = NativeView::fixture(&raw);
                let rich = source.sibling().unwrap();
                let initial = exact_body(&source);
                let gate = ModeGate::new(source.clone(), rich.clone());
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                let owner = gate.active.borrow().as_ref().unwrap().clone();
                select(&owner, 1);
                assert_eq!(owner.session.state().selection().anchor(), 1);
                assert_eq!(owner.session.state().selection().head(), 1);
                assert_eq!(owner.projection.borrow().source.len(), 76);
                assert_eq!(exact_body(&source), initial);
                assert_eq!(exact_body(&rich), initial);
                assert_eq!(md08_depth(&source), (0, 0));
                assert!(!initial.dirty);

                let original_revision = source.snapshot().unwrap().revision;
                md08_type_and_verify_exact_patch(&owner, "甲", 0..0);
                let first = exact_body(&source);
                assert_eq!(first.bytes, format!("甲{raw}").as_bytes());
                assert_eq!(first.bytes.len(), raw.len() + 3);
                assert_eq!(owner.projection.borrow().source.len(), 79);
                assert_eq!(first.profile, initial.profile);
                assert_eq!(first.eols, initial.eols);
                assert_ne!(first.token, initial.token);
                assert!(first.dirty);
                assert_eq!(exact_body(&rich), first);
                assert_eq!(source.snapshot().unwrap().revision, original_revision + 1);
                assert_eq!(md08_depth(&source), (1, 0));
                assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
                md08_assert_origins(&source, &raw, 0..0, "甲");
                if !continuous {
                    gate.to_source();
                    assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                    assert_eq!(source.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
                    md08_assert_source_undo_redo(&gate, &source, &rich, &initial, &first);
                    continue;
                }

                // Continue at the actual post-input caret, with no selection
                // repair or intervening mode/history fence.
                md08_type_and_verify_exact_patch(&owner, "乙", 3..3);
                let edited = exact_body(&source);
                assert_eq!(edited.bytes, format!("甲乙{raw}").as_bytes());
                assert_eq!(edited.bytes.len(), raw.len() + 6);
                assert_eq!(owner.projection.borrow().source.len(), 82);
                assert_eq!(edited.profile, initial.profile);
                assert_eq!(edited.eols, initial.eols);
                assert_ne!(edited.token, first.token);
                assert_ne!(edited.token, initial.token);
                assert_eq!(exact_body(&rich), edited);
                assert_eq!(source.snapshot().unwrap().revision, original_revision + 2);
                assert_eq!(md08_depth(&source), (1, 0));
                assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(6, 6)]);
                md08_assert_origins(&source, &raw, 0..0, "甲乙");
                gate.to_source();
                assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                assert_eq!(source.snapshot().unwrap().selections.ranges, vec![(6, 6)]);
                md08_assert_source_undo_redo(&gate, &source, &rich, &initial, &edited);
            }
        });
    }

    #[test]
    fn md08_selected_plain_link_label_typing_keeps_resource_auto_and_reference_spelling() {
        run(|| {
            for raw in [
                MD08_LINK_RAW.to_owned(),
                MD08_LINK_RAW.replace('\n', "\r\n"),
            ] {
                let source = NativeView::fixture(&raw);
                let rich = source.sibling().unwrap();
                let initial = exact_body(&source);
                let gate = ModeGate::new(source.clone(), rich.clone());
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                let owner = gate.active.borrow().as_ref().unwrap().clone();
                let state = owner.session.state();
                let mut selection = state.tr();
                selection.set_selection(TextSelection::create(state.doc(), 1, Some(3)));
                owner.session.dispatch(selection).unwrap();
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(exact_body(&source), initial);
                assert_eq!(md08_depth(&source), (0, 0));
                let revision = source.snapshot().unwrap().revision;

                // This uses the existing native text-input helper and leaves
                // replacement-link inheritance to the real Owner pipeline.
                type_text(&owner, "甲");
                let edited = exact_body(&source);
                let expected = raw.replacen("普通", "甲", 1);
                assert_eq!(edited.bytes, expected.as_bytes());
                assert_eq!(edited.profile, initial.profile);
                assert_eq!(edited.eols, initial.eols);
                assert_ne!(edited.token, initial.token);
                assert!(edited.dirty);
                assert_eq!(exact_body(&rich), edited);
                assert_eq!(source.snapshot().unwrap().revision, revision + 1);
                assert_eq!(md08_depth(&source), (1, 0));
                md08_assert_origins(&source, &raw, 1..7, "甲");
                gate.to_source();
                assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                md08_assert_source_undo_redo(&gate, &source, &rich, &initial, &edited);
            }
        });
    }

    #[test]
    fn md08_stored_marks_and_same_selection_keep_the_outside_link_source_caret() {
        run(|| {
            let source = NativeView::fixture(MD08_LINK_RAW);
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich.clone());
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            let owner = gate.active.borrow().as_ref().unwrap().clone();
            select(&owner, 1);
            md08_type_and_verify_exact_patch(&owner, "甲", 0..0);
            assert_eq!(bytes(&source), format!("甲{MD08_LINK_RAW}").as_bytes());
            assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
            let before = exact_body(&source);
            let revision = source.snapshot().unwrap().revision;
            let state = owner.session.state();
            let doc = state.doc().to_json();
            let selection = state.selection().to_json();
            let bold = state.schema().mark_type("bold").unwrap().clone();
            let toggle = nsh_base::rich_editor::commands::toggle_mark(bold.clone(), None, true);

            for enabled in [true, false] {
                let state = owner.session.state();
                assert!(toggle(
                    &state,
                    Some(&mut |transaction| owner.session.dispatch(transaction).unwrap()),
                ));
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                let current = owner.session.state();
                assert_eq!(
                    current
                        .stored_marks()
                        .is_some_and(|marks| bold.is_in_set(marks).is_some()),
                    enabled,
                );
                assert_eq!(current.doc().to_json(), doc);
                assert_eq!(current.selection().to_json(), selection);
                assert_eq!(exact_body(&source), before);
                assert_eq!(exact_body(&rich), before);
                assert_eq!(source.snapshot().unwrap().revision, revision);
                assert_eq!(md08_depth(&source), (1, 0));
                assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
            }

            let current = owner.session.state();
            let mut same_selection = current.tr();
            same_selection.set_selection(current.selection().clone());
            owner.session.dispatch(same_selection).unwrap();
            assert!(owner.status.get().is_empty(), "{}", owner.status.get());
            assert_eq!(owner.session.state().doc().to_json(), doc);
            assert_eq!(owner.session.state().selection().to_json(), selection);
            assert_eq!(exact_body(&source), before);
            assert_eq!(exact_body(&rich), before);
            assert_eq!(md08_depth(&source), (1, 0));
            assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
            gate.to_source();
            assert!(!gate.rich_mode.get(), "{}", gate.status.get());
            assert_eq!(source.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
            assert_eq!(exact_body(&source), before);
            assert_eq!(md08_depth(&source), (1, 0));
        });
    }

    #[test]
    fn md08_native_nonempty_bracket_selection_cannot_match_a_collapsed_rich_caret() {
        run(|| {
            let source = NativeView::fixture(MD08_LINK_RAW);
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich.clone());
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            let owner = gate.active.borrow().as_ref().unwrap().clone();
            select(&owner, 1);
            md08_type_and_verify_exact_patch(&owner, "甲", 0..0);
            assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(3, 3)]);
            let before_state = owner.session.state().to_json();
            assert_eq!(owner.session.state().selection().anchor(), 2);
            assert_eq!(owner.session.state().selection().head(), 2);
            let current = rich.snapshot().unwrap();
            let selected = rich
                .select(
                    current.revision,
                    current.view_epoch,
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(3, 4)],
                    },
                )
                .unwrap();
            assert_eq!(selected.selections.ranges, vec![(3, 4)]);
            assert_eq!(&bytes(&rich)[3..4], b"[");
            assert_eq!(owner.session.state().to_json(), before_state);
            let illegal_source = audit(&source);
            let illegal_rich = audit(&rich);
            let input = || {
                let state = owner.session.state();
                let mut transaction = state.tr();
                transaction.insert_text("乙", None, None);
                transaction.set_origin(TransactionOrigin::Input);
                owner.session.dispatch(transaction).unwrap();
            };

            // A real independent NativeView.select naturally advances its
            // epoch. First prove the ordinary stale-view rejection is atomic.
            input();
            assert!(owner.status.get().contains("富文本视图版本已过期"));
            assert_eq!(audit(&source), illegal_source);
            assert_eq!(audit(&rich), illegal_rich);
            assert_eq!(owner.session.state().to_json(), before_state);

            // Test-only private state injection acknowledges only that epoch
            // to isolate selection_matches. No Store/session selection is
            // repaired; this is not a claim of a normal UI-reachable route,
            // and no public setter is added.
            owner.epoch.set(selected.view_epoch);
            owner.status.set(String::new());
            let acknowledged_source = audit(&source);
            let acknowledged_rich = audit(&rich);
            assert_eq!(acknowledged_source, illegal_source);
            assert_eq!(acknowledged_rich, illegal_rich);
            assert!(!selection_matches(
                &owner.projection.borrow(),
                &owner.session.state(),
                &selected.selections,
            ));
            input();
            assert_eq!(
                owner.status.get(),
                "当前选区尚未同步到原文，请切换到纯文本后编辑；原文未变",
            );
            assert_eq!(audit(&source), acknowledged_source);
            assert_eq!(audit(&rich), acknowledged_rich);
            assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(3, 4)]);
            assert_eq!(owner.session.state().to_json(), before_state);
            assert_eq!(owner.epoch.get(), selected.view_epoch);
            assert_eq!(md08_depth(&source), (1, 0));
        });
    }

    fn type_text(owner: &RichOwner, text: &str) {
        let state = owner.session.state();
        let (from, to) = (state.selection().from(), state.selection().to());
        let mut fired = None;
        let handled = state.plugins().iter().any(|plugin| {
            plugin.handle_text_input(&state, from, to, text, &mut |tr| fired = Some(tr))
        });
        let mut tr = if handled {
            fired.unwrap()
        } else {
            let mut tr = state.tr();
            tr.insert_text(text, Some(from), Some(to));
            tr
        };
        if !handled {
            tr.set_origin(TransactionOrigin::Input);
        }
        owner.session.dispatch(tr).unwrap();
        assert!(
            owner.status.get().is_empty(),
            "input {text:?}: {}",
            owner.status.get()
        );
    }
    #[test]
    fn a_selection_only_change_after_accepted_typing_keeps_the_new_direction_and_body() {
        run(|| {
            let source = NativeView::fixture("Alpha\r\n\r\n");
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            select(&owner, owner.session.state().doc().child(0).node_size() + 1);
            type_text(&owner, "#");
            let captured = Rc::new(RefCell::new(None));
            let seen = captured.clone();
            *owner.input_rule_checkpoint.borrow_mut() = Some(Box::new(move |view| {
                let typed = view.snapshot().unwrap();
                let next = view
                    .select(
                        typed.revision,
                        typed.view_epoch,
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(4, 1)],
                        },
                    )
                    .unwrap();
                assert_eq!(next.revision, typed.revision);
                assert_ne!(next.view_epoch, typed.view_epoch);
                *seen.borrow_mut() = Some((typed, md08_depth(view)));
            }));
            let state = owner.session.state();
            let caret = state.selection().head();
            let mut trigger = None;
            assert!(state.plugins().iter().any(|p| p.handle_text_input(
                &state,
                caret,
                caret,
                " ",
                &mut |tr| trigger = Some(tr)
            )));
            owner.session.dispatch(trigger.unwrap()).unwrap();
            let (typed, history) = captured.borrow_mut().take().unwrap();
            let live = rich.snapshot().unwrap();
            assert!(
                owner.status.get().contains("自动格式未执行"),
                "{}",
                owner.status.get()
            );
            assert_eq!(typed.rope, live.rope);
            assert_eq!(live.revision, typed.revision);
            assert_eq!(live.selections.ranges, [(4, 1)]);
            assert_eq!(owner.epoch.get(), live.view_epoch);
            assert_eq!(owner.projection.borrow().source, typed.rope.to_string());
            let state = owner.session.state();
            assert_eq!(state.doc().child(1).text_content(), "# ");
            assert_eq!(
                (state.selection().anchor(), state.selection().head()),
                (5, 2)
            );
            assert_eq!(md08_depth(&source), history);
        });
    }

    #[test]
    fn an_edit_between_typed_input_and_automatic_format_rebuilds_from_the_latest_store() {
        run(|| {
            let source = NativeView::fixture("# 首段\r\n\r\n");
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            owner.activate().unwrap();
            let pos = owner.session.state().doc().child(0).node_size() + 1;
            select(&owner, pos);
            type_text(&owner, "#");
            let external = source.clone();
            let captured = Rc::new(RefCell::new(None));
            let seen = captured.clone();
            *owner.input_rule_checkpoint.borrow_mut() = Some(Box::new(move |_| {
                let typed = external.snapshot().unwrap();
                let end = typed.rope.len_bytes();
                let suffix = "\n\n邻段";
                let after = end + suffix.len();
                external
                    .edit(
                        typed.revision,
                        typed.view_epoch,
                        vec![(end..end, suffix.into())],
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(after, after)],
                        },
                        ExternalEditKind::Other,
                    )
                    .unwrap();
                *seen.borrow_mut() = Some((typed.rope, md08_depth(&external)));
            }));
            let state = owner.session.state();
            let caret = state.selection().head();
            let mut trigger = None;
            assert!(state.plugins().iter().any(|p| p.handle_text_input(
                &state,
                caret,
                caret,
                " ",
                &mut |tr| trigger = Some(tr)
            )));
            owner.session.dispatch(trigger.unwrap()).unwrap();
            assert!(
                owner.status.get().contains("自动格式未执行"),
                "{}",
                owner.status.get()
            );
            let (typed, history) = captured.borrow_mut().take().unwrap();
            let live = rich.snapshot().unwrap();
            assert_eq!(live.rope.to_string(), format!("{typed}\n\n邻段"));
            assert_eq!(owner.projection.borrow().source, live.rope.to_string());
            assert_eq!(owner.revision.get_untracked(), live.revision);
            assert_eq!(owner.epoch.get(), live.view_epoch);
            assert_eq!(
                owner.session.state().doc().child(1).ty().name(),
                "paragraph"
            );
            assert_eq!(owner.session.state().doc().child(2).text_content(), "邻段");
            assert_eq!(md08_depth(&source), history);
            owner.history(true);
            assert_eq!(rich.snapshot().unwrap().rope, typed);
        });
    }
    #[test]
    fn chinese_heading_and_next_paragraph_hashes_type_per_key_then_convert_and_undo() {
        run(|| {
            for imported in [false, true] {
                let raw = if imported {
                    "# 天命难违的眼镜框\r\n\r\n"
                } else {
                    ""
                };
                let source = NativeView::fixture(raw);
                let owner =
                    RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
                owner.activate().unwrap();
                if !imported {
                    type_text(&owner, "#");
                    type_text(&owner, " ");
                    type_text(&owner, "天命难违的眼镜框");
                    split(&owner);
                } else {
                    let pos = owner.session.state().doc().child(0).node_size() + 1;
                    select(&owner, pos);
                }
                assert_eq!(owner.session.state().doc().child(0).ty().name(), "heading");
                assert_eq!(
                    owner.session.state().doc().child(0).text_content(),
                    "天命难违的眼镜框"
                );
                for count in 1..=3 {
                    type_text(&owner, "#");
                    assert_eq!(
                        owner.session.state().doc().child(1).ty().name(),
                        "paragraph"
                    );
                    assert_eq!(
                        owner.session.state().doc().child(1).text_content(),
                        "#".repeat(count)
                    );
                }
                let hashes = bytes(&source);
                let checkpoint = Rc::new(RefCell::new(Vec::new()));
                let captured = checkpoint.clone();
                *owner.input_rule_checkpoint.borrow_mut() = Some(Box::new(move |native| {
                    let depth = native.inspect(|store, id| {
                        store.history_depth(store.view(id).unwrap().doc).unwrap()
                    });
                    captured.borrow_mut().push((
                        exact_body(native),
                        depth,
                        native.snapshot().unwrap(),
                    ));
                }));
                type_text(&owner, " ");
                let checkpoints = checkpoint.borrow();
                assert_eq!(
                    checkpoints.len(),
                    1,
                    "observe the actual accepted trigger-space typing before formatting"
                );
                let (typed, typed_depth, typed_view) = &checkpoints[0];
                assert!(typed.bytes.starts_with(&hashes));
                assert_eq!(
                    Projection::parse(owner.session.state().schema(), typed_view.rope.to_string())
                        .unwrap()
                        .doc
                        .child(1)
                        .text_content(),
                    "### "
                );
                let converted = exact_body(&source);
                let converted_view = owner.native.snapshot().unwrap();
                let converted_depth = source
                    .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap());
                assert_eq!(owner.session.state().doc().child(1).ty().name(), "heading");
                assert_eq!(
                    owner.session.state().doc().child(1).attrs()["level"],
                    serde_json::json!(3)
                );
                owner.history(true);
                assert!(owner.status.get().is_empty(), "{}", owner.status.get());
                assert_eq!(
                    &exact_body(&source),
                    typed,
                    "Undo restores the full accepted typing body/token/profile/EOL/origins/dirty"
                );
                assert_eq!(
                    owner.native.snapshot().unwrap().selections,
                    typed_view.selections
                );
                assert_eq!(
                    source.inspect(|store, id| store
                        .history_depth(store.view(id).unwrap().doc)
                        .unwrap()),
                    (typed_depth.0, 1)
                );
                assert!(owner.native.snapshot().unwrap().revision > converted_view.revision);
                assert_eq!(owner.session.state().doc().child(1).text_content(), "### ");
                owner.history(false);
                assert!(owner.status.get().is_empty());
                assert_eq!(
                    exact_body(&source),
                    converted,
                    "Redo restores the exact converted state"
                );
                assert_eq!(
                    owner.native.snapshot().unwrap().selections,
                    converted_view.selections
                );
                assert_eq!(
                    source.inspect(|store, id| store
                        .history_depth(store.view(id).unwrap().doc)
                        .unwrap()),
                    converted_depth
                );
                assert_eq!(owner.session.state().doc().child(1).ty().name(), "heading");
            }
        });
    }
    #[test]
    fn heading_conversion_undo_source_roundtrip_preserves_exact_typing_state_and_redo() {
        run(|| {
            let raw = "\u{feff}# 天命难违的眼镜框\r\n\r\n\r\n\r\n<custom>neighbor &amp; \\*keep\\*</custom>\n";
            let source = NativeView::fixture(raw);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            let owner = gate.active.borrow().as_ref().unwrap().clone();
            let paragraph = owner.session.state().doc().child(0).node_size() + 1;
            assert_eq!(
                owner.session.state().doc().child(1).ty().name(),
                "paragraph"
            );
            select(&owner, paragraph);
            for _ in 0..3 {
                type_text(&owner, "#");
            }
            let checkpoint = Rc::new(RefCell::new(None));
            let observed = checkpoint.clone();
            *owner.input_rule_checkpoint.borrow_mut() = Some(Box::new(move |native| {
                let history = native
                    .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap());
                *observed.borrow_mut() = Some((
                    exact_body(native),
                    history,
                    native.snapshot().unwrap().selections,
                ));
            }));
            type_text(&owner, " ");
            let converted = exact_body(&source);
            assert!(
                converted
                    .bytes
                    .starts_with("\u{feff}# 天命难违的眼镜框\r\n\r\n".as_bytes())
            );
            assert!(
                converted
                    .bytes
                    .ends_with("\r\n\r\n<custom>neighbor &amp; \\*keep\\*</custom>\n".as_bytes())
            );
            gate.shell_history(true).unwrap();
            let (typed, depth, selection) = checkpoint.borrow().as_ref().unwrap().clone();
            assert_eq!(exact_body(&source), typed);
            assert_eq!(gate.rich.snapshot().unwrap().selections, selection);
            let history = source
                .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap());
            assert_eq!(history, (depth.0, 1));
            assert_eq!(gate.session().state().doc().child(1).text_content(), "### ");
            drop(owner);
            gate.to_source();
            assert!(!gate.rich_mode.get(), "{}", gate.status.get());
            gate.source_mounted();
            assert_eq!(exact_body(&source), typed);
            assert_eq!(
                source
                    .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap()),
                history
            );
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            assert_eq!(exact_body(&source), typed);
            assert_eq!(
                source
                    .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap()),
                history
            );
            assert_eq!(gate.session().state().doc().child(1).text_content(), "### ");
            gate.shell_history(false).unwrap();
            assert_eq!(exact_body(&source), converted);
            assert_eq!(gate.session().state().doc().child(1).ty().name(), "heading");
        });
    }
    #[test]
    fn mode_switch_transfers_logical_selection_without_body_history_or_dirty_changes() {
        run(|| {
            let raw = "# 天命难违的眼镜框\r\n###\n\n末尾 &amp; \\*字\\*\r\n";
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich.clone());
            let before = source.inspect(|s, id| {
                let d = s.view(id).unwrap().doc;
                (
                    s.snapshot(d).unwrap().token,
                    s.history_depth(d).unwrap(),
                    s.dirty(d).unwrap(),
                )
            });
            let logical = source.snapshot().unwrap().rope.to_string();
            let at = logical.find("末尾").unwrap();
            let snap = source.snapshot().unwrap();
            source
                .select(
                    snap.revision,
                    snap.view_epoch,
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(at, at)],
                    },
                )
                .unwrap();
            for _ in 0..100 {
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(at, at)]);
                gate.to_source();
                assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                assert_eq!(source.snapshot().unwrap().selections.ranges, vec![(at, at)]);
                gate.source_mounted();
            }
            let after = source.inspect(|s, id| {
                let d = s.view(id).unwrap().doc;
                (
                    s.snapshot(d).unwrap().token,
                    s.history_depth(d).unwrap(),
                    s.dirty(d).unwrap(),
                )
            });
            assert_eq!(before, after);
            assert_eq!(bytes(&source), raw.as_bytes());
        });
    }
    #[test]
    fn supported_selection_synchronizes_authoritative_view() {
        run(|| {
            let source = NativeView::fixture("abc");
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            let old = owner.session.state();
            let mut tr = old.tr();
            tr.set_selection(TextSelection::create(old.doc(), 2, Some(3)));
            owner.session.dispatch(tr).unwrap();
            assert!(owner.status.get().is_empty());
            assert_eq!(rich.snapshot().unwrap().selections.ranges, vec![(1, 2)]);
            assert_eq!(bytes(&source), b"abc");
        });
    }
    #[test]
    fn ambiguous_multiline_newline_edit_is_rejected_before_any_owner_commit() {
        run(|| {
            let raw = "<custom>\r\nalpha\nbeta\r\n</custom>\n";
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            let old = owner.session.state();
            let before = (audit(&source), audit(&rich));
            let mut tr = old.tr();
            tr.insert_text("\n", Some(10), Some(10));
            owner.session.dispatch(tr).unwrap();
            assert!(!owner.status.get().is_empty());
            assert_eq!(owner.session.state().doc(), old.doc());
            assert_eq!(owner.session.state().selection(), old.selection());
            assert_eq!(before, (audit(&source), audit(&rich)));
        });
    }
    #[test]
    fn composition_and_prepare_failure_keep_mode_and_all_owner_state() {
        run(|| {
            let source = NativeView::fixture("abc");
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich.clone());
            let before = (audit(&source), audit(&rich));
            source.set_composing(true);
            gate.to_rich();
            assert!(!gate.rich_mode.get());
            assert_eq!(before, (audit(&source), audit(&rich)));
            source.set_composing(false);
            assert!(
                gate.prepare_and_switch(|| Err("controlled destination failure".into()))
                    .is_err()
            );
            assert!(!gate.rich_mode.get());
            assert!(gate.active.borrow().is_none());
            assert_eq!(before, (audit(&source), audit(&rich)));
            gate.to_rich();
            assert!(gate.rich_mode.get());
            rich.set_composing(true);
            let before = (audit(&source), audit(&rich));
            gate.to_source();
            assert!(gate.rich_mode.get());
            assert_eq!(before, (audit(&source), audit(&rich)));
            rich.set_composing(false);
            gate.to_source();
            assert!(!gate.rich_mode.get());
            assert_eq!(bytes(&source), b"abc");
        });
    }
    #[test]
    fn unrepresentable_document_change_cannot_publish_only_to_rich_state() {
        run(|| {
            use nsh_base::rich_editor::formats::{DocFormat, MarkdownFormat};
            let source = NativeView::fixture("abc");
            let rich = source.sibling().unwrap();
            let owner = RichOwner::new(rich.clone(), signal(String::new())).unwrap();
            let old = owner.session.state();
            let mut preview = old.tr();
            preview
                .set_node_attribute(0, "textAlign", serde_json::json!("center"))
                .unwrap();
            let candidate = old.apply(preview).unwrap();
            assert_ne!(candidate.doc(), old.doc());
            assert_eq!(
                MarkdownFormat::default()
                    .serialize(candidate.doc())
                    .unwrap(),
                MarkdownFormat::default().serialize(old.doc()).unwrap()
            );
            let before = (audit(&source), audit(&rich));
            let mut tr = old.tr();
            tr.set_node_attribute(0, "textAlign", serde_json::json!("center"))
                .unwrap();
            owner.session.dispatch(tr).unwrap();
            assert!(!owner.status.get().is_empty());
            assert_eq!(owner.session.state().doc(), old.doc());
            assert_eq!(before, (audit(&source), audit(&rich)));
        });
    }
}
