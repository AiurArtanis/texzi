//! Adapt Quiet's inline trigger and active marks to NSH UTF-16 positions.
use nsh_base::rich_editor::{
    model::{Attrs, Fragment, Mark, Schema},
    state::{EditorState, TextSelection, Transaction, TransactionOrigin},
};
use quiet_core::{
    editor::core::{Core, Pos, Selection},
    model::{Block, BlockKind, Document, Marks, RichText},
};

fn from_host(marks: &[Mark]) -> Option<Marks> {
    let mut result = Marks::default();
    for mark in marks {
        match mark.ty.name() {
            "bold" => result.bold = true,
            "italic" => result.italic = true,
            "strike" => result.strike = true,
            "underline" => result.underline = true,
            "code" => result.code = true,
            "link" => result.link = Some(mark.attrs.get("href")?.as_str()?.to_owned()),
            _ => return None,
        }
    }
    Some(result)
}

fn to_host(schema: &Schema, marks: &Marks) -> Option<Vec<Mark>> {
    if marks.inline.is_some() || marks.text_color.is_some() || marks.bg_color.is_some() {
        return None;
    }
    let mut out = Vec::new();
    for (active, name) in [
        (marks.bold, "bold"),
        (marks.italic, "italic"),
        (marks.strike, "strike"),
        (marks.underline, "underline"),
        (marks.code, "code"),
    ] {
        if active {
            out.push(schema.mark(name, None).ok()?);
        }
    }
    if let Some(href) = &marks.link {
        let mut attrs = Attrs::new();
        attrs.insert("href".into(), href.clone().into());
        out.push(schema.mark("link", Some(attrs)).ok()?);
    }
    Some(Mark::set_from(out))
}

fn rich(content: &Fragment, schema: &Schema) -> Option<RichText> {
    let mut rich = RichText::default();
    for i in 0..content.child_count() {
        let child = content.child(i);
        let marks = from_host(child.marks())?;
        // Keep titled links, custom attributes and inline atoms on the host path.
        if to_host(schema, &marks)?.as_slice() != child.marks() {
            return None;
        }
        rich.push(child.text()?, marks);
    }
    Some(rich)
}

/// NSH's marks_across drops a non-inclusive mark at its right edge. An
/// explicit selection of code is still an edit *inside* that one run.
/// Never infer this from a caret after a freshly closed or reopened span.
pub(crate) fn inherit_selected_code(
    state: &EditorState,
    tr: &mut Transaction,
) -> Result<(), String> {
    use nsh_base::rich_editor::transform::ReplaceStep;
    let selection = state.selection();
    if selection.as_text().is_none()
        || selection.empty() && state.stored_marks().is_none()
        || !matches!(tr.origin(), None | Some(TransactionOrigin::Input))
        || tr.stored_marks_set()
        || tr.get_meta("inputRule$").is_some()
        || tr.get_meta("paste").is_some()
        || tr.steps.len() != 1
        || tr.docs.first() != Some(state.doc())
    {
        return Ok(());
    }
    let Some(step) = tr.steps[0].as_any().downcast_ref::<ReplaceStep>() else {
        return Ok(());
    };
    if step.structure
        || (step.from, step.to) != (selection.from(), selection.to())
        || step.slice.open_start != 0
        || step.slice.open_end != 0
        || step.slice.content.child_count() != 1
    {
        return Ok(());
    }
    let inserted = step.slice.content.child(0);
    let from = step.from;
    let end = from + inserted.node_size();
    if !inserted.is_text() || !tr.selection().empty() || tr.selection().head() != end {
        return Ok(());
    }
    if selection.empty() {
        // Continue the active typing marks only while the input retained
        // them. An explicit caret move resets them in the normal NSH path.
        if let Some([mark]) = state.stored_marks()
            && mark.ty.name() == "code"
            && inserted.marks() == [mark.clone()]
            && selection
                .resolved_from()
                .node_before()
                .is_some_and(|n| mark.is_in_set(n.marks()))
        {
            tr.set_stored_marks(Some(vec![mark.clone()]));
        }
    } else if state.stored_marks().is_none()
        && inserted.marks().is_empty()
        && let Some(old) = selection.resolved_from().node_after()
        && old.is_text()
        && old.node_size() == step.to - from
        && let [mark] = old.marks()
        && mark.ty.name() == "code"
    {
        tr.add_mark(from, end, mark.clone())
            .map_err(|e| e.to_string())?;
        tr.set_stored_marks(Some(vec![mark.clone()]));
    }
    Ok(())
}

