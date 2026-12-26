//! An explicit wiki-link gesture emits a request for this rich editor only.
pub(crate) use crate::rich_projection::markdown_wiki::{WikiDestination, WikiError, WikiLink};

use super::{ExternalDocument, ModeGate, RichOwner};
use nsh_base::rich_editor::state::{
    ClickEvent, EditorState, KeyEvent, Plugin, PluginKey, PluginSpec, Transaction,
};
use nsh_core::prelude::{Signal, signal};
use std::{ops::Range, rc::Rc, sync::Arc};

#[cfg(all(test, windows))]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WikiActivation<T = WikiLink> {
    owner: u64,
    revision: u64,
    view_epoch: u64,
    pub link: T,
}

pub(super) struct WikiState {
    pending: Signal<Option<WikiActivation>>,
    markdown: Signal<Option<WikiActivation<String>>>,
}

impl WikiState {
    pub(super) fn new() -> Self {
        Self {
            pending: signal(None),
            markdown: signal(None),
        }
    }
}

impl ModeGate {
    pub(super) fn current_wiki_link(&self) -> Option<(Rc<RichOwner>, WikiLink)> {
        if !self.rich_mode.get() {
            return None;
        }
        self.rich.track_selection();
        let owner = self.active.borrow().as_ref()?.clone();
        let state = owner.session.state();
        let cursor = state.selection().cursor()?;
        let (_, link) = owner.wiki_at(&state, cursor.pos)?;
        Some((owner, link))
    }

    /// A shell effect follows rich mode, then the pending signal on its live
    /// owner. A second read can't reopen the same file.
    pub(crate) fn take_wiki_activation(&self) -> Option<WikiActivation> {
        if !self.rich_mode.get() {
            return None;
        }
        let owner = self.active.borrow().as_ref()?.clone();
        let request = owner.wiki.pending.get()?;
        owner.wiki.pending.set(None);
        self.accepts_wiki_activation(&request).then_some(request)
    }

    pub(crate) fn take_markdown_activation(&self) -> Option<WikiActivation<String>> {
        if !self.rich_mode.get() {
            return None;
        }
        let owner = self.active.borrow().as_ref()?.clone();
        let request = owner.wiki.markdown.get()?;
        owner.wiki.markdown.set(None);
        self.accepts_wiki_activation(&request).then_some(request)
    }

    pub(crate) fn accepts_wiki_activation<T>(&self, request: &WikiActivation<T>) -> bool {
        self.rich_mode.get_untracked()
            && self.active.borrow().as_ref().is_some_and(|o| {
                o.id == request.owner
                    && o.revision.get_untracked() == request.revision
                    && !o.session.composing()
                    && !o.native.is_composing()
                    && o.native.snapshot().is_ok_and(|s| {
                        s.revision == request.revision && s.view_epoch == request.view_epoch
                    })
            })
    }
}

impl RichOwner {
    fn wiki_at(&self, state: &EditorState, pos: usize) -> Option<(Range<usize>, WikiLink)> {
        self.projection.try_borrow().ok()?.wiki_at(state.doc(), pos)
    }

    pub(super) fn request_wiki(&self, link: WikiLink) -> bool {
        self.request_navigation(link, self.wiki.pending)
    }

    pub(super) fn request_markdown(&self, href: String) -> bool {
        self.request_navigation(href, self.wiki.markdown)
    }

    fn request_navigation<T: Clone + 'static>(
        &self,
        link: T,
        pending: Signal<Option<WikiActivation<T>>>,
    ) -> bool {
        if self.native.is_composing() || self.session.composing() {
            return false;
        }
        let revision = self.revision.get_untracked();
        let Ok(snapshot) = self.native.snapshot() else {
            return false;
        };
        if snapshot.revision != revision {
            return false;
        }
        pending.set(Some(WikiActivation {
            owner: self.id,
            revision,
            view_epoch: snapshot.view_epoch,
            link,
        }));
        true
    }
}

/// A non-picture embed is a link only on explicit activation. Resolve its
/// live source slot again before passing through the ordinary wiki guards.
pub(crate) fn open_embed_link(id: u64, pos: usize, raw: &str) -> Option<()> {
    use crate::rich_projection::{markdown_wiki::WikiIndex, wiki_images::SPELLING};
    let owner = super::owner(id)?;
    let state = owner.session.state();
    let node = state.doc().node_at(pos)?;
    if node.ty().name() != "image" || node.attrs().get(SPELLING)?.as_str()? != raw {
        return None;
    }
    let projection = owner.projection.try_borrow().ok()?;
    let at = projection.source_position(pos)?;
    let end = projection.source_position(pos + 1)?;
    if projection.source.get(at..end)? != raw || state.doc() != &projection.doc {
        return None;
    }
    let body = raw.strip_prefix('!')?;
    let index = WikiIndex::new(body);
    let [link] = index.links() else {
        return None;
    };
    if link.authored() != body {
        return None;
    }
    let mut link = link.clone();
    link.source = at + 1..end;
    drop(projection);
    owner.request_wiki(link).then_some(())
}

pub(super) fn plugin(id: u64) -> Plugin {
    Arc::new(WikiPlugin(id))
}

struct WikiPlugin(u64);

impl WikiPlugin {
    fn hit(
        &self,
        state: &EditorState,
        pos: usize,
        on_glyph: &dyn Fn(usize, usize) -> bool,
    ) -> Option<Range<usize>> {
        let owner = super::owner(self.0)?;
        let hit = |at| {
            let (range, _) = owner.wiki_at(state, at)?;
            on_glyph(range.start, range.end).then_some(range)
        };
        hit(pos).or_else(|| pos.checked_sub(1).and_then(hit))
    }
}

impl PluginSpec for WikiPlugin {
    fn key(&self) -> PluginKey {
        PluginKey::new("texziQuietWiki")
    }

    fn completed_click_target(
        &self,
        state: &EditorState,
        pos: usize,
        event: &ClickEvent,
        on_glyph: &dyn Fn(usize, usize) -> bool,
    ) -> Option<Range<usize>> {
        if event.button == 0 && event.ctrl && !event.alt && !event.meta && !event.shift {
            self.hit(state, pos, on_glyph)
        } else {
            None
        }
    }

    fn shows_link_cursor(
        &self,
        state: &EditorState,
        pos: usize,
        on_glyph: &dyn Fn(usize, usize) -> bool,
    ) -> bool {
        self.hit(state, pos, on_glyph).is_some()
    }

    fn handle_completed_click(
        &self,
        state: &EditorState,
        range: Range<usize>,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        super::owner(self.0).is_some_and(|owner| {
            owner
                .wiki_at(state, range.start)
                .is_some_and(|(current, link)| current == range && owner.request_wiki(link))
        })
    }

    fn handle_key_down(
        &self,
        state: &EditorState,
        key: &KeyEvent,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        if key.key != "Enter" || !key.ctrl || key.alt || key.shift || key.meta {
            return false;
        }
        let Some(cursor) = state.selection().cursor() else {
            return false;
        };
        super::owner(self.0).is_some_and(|owner| {
            owner
                .wiki_at(state, cursor.pos)
                .is_some_and(|(_, link)| owner.request_wiki(link))
        })
    }
}
