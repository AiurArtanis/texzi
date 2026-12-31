//! Per-view folds. The editor state always contains the full document and
//! its original positions. Only the renderer's child lists and geometry
//! omit hidden blocks.
use std::{collections::HashMap, ops::Range};

use super::{
    controller::{BlockItem, Rv, Tree},
    geometry::DOC,
};
use crate::rich_editor::{
    model::{Fragment, Node, Slice},
    state::{EditorState, Selection, TextSelection, Transaction, TransactionOrigin},
    tables::table_role,
    transform::ReplaceStep,
};

#[derive(Clone)]
pub(super) struct Span {
    id: u64,
    parent: u64,
    children: Range<usize>,
    range: Range<usize>,
    caret: usize,
    heading: bool,
}

#[derive(Default)]
pub(super) struct Folds {
    closed: HashMap<u64, Node>,
    originals: HashMap<u64, Vec<BlockItem>>,
    spans: Vec<Span>,
    outer: Vec<Span>,
}

impl Folds {
    pub(super) fn restore(&mut self, lanes: &mut HashMap<u64, Vec<BlockItem>>) {
        for (parent, all) in self.originals.drain() {
            lanes.insert(parent, all);
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.closed.is_empty()
    }

    pub(super) fn hidden(&self) -> Vec<Range<usize>> {
        self.outer.iter().map(|span| span.range.clone()).collect()
    }

    pub(super) fn covering(&self, pos: usize) -> Option<&Span> {
        let i = self
            .outer
            .partition_point(|span| span.range.start <= pos)
            .checked_sub(1)?;
        self.outer.get(i).filter(|span| span.range.contains(&pos))
    }

    fn selected_visible_slice(&self, state: &EditorState) -> Option<Slice> {
        let selected = state.selection();
        let mut covered = self
            .outer
            .iter()
            .rev()
            .filter(|s| s.range.start < selected.to() && selected.from() < s.range.end)
            .peekable();
        if covered.peek().is_none() {
            return Some(selected.content());
        }
        // This transform is never dispatched. Mapping the selection through
        // copies of the visible slots preserves inline marks and open depths.
        let mut visible = state.tr();
        for span in covered {
            visible.delete(span.range.start, span.range.end).ok()?;
        }
        Some(selected.map(visible.doc(), &visible.mapping).content())
    }

    fn changed_spans(&self, tr: &Transaction) -> Vec<u64> {
        if self.outer.is_empty() || !tr.doc_changed() {
            return Vec::new();
        }
        self.spans
            .iter()
            .filter_map(|s| {
                let mut r = s.range.clone();
                for step in &tr.steps {
                    let map = step.get_map();
                    let mut any = false;
                    let mut touches = false;
                    map.for_each(|a, b, _, _| {
                        any = true;
                        touches |=
                            (a < r.end && r.start < b) || (a == b && r.start < a && a < r.end);
                    });
                    // Mark and attribute steps can change content without moving
                    // positions. Inspect their affected old slice as well.
                    if !any {
                        let json = step.to_json();
                        let number = |key: &str| {
                            json.get(key)?
                                .as_u64()
                                .and_then(|n| usize::try_from(n).ok())
                        };
                        touches = match (number("from"), number("to"), number("pos")) {
                            (Some(a), Some(b), _) => a < r.end && r.start < b,
                            (_, _, Some(p)) => r.contains(&p),
                            _ => true,
                        }
                    }
                    if touches {
                        return Some(s.id);
                    }
                    r = map.map(r.start, 1)..map.map(r.end, -1);
                }
                None
            })
            .collect()
    }

    /// Quiet joins the selected visible blocks and retains the intervening
    /// folded blocks. A single top-level text replacement has an unambiguous
    /// split: replace the start's tail and delete the selected visible
    /// siblings, leaving the closed subtrees in their original order.
    fn visible_replacement(&self, state: &EditorState, input: &Transaction) -> Option<Transaction> {
        let [step] = input.steps.as_slice() else {
            return None;
        };
        // Plugin transactions such as input rules can describe a separate
        // undo boundary. Replaying an unknown rule with different steps
        // would make its history witness refer to the wrong source range.
        if input.meta_entries().any(|(key, _)| {
            !matches!(
                key,
                "composition" | "paste" | "uiEvent" | "addToHistory" | "closeHistory"
            )
        }) {
            return None;
        }
        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
        let sel = state.selection();
        if sel.as_text().is_none()
            || step.from != sel.from()
            || step.to != sel.to()
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || step.slice.content.iter().any(|n| !n.is_inline())
        {
            return None;
        }
        let doc = state.doc();
        let first = doc.resolve(step.from).ok()?;
        let last = doc.resolve(step.to).ok()?;
        if first.depth != 1
            || last.depth != 1
            || first.index(0) >= last.index(0)
            || !first.parent().inline_content()
            || !last.parent().inline_content()
            || self.covering(step.from).is_some()
            || self.covering(step.to).is_some()
        {
            return None;
        }
        let suffix = last
            .parent()
            .content()
            .cut(last.parent_offset, last.parent().content().size());
        let mut tr = state.tr();
        let mut pos = first.after(1);
        let mut delete: Vec<Range<usize>> = Vec::new();
        for i in first.index(0) + 1..=last.index(0) {
            let node = doc.child(i);
            let end = pos + node.node_size();
            if self.covering(pos).is_none() {
                if !node.is_textblock() {
                    return None;
                }
                if let Some(prev) = delete.last_mut().filter(|r| r.end == pos) {
                    prev.end = end
                } else {
                    delete.push(pos..end)
                }
            }
            pos = end;
        }
        for r in delete.into_iter().rev() {
            tr.delete(r.start, r.end).ok()?;
        }
        tr.replace_with(step.from, first.end(1), step.slice.content.append(&suffix))
            .ok()?;
        let caret = step.from + step.slice.content.size();
        tr.set_selection(TextSelection::create(tr.doc(), caret, None));
        tr.set_origin(input.origin().cloned().unwrap_or(TransactionOrigin::User));
        for (key, value) in input.meta_entries() {
            tr.set_meta(key, value.clone());
        }
        tr.set_meta(
            "nshFoldVisibleEdit",
            serde_json::json!([step.from, step.to, step.slice.content.size()]),
        );
        tr.scroll_into_view();
        self.changed_spans(&tr).is_empty().then_some(tr)
    }
}

pub(super) fn control_label(node: &Node, closed: bool) -> nsh_core::prelude::SharedString {
    let action = if closed {
        "展开正文"
    } else {
        "折叠正文"
    };
    let text = if node.inline_content() {
        Some(node)
    } else {
        node.first_child()
    };
    let title: String = text
        .into_iter()
        .flat_map(|n| n.content().iter())
        .filter_map(Node::text)
        .flat_map(str::chars)
        .take(32)
        .collect();
    if title.is_empty() {
        action.into()
    } else {
        format!("{action} · {title}").into()
    }
}

fn level(node: &Node) -> Option<u64> {
    (node.ty().name() == "heading")
        .then(|| node.attrs().get("level")?.as_u64())
        .flatten()
}

// The Markdown rich importer represents an alert as an ordinary blockquote.
// A normal quotation can still contain foldable headings and lists.
pub(super) fn excludes_descendants(state: &EditorState, node: &Node) -> bool {
    if table_role(node.ty()).is_some() || node.ty().name() == "callout" {
        return true;
    }
    if node.ty().name() != "blockquote" {
        return false;
    }
    let Some(first) = node
        .first_child()
        .and_then(Node::first_child)
        .and_then(Node::text)
    else {
        return false;
    };
    let line = first.trim_start();
    line.starts_with("💡 ")
        || line.split_once(' ').is_some_and(|(marker, _)| {
            !marker.is_ascii()
                && state
                    .plugins()
                    .iter()
                    .any(|p| p.is_outline_callout_emoji(marker))
        })
        || line
            .strip_prefix("[!")
            .and_then(|s| s.split_once(']'))
            .is_some_and(|(kind, _)| {
                !kind.is_empty()
                    && !kind.ends_with('-')
                    && kind
                        .bytes()
                        .all(|ch| ch.is_ascii_alphabetic() || ch == b'-')
            })
}

fn target(tree: &Tree, state: &EditorState, id: u64) -> Option<Span> {
    let doc = state.doc();
    let pos = tree.pos(id)?;
    let at = doc.resolve(pos).ok()?;
    let node = at.node_after()?;
    if (1..=at.depth).any(|d| {
        let n = at.node(d);
        excludes_descendants(state, n)
    }) {
        return None;
    }
    if let Some(lvl) = level(&node) {
        let parent = if at.depth == 0 {
            DOC
        } else {
            tree.id_at(at.before(at.depth))?
        };
        let start = at.index(at.depth) + 1;
        let mut end = pos + node.node_size();
        let mut next = start;
        while next < at.parent().child_count() {
            let sibling = at.parent().child(next);
            if level(sibling).is_some_and(|l| l <= lvl) {
                break;
            }
            end += sibling.node_size();
            next += 1;
        }
        let first = pos + node.node_size();
        return Some(Span {
            id,
            parent,
            children: start..next,
            range: first..end,
            caret: first - 1,
            heading: true,
        });
    }
    let first = node.first_child()?;
    if !matches!(node.ty().name(), "listItem" | "taskItem")
        || node.child_count() < 2
        || !first.is_textblock()
    {
        return None;
    }
    let start = pos + 1 + first.node_size();
    Some(Span {
        id,
        parent: id,
        children: 1..node.child_count(),
        range: start..pos + node.node_size() - 1,
        caret: start - 1,
        heading: false,
    })
}

pub(super) fn filter_tree(tree: &mut Tree, state: &EditorState) {
    let doc = state.doc();
    let mut folds = std::mem::take(&mut tree.folds);
    folds.spans.clear();
    folds.outer.clear();
    folds.closed.retain(|&id, owner| {
        let Some(pos) = tree.pos(id) else {
            return false;
        };
        // A replacement may reuse a renderer's ID at the same row. Only
        // preserve a fold while the owning node still has the same identity
        // or content. This also avoids applying a stale control after undo.
        if doc
            .node_at(pos)
            .is_none_or(|n| !n.ptr_eq(owner) && n != *owner)
        {
            return false;
        }
        let Some(span) = target(tree, state, id) else {
            return false;
        };
        if !span.range.is_empty() {
            folds.spans.push(span);
        }
        true
    });
    folds
        .spans
        .sort_unstable_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
    let mut omitted: HashMap<u64, Vec<Range<usize>>> = HashMap::new();
    for span in &folds.spans {
        omitted
            .entry(span.parent)
            .or_default()
            .push(span.children.clone());
        if folds
            .outer
            .last()
            .is_none_or(|prev| prev.range.end <= span.range.start)
        {
            folds.outer.push(span.clone());
        }
    }
    for (parent, ranges) in omitted {
        let Some(children) = tree.children.get_mut(&parent) else {
            continue;
        };
        let mut visible = Vec::with_capacity(children.len().saturating_sub(ranges[0].len()));
        let mut i = 0;
        for range in ranges {
            if range.start > i {
                visible.extend_from_slice(&children[i..range.start]);
            }
            i = i.max(range.end);
        }
        visible.extend_from_slice(&children[i..]);
        folds
            .originals
            .insert(parent, std::mem::replace(children, visible));
    }
    tree.folds = folds;
}

impl Rv {
    /// A handle on a closed root heading carries its complete section. This
    /// transaction alone can move hidden blocks: they come verbatim from the
    /// current document in a closed slice, never from an input payload.
    pub(super) fn drop_closed_heading(
        &self,
        state: &EditorState,
        (from, header_end): (usize, usize),
        pos: usize,
    ) -> bool {
        let tree = self.tree.borrow();
        let Some(id) = tree.id_at(from) else {
            return false;
        };
        let Some(span) = tree.folds.spans.iter().find(|s| s.id == id && s.heading) else {
            return false;
        };
        let to = span.range.end;
        if span.parent != DOC
            || span.range.start != header_end
            || (from..=to).contains(&pos)
            || tree.folds.covering(pos).is_some()
            || state.selection().as_node().is_none()
            || state.selection().from() != from
            || state.selection().to() != header_end
        {
            return true;
        }
        drop(tree);
        let Ok(target) = state.doc().resolve(pos) else {
            return true;
        };
        if target.depth != 0 {
            return true;
        }
        let Ok(section) = state.doc().slice(from, to, false) else {
            return true;
        };
        let mut tr = state.tr();
        if tr.delete(from, to).is_err() {
            return true;
        }
        let dest = tr.mapping.map(pos, 1);
        if tr.replace(dest, dest, section).is_err() {
            return true;
        }
        tr.set_selection(crate::rich_editor::state::NodeSelection::create(
            tr.doc(),
            dest,
        ));
        tr.set_origin(TransactionOrigin::Drop);
        tr.set_meta("uiEvent", "drop".into());
        tr.set_meta("nshBlockHandleDrop", true.into());
        tr.set_meta("nshFoldedSectionDrop", true.into());
        let expected = tr.doc().clone();
        if self.session.dispatch(tr).is_ok() {
            let accepted = self.session.state();
            if expected.ptr_eq(accepted.doc()) {
                self.sync_tree(&accepted);
                let mut tree = self.tree.borrow_mut();
                if let Some(id) = tree.id_at(dest)
                    && let Some(heading) = accepted.doc().node_at(dest)
                    && tree.folds.closed.insert(id, heading).is_none()
                {
                    drop(tree);
                    self.refresh_folds(&accepted);
                }
            }
        }
        true
    }

