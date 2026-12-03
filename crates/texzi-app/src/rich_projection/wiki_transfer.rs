//! Keep a normal rich clipboard's visible text and PM structure. Only links
//! projected from authored Wiki syntax carry a spelling hint in HTML.
use super::{Projection, SourceEdit, markdown_wiki::WikiLink, wiki_projection::FROM_WIKI};
use nsh_base::rich_editor::{
    formats::MarkdownFormat,
    model::{AttrSpec, Fragment, Mark, Node, Slice},
    state::{EditorState, Transaction, TransactionOrigin},
};
use serde_json::Value;

const HINT: &str = "data-texzi-wiki-spelling";
const META: &str = "texzi.markdown.pasteWiki";
const REFUSED: &str = "此处无法保留所粘贴 Wiki 链接的原始语法，原文未变。";

pub(super) fn clipboard_attr() -> (String, AttrSpec) {
    let mut attr = AttrSpec::default();
    attr.default = Some(Value::Null);
    attr.allowed_values = Some(vec!["alias".into(), "bare".into()]);
    (HINT.into(), attr)
}

fn projected(m: &Mark) -> bool {
    m.ty.name() == "link" && m.attrs.get(FROM_WIKI) == Some(&Value::Bool(true))
}

fn copied(m: &Mark) -> bool {
    m.ty.name() == "link" && m.attrs.get(HINT).is_some_and(Value::is_string)
}

fn has_link(fragment: &Fragment, matches: fn(&Mark) -> bool) -> bool {
    let mut found = false;
    fragment.descendants(&mut |node, _, _, _| {
        found |= node.marks().iter().any(matches);
        !found
    });
    found
}

// Offsets within a sliced paragraph include its open start. Never index into
// another document when the caller supplies a filtered (e.g. folded) slice.
fn map_nodes(f: &Fragment, base: usize, edit: &mut impl FnMut(&Node, usize) -> Node) -> Fragment {
    let mut pos = base;
    f.iter()
        .map(|node| {
            let next = if node.is_leaf() {
                edit(node, pos)
            } else {
                node.copy(map_nodes(node.content(), pos + 1, edit))
            };
            pos += node.node_size();
            next
        })
        .collect::<Vec<_>>()
        .into()
}

pub(crate) fn copy(
    state: &EditorState,
    slice: Slice,
    mut lookup: impl FnMut(usize) -> Option<WikiLink>,
) -> Slice {
    if !has_link(&slice.content, projected) {
        return slice;
    }
    let selection = state.selection();
    let mapped = selection.content() == slice;
    let start = selection.from().saturating_sub(slice.open_start);
    let content = map_nodes(&slice.content, start, &mut |node, pos| {
        let Some(mark) = node.marks().iter().find(|m| projected(m)) else {
            return node.clone();
        };
        let target = mark.attrs["href"]
            .as_str()
            .and_then(|s| s.strip_prefix("quiet-wiki:"));
        let mut stamped = mark.clone();
        let explicit_alias = mapped
            && lookup(pos)
                .is_some_and(|link| Some(link.authored_target()) == target && link.has_alias());
        let kind = if explicit_alias || node.text() != target {
            "alias"
        } else {
            "bare"
        };
        stamped.attrs.insert(HINT.into(), kind.into());
        node.mark(stamped.add_to_set(node.marks()))
    });
    Slice::new(content, slice.open_start, slice.open_end)
}

pub(crate) fn paste(state: &EditorState, slice: &Slice) -> Option<Result<Transaction, String>> {
    // An explicitly authored Markdown link can use the same scheme. Fit that
    // fragment locally too (including beside an entity), but never assign it
    // a Wiki spelling. Other ordinary links use their existing paste path.
    let relevant = has_link(&slice.content, |mark| {
        copied(mark)
            || (mark.ty.name() == "link"
                && mark
                    .attrs
                    .get("href")
                    .and_then(Value::as_str)
                    .is_some_and(|href| href.starts_with("quiet-wiki:")))
    });
    (relevant && (state.selection().as_text().is_some() || has_link(&slice.content, copied)))
        .then(|| paste_with_spelling(state, slice))
}

// Generate a delimiter absent from the originally rendered clipboard fragment,
// including literal private-use characters in text, links and code.
fn slot_for(rendered: &str) -> String {
    const PREFIX: char = '\u{e000}';
    if !rendered.contains(PREFIX) {
        return PREFIX.to_string();
    }
    let ids = rendered
        .split(PREFIX)
        .filter_map(|tail| {
            let (digits, _) = tail.split_once(':')?;
            digits.parse::<usize>().ok()
        })
        .collect::<std::collections::BTreeSet<_>>();
    let mut id = 0;
    while ids.contains(&id) {
        id += 1;
    }
    format!("{PREFIX}{id}:")
}

