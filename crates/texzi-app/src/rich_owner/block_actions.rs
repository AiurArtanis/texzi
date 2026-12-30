//! Actions anchored to the exact selected paragraph that opened a grip menu.
use super::{
    ExternalDocument, ModeGate, RichOwner, SlashKind, SlashOutcome, TransactionOrigin,
    selection_matches,
};
use nsh_base::rich_editor::{
    model::{Attrs, Fragment, Node},
    state::Selection,
    view::{RichEditorBlockMenu, clipboard_item_for_slice},
};
use nsh_core::prelude::{ClipboardWrite, set_clipboard_item, spawn};
use std::rc::Rc;

const STALE: &str = "段落、选区或版本已变化，请重新打开段落菜单";
const UNMAPPED: &str = "该段操作无法保留原文及相邻 Markdown 结构";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RichBlockAction {
    Paragraph,
    Heading(u8),
    Ordered,
    Bullet,
    Todo,
    Quote,
    Code,
    Indent,
    Outdent,
    Cut,
    Copy,
    Delete,
    AddBelow(SlashKind),
}
use RichBlockAction as Action;

impl ModeGate {
    fn menu_owner(&self, anchor: &RichEditorBlockMenu) -> Result<Rc<RichOwner>, String> {
        let owner = self.active.borrow().clone().ok_or(STALE)?;
        if !self.rich_mode.get_untracked()
            || self.busy()
            || !owner.session.is_editable()
            || owner.session.composing()
        {
            return Err(STALE.into());
        }
        let state = owner.session.state();
        let sel = state.selection();
        let snap = owner.native.snapshot()?;
        let pos = anchor.pos as usize;
        let exact = if anchor.insert_only {
            sel.empty()
                && sel.head() == pos + 1
                && sel.resolved_head().depth == 1
                && sel.resolved_head().parent().ty().name() == "paragraph"
                && sel.resolved_head().parent().content().size() == 0
        } else {
            sel.from() == pos && super::block_node_range(&owner.projection.borrow(), sel).is_some()
        };
        if state.revision() != anchor.revision
            || !exact
            || snap.revision != owner.revision.get_untracked()
            || snap.view_epoch != owner.epoch.get()
            || !selection_matches(&owner.projection.borrow(), &state, &snap.selections)
        {
            return Err(STALE.into());
        }
        Ok(owner)
    }
    pub(crate) fn can_block_action(&self, anchor: &RichEditorBlockMenu, action: Action) -> bool {
        self.menu_owner(anchor).is_ok_and(|o| available(&o, action))
    }
    pub(crate) fn run_block_action(
        self: &Rc<Self>,
        anchor: &RichEditorBlockMenu,
        action: Action,
    ) -> Result<SlashOutcome, String> {
        let o = self.menu_owner(anchor)?;
        if !available(&o, action) {
            return Err(UNMAPPED.into());
        }
        let mut anchor = *anchor;
        if !anchor.insert_only {
            // The menu's block is selected as an object. Shown source belongs to
            // the caret, and there is none.
            o.plain();
            let state = o.session.state();
            anchor.pos = state.selection().from() as u32;
            anchor.revision = state.revision();
        }
        match action {
            Action::AddBelow(kind) if anchor.insert_only => super::slash::insert_at_empty(&o, kind),
            Action::AddBelow(kind) => super::slash::add_below(&o, kind),
            Action::Copy | Action::Cut => {
                let state = o.session.state();
                let answer = set_clipboard_item(clipboard_item_for_slice(
                    &state,
                    state.selection().content(),
                ));
                if action == Action::Cut {
                    let gate = Rc::downgrade(self);
                    let original = Rc::downgrade(&o);
                    let target = anchor;
                    spawn(async move {
                        let written = answer.await;
                        let Some(gate) = gate.upgrade() else { return };
                        let Ok(current) = gate.menu_owner(&target) else {
                            return;
                        };
                        if !original
                            .upgrade()
                            .is_some_and(|old| Rc::ptr_eq(&old, &current))
                        {
                            return;
                        }
                        if written == ClipboardWrite::Written {
                            if let Err(e) = edit(&current, Action::Delete) {
                                current.status.set(e)
                            }
                        } else {
                            current.status.set("剪贴板未确认写入，原段已保留".into());
                        }
                    });
                }
                Ok(SlashOutcome::Applied)
            }
            _ => edit(&o, action).map(|_| SlashOutcome::Applied),
        }
    }
}
fn available(o: &RichOwner, action: Action) -> bool {
    let state = o.session.state();
    let sel = state.selection();
    let i = sel.resolved_from().index(0);
    let projection = o.projection.borrow();
    let Some(b) = projection.blocks.get(i) else {
        return false;
    };
    if b.opaque || b.frontmatter.is_some() {
        return false;
    }
    if sel.empty() {
        return match action {
            Action::AddBelow(SlashKind::Text) => false,
            Action::AddBelow(SlashKind::Heading(level)) => (1..=5).contains(&level),
            Action::AddBelow(_) => true,
            _ => false,
        };
    }
    let selected = sel.as_node().map(|n| n.node());
    if sel.resolved_from().depth != 0
        || selected.is_some_and(|n| {
            n.ty().name() != "paragraph"
                || (n.child_count() == 1 && n.child(0).ty().name() == "image")
        })
    {
        // Shape conversions and slash insertion require a paragraph text cursor.
        // Other whole blocks can still be copied, cut or deleted as one unit.
        return match action {
            Action::Copy => true,
            Action::AddBelow(kind) => {
                sel.resolved_from().depth == 0
                    && !matches!(kind, SlashKind::Heading(n) if !(1..=5).contains(&n))
            }
            Action::Paragraph => sel.resolved_from().depth == 0 && b.node.ty().name() == "heading",
            Action::Heading(n) => {
                sel.resolved_from().depth == 0
                    && b.node.ty().name() == "heading"
                    && (1..=5).contains(&n)
                    && b.node.attrs().get("level").and_then(|v| v.as_u64()) != Some(n.into())
            }
            Action::Cut | Action::Delete => {
                sel.resolved_from().depth == 0 || nested_delete_range(&projection, sel).is_some()
            }
            _ => false,
        };
    }
    match action {
        Action::Paragraph | Action::Outdent => false,
        Action::Heading(n) | Action::AddBelow(SlashKind::Heading(n)) => (1..=5).contains(&n),
        Action::Indent => {
            i > 0
                && projection.blocks.get(i - 1).is_some_and(|p| {
                    matches!(
                        p.node.ty().name(),
                        "bulletList" | "orderedList" | "taskList"
                    )
                })
        }
        Action::Code => b
            .node
            .content()
            .iter()
            .all(|n| n.is_text() && n.marks().is_empty()),
        _ => true,
    }
}