    pub(super) fn visible_clipboard_slice(&self, state: &EditorState) -> Option<Slice> {
        if !self.props.outline_folding.get_untracked() {
            return Some(state.selection().content());
        }
        self.tree.borrow().folds.selected_visible_slice(state)
    }

    // Track an edited owner's opening token only across an accepted local
    // transaction. Never transfer an old renderer id to a replacement block.
    pub(super) fn folded_owners_after(&self, tr: &Transaction) -> Vec<(u64, usize, Node)> {
        let tree = self.tree.borrow();
        tree.folds
            .closed
            .iter()
            .filter_map(|(&id, old)| {
                let before = tree.pos(id)?;
                let to = tr.mapping.map_result(before, 1);
                if to.deleted {
                    return None;
                }
                let new = tr.doc().node_at(to.pos)?;
                (!new.ptr_eq(old) && new.same_markup(old)).then_some((id, to.pos, new))
            })
            .collect()
    }
    pub(super) fn accept_folded_owners(&self, anticipated: Vec<(u64, usize, Node)>) {
        if anticipated.is_empty() {
            return;
        }
        let state = self.session.state();
        let mut tree = self.tree.borrow_mut();
        for (id, at, node) in anticipated {
            if let Some(accepted) = state.doc().node_at(at)
                && (accepted.ptr_eq(&node) || accepted == node)
                && let Some(saved) = tree.folds.closed.get_mut(&id)
            {
                *saved = accepted;
            }
        }
    }

