//! A resize owns the number in one authored image label, or a single insertion
//! point inside that label. The document Store keeps every other source byte.
use super::{Projection, SourceEdit, message};
use nsh_base::rich_editor::{
    model::Node,
    state::{EditorState, NodeSelection, Transaction, TransactionOrigin},
};
use std::ops::Range;

const META: &str = "texzi.imageWidth";
const INVALID: &str = "无法保留此图片的原始写法，已保留原文。";
pub(crate) const MAX_WIDTH: u32 = 16384;

#[derive(Clone, Debug)]
pub(crate) struct WidthSlot {
    pub width: Option<u32>,
    pub range: Range<usize>,
    needs_pipe: bool,
}

fn numeric_slot(label: &str, start: usize, wiki: bool) -> Option<WidthSlot> {
    // A backslash-escaped pipe belongs to the caption.
    let mut escaped = false;
    let mut pipe = None;
    for (i, ch) in label.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            if wiki && pipe.is_some() {
                return None;
            }
            pipe = Some(i);
        }
    }
    if let Some(i) = pipe {
        let tail = &label[i + 1..];
        let size = tail.trim();
        let (w, h) = size
            .split_once('x')
            .map_or((size, None), |(w, h)| (w, Some(h)));
        if !w.is_empty()
            && w.bytes().all(|c| c.is_ascii_digit())
            && h.is_none_or(|h| !h.is_empty() && h.bytes().all(|c| c.is_ascii_digit()))
        {
            let width = w
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=MAX_WIDTH).contains(n))?;
            let at = start + i + 1 + tail.len() - tail.trim_start().len();
            return Some(WidthSlot {
                width: Some(width),
                range: at..at + w.len(),
                needs_pipe: false,
            });
        }
        // Wiki's one suffix can hold either an alias or dimensions. Don't
        // turn an existing author's alias into a size.
        if wiki || size.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
    }
    let at = start + label.len();
    Some(WidthSlot {
        width: None,
        range: at..at,
        needs_pipe: true,
    })
}

fn slot(raw: &str, start: usize) -> Option<WidthSlot> {
    if let Some(body) = raw.strip_prefix("![[").and_then(|s| s.strip_suffix("]]")) {
        return numeric_slot(body, start + 3, true);
    }
    let body = raw.strip_prefix("![")?;
    let mut depth = 0usize;
    let mut escaped = false;
    for (n, c) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            ']' => {
                let after = &body[n + 1..];
                // A shortcut reference derives its target from this same label.
                if !after.starts_with('(') && !(after.starts_with('[') && after != "[]") {
                    return None;
                }
                return numeric_slot(&body[..n], start + 2, false);
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn at(p: &Projection, pos: usize) -> Option<WidthSlot> {
    let image = p.doc.node_at(pos)?;
    if image.ty().name() != "image" {
        return None;
    }
    let start = p.source_position(pos)?;
    let end = p.source_position(pos + 1)?;
    let raw = p.source.get(start..end)?;
    if let Some(wiki) = image
        .attrs()
        .get(super::wiki_images::SPELLING)
        .and_then(|v| v.as_str())
        && raw != wiki
    {
        return None;
    }
    slot(raw, start)
}
fn plan(p: &Projection, pos: usize, width: u32) -> Result<(SourceEdit, Projection), String> {
    if !(1..=MAX_WIDTH).contains(&width) {
        return Err(INVALID.into());
    }
    let slot = at(p, pos).ok_or(INVALID)?;
    let replacement = if slot.needs_pipe {
        format!("|{width}")
    } else {
        width.to_string()
    };
    let mut raw = p.source.clone();
    raw.replace_range(slot.range.clone(), &replacement);
    let edit = (slot.range, replacement);
    let projected = p.reparse_edits(raw, std::slice::from_ref(&edit))?;
    Ok((edit, projected))
}
pub(crate) fn transaction(
    p: &Projection,
    state: &EditorState,
    pos: usize,
    width: u32,
) -> Result<Transaction, String> {
    if state.doc() != &p.doc
        || state.selection().as_node().is_none()
        || state.selection().from() != pos
    {
        return Err(INVALID.into());
    }
    let (_, projected) = plan(p, pos, width)?;
    let image = projected
        .doc
        .node_at(pos)
        .filter(|n| n.ty().name() == "image")
        .ok_or(INVALID)?;
    let mut tr = state.tr();
    tr.set_node_markup(pos, None, Some(image.attrs().clone()), None)
        .map_err(message)?;
    if tr.doc() != &projected.doc {
        return Err(INVALID.into());
    }
    tr.set_selection(NodeSelection::create(tr.doc(), pos));
    tr.set_meta(META, serde_json::json!([pos, width]));
    tr.set_origin(TransactionOrigin::User);
    Ok(tr)
}
pub(super) fn verify(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(SourceEdit, Projection)>, String> {
    let mut values = applied.iter().filter_map(|t| t.get_meta(META));
    let Some(v) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(INVALID.into());
    }
    let (pos, width): (usize, u32) = serde_json::from_value(v.clone()).map_err(message)?;
    let (edit, projected) = plan(p, pos, width)?;
    if &projected.doc != next {
        return Err(INVALID.into());
    }
    Ok(Some((edit, projected)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_image_labels_offer_no_resize_and_explicit_references_keep_their_id() {
        for raw in [
            "![[pic.png|作者别名]]",
            "![[pic.png|120x]]",
            "![[pic.png|0]]",
            "![[pic.png|99999999]]",
            "![[pic.png|10|20]]",
            "![alt|200xbad](pic.png)",
            "![auto][]",
            "![auto]",
        ] {
            assert!(slot(raw, 0).is_none(), "{raw}");
        }
        for (source, expected) in [
            ("![大小| 0300x040 ][ref]", "![大小| 450x040 ][ref]"),
            (r"![文字\|300](a.png)", r"![文字\|300|450](a.png)"),
            (
                "![a [nested] label](pic.png)",
                "![a [nested] label|450](pic.png)",
            ),
        ] {
            let width = slot(source, 0).expect("unambiguous source range");
            let mut actual = source.to_owned();
            actual.replace_range(width.range, if width.needs_pipe { "|450" } else { "450" });
            assert_eq!(actual, expected);
        }
    }
}
