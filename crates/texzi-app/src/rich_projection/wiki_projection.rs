//! Project the wiki label onto its own authored bytes. The original target,
//! pipe and brackets remain in the source and in Markdown copy.
use super::{
    Projection, SourceEdit,
    markdown_wiki::{WikiIndex, WikiLink},
    text_map::TextMap,
};
use markdown::mdast;
use nsh_base::rich_editor::{
    extensions::{Extension, GlobalAttributes},
    model::{AttrParse, AttrSpec, Fragment, Node},
    transform::ReplaceStep,
};
use std::ops::Range;

pub(super) const FROM_WIKI: &str = "texziAuthoredWiki";

pub(super) fn extension() -> Extension {
    Extension::new("texziWikiSpelling").add_global_attributes(|_| {
        let mut attr = AttrSpec::default();
        attr.default = Some(false.into());
        attr.rendered = false;
        attr.parse_html = Some(AttrParse::Skip);
        vec![GlobalAttributes::new(
            vec!["link".into()],
            vec![
                (FROM_WIKI.into(), attr),
                super::wiki_transfer::clipboard_attr(),
            ],
        )]
    })
}

// A real Markdown link is allowed to have exactly the same href.
// Only the authored wiki parser introduces this private mark attribute.
pub(super) fn contains_projected_mark(node: &Node) -> bool {
    let mut found = false;
    node.descendants(&mut |n, _, _, _| {
        found |= n.marks().iter().any(|m| {
            m.ty.name() == "link"
                && m.attrs().get(FROM_WIKI).and_then(|v| v.as_bool()) == Some(true)
        });
        !found
    });
    found
}

#[derive(Clone, Debug)]
pub(super) struct VisibleWiki {
    pub(super) rich: Range<usize>,
    pub(super) link: WikiLink,
}

struct Candidate {
    full: Range<usize>,
    visible: Range<usize>,
    link: WikiLink,
}

fn byte_at(text: &str, utf16: usize) -> Option<usize> {
    if utf16 == 0 {
        return Some(0);
    }
    let mut count = 0;
    for (i, c) in text.char_indices() {
        count += c.len_utf16();
        if count == utf16 {
            return Some(i + c.len_utf8());
        }
        if count > utf16 {
            return None;
        }
    }
    None
}

// Every verified candidate belongs to one plain text leaf. Walk that leaf
// only forwards, even for thousands of adjacent links on one source line.
fn rewrite(
    node: &Node,
    base: usize,
    plans: &[Candidate],
    out: &mut Vec<Node>,
    verified: &mut Vec<(Range<usize>, Range<usize>, WikiLink)>,
) {
    if plans.is_empty() {
        out.push(node.clone());
        return;
    }
    if let Some(text) = node.text() {
        if node
            .marks()
            .iter()
            .any(|m| matches!(m.ty.name(), "link" | "code"))
        {
            out.push(node.clone());
            return;
        }
        let mut rich = base;
        let mut offset = 0;
        for p in plans
            .iter()
            .filter(|p| base <= p.full.start && p.full.end <= base + node.node_size())
        {
            let Some(left) = byte_at(&text[offset..], p.full.start - rich).map(|b| b + offset)
            else {
                continue;
            };
            let Some(label) =
                byte_at(&text[left..], p.visible.start - p.full.start).map(|b| b + left)
            else {
                continue;
            };
            let Some(after) = byte_at(&text[label..], p.visible.len()).map(|b| b + label) else {
                continue;
            };
            let Some(end) = byte_at(&text[after..], p.full.end - p.visible.end).map(|b| b + after)
            else {
                continue;
            };
            if &text[label..after] != p.link.label() {
                continue;
            }
            let attrs = [
                (
                    "href".into(),
                    format!("quiet-wiki:{}", p.link.authored_target()).into(),
                ),
                (FROM_WIKI.into(), true.into()),
            ]
            .into();
            let Ok(mark) = node.ty().schema().mark("link", Some(attrs)) else {
                continue;
            };
            if offset < left {
                out.push(node.with_text(&text[offset..left]));
            }
            out.push(
                node.with_text(&text[label..after])
                    .mark(mark.add_to_set(node.marks())),
            );
            verified.push((p.full.clone(), p.visible.clone(), p.link.clone()));
            offset = end;
            rich = p.full.end;
        }
        if offset < text.len() {
            out.push(node.with_text(&text[offset..]));
        }
    } else {
        let mut children = Vec::new();
        node.for_each(&mut |child, at, _| {
            let start = base + 1 + at;
            let end = start + child.node_size();
            let first = plans.partition_point(|p| p.full.end <= start);
            let last = plans.partition_point(|p| p.full.start < end);
            rewrite(child, start, &plans[first..last], &mut children, verified);
        });
        out.push(node.copy(Fragment::from(children)));
    }
}

