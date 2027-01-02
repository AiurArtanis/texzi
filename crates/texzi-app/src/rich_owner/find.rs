use super::*;
use nsh_base::rich_editor::model::Node;
use std::{ops::Range, sync::atomic::AtomicBool};
use texzi_markdown::rendered::{BuildError, RenderedBuilder, RenderedText};

/// NSH owns node sizes and traversal. The rendered index is scoped to the
/// current visible root in the find panel, separate from source-only queries.
pub(crate) fn rendered_text(root: &Node, cancel: &AtomicBool) -> Result<RenderedText, String> {
    fn visit(
        mut b: RenderedBuilder,
        node: &Node,
        pos: usize,
        root: bool,
        cancel: &AtomicBool,
    ) -> Result<RenderedBuilder, BuildError> {
        let cancelled = || cancel.load(Ordering::Relaxed);
        if cancelled() {
            return Err(BuildError::Cancelled);
        }
        if let Some(value) = node.text() {
            return b.leaf(value, pos..pos + node.node_size(), cancelled);
        }
        if node.ty().name() == "hardBreak" {
            return b.leaf("\n", pos..pos + 1, cancelled);
        }
        let mut at = if root { pos } else { pos + 1 };
        for i in 0..node.child_count() {
            let child = node.child(i);
            if i != 0 && child.is_block() {
                let separator = if node.ty().name() == "tableRow" {
                    '\t'
                } else {
                    '\n'
                };
                b.separator(separator, pos, at + 1)?;
            }
            b = visit(b, child, at, false, cancel)?;
            at += child.node_size();
        }
        Ok(b)
    }
    visit(RenderedBuilder::default(), root, 0, true, cancel)
        .map(RenderedBuilder::finish)
        .map_err(|error| match error {
            BuildError::Cancelled => "已取消查找".into(),
            BuildError::InvalidRange => "正文位置已变化，请重新查找".into(),
        })
}

/// Positions that outlive a move of the caret count in the ordinary display,
/// which is the same wherever the caret is. The place at the caret shows its
/// source, so a position on screen is another one from there on.
impl ModeGate {
    pub(crate) fn with_plain_projection<T>(
        &self,
        revision: u64,
        read: impl FnOnce(&Projection) -> T,
    ) -> Option<T> {
        let owner = self.active.borrow().as_ref().cloned()?;
        if owner.track() != revision {
            return None;
        }
        let mut projection = owner.projection.try_borrow_mut().ok()?;
        Some(projection.plainly(read))
    }

    /// Where positions of the ordinary display are on screen now.
    pub(crate) fn shown_ranges(&self, plain: &[Range<usize>]) -> Option<Vec<Option<Range<usize>>>> {
        let owner = self.active.borrow().as_ref().cloned()?;
        owner.track();
        let mut projection = owner.projection.try_borrow_mut().ok()?;
        Some(projection.shown_ranges(plain))
    }

    pub(crate) fn shown_position(&self, plain: usize) -> Option<usize> {
        Some(self.shown_ranges(&[plain..plain])?[0].as_ref()?.start)
    }

    /// What a range on screen covers in the ordinary display.
    pub(crate) fn plain_range(&self, shown: Range<usize>) -> Option<Range<usize>> {
        let owner = self.active.borrow().as_ref().cloned()?;
        let mut projection = owner.projection.try_borrow_mut().ok()?;
        projection.plain_ranges(&[shown]).pop()?
    }

    pub(crate) fn plain_position(&self, shown: usize) -> Option<usize> {
        Some(self.plain_range(shown..shown)?.start)
    }

    /// The same for the starts of blocks, such as the folded ones.
    pub(crate) fn plain_blocks(&self, shown: &[u32]) -> Vec<u32> {
        self.moved_blocks(shown, Projection::plain_block)
    }

    pub(crate) fn shown_blocks(&self, plain: &[u32]) -> Vec<u32> {
        self.moved_blocks(plain, Projection::shown_block)
    }

    fn moved_blocks(
        &self,
        blocks: &[u32],
        moved: impl Fn(&Projection, usize) -> Option<usize>,
    ) -> Vec<u32> {
        let owner = self.active.borrow().as_ref().cloned();
        let Some(owner) = owner else {
            return blocks.to_vec();
        };
        let Ok(projection) = owner.projection.try_borrow() else {
            return blocks.to_vec();
        };
        let moved = blocks
            .iter()
            .filter_map(|&pos| moved(&projection, pos as usize));
        moved.filter_map(|pos| pos.try_into().ok()).collect()
    }

