use super::{CLOSE, RichOwner, STALE, SlashKind, SlashMenu, SlashOutcome, SlashTarget};
use crate::rich_projection::{Projection, ResourceValues};
use nsh_base::rich_editor::{
    model::{Attrs, Fragment, Node},
    state::{Selection, Transaction, TransactionOrigin},
};
use std::{ops::Range, sync::Arc};

const UNMAPPED: &str = "该位置不能保真插入此 Markdown 块，原文已保留";
type Edits = Vec<(Range<usize>, String)>;
// The typed metadata can only be attached by this module. The Store also checks
// the resulting complete document against the independently constructed tree.
struct SourcePatch(Edits);
const META: &str = "texzi.slash.source";
pub(in crate::rich_owner) fn mark_edits(tr: &mut Transaction, edits: Edits) {
    tr.set_meta_any(META, Arc::new(SourcePatch(edits)));
}

pub(crate) fn verified_edits(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(Edits, Projection)>, String> {
    let Some(patch) = applied
        .iter()
        .find_map(|t| t.get_meta_any::<SourcePatch>(META))
    else {
        return Ok(None);
    };
    let verified = reparse(p, &patch.0, next).ok_or(UNMAPPED)?;
    Ok(Some((patch.0.clone(), verified)))
}
fn reparse(p: &Projection, edits: &Edits, expected: &Node) -> Option<Projection> {
    let mut raw = p.source.clone();
    let mut limit = raw.len();
    for (range, text) in edits.iter().rev() {
        if range.end > limit {
            return None;
        }
        raw.get(range.clone())?;
        raw.replace_range(range.clone(), text);
        limit = range.start;
    }
    Projection::parse(expected.ty().schema(), raw)
        .ok()
        .filter(|v| &v.doc == expected)
}
fn source_range(p: &Projection, menu: &SlashMenu) -> Result<Range<usize>, String> {
    let start = p.source_position(menu.anchor).ok_or(STALE)?;
    let end = p.source_position(menu.target.caret).ok_or(STALE)?;
    let r = start..end;
    if p.source
        .get(r.clone())
        .and_then(|s| s.strip_prefix(menu.opener))
        != Some(menu.query.as_str())
    {
        return Err(STALE.into());
    }
    Ok(r)
}
pub(super) fn accept(
    o: &RichOwner,
    menu: &SlashMenu,
    kind: SlashKind,
) -> Result<SlashOutcome, String> {
    let range = source_range(&o.projection.borrow(), menu)?;
    let (mut from, mut to) = (menu.anchor, menu.target.caret);
    if o.projection.borrow().focused().is_some() {
        o.plain();
        let p = o.projection.borrow();
        from = p.rich_position(range.start).ok_or(STALE)?;
        to = p.rich_position(range.end).ok_or(STALE)?;
    }
    let state = o.session.state();
    let mut tr = state.tr();
    tr.delete(from, to).map_err(|e| e.to_string())?;
    tr.set_meta(CLOSE, true.into())
        .set_origin(TransactionOrigin::User);
    insert_kind(o, tr, Some(range), kind)
}

pub(in crate::rich_owner) fn add_below(
    o: &RichOwner,
    kind: SlashKind,
) -> Result<SlashOutcome, String> {
    let state = o.session.state();
    let selection = state.selection();
    if selection.as_node().is_none() || selection.resolved_from().depth != 0 {
        return Err(STALE.into());
    }
    if matches!(kind, SlashKind::Image | SlashKind::Link) {
        // Quiet's Add Below creates a blank paragraph before opening an inline
        // link/image form. Its caret belongs to that new paragraph on cancel.
        insert_kind(o, o.session.state().tr(), None, SlashKind::Text)?;
        return Ok(if kind == SlashKind::Image {
            SlashOutcome::Image(SlashTarget::capture(o))
        } else {
            SlashOutcome::Link
        });
    }
    insert_kind(o, o.session.state().tr(), None, kind)
}

pub(in crate::rich_owner) fn insert_at_empty(
    o: &RichOwner,
    kind: SlashKind,
) -> Result<SlashOutcome, String> {
    if o.blank_without_row().is_some() {
        return on_blank(o, kind);
    }
    o.plain();
    let state = o.session.state();
    let at = state.selection().resolved_head();
    if !state.selection().empty()
        || at.depth != 1
        || at.parent().ty().name() != "paragraph"
        || at.parent().content().size() != 0
    {
        return Err(STALE.into());
    }
    insert_kind(o, state.tr(), None, kind)
}

/// On a line that is only a place for the caret, the source is written directly.
fn on_blank(o: &RichOwner, kind: SlashKind) -> Result<SlashOutcome, String> {
    let (markdown, back) = match kind {
        SlashKind::Text => return Ok(SlashOutcome::Applied),
        SlashKind::Image => return Ok(SlashOutcome::Image(SlashTarget::capture(o))),
        SlashKind::Table => return Ok(SlashOutcome::Table(SlashTarget::capture(o))),
        SlashKind::Link => return Ok(SlashOutcome::Link),
        SlashKind::Code => ("~~~\n~~~".to_owned(), 4),
        SlashKind::Divider => ("---\n".to_owned(), 0),
        SlashKind::Heading(level) => (format!("{} ", "#".repeat(level as usize)), 0),
        SlashKind::Quote => ("> ".to_owned(), 0),
        SlashKind::Ordered => ("1. ".to_owned(), 0),
        SlashKind::Bullet => ("- ".to_owned(), 0),
        SlashKind::Todo => ("- [ ] ".to_owned(), 0),
    };
    o.write_on_blank(&markdown, back)?;
    Ok(SlashOutcome::Applied)
}

fn insert_kind(
    o: &RichOwner,
    tr: Transaction,
    consumed: Option<Range<usize>>,
    kind: SlashKind,
) -> Result<SlashOutcome, String> {
    let state = o.session.state();
    if matches!(kind, SlashKind::Image | SlashKind::Table | SlashKind::Link) {
        o.dispatch(&o.session, tr)?;
        let target = SlashTarget::capture(o);
        return Ok(match kind {
            SlashKind::Image => SlashOutcome::Image(target),
            SlashKind::Table => SlashOutcome::Table(target),
            _ => SlashOutcome::Link,
        });
    }
    let schema = state.schema();
    let paragraph = || {
        schema
            .node("paragraph", None, Fragment::empty(), vec![])
            .map_err(|e| e.to_string())
    };
    let node = |name: &str, attrs: Option<Attrs>, content: Vec<Node>| {
        schema
            .node(name, attrs, Fragment::from(content), vec![])
            .map_err(|e| e.to_string())
    };
    let (nodes, spell) = match kind {
        SlashKind::Text => (vec![paragraph()?], String::new()),
        SlashKind::Heading(level @ 1..=6) => (
            vec![node(
                "heading",
                Some(Attrs::from([("level".into(), level.into())])),
                vec![],
            )?],
            format!("{} ", "#".repeat(level as usize)),
        ),
        SlashKind::Code => (vec![node("codeBlock", None, vec![])?], "~~~\n~~~".into()),
        SlashKind::Quote => (
            vec![node("blockquote", None, vec![paragraph()?])?],
            "> ".into(),
        ),
        SlashKind::Divider => (
            vec![node("horizontalRule", None, vec![])?, paragraph()?],
            "---\n\n".into(),
        ),
        SlashKind::Ordered | SlashKind::Bullet | SlashKind::Todo => {
            let (list, item, prefix) = match kind {
                SlashKind::Ordered => ("orderedList", "listItem", "1. "),
                SlashKind::Bullet => ("bulletList", "listItem", "- "),
                _ => ("taskList", "taskItem", "- [ ] "),
            };
            (
                vec![node(
                    list,
                    None,
                    vec![node(item, None, vec![paragraph()?])?],
                )?],
                prefix.into(),
            )
        }
        _ => return Err(STALE.into()),
    };
    block(o, tr, consumed, nodes, &spell, kind == SlashKind::Divider)?;
    Ok(SlashOutcome::Applied)
}

fn block(
    o: &RichOwner,
    mut tr: Transaction,
    consumed: Option<Range<usize>>,
    nodes: Vec<Node>,
    spelling: &str,
    after_atom: bool,
) -> Result<(), String> {
    let state = o.session.state();
    let original = state.selection().resolved_head();
    let selected_block =
        state.selection().as_node().is_some() && state.selection().resolved_from().depth == 0;
    let selected = tr.selection();
    let at = selected.resolved_head();
    if !selected_block && (at.depth == 0 || !at.parent().is_textblock()) {
        return Err(UNMAPPED.into());
    }
    let empty = at.parent().ty().name() == "paragraph" && at.parent().content().size() == 0;
    let end = if selected_block {
        state.selection().to()
    } else {
        at.after(at.depth)
    };
    let start = if empty { at.before(at.depth) } else { end };
    let caret = start
        + if after_atom {
            nodes[0].node_size() + 1
        } else {
            1
        };
    tr.replace_with(start, end, Fragment::from(nodes))
        .map_err(|e| e.to_string())?;
    let new_pos = tr.doc().resolve(caret).map_err(|e| e.to_string())?;
    tr.set_selection(
        Selection::find_from(&new_pos, 1, true).unwrap_or_else(|| Selection::near(&new_pos, -1)),
    );
    tr.set_meta(CLOSE, true.into())
        .set_origin(TransactionOrigin::User);
    // For a top-level block change, bind the trigger deletion and new block to
    // exact source ranges. Existing spelling on the rest of a paragraph never
    // goes through a serializer, even when the slash followed an entity.
    if original.depth == 1 || selected_block {
        let p = o.projection.borrow();
        let b = p
            .blocks
            .get(if selected_block {
                state.selection().resolved_from().index(0)
            } else {
                original.index(0)
            })
            .filter(|b| !b.opaque)
            .ok_or(UNMAPPED)?;
        let mut found = None;
        let separators: &[&str] = if empty {
            &[""]
        } else {
            &["\n\n", "\n", "\n\n\n"]
        };
        for sep in separators {
            for pad in ["", "\n", "\n\n"] {
                let mut edits = vec![];
                if empty {
                    let r = consumed.clone().unwrap_or(b.source.end..b.source.end);
                    edits.push((r, format!("{spelling}{pad}")));
                } else {
                    if let Some(r) = consumed.clone() {
                        edits.push((r, String::new()));
                    }
                    edits.push((b.source.end..b.source.end, format!("{sep}{spelling}{pad}")));
                }
                if reparse(&p, &edits, tr.doc()).is_some() {
                    found = Some(edits);
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let edits = found.ok_or(UNMAPPED)?;
        tr.set_meta_any(META, Arc::new(SourcePatch(edits)));
    }
    o.dispatch(&o.session, tr)
}
pub(super) fn table(o: &RichOwner, rows: usize, columns: usize) -> Result<(), String> {
    if rows == 0 || columns == 0 || rows > 9 || columns > 9 {
        return Err("斜线表格可选择 1–9 行和列".into());
    }
    insert_table(o, rows, columns, false)
}

pub(super) fn insert_table(
    o: &RichOwner,
    rows: usize,
    columns: usize,
    header: bool,
) -> Result<(), String> {
    let on_blank = o.blank_without_row().is_some();
    if !on_blank {
        o.plain();
    }
    let state = o.session.state();
    let table = nsh_base::rich_editor::tables::commands::create_table(
        state.schema(),
        rows,
        columns,
        header,
    )
    .ok_or(UNMAPPED)?;
    let mut source = if header {
        String::new()
    } else {
        format!("{}\n", crate::rich_projection::headerless_table_marker())
    };
    let line = format!("{}|", "| ".repeat(columns));
    let delim = format!("{}|", "| --- ".repeat(columns));
    source.push_str(&line);
    source.push('\n');
    source.push_str(&delim);
    for _ in 1..rows {
        source.push('\n');
        source.push_str(&line);
    }
    if on_blank {
        // The caret goes to the first cell.
        let first = source.find('|').map_or(0, |at| at + 2);
        return o.write_on_blank(&source, source.len() - first);
    }
    block(o, state.tr(), None, vec![table], &source, false)
}
pub(super) fn image(
    o: &RichOwner,
    url: &str,
    alt: &str,
    title: Option<&str>,
) -> Result<(), String> {
    let image = ResourceValues {
        url: url.into(),
        alt: alt.into(),
        title: title.map(str::to_owned),
    };
    insert_images(o, &[image], TransactionOrigin::User)
}
pub(in crate::rich_owner) fn paste_images(
    o: &RichOwner,
    images: &[(String, String)],
) -> Result<bool, String> {
    if images.is_empty() {
        return Ok(false);
    }
    let values = images
        .iter()
        .map(|(url, alt)| ResourceValues {
            url: url.clone(),
            alt: alt.clone(),
            title: None,
        })
        .collect::<Vec<_>>();
    insert_images(o, &values, TransactionOrigin::Paste).map(|()| true)
}
fn insert_images(
    o: &RichOwner,
    images: &[ResourceValues],
    origin: TransactionOrigin,
) -> Result<(), String> {
    if o.blank_without_row().is_some() {
        let images: Vec<_> = images
            .iter()
            .map(crate::rich_projection::new_image_source)
            .collect::<Result<_, _>>()?;
        return o.write_on_blank(&images.concat(), 0);
    }
    o.plain();
    let state = o.session.state();
    let sel = state.selection();
    let p = o.projection.borrow();
    let from = p.source_position(sel.from()).ok_or(UNMAPPED)?;
    let to = p.source_position(sel.to()).ok_or(UNMAPPED)?;
    let mut spelling = String::new();
    let mut nodes = Vec::with_capacity(images.len());
    let head = sel.resolved_head();
    // A single terminal Markdown space is elided from a rendered paragraph.
    // At its visible end, pasting an image makes that authored space internal.
    // Include it in the prospective rich tree, and leave its source byte alone.
    let reveal_space = sel.empty()
        && head.depth == 1
        && head.parent().ty().name() == "paragraph"
        && head.parent_offset == head.parent().content().size()
        && p.source
            .get(from..)
            .is_some_and(|tail| tail == " " || tail.starts_with(" \n"));
    let range = if reveal_space {
        nodes.push(state.schema().text(" ", vec![]));
        from + 1..from + 1
    } else {
        from..to
    };
    for values in images {
        spelling.push_str(&crate::rich_projection::new_image_source(values)?);
        let attrs = Attrs::from([
            ("src".into(), values.url.as_str().into()),
            ("alt".into(), values.alt.as_str().into()),
            ("title".into(), serde_json::json!(values.title)),
        ]);
        nodes.push(
            state
                .schema()
                .node("image", Some(attrs), Fragment::empty(), vec![])
                .map_err(|e| e.to_string())?,
        );
    }
    let mut tr = state.tr();
    tr.replace_selection(nsh_base::rich_editor::model::Slice::new(
        Fragment::from(nodes),
        0,
        0,
    ));
    if !tr.doc_changed() {
        return Err(UNMAPPED.into());
    }
    tr.set_meta_any(META, Arc::new(SourcePatch(vec![(range, spelling)])));
    tr.set_origin(origin);
    drop(p);
    o.dispatch(&o.session, tr)
}