pub(super) fn byte_offset(text: &str, units: usize) -> Option<usize> {
    let mut left = units;
    for (byte, ch) in text.char_indices() {
        if left == 0 {
            return Some(byte);
        }
        left = left.checked_sub(ch.len_utf16())?;
    }
    (left == 0).then_some(text.len())
}

/// Quiet's single-delimiter shortcut would consume a literal backtick in
/// the middle of a double-delimited span. Only consider a single unmarked
/// text run. A triple prefix remains available to the fence input rule.
fn double_tick(
    owner: &super::super::RichOwner,
    state: &EditorState,
    from: usize,
) -> Option<Transaction> {
    let at = state.doc().resolve(from).ok()?;
    let node = at.node_before()?;
    if !node.marks().is_empty() || state.stored_marks().is_some_and(|m| !m.is_empty()) {
        return None;
    }
    let text = node.text()?;
    let (prefix, body) = text.rsplit_once("``")?;
    if prefix.ends_with(['`', '\\']) || body.is_empty() || body.contains('\n') {
        return None;
    }
    let projection = owner.projection.borrow();
    let start = from.checked_sub(body.encode_utf16().count() + 2)?;
    let opener = projection.source_position(start + 2)?;
    let literal = || {
        let mut input = state.tr();
        input.insert_text("`", Some(from), Some(from));
        input.set_meta("texziCodeTick", true.into());
        input.set_origin(TransactionOrigin::Input);
        input
    };
    // Never reinterpret an author's escaped delimiter or a raw character
    // reference as syntax. Require the actual opening run in the source.
    if !projection.source[..opener].ends_with("``") || projection.source[..opener].ends_with("\\``")
    {
        return Some(literal());
    }
    let mut tr = state.tr();
    if let Some(code) = body.strip_suffix('`') {
        if code.is_empty() || code.starts_with('`') || code.ends_with('`') {
            return None;
        }
        // GFM strips one space from each edge of a non-blank span.
        // Never accept that as the result of a literal typing sequence.
        if code.starts_with(' ') && code.ends_with(' ') && !code.trim_matches(' ').is_empty() {
            return Some(literal());
        }
        let close = projection.source_position(from)?;
        let encoded =
            owner.pending_code_tick.get() == Some((owner.revision.get_untracked(), from, from));
        let raw = projection.source.get(opener..close)?;
        if !(raw.strip_suffix('`') == Some(code)
            || encoded && raw.strip_suffix("&#96;") == Some(code))
        {
            return Some(literal());
        }
        let content = state
            .schema()
            .text(code, vec![state.schema().mark("code", None).ok()?]);
        tr.replace_with(start, from, Fragment::from(vec![content]))
            .ok()?;
        tr.set_selection(TextSelection::create(tr.doc(), from - 3, None));
        tr.set_stored_marks(Some(vec![]));
        tr.set_meta(
            "inputRule$",
            serde_json::json!({
                "key":"inputRules","from":from,"to":from,"text":"`","alreadyInserted":false,
                "encodedFirstTick":encoded, "quietDelimiter":[start, start+2, from-1, "``"]
            }),
        );
    } else {
        // In an existing unmatched prefix the inner single delimiter can
        // still close normally. Reserve it for a double span only if we
        // witnessed that inner delimiter in this uninterrupted input run.
        if let Some((_, tail)) = body.rsplit_once('`') {
            let inner_end = from.checked_sub(tail.encode_utf16().count())?;
            if owner.pending_code_tick.get()
                != Some((owner.revision.get_untracked(), inner_end, from))
            {
                return None;
            }
        }
        return Some(literal());
    }
    tr.set_origin(TransactionOrigin::Input);
    Some(tr)
}

