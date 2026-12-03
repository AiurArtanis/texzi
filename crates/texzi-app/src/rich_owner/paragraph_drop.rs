//! A mounted block drop already describes an exact permutation. Move source
//! slices with their original EOLs and provenance instead of printing nodes.
use super::{
    EditorState, ExternalDocument, ExternalSnapshot, Projection, RichOwner, Transaction,
    TransactionOrigin, selection_matches,
};
use nsh_base::rich_editor::transform::ReplaceStep;

impl RichOwner {
    pub(super) fn commit_paragraph_drop(
        &self,
        current: &ExternalSnapshot,
        old: &EditorState,
        next: &EditorState,
        transactions: &[Transaction],
    ) -> Result<bool, String> {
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
        let insert_at = next.selection().from();
        if step(delete) != Some((start, start + size, 0))
            || step(insert) != Some((insert_at, insert_at, size))
        {
            return unsupported();
        }
        let p = self.projection.borrow();
        if old.doc() != &p.doc || !selection_matches(&p, old, &current.selections) {
            return Err(UNSAFE.into());
        }
        let (moved, neighbor) = if parent != path(after) {
            // A move between authored lists can carry a complete physical line,
            // including its own EOL. Never reindent or invent a list marker.
            if length != 1
                || !matches!(old_node.node().ty().name(), "listItem" | "taskItem")
                || before.parent().ty() != after.parent().ty()
            {
                return unsupported();
            }
            let original_at = if insert_at >= start {
                insert_at + size
            } else {
                insert_at
            };
            let destination = old.doc().resolve(original_at).map_err(|_| UNSAFE)?;
            let target_path = path(&destination);
            if parent.len() != target_path.len()
                || destination.parent().ty() != before.parent().ty()
            {
                return unsupported();
            }
            let source_spans = p.handle_sibling_spans(&parent).ok_or(UNSAFE)?;
            let target_spans = p.handle_sibling_spans(&target_path).ok_or(UNSAFE)?;
            let item = source_spans.get(src).ok_or(UNSAFE)?;
            cross_list_lines(
                &p.source,
                item,
                &target_spans,
                destination.index(destination.depth),
            )
            .ok_or(UNSAFE)?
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
            (moved, neighbor)
        };
        let down = moved.start < neighbor.start;
        let (l, r) = if down {
            (&moved, &neighbor)
        } else {
            (&neighbor, &moved)
        };
        let mut raw = String::with_capacity(p.source.len());
        for range in [
            0..l.start,
            r.clone(),
            l.end..r.start,
            l.clone(),
            r.end..p.source.len(),
        ] {
            raw.push_str(&p.source[range]);
        }
        let mut verified = Projection::parse_live(next.doc(), raw)?;
        if verified.doc != *next.doc() {
            return Err(UNSAFE.into());
        }
        let moved_to = if down { r.end - moved.len() } else { l.start };
        let mut selected = current.selections.clone();
        for (anchor, head) in &mut selected.ranges {
            for byte in [anchor, head] {
                if !(moved.start..=moved.end).contains(byte) {
                    return Err(UNSAFE.into());
                }
                *byte = moved_to + (*byte - moved.start);
            }
        }
        if !selection_matches(&verified, next, &selected) {
            return Err(UNSAFE.into());
        }
        drop(p);
        let applied = self.native.transpose_source_blocks(
            current.revision,
            current.view_epoch,
            moved,
            neighbor,
        )?;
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
    let neighbor = if moved.end < boundary {
        moved.end..boundary
    } else if boundary < moved.start {
        boundary..moved.start
    } else {
        return None;
    };
    Some((moved, neighbor))
}
