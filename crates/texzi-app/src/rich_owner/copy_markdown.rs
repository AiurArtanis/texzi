//! Quiet's explicit Markdown copy, implemented over the current workbench source.
use super::{EditorState, ExternalDocument, ModeGate, Projection, RichOwner};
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