fn nested_delete_range(p: &super::Projection, sel: &Selection) -> Option<std::ops::Range<usize>> {
    let pos = sel.resolved_from();
    let path: Vec<_> = (0..pos.depth).map(|d| pos.index(d)).collect();
    let spans = p.handle_sibling_spans(&path)?;
    let i = pos.index(pos.depth);
    let current = spans.get(i)?;
    // Leave the mandatory final child and parent markers to a parent action.
    let (range, gap) = if let Some(next) = spans.get(i + 1) {
        (current.start..next.start, current.end..next.start)
    } else {
        let prev = spans.get(i.checked_sub(1)?)?;
        (prev.end..current.end, prev.end..current.start)
    };
    p.source
        .get(gap)?
        .bytes()
        .all(|ch| matches!(ch, b' ' | b'\t' | b'\n' | b'>'))
        .then_some(range)
}

// Convert only this paragraph. The existing source-patch route independently
// reparses the entire document and compares it to this constructed tree.
fn edit(o: &RichOwner, action: Action) -> Result<(), String> {
    let state = o.session.state();
    let sel = state.selection();
    let idx = sel.resolved_from().index(0);
    let projection = o.projection.borrow();
    let b = projection.blocks.get(idx).ok_or(UNMAPPED)?;
    let raw = &projection.source[b.source.clone()];
    let paragraph = &b.node;
    let mut tr = state.tr();
    let mut edits = vec![];
    let new = |name: &str, attrs: Option<Attrs>, children: Fragment| {
        state
            .schema()
            .node(name, attrs, children, vec![])
            .map_err(|e| e.to_string())
    };
    if paragraph.ty().name() == "heading"
        && matches!(action, Action::Paragraph | Action::Heading(_))
    {
        let node = match action {
            Action::Heading(n) => new(
                "heading",
                Some(Attrs::from([("level".into(), n.into())])),
                paragraph.content().clone(),
            )?,
            _ => new("paragraph", None, paragraph.content().clone())?,
        };
        tr.replace_with_node(sel.from(), sel.to(), node)
            .map_err(|e| e.to_string())?;
        tr.set_selection(nsh_base::rich_editor::state::TextSelection::create(
            tr.doc(),
            sel.from() + 1,
            None,
        ));
        tr.set_origin(TransactionOrigin::User);
        drop(projection);
        return o.dispatch(&o.session, tr);
    }
    let mut caret = sel.from() + 1;
    match action {
        Action::Delete => {
            tr.delete_selection();
            if sel.resolved_from().depth > 0 {
                edits.push((
                    nested_delete_range(&projection, sel).ok_or(UNMAPPED)?,
                    String::new(),
                ));
                super::slash::mark_edits(&mut tr, edits);
                tr.set_origin(TransactionOrigin::User);
                drop(projection);
                return o.dispatch(&o.session, tr);
            }
            let mut range = projection.handle_root_span(idx).ok_or(UNMAPPED)?;
            // Consume at most one inter-block blank separator. Definitions and
            // attached comments left outside the node keep their exact bytes.
            if let Some(next) = projection.blocks.get(idx + 1)
                && projection.source[range.end..next.source.start].starts_with("\n\n")
            {
                range.end += 2;
            } else if idx > 0
                && projection.source[projection.blocks[idx - 1].source.end..range.start]
                    .ends_with("\n\n")
            {
                range.start -= 2;
            }
            edits.push((range, String::new()));
        }
        Action::Indent => {
            let prev = &projection.blocks[idx - 1];
            let parent = &prev.node;
            let last = parent.child_count().checked_sub(1).ok_or(UNMAPPED)?;
            let item = parent.child(last);
            let nested = item.copy(item.content().append(&Fragment::from(paragraph.clone())));
            let updated = parent.copy(parent.content().replace_child(last, nested));
            let start = sel.from().checked_sub(parent.node_size()).ok_or(UNMAPPED)?;
            tr.replace_with_node(start, sel.to(), updated)
                .map_err(|e| e.to_string())?;
            // Preserve the paragraphs' authored bytes. Only insert indentation.
            let spelling = projection.source.get(prev.source.clone()).ok_or(UNMAPPED)?;
            let marker = spelling
                .lines()
                .rev()
                .find_map(|line| {
                    let left = line.trim_start_matches(' ');
                    let n = left.bytes().take_while(u8::is_ascii_digit).count();
                    let width = if ["- ", "* ", "+ "].iter().any(|m| left.starts_with(m)) {
                        2
                    } else if n > 0 && (left[n..].starts_with(". ") || left[n..].starts_with(") "))
                    {
                        n + 2
                    } else {
                        return None;
                    };
                    Some(line.len() - left.len() + width)
                })
                .ok_or(UNMAPPED)?;
            let pad = " ".repeat(marker);
            prefix_lines(&mut edits, b.source.start, raw, &pad, &pad);
            caret = start + updated_caret_offset(parent, last);
        }
        _ => {
            let (node, first, rest) = match action {
                Action::Heading(level) => (
                    new(
                        "heading",
                        Some(Attrs::from([("level".into(), level.into())])),
                        paragraph.content().clone(),
                    )?,
                    format!("{} ", "#".repeat(level as usize)),
                    None,
                ),
                Action::Quote => (
                    new("blockquote", None, Fragment::from(paragraph.clone()))?,
                    "> ".into(),
                    Some("> ".to_owned()),
                ),
                Action::Ordered | Action::Bullet | Action::Todo => {
                    let (kind, item, mark) = match action {
                        Action::Ordered => ("orderedList", "listItem", "1. "),
                        Action::Bullet => ("bulletList", "listItem", "- "),
                        _ => ("taskList", "taskItem", "- [ ] "),
                    };
                    let wrapped = new(item, None, Fragment::from(paragraph.clone()))?;
                    (
                        new(kind, None, Fragment::from(wrapped))?,
                        mark.to_owned(),
                        Some(" ".repeat(if action == Action::Ordered { 3 } else { 2 })),
                    )
                }
                Action::Code => {
                    let text = paragraph.text_content();
                    let max = text
                        .lines()
                        .map(|l| {
                            l.trim_start_matches(' ')
                                .bytes()
                                .take_while(|c| *c == b'~')
                                .count()
                        })
                        .max()
                        .unwrap_or(0);
                    let fence = "~".repeat(3.max(max + 1));
                    let node = new(
                        "codeBlock",
                        None,
                        Fragment::from(state.schema().text(&text, vec![])),
                    )?;
                    edits.push((b.source.clone(), format!("{fence}\n{text}\n{fence}")));
                    (node, String::new(), None)
                }
                _ => return Err(UNMAPPED.into()),
            };
            if !first.is_empty() {
                if let Some(rest) = rest {
                    prefix_lines(&mut edits, b.source.start, raw, &first, &rest);
                } else {
                    edits.push((b.source.start..b.source.start, first));
                }
            }
            tr.replace_with_node(sel.from(), sel.to(), node)
                .map_err(|e| e.to_string())?;
        }
    }
    if action != Action::Delete {
        let at = tr
            .doc()
            .resolve(caret.min(tr.doc().content().size()))
            .map_err(|e| e.to_string())?;
        tr.set_selection(
            Selection::find_from(&at, 1, true).unwrap_or_else(|| Selection::near(&at, -1)),
        );
    }
    tr.set_origin(TransactionOrigin::User);
    super::slash::mark_edits(&mut tr, edits);
    drop(projection);
    o.dispatch(&o.session, tr)
}

fn prefix_lines(
    edits: &mut Vec<(std::ops::Range<usize>, String)>,
    start: usize,
    raw: &str,
    first: &str,
    rest: &str,
) {
    edits.push((start..start, first.to_owned()));
    for (i, _) in raw.match_indices('\n') {
        if i + 1 < raw.len() {
            let at = start + i + 1;
            edits.push((at..at, rest.to_owned()));
        }
    }
}
fn updated_caret_offset(list: &Node, last: usize) -> usize {
    2 + list.content().children()[..last]
        .iter()
        .map(Node::node_size)
        .sum::<usize>()
        + list.child(last).content().size()
        + 1
}
