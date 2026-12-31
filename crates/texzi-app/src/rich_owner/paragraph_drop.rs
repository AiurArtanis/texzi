//! A mounted block drop already describes an exact permutation. Move source
//! slices with their original EOLs and provenance instead of printing nodes.
use super::{
    EditorState, ExternalDocument, ExternalSnapshot, Projection, RichOwner, Transaction,
    TransactionOrigin, Unfinished, selection_matches,
};
use nsh_base::rich_editor::transform::ReplaceStep;

impl RichOwner {
    pub(super) fn commit_paragraph_drop(
        &self,
        current: &ExternalSnapshot,
        old: &EditorState,
        next: &EditorState,
        transactions: &[Transaction],
    ) -> Result<bool, Unfinished> {
        let [tr] = transactions else { return Ok(false) };
        if tr.origin() != Some(&TransactionOrigin::Drop)
            || tr.get_meta("uiEvent").and_then(|v| v.as_str()) != Some("drop")
        {
            return Ok(false);
        }
        const UNSAFE: &str = "此段与邻块的源边界不能保真移动，已保留原文";
        let handle = tr.get_meta("nshBlockHandleDrop").and_then(|v| v.as_bool()) == Some(true);
        let unsupported = || {
            if handle {
                Err(UNSAFE.into())
            } else {
                Ok(false)
            }
        };
        let Some(old_node) = old.selection().as_node() else {
            // Ordinary text and pre-existing multi-block selections retain
            // their source-checked transaction path.
            return Ok(false);
        };
        let Some(new_node) = next.selection().as_node() else {
            return unsupported();
        };
        let before = old.selection().resolved_from();
        let after = next.selection().resolved_from();
        if !matches!(
            old_node.node().ty().name(),
            "paragraph"
                | "heading"
                | "listItem"
                | "taskItem"
                | "codeBlock"
                | "blockquote"
                | "table"
                | "horizontalRule"
        ) {
            return unsupported();
        }
        let path = |at: &nsh_base::rich_editor::model::ResolvedPos| {
            (0..at.depth).map(|d| at.index(d)).collect::<Vec<_>>()
        };
        let parent = path(before);
        if !old_node.node().ptr_eq(new_node.node()) {
            return unsupported();
        }
        let (src, dst) = (before.index(before.depth), after.index(after.depth));
        if src == dst && parent == path(after) {
            return unsupported();
        }
        let [delete, insert] = tr.steps.as_slice() else {
            return unsupported();
        };
        let step = |s: &nsh_base::rich_editor::transform::BoxStep| {
            s.as_any()
                .downcast_ref::<ReplaceStep>()
                .map(|r| (r.from, r.to, r.slice.content.size()))
        };
        let start = old.selection().from();
        let length = if tr
            .get_meta("nshFoldedSectionDrop")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            if !parent.is_empty() || old_node.node().ty().name() != "heading" {
                return unsupported();
            }
            let level = old_node
                .node()
                .attrs()
                .get("level")
                .and_then(|v| v.as_u64())
                .ok_or(UNSAFE)?;
            let mut count = 1;
            for i in src + 1..before.parent().child_count() {
                let child = before.parent().child(i);
                if child.ty().name() == "heading"
                    && child
                        .attrs()
                        .get("level")
                        .and_then(|v| v.as_u64())
                        .is_some_and(|v| v <= level)
                {
                    break;
                }
                count += 1;
            }
            count
        } else {
            1
        };
        if dst + length > after.parent().child_count()
            || (0..length).any(|i| {
                !before
                    .parent()
                    .child(src + i)
                    .ptr_eq(after.parent().child(dst + i))
            })
        {
            return unsupported();
        }
        let size = (src..src + length)
            .map(|i| before.parent().child(i).node_size())
            .sum::<usize>();
        let (df, dt, deleted_content) = step(delete).ok_or(UNSAFE)?;
        let (insert_at, insert_end, insert_size) = step(insert).ok_or(UNSAFE)?;
        let list_item =
            length == 1 && matches!(old_node.node().ty().name(), "listItem" | "taskItem");
        let empty_list = list_item
            && before.depth > 0
            && before.parent().child_count() == 1
            && df + 1 == start
            && dt == start + size + 1;
        let wrapped = list_item
            && next.selection().from() == insert_at + 1
            && insert_size == size + 2
            && after.parent().child_count() == 1;
        if deleted_content != 0
            || (!empty_list && (df, dt) != (start, start + size))
            || insert_end != insert_at
            || (!wrapped && (next.selection().from() != insert_at || insert_size != size))
        {
            return unsupported();
        }
        let p = self.projection.borrow();
        if old.doc() != &p.doc || !selection_matches(&p, old, &current.selections) {
            return Err(UNSAFE.into());
        }
        let plan = if parent != path(after) || empty_list || wrapped {
            if !list_item || before.parent().ty() != after.parent().ty() {
                return unsupported();
            }
            let origin = tr
                .get_meta("nshBlockInsertTarget")
                .and_then(|v| v.as_u64())
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(UNSAFE)?;
            if delete.get_map().map(origin, 1) != insert_at {
                return unsupported();
            }
            let target = old.doc().resolve(origin).map_err(|_| UNSAFE)?;
            let mut target_path = path(&target);
            let source_spans = p.handle_sibling_spans(&parent).ok_or(UNSAFE)?;
            let item = source_spans.get(src).ok_or(UNSAFE)?;
            let (moved, neighbor, target_indent) = if wrapped {
                if !matches!(target.parent().ty().name(), "listItem" | "taskItem")
                    || target.parent().child_count() != 1
                    || target.index(target.depth) != 1
                {
                    return unsupported();
                }
                let i = target_path.pop().ok_or(UNSAFE)?;
                let spans = p.handle_sibling_spans(&target_path).ok_or(UNSAFE)?;
                let leaf = spans.get(i).ok_or(UNSAFE)?;
                let (_, width) = list_indent(&p.source, leaf.start).ok_or(UNSAFE)?;
                let (a, b) = cross_list_lines(&p.source, item, std::slice::from_ref(leaf), 1)
                    .ok_or(UNSAFE)?;
                (a, b, width)
            } else {
                if target.parent().ty() != before.parent().ty() {
                    return unsupported();
                }
                let spans = p.handle_sibling_spans(&target_path).ok_or(UNSAFE)?;
                let i = target.index(target.depth);
                let exemplar = spans.get(i).or_else(|| spans.last()).ok_or(UNSAFE)?;
                let padding = list_indent(&p.source, exemplar.start).ok_or(UNSAFE)?.0;
                let (a, b) = cross_list_lines(&p.source, item, &spans, i).ok_or(UNSAFE)?;
                (a, b, padding)
            };
            let (old_indent, _) = list_indent(&p.source, item.start).ok_or(UNSAFE)?;
            let delta = target_indent as isize - old_indent as isize;
            let mut lines = Vec::new();
            if delta != 0 {
                let mut at = item.start;
                for line in p.source[item.clone()].split_inclusive('\n') {
                    if !line.bytes().all(|c| matches!(c, b' ' | b'\t' | b'\n')) {
                        if !line
                            .as_bytes()
                            .get(..old_indent)
                            .is_some_and(|s| s.iter().all(|&c| c == b' '))
                        {
                            return unsupported();
                        }
                        lines.push(at);
                    }
                    at += line.len();
                }
            }
            texzi_document::SourceSwap::reindent(moved, neighbor, &lines, delta)
                .map_err(|_| UNSAFE)?
        } else {
            let lo = src.min(dst);
            let hi = src.max(dst) + length - 1;
            let spans = if parent.is_empty() {
                let blocks = p.blocks.get(lo..=hi).ok_or(UNSAFE)?;
                if blocks
                    .iter()
                    .any(|b| b.frontmatter.is_some() || b.source.is_empty() || b.opaque)
                {
                    return Err(UNSAFE.into());
                }
                (lo..=hi)
                    .map(|i| p.handle_root_span(i))
                    .collect::<Option<Vec<_>>>()
                    .ok_or(UNSAFE)?
            } else {
                let all = p.handle_sibling_spans(&parent).ok_or(UNSAFE)?;
                all.get(lo..=hi).ok_or(UNSAFE)?.to_vec()
            };
            if spans.windows(2).any(|pair| {
                p.source.get(pair[0].end..pair[1].start).is_none_or(|s| {
                    !s.bytes().all(|ch| {
                        matches!(ch, b' ' | b'\t' | b'\n') || !parent.is_empty() && ch == b'>'
                    })
                })
            }) {
                return Err(UNSAFE.into());
            }
            let moved = spans[src - lo].start..spans[src - lo + length - 1].end;
            let neighbor = if src < dst {
                spans[length].start..spans[dst - lo + length - 1].end
            } else {
                spans[0].start..spans[src - lo - 1].end
            };
            texzi_document::SourceSwap::reindent(moved, neighbor, &[], 0).map_err(|_| UNSAFE)?
        };
        let raw = plan.preview(&p.source).ok_or(UNSAFE)?;
        let mut verified = Projection::parse_live(next.doc(), raw)?;
        if verified.doc != *next.doc() {
            return Err(UNSAFE.into());
        }
        let mut selected = current.selections.clone();
        for (anchor, head) in &mut selected.ranges {
            for byte in [anchor, head] {
                *byte = plan.selected_offset(*byte).ok_or(UNSAFE)?;
            }
        }
        if !selection_matches(&verified, next, &selected) {
            return Err(UNSAFE.into());
        }
        drop(p);
        let applied = self
            .native
            .move_source_block(current.revision, current.view_epoch, plan)
            .map_err(Unfinished::Rejected)?;
        verified.generated_spaces = self
            .native
            .generated_heading_spaces(applied.snapshot.revision);
        self.epoch.set(applied.snapshot.view_epoch);
        *self.projection.borrow_mut() = verified;
        self.revision.set(applied.snapshot.revision);
        self.session.commit(next.clone(), transactions);
        self.update_slash(&self.session, transactions);
        self.native.notify();
        self.status.set(String::new());
        Ok(true)
    }
}

