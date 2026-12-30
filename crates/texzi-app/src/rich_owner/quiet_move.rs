//! Reorder sibling blocks by identity. Quiet owns the operation; source ranges
//! carry the untouched author spelling and Store owns the single history entry.
use super::{
    EditorState, EditorStateConfig, ExternalDocument, Node, Projection, RichOwner,
    restored_selection, selection_matches,
};
use nsh_base::rich_editor::model::{Fragment, ResolvedPos};
use quiet_core::{
    editor::core::Core,
    model::{Block, BlockKind, Document, RichText},
};
use std::ops::Range;

#[cfg(test)]
mod tests;

struct Siblings {
    path: Vec<usize>,
    first: usize,
    last: usize,
    other: usize,
}

fn group(at: &ResolvedPos) -> Option<(Vec<usize>, usize)> {
    for depth in (0..=at.depth).rev() {
        let node = at.node(depth);
        match node.ty().name() {
            "doc" | "blockquote" | "bulletList" | "orderedList" | "taskList" => {
                let index = at.index(depth);
                return (index < node.child_count())
                    .then(|| ((0..depth).map(|d| at.index(d)).collect(), index));
            }
            // A GFM cell contains one inline paragraph. Its contents never
            // move a row or escape into the surrounding document.
            "table" | "tableCell" | "tableHeader" | "tableRow" => return None,
            _ => {}
        }
    }
    None
}

fn child_at<'a>(mut node: &'a Node, path: &[usize]) -> Option<&'a Node> {
    for &index in path {
        node = node.maybe_child(index)?;
    }
    Some(node)
}

// Convert only participating siblings. Quiet needs their real block kinds
// and identity; labels, inline marks and child byte ranges stay in the source.
fn quiet_sibling(node: &Node, parent: &Node, raw: Option<&str>) -> Option<Block> {
    let kind = match node.ty().name() {
        "paragraph" => BlockKind::Text,
        "heading" => BlockKind::Heading {
            level: node.attrs().get("level")?.as_u64()?.try_into().ok()?,
            seq_auto: false,
        },
        "codeBlock" => BlockKind::Code {
            lang: node
                .attrs()
                .get("language")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
            caption: None,
            wrap: false,
            show_code: false,
        },
        "horizontalRule" => BlockKind::Divider,
        "taskItem" => BlockKind::Todo {
            done: node.attrs().get("checked")?.as_bool()?,
        },
        "listItem" if parent.ty().name() == "orderedList" => BlockKind::Ordered { seq: None },
        "listItem" => BlockKind::Bullet,
        // A single NSH list wrapper represents as many Quiet siblings as it
        // has items. Do not move an entire multi-item list in place of one.
        "bulletList" | "orderedList" | "taskList" if node.child_count() == 1 => {
            return quiet_sibling(node.child(0), node, raw);
        }
        "bulletList" | "orderedList" | "taskList" => return None,
        _ => {
            let mut blocks = quiet_core::markdown::parse_file(raw?, "", None).blocks;
            return (blocks.len() == 1).then(|| blocks.remove(0));
        }
    };
    Some(Block::new(kind, RichText::plain(node.text_content())))
}

impl Siblings {
    fn for_state(state: &EditorState, p: &Projection, down: bool) -> Option<Self> {
        let selection = state.selection();
        let (path, first) = group(selection.resolved_from())?;
        let (last_path, last) = if selection.as_node().is_some() {
            (path.clone(), first)
        } else {
            group(selection.resolved_to())?
        };
        if path != last_path {
            return None;
        }
        let parent = child_at(state.doc(), &path)?;
        let other = if down {
            last.checked_add(1)?
        } else {
            first.checked_sub(1)?
        };
        if other >= parent.child_count() {
            return None;
        }
        if parent.content().children()[first.min(other)..=last.max(other)]
            .iter()
            .any(|node| {
                matches!(node.ty().name(), "bulletList" | "orderedList" | "taskList")
                    && node.child_count() > 1
            })
        {
            return None;
        }
        if path.is_empty() {
            let span = &p.blocks[first.min(other)..=last.max(other)];
            if span
                .iter()
                .any(|block| block.source.is_empty() || block.frontmatter.is_some())
            {
                return None;
            }
        }
        Some(Self {
            path,
            first,
            last,
            other,
        })
    }

