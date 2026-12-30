//! Formulas typed between dollar signs in one small mounted textblock.
//! Only an actual accepted text-input change arms deferred conversion. Pasting
//! and moving past an existing escaped dollar pair never arm it.
use super::{RichOwner, projection};
use nsh_base::rich_editor::{
    model::{Fragment, Node},
    state::{EditorState, TextSelection, Transaction, TransactionOrigin},
};
use serde_json::json;
use std::ops::Range;
use texzi_markdown::formula;

pub(in crate::rich_owner) const ARM: &str = "texzi.quiet.equation.armed";
pub(in crate::rich_owner) const FINISH: &str = "texzi.quiet.equation.finish";
pub(in crate::rich_owner) const PREFIX: &str = "texzi.quiet.equation.prefix";
struct Pair {
    rich: Range<usize>,
    visible: String,
    latex: String,
    immediate: bool,
    display: bool,
}

fn byte(text: &str, units: usize) -> Option<usize> {
    let mut n = 0;
    for (i, ch) in text.char_indices() {
        if n == units {
            return Some(i);
        }
        n += ch.len_utf16();
    }
    (n == units).then_some(text.len())
}

fn paired(doc: &Node, at: usize, leave: Option<(usize, usize)>) -> Option<Pair> {
    let resolved = doc.resolve(at).ok()?;
    let parent = resolved.parent();
    if !matches!(parent.ty().name(), "heading" | "paragraph") || parent.content().size() > 8192 {
        return None;
    }
    let mut text = String::new();
    let mut code = Vec::new();
    for node in parent.content().iter() {
        let from = text.len();
        match node.text() {
            Some(words) => text.push_str(words),
            None => text.push(formula::OBJECT),
        }
        if node.marks().iter().any(|m| m.ty.name() == "code") {
            code.push(from..text.len());
        }
    }
    let start = at - resolved.parent_offset;
    let caret = byte(&text, resolved.parent_offset)?;
    let outside_code = |pair: &formula::Pair| {
        let apart =
            |code: &Range<usize>| code.end <= pair.range.start || pair.range.end <= code.start;
        code.iter().all(apart)
    };
    let closed = formula::closed(&text, caret).filter(outside_code);
    let immediate = closed.is_some();
    let pair = match closed {
        Some(pair) => pair,
        None => formula::around(&text, caret).filter(outside_code)?,
    };
    if let Some((anchor, head)) = leave
        && !immediate
        && anchor == head
    {
        // The caret only moved between the two signs.
        let head = head.checked_sub(start).and_then(|units| byte(&text, units));
        let around = head.and_then(|head| formula::around(&text, head));
        if around.is_some_and(|other| other.range.start == pair.range.start) {
            return None;
        }
    }
    let visible = text[pair.range.clone()].to_owned();
    let display = pair.range == (0..text.len())
        && visible.starts_with("$$")
        && parent.ty().name() == "paragraph"
        && resolved.depth == 1;
    let rich_at = |byte: usize| start + text[..byte].encode_utf16().count();
    Some(Pair {
        rich: rich_at(pair.range.start)..rich_at(pair.range.end),
        latex: formula::tex(&text[pair.body]),
        visible,
        immediate,
        display,
    })
}

fn literal_spelling(s: &str) -> String {
    s.replace('$', "\\$")
}

fn source_span(owner: &RichOwner, rich: Range<usize>) -> Option<(Range<usize>, String)> {
    let p = owner.projection.borrow();
    let mut source = p.source_position(rich.start)?..p.source_position(rich.end)?;
    // A Markdown text span at the start of a paragraph can begin immediately
    // after its escape. Include that syntax for the exact spelling check; an
    // authored escape then fails unless this input session owns it.
    if p.source.as_bytes().get(source.start) == Some(&b'$')
        && p.source[..source.start]
            .bytes()
            .rev()
            .take_while(|b| *b == b'\\')
            .count()
            % 2
            == 1
    {
        source.start -= 1;
    }
    Some((source.clone(), p.source.get(source)?.to_owned()))
}

fn atom(state: &EditorState, pair: &Pair, position: usize) -> Option<Node> {
    let old = state.doc().resolve(position).ok()?;
    projection::node(
        state.schema(),
        &pair.visible,
        &pair.latex,
        pair.display,
        &old.marks(),
    )
}