/// Rotate complete authored lines between two list parents. If either line
/// reaches EOF, take the preceding separator instead: no final EOL is invented.
fn cross_list_lines(
    source: &str,
    item: &std::ops::Range<usize>,
    targets: &[std::ops::Range<usize>],
    index: usize,
) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let after = |end: usize| (source.as_bytes().get(end) == Some(&b'\n')).then_some(end + 1);
    let before = |start: usize| {
        start
            .checked_sub(1)
            .filter(|p| source.as_bytes().get(*p) == Some(&b'\n'))
    };
    let next = targets.get(index);
    let end = targets.last()?.end;
    let trailing = after(item.end).zip(next.map(|s| s.start).or_else(|| after(end)));
    let (moved, boundary) = if let Some((stop, boundary)) = trailing {
        (item.start..stop, boundary)
    } else {
        let boundary = match next {
            Some(next) => before(next.start)?,
            None => end,
        };
        (before(item.start)?..item.end, boundary)
    };
    let neighbor = if boundary == moved.start || boundary == moved.end {
        moved.end..moved.end
    } else if moved.end < boundary {
        moved.end..boundary
    } else if boundary < moved.start {
        boundary..moved.start
    } else {
        return None;
    };
    Some((moved, neighbor))
}

/// Read the physical marker and content columns; a task checkbox is content.
fn list_indent(source: &str, start: usize) -> Option<(usize, usize)> {
    let line = source.get(start..)?.split('\n').next()?.as_bytes();
    let indent = line.iter().take_while(|&&c| c == b' ').count();
    let tail = line.get(indent..)?;
    let marker = if matches!(tail.first()?, b'-' | b'+' | b'*') {
        1
    } else {
        let n = tail.iter().take_while(|c| c.is_ascii_digit()).count();
        if !(1..=9).contains(&n) || !matches!(tail.get(n)?, b'.' | b')') {
            return None;
        }
        n + 1
    };
    let spaces = tail[marker..].iter().take_while(|&&c| c == b' ').count();
    (1..=4)
        .contains(&spaces)
        .then_some((indent, indent + marker + spaces))
}