fn paste_with_spelling(state: &EditorState, slice: &Slice) -> Result<Transaction, String> {
    if state.selection().as_text().is_none() {
        return Err(REFUSED.into());
    }
    // Keep Markdown's existing delimiter/escaping decisions for every other
    // mark and block. Substitute only our selected link runs in this scratch
    // fragment. A collision with real content refuses before dispatch.
    let format = MarkdownFormat::default();
    let slot = slot_for(&format.serialize_fragment(&slice.content));
    let mut spellings = Vec::new();
    let mut valid = true;
    let stencil = map_nodes(&slice.content, 0, &mut |node, _| {
        let Some(mark) = node.marks().iter().find(|m| copied(m)) else {
            return node.clone();
        };
        let Some((label, target)) = node.text().zip(
            mark.attrs
                .get("href")
                .and_then(Value::as_str)
                .and_then(|href| href.strip_prefix("quiet-wiki:")),
        ) else {
            valid = false;
            return node.clone();
        };
        if label.contains(['[', ']', '\r', '\n'])
            || target.contains(['[', ']', '|', '\r', '\n'])
            || target.is_empty()
        {
            valid = false;
            return node.clone();
        }
        let bare = mark.attrs[HINT] == "bare" && label == target;
        spellings.push(if bare {
            format!("[[{target}]]")
        } else {
            format!("[[{target}|{label}]]")
        });
        node.with_text(slot.clone())
            .mark(mark.remove_from_set(node.marks()))
    });
    if !valid {
        return Err(REFUSED.into());
    }
    let rendered = format.serialize_fragment(&stencil);
    let mut parts = rendered.split(&slot);
    let mut source = parts.next().unwrap_or_default().to_owned();
    for token in spellings {
        source.push_str(&token);
        source.push_str(parts.next().ok_or(REFUSED)?);
    }
    if parts.next().is_some() {
        return Err(REFUSED.into());
    }
    let content = map_nodes(&slice.content, 0, &mut |node, _| {
        let Some(mark) = node.marks().iter().find(|m| copied(m)) else {
            return node.clone();
        };
        let mut native = mark.clone();
        native.attrs.insert(HINT.into(), Value::Null);
        native.attrs.insert(FROM_WIKI.into(), true.into());
        node.mark(native.add_to_set(node.marks()))
    });
    let selection = state.selection();
    let mut tr = state.tr();
    tr.replace_selection(Slice::new(content, slice.open_start, slice.open_end));
    tr.set_origin(TransactionOrigin::Paste);
    tr.set_meta("paste", Value::Bool(true));
    tr.set_meta(
        META,
        serde_json::json!([selection.from(), selection.to(), source]),
    );
    tr.scroll_into_view();
    Ok(tr)
}

pub(super) fn verified(
    current: &Projection,
    next: &Node,
    trs: &[Transaction],
) -> Result<Option<(SourceEdit, Projection)>, String> {
    let Some(meta) = trs.iter().find_map(|tr| tr.get_meta(META)) else {
        return Ok(None);
    };
    let pos = |i: usize| meta[i].as_u64().and_then(|v| usize::try_from(v).ok());
    let from = pos(0).ok_or(REFUSED)?;
    let to = pos(1).ok_or(REFUSED)?;
    let left = current.doc.resolve(from).map_err(|_| REFUSED)?.index(0);
    let right = current.doc.resolve(to).map_err(|_| REFUSED)?.index(0);
    let blocks = current.blocks.get(left..=right).ok_or(REFUSED)?;
    // A selection cannot grant permission to replace invisible definitions
    // between its displayed paragraphs, even if the rich tree would compare equal.
    if blocks.iter().any(|b| b.opaque || b.frontmatter.is_some())
        || blocks.windows(2).any(|pair| {
            current
                .source
                .get(pair[0].source.end..pair[1].source.start)
                .is_none_or(|s| !s.bytes().all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r')))
        })
    {
        return Err(REFUSED.into());
    }
    let range = current.source_position(from).ok_or(REFUSED)?
        ..current.source_position(to).ok_or(REFUSED)?;
    if current.source.get(range.clone()).is_none() {
        return Err(REFUSED.into());
    }
    let source = meta[2].as_str().ok_or(REFUSED)?;
    let mut raw = current.source.clone();
    raw.replace_range(range.clone(), source);
    let projected = Projection::parse_live(next, raw).map_err(|_| REFUSED)?;
    if projected.doc != *next {
        return Err(REFUSED.into());
    }
    Ok(Some(((range, source.to_owned()), projected)))
}