    pub(super) fn folded_edit(&self, tr: Transaction) -> Option<(Transaction, Vec<u64>)> {
        if !self.props.outline_folding.get_untracked() || !tr.doc_changed() {
            return Some((tr, Vec::new()));
        }
        self.fold_notice.set(false);
        let tree = self.tree.borrow();
        let affected = tree.folds.changed_spans(&tr);
        if affected.is_empty() {
            return Some((tr, Vec::new()));
        }
        let state = self.session.state();
        if let Some(safe) = tree.folds.visible_replacement(&state, &tr) {
            return Some((safe, affected));
        }
        drop(tree);
        self.reveal_refused_edit(affected);
        None
    }

    pub(super) fn reveal_refused_edit(&self, affected: Vec<u64>) {
        let mut tree = self.tree.borrow_mut();
        for id in affected {
            tree.folds.closed.remove(&id);
        }
        drop(tree);
        self.refresh_folds(&self.session.state());
        self.fold_notice.set(true);
    }

    pub(super) fn redirect_folded_split(&self, state: &EditorState, tr: &Transaction) -> bool {
        if !self.props.outline_folding.get_untracked() {
            return false;
        }
        let [step] = tr.steps.as_slice() else {
            return false;
        };
        let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() else {
            return false;
        };
        step.from == state.selection().head()
            && step.to == step.from
            && step.slice.open_start == 1
            && step.slice.open_end == 1
            && self.enter_after_folded_heading(state)
    }

