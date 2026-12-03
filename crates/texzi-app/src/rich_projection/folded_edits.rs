//! A view can replace a selection across closed heading sections. Reproduce
//! only its verified visible text edit and complete visible block removals.
//! Hidden source and references never pass through a Markdown serializer.
use super::{Node, Projection, ReplaceStep, SourceEdit, Transaction};

pub(super) fn verified(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(Vec<SourceEdit>, Projection)>, String> {
    let Some(meta) = applied
        .iter()
        .find_map(|tr| tr.get_meta("nshFoldVisibleEdit"))
    else {
        return Ok(None);
    };
    let checked = || -> Option<(Vec<SourceEdit>, Projection)> {
        let [tr] = applied else { return None };
        let [from, to, inserted]: [usize; 3] = serde_json::from_value(meta.clone()).ok()?;
        let first = p.doc.resolve(from).ok()?;
        let last = p.doc.resolve(to).ok()?;
        if first.depth != 1
            || last.depth != 1
            || first.index(0) >= last.index(0)
            || !first.parent().is_textblock()
            || !last.parent().is_textblock()
        {
            return None;
        }
        let (tail, removed) = tr.steps.split_last()?;
        let tail = tail.as_any().downcast_ref::<ReplaceStep>()?;
        if removed.is_empty()
            || tail.from != from
            || tail.to != first.end(1)
            || tail.slice.open_start != 0
            || tail.slice.open_end != 0
            || inserted > tail.slice.content.size()
        {
            return None;
        }
        let remainder = last
            .parent()
            .content()
            .cut(last.parent_offset, last.parent().content().size());
        if tail.slice.content.cut(inserted, tail.slice.content.size()) != remainder {
            return None;
        }
        let prefix = tail.slice.content.cut(0, inserted);
        let mut typed = String::new();
        for n in prefix.iter() {
            typed.push_str(n.text()?);
        }
        if typed.contains(['\n', '\r']) {
            return None;
        }
        let insertion = p.source_position(from)?..p.source_position(first.end(1))?;
        let carry = p.source_position(to)?..p.source_position(last.end(1))?;
        // Mapped endpoints can fall inside a Markdown token. Verify the entire
        // tree below, including marks and unselected siblings, before commit.
        let carry = p.source.get(carry)?;
        let mut edits = Vec::new();
        let mut high = last.after(1);
        for (i, step) in removed.iter().enumerate() {
            let step = step.as_any().downcast_ref::<ReplaceStep>()?;
            if step.slice.size() != 0
                || step.from < first.after(1)
                || step.to > high
                || step.from >= step.to
                || (i == 0 && step.to != last.after(1))
            {
                return None;
            }
            let a = p.doc.resolve(step.from).ok()?;
            let b = p.doc.resolve(step.to).ok()?;
            if a.depth != 0 || b.depth != 0 {
                return None;
            }
            let lo = a.index(0);
            let hi = b.index(0);
            for idx in lo..hi {
                let block = p.blocks.get(idx)?;
                if block.opaque || block.frontmatter.is_some() || !block.node.is_textblock() {
                    return None;
                }
                let end = match p.blocks.get(idx + 1) {
                    Some(next)
                        if p.source
                            .get(block.source.end..next.source.start)?
                            .bytes()
                            .all(|ch| matches!(ch, b'\n' | b'\t' | b' ' | b'\r')) =>
                    {
                        next.source.start
                    }
                    _ => block.source.end,
                };
                edits.push((block.source.start..end, String::new()));
            }
            high = step.from;
        }
        edits.sort_by_key(|(r, _)| r.start);
        if edits.first()?.0.start < insertion.end
            || edits.windows(2).any(|pair| pair[0].0.end > pair[1].0.start)
        {
            return None;
        }
        let verify = |literal: &str| {
            let mut raw = p.source.clone();
            for (deleted, _) in edits.iter().rev() {
                raw.replace_range(deleted.clone(), "");
            }
            let replacement = format!("{literal}{carry}");
            raw.replace_range(insertion.clone(), &replacement);
            let verified = Projection::parse_live(next, raw).ok()?;
            if &verified.doc != next {
                return None;
            }
            let mut result = vec![(insertion.clone(), replacement)];
            result.extend(edits.iter().cloned());
            Some((result, verified))
        };
        if let Some(result) = verify(&typed) {
            return Some(result);
        }
        let mut escaped = String::new();
        for ch in typed.chars() {
            if ch.is_ascii_punctuation() {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        if escaped == typed {
            return None;
        }
        verify(&escaped)
    };
    checked()
        .map(Some)
        .ok_or_else(|| "无法保真映射折叠区两端的编辑，原文未变".into())
}