pub(super) fn shortcut(
    id: u64,
    state: &EditorState,
    from: usize,
    typed: &str,
) -> Option<Transaction> {
    // Bare web addresses already have a validated link target on the host
    // without changing their Markdown spelling. A following Space stays text.
    if !matches!(typed, "*" | "_" | "~" | "`") {
        return None;
    }
    let at = state.doc().resolve(from).ok()?;
    let parent = at.parent();
    if !matches!(parent.ty().name(), "paragraph" | "heading") || parent.content().size() > 8192 {
        return None;
    }
    let before = parent.content().cut(0, at.parent_offset);
    if typed == "`"
        && let Some(owner) = super::super::owner(id)
        && let Some(tr) = double_tick(&owner, state, from)
    {
        return Some(tr);
    }
    let mut text = rich(&before, state.schema())?;
    let byte = text.len();
    if !text.text.contains(typed) {
        return None;
    }
    let before_text = text.text.clone();
    // Quiet tests the next character for underscore/tilde boundaries. Later
    // nodes stay in their original host representation, including link titles.
    let suffix = parent.content().text_between(
        at.parent_offset,
        parent.content().size(),
        None,
        Some("\u{fffc}"),
    );
    if let Some(next) = suffix.chars().next() {
        text.push(&next.to_string(), Marks::default());
    }
    let block = Block::new(BlockKind::Text, text);
    let pos = Pos::new(block.id, byte);
    let mut core = Core::new(Document {
        blocks: vec![block],
        ..Default::default()
    });
    core.sel = Selection::caret(pos);
    if let Some(marks) = state.stored_marks() {
        core.pending_marks = Some(from_host(marks)?);
    }
    core.insert_text(typed);
    let converted = core.markdown_inline_shortcut();
    if !converted {
        return None;
    }
    let after = &core.doc.blocks.first()?.text;
    let head = after
        .text
        .get(..core.sel.head.offset)?
        .encode_utf16()
        .count();
    let mut nodes = Vec::new();
    for (range, marks) in after.spans() {
        nodes.push(
            state
                .schema()
                .text(&after.text[range], to_host(state.schema(), marks)?),
        );
    }
    let fragment = Fragment::from(nodes);
    let first = before
        .find_diff_start(&fragment, 0)?
        .min(at.parent_offset)
        .min(head);
    let start = at.start(at.depth);
    let mut tr = state.tr();
    tr.replace_with(start + first, from, fragment.cut(first, head))
        .ok()?;
    tr.set_selection(TextSelection::create(tr.doc(), start + head, None));
    if let Some(marks) = core.pending_marks.as_ref() {
        tr.set_stored_marks(Some(to_host(state.schema(), marks)?));
    }
    let mut meta = serde_json::json!({"key":"inputRules","from":from,"to":from,"text":typed,"alreadyInserted":false});
    // The official core removed exactly one matching delimiter run on
    // each side. Pass its locations; never reserialize the body between.
    let removed = before_text
        .len()
        .checked_add(typed.len())?
        .checked_sub(core.sel.head.offset)?;
    let width = removed / 2;
    if !(1..=3).contains(&width) || width * 2 != removed {
        return None;
    }
    let close = byte.checked_sub(width - 1)?;
    let marker = typed.repeat(width);
    let open = before_text.get(..close)?.rfind(&marker)?;
    // A visible escape is user text. Do not let either shortcut engine
    // consume a protected asterisk or format across the backslash.
    let escaped = |at: usize| {
        before_text[..at]
            .bytes()
            .rev()
            .take_while(|b| *b == b'\\')
            .count()
            % 2
            == 1
    };
    let authored_escape = typed == "`"
        && super::super::owner(id).is_some_and(|owner| {
            let projection = owner.projection.borrow();
            let right = start + before_text[..open + width].encode_utf16().count();
            projection.source_position(right).is_some_and(|end| {
                let raw = &projection.source[..end];
                raw.ends_with("\\`") || raw.ends_with("&#96;")
            })
        });
    if authored_escape || matches!(typed, "*" | "`") && (escaped(open) || escaped(close)) {
        let mut literal = state.tr();
        literal.insert_text(typed, Some(from), Some(from));
        literal.set_origin(TransactionOrigin::Input);
        return Some(literal);
    }
    if before_text.get(close..byte)? != typed.repeat(width - 1)
        || !after.text.starts_with(&before_text[..open])
    {
        return None;
    }
    let host = |p: usize| start + before_text[..p].encode_utf16().count();
    meta["quietDelimiter"] =
        serde_json::json!([host(open), host(open + width), host(close), marker]);
    tr.set_meta("inputRule$", meta);
    tr.set_origin(TransactionOrigin::Input);
    Some(tr)
}