pub(super) fn display(ast: &mdast::Node, source: &str, node: &mut Node, map: &mut TextMap) {
    let index = WikiIndex::from_ast(source, ast);
    let plans = index
        .links()
        .iter()
        .filter_map(|link| {
            let full = map.rich_span_of_source(&link.source)?;
            let visible = map.rich_span_of_source(&link.label_source())?;
            (full.start < visible.start && visible.end < full.end).then(|| Candidate {
                full,
                visible,
                link: link.clone(),
            })
        })
        .collect::<Vec<_>>();
    if plans.is_empty() {
        return;
    }
    let mut out = Vec::new();
    let mut verified = Vec::new();
    rewrite(node, 0, &plans, &mut out, &mut verified);
    if verified.is_empty() {
        return;
    }
    *node = out.pop().expect("one rebuilt block");
    let mut removed = 0;
    let mut hidden = Vec::with_capacity(verified.len() * 2);
    for (full, visible, link) in verified {
        let left = full.start..visible.start;
        let right = visible.end..full.end;
        removed += left.len();
        hidden.push((left, removed));
        map.wiki.push(VisibleWiki {
            rich: visible.start - removed..visible.end - removed,
            link,
        });
        removed += right.len();
        hidden.push((right, removed));
    }
    let mut retained_text = 0;
    let mut i = 0;
    let split = map.inline_start;
    map.units.edit(|units| {
        units.retain_mut(|unit| {
            let text = i < split;
            i += 1;
            let j = hidden.partition_point(|(r, _)| r.end <= unit.rich.start);
            if hidden.get(j).is_some_and(|(r, _)| r.start < unit.rich.end) {
                return false;
            }
            let delta = j.checked_sub(1).map_or(0, |prev| hidden[prev].1);
            unit.rich.start -= delta;
            unit.rich.end -= delta;
            retained_text += usize::from(text);
            true
        })
    });
    map.inline_start = retained_text;
}

impl Projection {
    pub(crate) fn wiki_at(&self, doc: &Node, pos: usize) -> Option<(Range<usize>, WikiLink)> {
        let at = doc.resolve(pos).ok()?;
        if at.depth == 0 {
            return None;
        }
        let base = at.before(1);
        let block = self.blocks.get(at.index(0))?;
        // Transactions and the verified source reparse may produce distinct
        // nodes with identical content. Compare just the hit block, as for
        // ordinary Markdown links; a changed block must never use old spans.
        if &block.node != at.node(1) {
            return None;
        }
        let local = pos.checked_sub(base)?;
        let links = &block.text_map.wiki;
        let i = links.partition_point(|hit| hit.rich.end <= local);
        let hit = links.get(i).filter(|h| h.rich.contains(&local))?;
        Some((base + hit.rich.start..base + hit.rich.end, hit.link.clone()))
    }
}

