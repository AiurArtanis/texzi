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

pub(super) fn shortcut(state: &EditorState, from: usize, typed: &str) -> Option<Transaction> {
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
    if typed == "*" && (escaped(open) || escaped(close)) {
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