    pub(super) fn enter_after_folded_heading(&self, state: &EditorState) -> bool {
        if !self.props.outline_folding.get_untracked() || !state.selection().empty() {
            return false;
        }
        let tree = self.tree.borrow();
        let sel = state.selection().resolved_head();
        if sel.depth == 0
            || sel.parent_offset != sel.parent().content().size()
            || level(sel.parent()).is_none()
        {
            return false;
        }
        let Some(span) = tree.id_at(sel.before(sel.depth)).and_then(|id| {
            tree.folds
                .closed
                .contains_key(&id)
                .then(|| target(&tree, state, id))
                .flatten()
        }) else {
            return false;
        };
        if !span.heading {
            return false;
        }
        drop(tree);
        let mut tr = state.tr();
        let pos = span.range.end;
        if tr
            .insert_node(pos, sel.parent().copy(Fragment::empty()))
            .is_err()
        {
            return false;
        }
        tr.set_selection(TextSelection::create(tr.doc(), pos + 1, None));
        tr.set_origin(TransactionOrigin::User).scroll_into_view();
        self.dispatch(tr);
        true
    }
    pub(super) fn collapsed_block_positions(&self) -> Vec<u32> {
        let tree = self.tree.borrow();
        let mut positions: Vec<_> = tree
            .folds
            .closed
            .keys()
            .filter_map(|&id| u32::try_from(tree.pos(id)?).ok())
            .collect();
        positions.sort_unstable();
        positions
    }

