//! Typed delimiters that close a style, in the ordinary display.
use nsh_base::rich_editor::{
    model::{Attrs, Fragment, Mark, Schema},
    state::{EditorState, TextSelection, Transaction, TransactionOrigin},
};
use std::ops::Range;
use texzi_markdown::typing::{self, Style};

fn style_name(style: Style) -> &'static str {
    match style {
        Style::Bold => "bold",
        Style::Italic => "italic",
        Style::Strike => "strike",
        Style::Underline => "underline",
        Style::Code => "code",
    }
}

/// Titled links, custom attributes and inline objects stay on the host path.
fn plain_marks(schema: &Schema, marks: &[Mark]) -> bool {
    marks.iter().all(|mark| {
        let attrs = match mark.ty.name() {
            "bold" | "italic" | "strike" | "underline" | "code" => None,
            "link" => match mark.attrs.get("href") {
                Some(href) => Some(Attrs::from([("href".into(), href.clone())])),
                None => return false,
            },
            _ => return false,
        };
        schema
            .mark(mark.ty.name(), attrs)
            .is_ok_and(|plain| &plain == mark)
    })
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

/// A single delimiter would consume a literal backtick in the middle of a
/// double-delimited span. Only consider a single unmarked text run. A triple
/// prefix remains available to the fence input rule.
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

/// The delimiter pair that `typed` closes. The source keeps both delimiters
/// where they were typed; the view shows their text in the style.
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
    if typed == "`"
        && let Some(owner) = super::super::owner(id)
        && let Some(tr) = double_tick(&owner, state, from)
    {
        return Some(tr);
    }
    let schema = state.schema();
    let before = parent.content().cut(0, at.parent_offset);
    let mut text = String::new();
    let mut runs: Vec<(Range<usize>, &[Mark])> = Vec::new();
    for child in before.iter() {
        if !plain_marks(schema, child.marks()) {
            return None;
        }
        let start = text.len();
        text.push_str(child.text()?);
        runs.push((start..text.len(), child.marks()));
    }
    let byte = text.len();
    if !text.contains(typed) {
        return None;
    }
    text.push_str(typed);
    // Underscores and tildes depend on the next character. Later nodes stay in
    // their original host representation, including link titles.
    let next = parent
        .content()
        .text_between(
            at.parent_offset,
            parent.content().size(),
            None,
            Some("\u{fffc}"),
        )
        .chars()
        .next();
    let touched = |range: Range<usize>| {
        runs.iter()
            .filter(move |(run, _)| run.start < range.end && range.start < run.end)
    };
    let has =
        |marks: &[Mark], style: &Style| marks.iter().any(|m| m.ty.name() == style_name(*style));
    let pair = typing::pair(&text, next, |pair| {
        let inner = pair.inner(text.len());
        let code = typed != "`" && touched(pair.open..inner.end).any(|(_, m)| has(m, &Style::Code));
        // Text that is styled this way already stays as it is.
        let styled = touched(inner).all(|(_, m)| pair.styles.iter().all(|style| has(m, style)));
        !code && !styled
    })?;
    let (open, width) = (pair.open, pair.width);
    let inner = pair.inner(text.len());
    let close = inner.end;
    let start = at.start(at.depth);
    let host = |byte: usize| start + text[..byte].encode_utf16().count();
    // A visible escape is user text. Do not let either shortcut engine
    // consume a protected asterisk or format across the backslash.
    let escaped = |at: usize| text[..at].bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1;
    let authored_escape = typed == "`"
        && super::super::owner(id).is_some_and(|owner| {
            let projection = owner.projection.borrow();
            projection
                .source_position(host(open + width))
                .is_some_and(|end| {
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
    let mut nodes = Vec::new();
    for (run, marks) in touched(inner.clone()) {
        let part = run.start.max(inner.start)..run.end.min(inner.end);
        let mut marks = marks.to_vec();
        for style in pair.styles {
            marks.push(schema.mark(style_name(*style), None).ok()?);
        }
        marks.dedup();
        nodes.push(schema.text(&text[part], Mark::set_from(marks)));
    }
    let mut tr = state.tr();
    tr.replace_with(host(open), from, Fragment::from(nodes))
        .ok()?;
    let caret = host(open) + text[inner].encode_utf16().count();
    tr.set_selection(TextSelection::create(tr.doc(), caret, None));
    // Text typed behind the closing delimiter is outside the style.
    tr.set_stored_marks(Some(Vec::new()));
    debug_assert_eq!(close + width, byte + typed.len());
    tr.set_meta(
        "inputRule$",
        serde_json::json!({
            "key": "inputRules", "from": from, "to": from, "text": typed, "alreadyInserted": false,
            "quietDelimiter": [host(open), host(open + width), host(close), typed.repeat(width)]
        }),
    );
    tr.set_origin(TransactionOrigin::Input);
    Some(tr)
}
