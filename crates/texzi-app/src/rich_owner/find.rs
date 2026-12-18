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

impl ModeGate {
    pub(crate) fn find_source_position(&self, rich: usize) -> Option<usize> {
        let active = self.active.borrow();
        active.as_ref()?.projection.borrow().source_position(rich)
    }

    pub(crate) fn find_rich_root(&self) -> Option<(Node, Range<usize>)> {
        let active = self.active.borrow();
        let owner = active.as_ref()?;
        owner.refresh_external().ok()?;
        let state = owner.session.state();
        Some((
            state.doc().clone(),
            state.selection().from()..state.selection().to(),
        ))
    }
    pub(crate) fn find_rich_scope(
        &self,
        source: &[Range<usize>],
    ) -> Result<Vec<Range<usize>>, String> {
        let active = self.active.borrow();
        let owner = active.as_ref().ok_or("正文视图尚未就绪")?;
        let projection = owner.projection.borrow();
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
    }
    pub(crate) fn find_rich_select(
        &self,
        revision: u64,
        range: Range<usize>,
    ) -> Result<(), String> {
        self.select_rich_range(revision, range, true)
    }

    pub(crate) fn select_outline_heading(&self, revision: u64, pos: usize) -> Result<(), String> {
        self.select_rich_range(revision, pos..pos, false)
    }

    fn select_rich_range(
        &self,
        revision: u64,
        range: Range<usize>,
        reveal: bool,
    ) -> Result<(), String> {
        let active = self.active.borrow();
        let owner = active.as_ref().ok_or("正文视图尚未就绪")?;
        owner.refresh_external()?;
        let (snap, _) = owner.native.search_snapshot()?;
        if snap.revision.0 != revision {
            return Err("正文已变化，请重新查找".into());
        }
        let bound = |pos, affinity| -> Result<usize, String> {
            let projection = owner.projection.borrow();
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
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), a, Some(z)));
        if reveal {
            tr.scroll_into_view();
        }
        owner.dispatch(&owner.session, tr)
    }
}