    pub(super) fn restore_collapsed_blocks(&self, state: &EditorState) {
        if !self.props.outline_folding.get_untracked() {
            return;
        }
        let positions = self.props.initial_collapsed_blocks.get_untracked();
        if positions.is_empty() {
            return;
        }
        let mut tree = self.tree.borrow_mut();
        let selection = state.selection();
        let anchor = selection.anchor();
        let head = if selection.as_node().is_some() {
            selection.from()
        } else {
            selection.head()
        };
        for position in positions {
            let pos = position as usize;
            let Some(id) = tree.id_at(pos) else { continue };
            let Some(span) = target(&tree, state, id) else {
                continue;
            };
            if span.range.contains(&anchor) || span.range.contains(&head) {
                continue;
            }
            if let Some(node) = state.doc().node_at(pos) {
                tree.folds.closed.insert(id, node);
            }
        }
        let needs_refresh = !tree.folds.closed.is_empty();
        drop(tree);
        if needs_refresh {
            self.sync_tree(state);
        }
    }

    pub(super) fn fold_button(&self, id: u64) -> Option<bool> {
        if !self.props.outline_folding.get_untracked() {
            return None;
        }
        let tree = self.tree.borrow();
        let state = self.st.borrow();
        let at = state.doc().resolve(tree.pos(id)?).ok()?;
        let node = at.node_after()?;
        if level(&node).is_none()
            && !(matches!(node.ty().name(), "listItem" | "taskItem")
                && node.child_count() > 1
                && node.first_child().is_some_and(Node::is_textblock))
        {
            return None;
        }
        if (1..=at.depth).any(|d| excludes_descendants(&state, at.node(d))) {
            return None;
        }
        Some(tree.folds.closed.contains_key(&id))
    }

    fn refresh_folds(&self, state: &EditorState) {
        self.cancel_thumb();
        self.block_heights
            .borrow_mut()
            .reset_layout(nsh_core::element::pixel_ratio());
        self.block_heights_rev.update(|r| *r += 1);
        self.block_layout.update(|v| *v += 1);
        self.sync_tree(state);
        // Hidden text has no place, so its decorations were held back.
        self.sync_marks();
        self.doc_rev.update(|v| *v += 1);
        self.layout_rev.update(|v| *v += 1);
    }

    pub(super) fn toggle_fold(&self, id: u64) {
        let state = self.session.state();
        if self.session.composing() || !self.props.outline_folding.get_untracked() {
            return;
        }
        self.fold_notice.set(false);
        let closing = {
            let mut tree = self.tree.borrow_mut();
            let Some(span) = target(&tree, &state, id) else {
                return;
            };
            if tree.folds.closed.remove(&id).is_some() {
                None
            } else {
                let owner = state.doc().node_at(tree.pos(id).unwrap()).unwrap();
                tree.folds.closed.insert(id, owner);
                Some(span)
            }
        };
        self.refresh_folds(&state);
        if let Some(s) = closing {
            let sel = state.selection();
            if s.range.contains(&sel.anchor()) || s.range.contains(&sel.head()) {
                self.set_selection(TextSelection::create(state.doc(), s.caret, None), false);
            }
        }
    }

    pub(super) fn expand_positions(&self, state: &EditorState, positions: &[usize]) {
        if !self.props.outline_folding.get_untracked() {
            return;
        }
        let mut tree = self.tree.borrow_mut();
        if !positions.iter().any(|p| tree.folds.covering(*p).is_some()) {
            return;
        }
        let ids: Vec<_> = tree
            .folds
            .spans
            .iter()
            .filter(|span| positions.iter().any(|p| span.range.contains(p)))
            .map(|v| v.id)
            .collect();
        for id in ids {
            tree.folds.closed.remove(&id);
        }
        drop(tree);
        self.refresh_folds(state);
    }

    pub(super) fn visible_move(
        &self,
        state: &EditorState,
        selection: Selection,
        dir: i32,
        extend: bool,
    ) -> Selection {
        if !self.props.outline_folding.get_untracked() {
            return selection;
        }
        let tree = self.tree.borrow();
        let Some(span) = tree.folds.covering(selection.head()) else {
            return selection;
        };
        let doc = state.doc();
        let pos = if dir < 0 {
            span.caret
        } else {
            doc.resolve(span.range.end)
                .ok()
                .and_then(|at| Selection::find_from(&at, 1, true))
                .map_or(span.caret, |s| s.head())
        };
        if extend {
            TextSelection::create(doc, state.selection().anchor(), Some(pos))
        } else {
            TextSelection::create(doc, pos, None)
        }
    }
}
