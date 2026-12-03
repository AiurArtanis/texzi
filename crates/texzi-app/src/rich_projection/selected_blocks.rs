//! A real structural selection followed by text input may consume authored
//! escapes inside the selected blocks. Never infer that permission from a diff.
use super::{Projection, SourceEdit};
use nsh_base::rich_editor::{model::Node, state::Transaction, transform::ReplaceStep};

pub(super) fn edit(
    current: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(SourceEdit, Projection)>, String> {
    let Some(request) = applied
        .iter()
        .find_map(|tr| tr.get_meta("texziQuietSelectedBlocks"))
    else {
        return Ok(None);
    };
    let refused = || "所选区域包含无法保真替换的结构；原文未变".to_owned();
    let from = request[0]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(refused)?;
    let to = request[1]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(refused)?;
    let text = request[2].as_str().ok_or_else(refused)?;
    let mut steps = applied.iter().flat_map(|tr| &tr.steps);
    let step = steps
        .next()
        .and_then(|s| s.as_any().downcast_ref::<ReplaceStep>())
        .ok_or_else(refused)?;
    if (step.from, step.to) != (from, to) || steps.next().is_some() {
        return Err(refused());
    }
    let start = current.doc.resolve(from).map_err(|_| refused())?;
    let end = current.doc.resolve(to).map_err(|_| refused())?;
    if start.depth != 0 || end.depth != 0 || start.index(0) >= end.index(0) {
        return Err(refused());
    }
    let blocks = &current.blocks[start.index(0)..end.index(0)];
    if blocks.iter().any(|b| b.opaque || b.frontmatter.is_some()) {
        return Err(refused());
    }
    // Only blank Markdown separators lie between these selected source spans.
    // A hidden definition or other nontrivia gap is never collateral text.
    if blocks.windows(2).any(|pair| {
        !current
            .source
            .get(pair[0].source.end..pair[1].source.start)
            .is_some_and(|gap| gap.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n')))
    }) {
        return Err(refused());
    }
    let span = blocks[0].source.start..blocks[blocks.len() - 1].source.end;
    let verify = |insert: &str| {
        let mut raw = current.source.clone();
        raw.replace_range(span.clone(), insert);
        let projection = Projection::parse_live(next, raw).ok()?;
        (projection.doc == *next).then(|| ((span.clone(), insert.to_owned()), projection))
    };
    if let Some(result) = verify(text) {
        return Ok(Some(result));
    }
    // Literal typing may spell Markdown (e.g. *em*). Escape punctuation in
    // the inserted string only; the same whole-tree check still applies.
    let mut escaped = String::new();
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    verify(&escaped).map(Some).ok_or_else(refused)
}
