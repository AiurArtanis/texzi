//! Reuse an already parsed, standalone paragraph. The old and requested
//! documents each have exactly one text leaf, so markup plus exact text
//! comparison checks the complete tree. Nothing else can acquire new syntax.
use super::{Projection, SourceEdit, TextMap, boundary, rebuilt};
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use std::ops::Range;

pub(super) fn project(
    current: &Projection,
    next: &Node,
    step: &ReplaceStep,
    range: Range<usize>,
    inserted: &str,
) -> Option<(SourceEdit, Projection)> {
    let [block] = current.blocks.as_slice() else {
        return None;
    };
    if block.source.start != 0
        || block.frontmatter.is_some()
        || !current.generated_spaces.is_empty()
        || !current.literal_footnotes.is_empty()
        || !current.unbound_atoms.is_empty()
        || current.doc.child_count() != 1
        || &block.node != current.doc.child(0)
        || block.node.child_count() != 1
        || !block.text_map.wiki.is_empty()
        || block.text_map.inline_start != block.text_map.units.len()
    {
        return None;
    }
    let target = next.child(0);
    let leaf = block.node.child(0);
    if target.child_count() != 1
        || !block.node.same_markup(target)
        || !leaf.is_text()
        || !leaf.marks().is_empty()
        || !leaf.same_markup(target.child(0))
    {
        return None;
    }
    let old = leaf.text()?;
    let new = target.child(0).text_arc()?;
    // A final line ending and spaces can be outside the visible text.
    // Preserve both the parser's own block end and every byte past the leaf.
    let source = &current.source;
    let line = source
        .strip_suffix("\r\n")
        .or_else(|| source.strip_suffix('\n'))
        .unwrap_or(source);
    if old != line.trim_end_matches(' ')
        || old.starts_with(char::is_whitespace)
        || (block.source.end != old.len() && block.source.end != line.len())
        || block.unique_text_source(1) != Some(0)
        || block.unique_text_source(1 + leaf.utf16_len()) != Some(old.len())
        || old.get(range.clone())?.encode_utf16().count() != step.to - step.from
    {
        return None;
    }
    let caret = range.start.checked_add(inserted.len())?;
    if !boundary(old, range.start)
        || !boundary(old, range.end)
        || !new.is_char_boundary(range.start)
        || !new.is_char_boundary(caret)
        || !boundary(new, range.start)
        || !boundary(new, caret)
    {
        return None;
    }
    let units = texzi_markdown::incremental::literal_line_edit(old, range.clone(), inserted, new)?;
    let map = TextMap {
        inline_start: units.len(),
        units,
        wiki: Vec::new(),
    };
    if map.rich_position(range.start) != Some(step.from)
        || map.rich_position(caret) != Some(step.from + inserted.encode_utf16().count())
    {
        return None;
    }
    let mut changed = block.clone();
    changed.node = target.clone();
    changed.text_map = map;
    changed.source.end = new.len() + (block.source.end - old.len());
    let mut body = String::with_capacity(new.len() + (source.len() - old.len()));
    body.push_str(new);
    body.push_str(&source[old.len()..]);
    Some((
        (range, inserted.to_owned()),
        rebuilt(next, body, vec![changed], Vec::new()),
    ))
}
