//! Verify a single anchored break before falling back to block serialization.
use super::{Block, Projection, ResourceKind, SourceEdit, paragraph_mark_edges};
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use texzi_markdown::breaks::Break;

pub(super) fn edit(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    if step.from != step.to {
        return None;
    }
    let action = if step.structure && step.slice.open_start == 1 && step.slice.open_end == 1 {
        Break::Block
    } else if !step.structure
        && step.slice.open_start == 0
        && step.slice.open_end == 0
        && step.slice.content.child_count() == 1
        && step.slice.content.child(0).ty().name() == "hardBreak"
    {
        Break::Hard
    } else {
        return None;
    };
    let caret = p.doc.resolve(step.from).ok()?;
    if action == Break::Block && caret.depth == 2 && caret.node(1).ty().name() == "blockquote" {
        let block = p.blocks.get(caret.index(0))?;
        if let Some(edit) = super::quote_edges::split(p, block, &caret, next) {
            return Some(edit);
        }
    }
    if caret.depth == 0
        || caret.parent_offset == 0
        || caret.parent_offset == caret.parent().content().size()
    {
        return None;
    }
    let block = p.blocks.get(caret.index(0))?;
    let byte = p.source_position(step.from)?;
    if block.opaque || byte <= block.source.start || byte >= block.source.end {
        return None;
    }
    let verify = |insert: String| {
        let mut source = p.source.clone();
        source.insert_str(byte, &insert);
        let verified = Projection::parse_live(next, source).ok()?;
        (&verified.doc == next).then_some(((byte..byte, insert), verified))
    };
    let raw = p.source.get(block.source.clone())?;
    match (caret.depth, caret.parent().ty().name()) {
        (1, "heading") => return verify(action.heading(raw)?),
        (1, "paragraph") => {}
        (depth, "paragraph") if (1..depth).all(|i| caret.node(i).ty().name() == "blockquote") => {
            let line = p.source[..byte].rsplit('\n').next()?;
            return verify(action.quoted(line, depth - 1)?);
        }
        _ => return None,
    }

    // A break inside a text run may have to close/reopen its exact delimiters.
    // Neither adjacent marks nor the inline serializer own the neighboring text.
    if caret.text_offset() != 0 {
        let marks = caret.marks();
        if marks.len() == 1
            && marks[0].ty.name() == "link"
            && let Some(separator) = link_break(p, block, step.from, byte, action)
            && let Some(done) = verify(separator)
        {
            return Some(done);
        }
        let local = byte - block.source.start;
        if action == Break::Block
            && marks.iter().any(|mark| mark.ty.name() == "underline")
            && block.unique_text_source(caret.parent_offset + 1) == Some(byte)
            && let Some(separator) = super::copy_markdown::underline_split(raw, local, marks.len())
            && let Some(done) = verify(separator)
        {
            return Some(done);
        }
        if marks
            .iter()
            .any(|mark| matches!(mark.ty.name(), "bold" | "italic"))
            && let Some((close, open)) = paragraph_mark_edges(raw, local..local)
            && let Some(done) = verify(format!("{close}{}{open}", action.separator()))
        {
            return Some(done);
        }
    }
    verify(action.separator().to_owned())
}

fn link_break(
    p: &Projection,
    block: &Block,
    pos: usize,
    byte: usize,
    action: Break,
) -> Option<String> {
    // Equal link marks can merge across adjacent resources. Use the parser's
    // actual link extent and visible units, not the whole rich text leaf.
    let link = p.resource_at(pos, ResourceKind::Link).ok()?;
    let span = block.text_map.rich_span_of_source(&link.source)?;
    let first = block.text_map.unit_at(span.start)?.source.start;
    let last = block.text_map.unit_at(span.end.checked_sub(1)?)?.source.end;
    if !(first < byte && byte < last) || p.source.get(link.source.start..first)? != "[" {
        return None;
    }
    action.link(p.source.get(last..link.source.end)?)
}

#[test]
fn mounted_breaks_keep_authored_bytes_and_selection_through_history() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("text_breaks/cases.json")).unwrap();
    for case in &cases {
        if case["originalDisk"].is_string() {
            crate::quiet_input_tests::run_case(case, "mixed");
        } else {
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(case, eol);
            }
        }
    }
}