pub(in crate::rich_owner) fn on_input(
    owner: &RichOwner,
    state: &EditorState,
    at: usize,
    text: &str,
) -> Option<Transaction> {
    if text.is_empty() || text.contains(['\r', '\n']) || text.len() > 8192 {
        return None;
    }
    let parent = state.doc().resolve(at).ok()?.parent().clone();
    if parent.content().size() > 8192
        || !parent
            .content()
            .iter()
            .any(|n| n.text().is_some_and(|s| s.contains('$')))
    {
        return None;
    }
    let mut tr = state.tr();
    tr.insert_text(text, Some(at), Some(at));
    let caret = tr.selection().head();
    let Some(pair) = paired(tr.doc(), caret, None) else {
        // At column zero a bare second dollar would already be a GFM
        // unclosed display fence. Keep this freshly typed line editable until
        // there is a real closing pair. A reopened escaped line has no token.
        let pos = state.doc().resolve(at).ok()?;
        if pos.depth != 1
            || parent.ty().name() != "paragraph"
            || !parent
                .content()
                .iter()
                .all(|n| n.is_text() && n.marks().is_empty())
        {
            return None;
        }
        let start = at - pos.parent_offset;
        let visible = parent.text_content();
        let current = owner.equation_prefix.get() == Some((owner.revision.get_untracked(), start));
        if !current && !(visible == "$" && text == "$" && pos.parent_offset == 1) {
            return None;
        }
        let (bytes, original) = source_span(owner, start..start + parent.content().size())?;
        if original != visible && !(current && original == literal_spelling(&visible)) {
            return None;
        }
        let new = tr.doc().resolve(caret).ok()?.parent().text_content();
        if !new.starts_with("$$") {
            return None;
        }
        tr.set_meta(PREFIX, json!(start));
        tr.set_meta(
            projection::TYPED,
            json!([bytes, original, literal_spelling(&new)]),
        );
        tr.set_origin(TransactionOrigin::Input);
        return Some(tr);
    };
    let inserted = text.encode_utf16().count();
    if pair.rich.start > at || pair.rich.end < caret {
        return None;
    }
    let old_range = pair.rich.start..pair.rich.end.checked_sub(inserted)?;
    let (bytes, original) = source_span(owner, old_range.clone())?;
    let mut previous = pair.visible.clone();
    let local = byte(&previous, at - pair.rich.start)?;
    previous.replace_range(local..local + text.len(), "");
    let armed = owner.pending_equation.get().is_some_and(|(rev, old)| {
        rev == owner.revision.get_untracked()
            && paired(state.doc(), old, None)
                .is_some_and(|p| p.rich == old_range && p.visible == previous)
    });
    let prefix =
        owner.equation_prefix.get() == Some((owner.revision.get_untracked(), old_range.start));
    if original != previous && !((armed || prefix) && original == literal_spelling(&previous)) {
        return None;
    }
    if pair.immediate {
        tr.set_meta(FINISH, json!(true));
    }
    tr.set_meta(ARM, json!(caret));
    let new = literal_spelling(&pair.visible);
    tr.set_meta(projection::TYPED, json!([bytes, original, new]));
    tr.set_origin(TransactionOrigin::Input);
    Some(tr)
}

pub(in crate::rich_owner) fn on_leave(
    owner: &RichOwner,
    state: &EditorState,
    tr: &Transaction,
) -> Option<Transaction> {
    let (rev, at) = owner.pending_equation.get()?;
    if rev != owner.revision.get_untracked() || tr.doc_changed() || !tr.selection_set() {
        return None;
    }
    let selection = tr.selection();
    if selection.as_text().is_none() {
        return None;
    }
    let pair = paired(
        state.doc(),
        at,
        Some((selection.anchor(), selection.head())),
    )?;
    promote(owner, state, at, pair, &selection)
}

pub(in crate::rich_owner) fn finish(
    owner: &RichOwner,
    state: &EditorState,
    at: usize,
) -> Option<Transaction> {
    let pair = paired(state.doc(), at, None)?;
    if !pair.immediate {
        return None;
    }
    promote(owner, state, at, pair, state.selection())
}
fn promote(
    owner: &RichOwner,
    state: &EditorState,
    at: usize,
    pair: Pair,
    selection: &nsh_base::rich_editor::state::Selection,
) -> Option<Transaction> {
    let (bytes, original) = source_span(owner, pair.rich.clone())?;
    if original != literal_spelling(&pair.visible) {
        return None;
    }
    let mut promote = state.tr();
    promote
        .replace_with(
            pair.rich.start,
            pair.rich.end,
            Fragment::from(vec![atom(state, &pair, at)?]),
        )
        .ok()?;
    if pair.display {
        promote
            .set_node_attribute(
                pair.rich.start.checked_sub(1)?,
                "textAlign",
                json!("center"),
            )
            .ok()?;
    }
    let map = |pos: usize| {
        if pos <= pair.rich.start {
            pos
        } else if pos >= pair.rich.end {
            pos - (pair.rich.len() - 1)
        } else {
            pair.rich.start + 1
        }
    };
    promote.set_selection(TextSelection::create(
        promote.doc(),
        map(selection.anchor()),
        Some(map(selection.head())),
    ));
    promote.set_meta(projection::TYPED, json!([bytes, original, pair.visible]));
    promote.set_origin(TransactionOrigin::User);
    Some(promote)
}