/// A fully selected link keeps its spelling. For part of an unaliased label,
/// keep the original target and turn just the selected text into its alias.
pub(super) fn copy_fragments(
    block: &super::Block,
    range: &Range<usize>,
    body: &texzi_document::Body,
    out: &mut Vec<(Range<usize>, String)>,
) -> Option<()> {
    for hit in &block.text_map.wiki {
        let link = &hit.link;
        if range.start <= link.source.start && range.end >= link.source.end {
            continue;
        }
        let label = link.label_source();
        let selected = range.start.max(label.start)..range.end.min(label.end);
        if selected.is_empty() {
            continue;
        }
        let span = range.start.max(link.source.start)..range.end.min(link.source.end);
        let fragment = if selected == label {
            body.source_spelling(link.source.clone())?
        } else {
            let mut text = body.source_spelling(link.source.start..label.start)?;
            if !link.has_alias() {
                text.push_str(link.authored_target());
                text.push_str(if block.node.ty().name() == "table" {
                    "\\|"
                } else {
                    "|"
                });
            }
            text.push_str(&body.source_spelling(selected)?);
            text.push_str(&body.source_spelling(label.end..link.source.end)?);
            text
        };
        out.push((span, fragment));
    }
    Some(())
}

/// At a link's non-inclusive end, inherit_replacement_link appends
/// exactly the original link mark over the newly typed text. It carries
/// no second source edit. Do not accept arbitrary multi-step commands.
pub(super) fn inherited_label(
    p: &Projection,
    next: &Node,
    applied: &[nsh_base::rich_editor::state::Transaction],
) -> Option<(SourceEdit, Projection)> {
    use nsh_base::rich_editor::{state::TransactionOrigin, transform::AddMarkStep};
    let [input] = applied else { return None };
    let [replace, add] = input.steps.as_slice() else {
        return None;
    };
    let step = replace.as_any().downcast_ref::<ReplaceStep>()?;
    let mark = add.as_any().downcast_ref::<AddMarkStep>()?;
    let [leaf] = step.slice.content.children() else {
        return None;
    };
    if input.origin() != Some(&TransactionOrigin::Input)
        || input.before() != &p.doc
        || step.from >= step.to
        || !leaf.is_text()
        || leaf.marks().iter().any(|m| m.ty.name() == "link")
        || mark.from != step.from
        || mark.to != step.from + step.slice.size()
        || mark.mark.ty.name() != "link"
        || mark.mark.attrs().get(FROM_WIKI).and_then(|v| v.as_bool()) != Some(true)
        || !p.doc.node_at(step.from)?.marks().contains(&mark.mark)
    {
        return None;
    }
    relabel(p, next, step)
}

pub(super) fn relabel(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    if step.structure || step.slice.open_start != 0 || step.slice.open_end != 0 {
        return None;
    }
    let (span, link) = p.wiki_at(&p.doc, step.from)?;
    if step.to > span.end {
        return None;
    }
    let mut insertion = String::new();
    for child in step.slice.content.iter() {
        insertion.push_str(child.text()?);
    }
    let old = link.label();
    let mut new = old.to_owned();
    let from = byte_at(old, step.from - span.start)?;
    let to = byte_at(old, step.to - span.start)?;
    new.replace_range(from..to, &insertion);
    if new.contains(['[', ']', '\n', '\r']) {
        return None;
    }
    let label = link.label_source();
    let (range, text) = if new.is_empty() {
        (link.source.clone(), String::new())
    } else if link.has_alias() {
        (label.start + from..label.start + to, insertion)
    } else {
        let resolved = p.doc.resolve(step.from).ok()?;
        let in_cell = (0..=resolved.depth)
            .any(|d| matches!(resolved.node(d).ty().name(), "tableCell" | "tableHeader"));
        let pipe = if in_cell { "\\|" } else { "|" };
        (label.end..label.end, format!("{pipe}{new}"))
    };
    let mut raw = p.source.clone();
    raw.replace_range(range.clone(), &text);
    let verified = Projection::parse_live(next, raw).ok()?;
    if &verified.doc == next {
        return Some(((range, text), verified));
    }
    if !new.is_empty() || step.slice.size() != 0 || span != (step.from..step.to) {
        return None;
    }
    delete_edge_label(p, next, &span, range)
}

