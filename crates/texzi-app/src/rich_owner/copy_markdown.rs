//! Quiet's explicit Markdown copy, implemented over the current workbench source.
use super::{EditorState, ExternalDocument, ModeGate, Projection, RichOwner, selection_matches};
use nsh_core::prelude::set_clipboard;
use texzi_document::Body;

pub(crate) const ID: &str = "texzi.markdown.copyMarkdown";
const STALE: &str = "文档或选区已变化，请重新复制";
const COMPOSING: &str = "请先完成或取消中文组合，再复制 Markdown";

impl RichOwner {
    pub(super) fn markdown_clip(&self) -> Result<String, String> {
        self.markdown_clip_of(&self.session.state())
    }

    /// The exact Markdown of a selection that this view shows.
    fn markdown_clip_of(&self, state: &EditorState) -> Result<String, String> {
        self.clipped(|p, body| p.markdown_clip(state, body))
    }

    /// The same for the next paste in this editor, if it can go by that.
    pub(super) fn own_clip_of(&self, state: &EditorState) -> Option<String> {
        self.clipped(|p, body| p.own_clip(state, body)).ok()?
    }

    /// The selection in the source at the caret, if the ordinary display cannot
    /// stand for it. A part of an address, of a formula or of the markup is text
    /// here, and nothing or the whole object there. With all of the markup at
    /// its ends the rendered text says the same, such as that of a heading.
    pub(super) fn only_in_source(&self) -> Option<String> {
        let current = self.current()?;
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return None;
        };
        let edges = {
            let p = self.projection.borrow();
            let focus = p.focused()?;
            let extent = focus.place.extent();
            [focus.prefix.start, extent.start, extent.end]
        };
        if anchor == head || self.is_in_ordinary() {
            return None;
        }
        let rendered = self.plain_context(|state, p| {
            let selection = state.selection();
            let ends = [(anchor, selection.anchor()), (head, selection.head())];
            let stands = |(byte, pos)| edges.contains(&byte) || p.rich_position(byte) == Some(pos);
            !selection.empty() && !p.is_opaque_at(head) && ends.into_iter().all(stands)
        });
        if rendered == Some(true) {
            return None;
        }
        let range = anchor.min(head)..anchor.max(head);
        self.clipped(|_, body| body.source_spelling(range).ok_or(STALE.into()))
            .ok()
    }

    /// Whether the ordinary display has this selection as well, in text that can
    /// be edited there.
    pub(super) fn is_in_ordinary(&self) -> bool {
        let Some(current) = self.current() else {
            return false;
        };
        let same = self.plain_context(|state, p| {
            let ends = current.selections.ranges.iter();
            selection_matches(p, state, &current.selections)
                && !ends.clone().any(|&(_, head)| p.is_opaque_at(head))
        });
        same == Some(true)
    }

    fn clipped<T>(
        &self,
        read: impl FnOnce(&Projection, &Body) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.native.is_composing() || self.session.composing() {
            return Err(COMPOSING.into());
        }
        let snapshot = self.native.snapshot()?;
        if snapshot.revision != self.revision.get_untracked()
            || snapshot.view_epoch != self.epoch.get()
        {
            return Err(STALE.into());
        }
        let body = self.native.body_snapshot().ok_or(STALE)?;
        if body.revision.0 != snapshot.revision {
            return Err(STALE.into());
        }
        read(&self.projection.borrow(), &body.body)
    }

    pub(super) fn send_markdown_clip(&self) -> Result<(), String> {
        drop(set_clipboard(self.markdown_clip()?));
        Ok(())
    }
}
impl ModeGate {
    pub(crate) fn markdown_copy_ready(&self) -> Result<(), String> {
        if self.busy() {
            return Err(COMPOSING.into());
        }
        if self.rich_mode.get_untracked()
            && self
                .active
                .borrow()
                .as_ref()
                .is_none_or(|owner| owner.session.composing())
        {
            return Err(COMPOSING.into());
        }
        Ok(())
    }
    pub(crate) fn copy_as_markdown(&self) -> Result<(), String> {
        self.markdown_copy_ready()?;
        if self.rich_mode.get_untracked() {
            return self
                .active
                .borrow()
                .as_ref()
                .ok_or(STALE)?
                .send_markdown_clip();
        }
        let native = self.source.snapshot()?;
        let snap = self.source.body_snapshot().ok_or(STALE)?;
        if snap.revision.0 != native.revision {
            return Err(STALE.into());
        }
        let body = &snap.body;
        let mut selected = Vec::new();
        for &(a, h) in &native.selections.ranges {
            if a != h {
                selected.push(body.source_spelling(a.min(h)..a.max(h)).ok_or(STALE)?);
            }
        }
        let text = if selected.is_empty() {
            body.source_spelling(0..body.len_bytes()).ok_or(STALE)?
        } else {
            selected.join("\n")
        };
        drop(set_clipboard(text));
        Ok(())
    }
}