    /// Changes whenever the place at the caret is shown in another way.
    pub(crate) fn display_stamp(&self) -> u64 {
        self.active
            .borrow()
            .as_ref()
            .map_or(0, |owner| owner.display.get_untracked())
    }

    /// The source byte at a position on screen.
    pub(crate) fn find_source_position(&self, shown: usize) -> Option<usize> {
        let active = self.active.borrow();
        active.as_ref()?.projection.borrow().source_position(shown)
    }

    /// The text that a search in the rich view reads, and the selection in it.
    pub(crate) fn find_rich_root(&self) -> Option<(Node, Range<usize>)> {
        let owner = self.active.borrow().as_ref().cloned()?;
        owner.refresh_external().ok()?;
        let state = owner.session.state();
        let shown = state.selection().from()..state.selection().to();
        let mut projection = owner.projection.try_borrow_mut().ok()?;
        let plain = projection.plain_ranges(&[shown]).pop()??;
        Some((projection.plain_doc().clone(), plain))
    }

    pub(crate) fn find_rich_scope(
        &self,
        source: &[Range<usize>],
    ) -> Result<Vec<Range<usize>>, String> {
        let active = self.active.borrow();
        let owner = active.as_ref().ok_or("正文视图尚未就绪")?;
        let mut projection = owner
            .projection
            .try_borrow_mut()
            .map_err(|_| "正文视图尚未就绪")?;
        projection.plainly(|projection| {
            source
                .iter()
                .map(|r| {
                    let start = projection
                        .rich_position(r.start)
                        .ok_or("选区起点暂不能映射至正文")?;
                    let end = projection
                        .rich_position(r.end)
                        .ok_or("选区终点暂不能映射至正文")?;
                    Ok(start.min(end)..start.max(end))
                })
                .collect()
        })
    }

    /// Selects a match. All blocks stay rendered until the next input to the
    /// editor, so that a walk through the matches moves no text.
    pub(crate) fn find_rich_select(
        &self,
        revision: u64,
        range: Range<usize>,
    ) -> Result<(), String> {
        let active = self.active.borrow();
        let owner = active.as_ref().ok_or("正文视图尚未就绪")?;
        owner.refresh_external()?;
        owner.show_plainly();
        owner.select_rich_range(revision, range, true)
    }

    /// Puts the caret at a source byte, as an entry of the outline or a
    /// bookmark does.
    pub(crate) fn go_to_source(
        &self,
        revision: u64,
        byte: usize,
        reveal: bool,
    ) -> Result<(), String> {
        let active = self.active.borrow();
        let owner = active.as_ref().ok_or("正文视图尚未就绪")?;
        owner.refresh_external()?;
        let at = owner
            .projection
            .borrow()
            .nearest_rich_position(byte)
            .ok_or("匹配位置暂不能映射为正文选区")?;
        owner.select_rich_range(revision, at..at, reveal)
    }
}

impl RichOwner {
    pub(super) fn select_rich_range(
        &self,
        revision: u64,
        range: Range<usize>,
        reveal: bool,
    ) -> Result<(), String> {
        let (snap, _) = self.native.search_snapshot()?;
        if snap.revision.0 != revision {
            return Err("正文已变化，请重新查找".into());
        }
        let bound = |pos, affinity| -> Result<usize, String> {
            let projection = self.projection.borrow();
            let source = projection
                .source_position(pos)
                .ok_or("匹配位置暂不能映射为正文选区")?;
            let nearest = snap
                .snap_source_offset(source, affinity)
                .map_err(|e| format!("{e:?}"))?;
            if nearest == source {
                Ok(pos)
            } else {
                projection
                    .rich_position(nearest)
                    .ok_or_else(|| "匹配位置暂不能映射为完整字素".into())
            }
        };
        let a = bound(range.start, texzi_document::Affinity::Before)?;
        let z = if range.is_empty() {
            a
        } else {
            bound(range.end, texzi_document::Affinity::After)?
        };
        let state = self.session.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), a, Some(z)));
        if reveal {
            tr.scroll_into_view();
        }
        self.dispatch(&self.session, tr)
    }
}