/// Removing the entire first or last Wiki link can leave its *visible*
/// separator at a paragraph edge, where Markdown discards a literal space.
/// The hidden brackets mean exposed_space cannot prove a contiguous text
/// range. Require the actual two link spans and one mapped space between.
fn delete_edge_label(
    p: &Projection,
    next: &Node,
    span: &Range<usize>,
    source: Range<usize>,
) -> Option<(SourceEdit, Projection)> {
    use texzi_markdown::spelling::SPACE_ENTITY;
    let from = p.doc.resolve(span.start).ok()?;
    if from.depth != 1 || from.parent().ty().name() != "paragraph" {
        return None;
    }
    let block = p.blocks.get(from.index(0))?;
    let (space, byte, range) = if span.start == from.start(1) {
        let (other, link) = p.wiki_at(&p.doc, span.end + 1)?;
        if other.start != span.end + 1 || link.source.start != source.end + 1 {
            return None;
        }
        (span.end, source.end, source.start..source.end + 1)
    } else if span.end == from.end(1) {
        let (other, link) = p.wiki_at(&p.doc, span.start.checked_sub(2)?)?;
        if other.end + 1 != span.start || link.source.end + 1 != source.start {
            return None;
        }
        (span.start - 1, link.source.end, link.source.end..source.end)
    } else {
        return None;
    };
    let local = space - from.before(1);
    let unit = block.text_map.unit_at(local)?;
    if unit.rich != (local..local + 1)
        || p.source.get(unit.source.clone())? != " "
        || unit.source.start != byte
        || !p.doc.node_at(space)?.marks().is_empty()
    {
        return None;
    }
    let mut raw = p.source.clone();
    raw.replace_range(range.clone(), SPACE_ENTITY);
    let verified = Projection::parse_live(next, raw).ok()?;
    (&verified.doc == next).then_some(((range, SPACE_ENTITY.to_owned()), verified))
}

/// Close and reopen the same authored link on a block/line break. Insertions
/// leave the original spelling and all other bytes in Store's provenance.
pub(super) fn split_label(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(Vec<SourceEdit>, Projection)> {
    if step.from != step.to {
        return None;
    }
    let separator = if step.structure && step.slice.open_start == 1 && step.slice.open_end == 1 {
        "\n\n"
    } else if !step.structure
        && step.slice.open_start == 0
        && step.slice.open_end == 0
        && step.slice.content.child_count() == 1
        && step.slice.content.child(0).ty().name() == "hardBreak"
    {
        "\\\n"
    } else {
        return None;
    };
    let (rich, link) = p
        .wiki_at(&p.doc, step.from)
        .or_else(|| p.wiki_at(&p.doc, step.from.checked_sub(1)?))?;
    if !rich.contains(&step.from) && step.from != rich.end {
        return None;
    }
    let label = link.label_source();
    let byte = if step.from == rich.start {
        link.source.start
    } else if step.from == rich.end {
        link.source.end
    } else {
        label.start + byte_at(link.label(), step.from - rich.start)?
    };
    let inside = rich.start < step.from && step.from < rich.end;
    let caret = p.doc.resolve(step.from).ok()?;
    let block = p.blocks.get(caret.index(0))?;
    let verify = |between: &str| {
        let mut edits = Vec::new();
        if inside {
            let mut prefix = p.source.get(link.source.start..label.start)?.to_owned();
            if !link.has_alias() {
                let target = format!("{}|", link.authored_target());
                edits.push((label.start..label.start, target.clone()));
                prefix.push_str(&target);
            }
            edits.push((byte..byte, format!("]]{between}{prefix}")));
        } else {
            edits.push((byte..byte, between.to_owned()));
        }
        let mut raw = p.source.clone();
        for (range, text) in edits.iter().rev() {
            raw.insert_str(range.start, text);
        }
        let verified = Projection::parse_live(next, raw).ok()?;
        (&verified.doc == next).then_some((edits, verified))
    };
    if let Some(done) = verify(separator) {
        return Some(done);
    }
    let raw = p.source.get(block.source.clone())?;
    let wrapped = super::paragraph_mark_separator(raw, byte.checked_sub(block.source.start)?)?;
    let (close, open) = wrapped.split_once("\n\n")?;
    verify(&format!("{close}{separator}{open}"))
}
#[cfg(all(test, windows))]
mod spelling_tests;