    fn plan(&self, p: &Projection) -> Option<(Range<usize>, Range<usize>, Node)> {
        let parent = child_at(&p.doc, &self.path)?;
        let start = self.first.min(self.other);
        let end = self.last.max(self.other);
        let blocks: Vec<_> = (start..=end)
            .map(|i| {
                let raw = self
                    .path
                    .is_empty()
                    .then(|| &p.source[p.blocks[i].source.clone()]);
                quiet_sibling(parent.child(i), parent, raw)
            })
            .collect::<Option<_>>()?;
        let ids: Vec<_> = blocks.iter().map(|b| b.id).collect();
        let mut core = Core::new(Document {
            blocks,
            ..Default::default()
        });
        core.select_blocks(ids[self.first - start], ids[self.last - start]);
        let selected = core.selected_blocks();
        if selected != ids[self.first - start..=self.last - start] {
            return None;
        }
        let down = self.other > self.last;
        let target = if down {
            *selected.first()?
        } else {
            *selected.last()?
        };
        core.move_block(ids[self.other - start], target, !down);
        let mut children = parent.content().children().to_vec();
        let originals = &parent.content().children()[start..=end];
        let slots: std::collections::HashMap<_, _> =
            ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        if core.doc.blocks.len() != originals.len() {
            return None;
        }
        for (output, moved) in children[start..=end].iter_mut().zip(&core.doc.blocks) {
            *output = originals[*slots.get(&moved.id)?].clone();
        }
        let mut updated = parent.copy(Fragment::from(children));
        for depth in (0..self.path.len()).rev() {
            let node = child_at(&p.doc, &self.path[..depth])?;
            updated = node.copy(node.content().replace_child(self.path[depth], updated));
        }
        let (first, last, other) = if self.path.is_empty() {
            (
                p.blocks[self.first].source.clone(),
                p.blocks[self.last].source.clone(),
                p.blocks[self.other].source.clone(),
            )
        } else {
            let spans = p.handle_sibling_spans(&self.path)?;
            (
                spans.get(self.first)?.clone(),
                spans.get(self.last)?.clone(),
                spans.get(self.other)?.clone(),
            )
        };
        Some((first.start..last.end, other, updated))
    }
}

/// Whether the selected blocks have a neighbour to change places with.
pub(crate) fn blocks_can_move(state: &EditorState, p: &Projection, down: bool) -> bool {
    Siblings::for_state(state, p, down).is_some()
}

impl RichOwner {
    pub(crate) fn can_move_quiet_blocks(&self, down: bool) -> bool {
        !self.native.is_composing()
            && self
                .plain_context(|state, p| blocks_can_move(state, p, down))
                .unwrap_or(false)
    }

    pub(crate) fn move_quiet_blocks(&self, down: bool) -> Result<bool, String> {
        if self.native.is_composing() {
            return Ok(false);
        }
        let current = self.native.snapshot()?;
        let state = self.session.state();
        let p = self.projection.borrow();
        if current.revision != self.revision.get_untracked()
            || current.view_epoch != self.epoch.get()
            || state.doc() != &p.doc
            || !selection_matches(&p, &state, &current.selections)
        {
            return Err("富文本选区已更改，请在当前正文重试".into());
        }
        let Some(siblings) = Siblings::for_state(&state, &p, down) else {
            return Ok(false);
        };
        let (moving, neighbor, expected) = siblings.plan(&p).ok_or("当前块的源边界不能保真移动")?;
        let (l, r) = if down {
            (&moving, &neighbor)
        } else {
            (&neighbor, &moving)
        };
        if l.is_empty() || r.is_empty() || l.end > r.start || r.end > p.source.len() {
            return Err("相邻块没有独立的源边界".into());
        }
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
        let mut projected = Projection::parse(state.schema(), raw)?;
        if projected.doc != expected {
            return Err("移动会改变邻块的 Markdown 结构，已保留原文".into());
        }
        let target_start = if down { r.end - l.len() } else { l.start };
        let mut after = current.selections.clone();
        for (a, h) in &mut after.ranges {
            for point in [a, h] {
                if !(moving.start..=moving.end).contains(point) {
                    return Err("选择超出可移动块".into());
                }
                *point = target_start + (*point - moving.start);
            }
        }
        let selection = restored_selection(&projected, &after).ok_or("移动后选区不能映射到正文")?;
        let next = EditorState::create(
            EditorStateConfig::new(state.schema().clone())
                .doc(projected.doc.clone())
                .plugins(state.plugins().to_vec())
                .selection(selection),
        )
        .map_err(|e| e.to_string())?;
        if !selection_matches(&projected, &next, &after) {
            return Err("移动后无法保留精确选区".into());
        }
        drop(p);
        let update = self.native.transpose_source_blocks(
            current.revision,
            current.view_epoch,
            moving,
            neighbor,
        )?;
        if update.snapshot.revision == current.revision {
            return Ok(false);
        }
        projected.generated_spaces = self
            .native
            .generated_heading_spaces(update.snapshot.revision);
        self.epoch.set(update.snapshot.view_epoch);
        *self.projection.borrow_mut() = projected;
        self.revision.set(update.snapshot.revision);
        self.session.update_state(next);
        self.native.notify();
        self.status.set(String::new());
        Ok(true)
    }
}
