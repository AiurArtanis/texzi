//! Quiet spaces only gaps inside the committed input. Keep the neighbouring
//! token for URL/email recognition and the host's original marks for writeback.
use super::inline::byte_offset;
use nsh_base::rich_editor::{
    model::{Fragment, Mark, Node, Slice},
    state::{EditorState, Transaction, TransactionOrigin},
};
use quiet_core::{
    editor::core::{Core, Pos, Selection},
    model::{Block, BlockKind, Document, Marks, RichText},
};

type Run<'a> = (&'a str, &'a [Mark]);

fn neighbours(parent: &Node, pos: usize, left: bool) -> Option<Vec<Run<'_>>> {
    let (mut index, base) = parent.content().find_index(pos, 0);
    let mut partial = Some(pos - base);
    if left && pos == base {
        if index == 0 {
            return Some(Vec::new());
        }
        index -= 1;
        partial = None;
    }
    let mut runs = Vec::new();
    while let Some(child) = parent.maybe_child(index) {
        let text = child.text().unwrap_or("\u{fffc}");
        let portion = match partial.take() {
            Some(units) => {
                let byte = byte_offset(text, units)?;
                if left { &text[..byte] } else { &text[byte..] }
            }
            None => text,
        };
        let rest = if left {
            portion.rsplit_once(char::is_whitespace).map(|(_, r)| r)
        } else {
            portion.split_once(char::is_whitespace).map(|(r, _)| r)
        };
        let token = rest.unwrap_or(portion);
        if !token.is_empty() {
            runs.push((token, child.marks()));
        }
        if rest.is_some() || (left && index == 0) {
            break;
        }
        if left { index -= 1 } else { index += 1 }
    }
    if left {
        runs.reverse();
    }
    Some(runs)
}

fn spacing_marks(marks: &[Mark]) -> Marks {
    Marks {
        code: marks.iter().any(|m| m.ty.name() == "code"),
        link: marks
            .iter()
            .find(|m| m.ty.name() == "link")
            .and_then(|m| m.attrs.get("href")?.as_str())
            .map(str::to_owned),
        ..Default::default()
    }
}

pub(super) fn transaction(state: &EditorState, from: usize, typed: &str) -> Option<Transaction> {
    state.selection().as_text()?;
    let at = state.doc().resolve(from).ok()?;
    if !matches!(at.parent().ty().name(), "paragraph" | "heading") || typed.contains(['\r', '\n']) {
        return None;
    }
    let first = typed.chars().next()?;
    let internal = typed
        .chars()
        .zip(typed.chars().skip(1))
        .any(|(a, b)| quiet_core::spacing::wants_space(a, b));
    if !internal {
        if !quiet_core::spacing::is_han(first) && !first.is_ascii_alphanumeric() {
            return None;
        }
        let p = at.parent_offset;
        let preceding = at
            .parent()
            .text_between(p.saturating_sub(2), p, None, Some("\u{fffc}"));
        if !preceding
            .chars()
            .next_back()
            .is_some_and(|c| quiet_core::spacing::wants_space(c, first))
        {
            return None;
        }
    }
    // Ask the ordinary editor insertion for the actual target, including
    // stored marks and the result of replacing an existing text selection.
    let mut ordinary = state.tr();
    ordinary.insert_text(typed, None, None);
    let caret = ordinary.selection();
    let end = ordinary.doc().resolve(caret.head()).ok()?;
    let parent = end.parent();
    if !matches!(parent.ty().name(), "paragraph" | "heading") {
        return None;
    }
    let start = end
        .parent_offset
        .checked_sub(typed.encode_utf16().count())?;
    let (i, _) = parent.content().find_index(start, 0);
    let marks = parent.maybe_child(i)?.marks();
    let left = neighbours(parent, start, true)?;
    let right = neighbours(parent, end.parent_offset, false)?;
    let mut rich = RichText::default();
    for &(s, m) in &left {
        rich.push(s, spacing_marks(m));
    }
    let base = rich.len();
    rich.push(typed, spacing_marks(marks));
    let typed_end = rich.len();
    for (s, m) in right {
        rich.push(s, spacing_marks(m));
    }
    let block = Block::new(BlockKind::Text, rich);
    let pos = Pos::new(block.id, typed_end);
    let mut core = Core::new(Document {
        blocks: vec![block],
        ..Default::default()
    });
    core.sel = Selection::caret(pos);
    if !core.space_typed(typed.len()) {
        return None;
    }
    let spaced = core
        .doc
        .blocks
        .first()?
        .text
        .text
        .get(base..core.sel.head.offset)?;
    // This is the only new payload. Author text outside the typed selection
    // never enters the replacement. Generated spaces drop link/code marks.
    let mut target = spaced.chars().peekable();
    let mut parts = Vec::new();
    let mut chunk = 0;
    for (byte, expected) in typed.char_indices() {
        if target.peek() == Some(&' ') && expected != ' ' {
            target.next();
            if chunk < byte {
                parts.push(state.schema().text(&typed[chunk..byte], marks.to_vec()));
            }
            let inherited = if byte == 0 { left.last()?.1 } else { marks };
            let space_marks = inherited
                .iter()
                .filter(|m| !matches!(m.ty.name(), "link" | "code"))
                .cloned()
                .collect();
            parts.push(state.schema().text(" ", space_marks));
            chunk = byte;
        }
        if target.next()? != expected {
            return None;
        }
    }
    if target.next().is_some() {
        return None;
    }
    parts.push(state.schema().text(&typed[chunk..], marks.to_vec()));
    let mut tr = state.tr();
    tr.replace_selection(Slice::new(Fragment::from(parts), 0, 0));
    tr.set_origin(TransactionOrigin::Input).scroll_into_view();
    Some(tr)
}

#[cfg(all(test, windows))]
mod tests {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;

    #[test]
    fn local_spacing_keeps_existing_source_and_authored_spaces() {
        let neighbour = "\n\n[邻](<target.txt> 'keep') &amp;\n";
        for (id, source, typed, expected, setting) in [
            ("default", "中|", "A", "中A", None),
            ("enabled", "中|", "A", "中 A", Some(true)),
            (
                "unaffected",
                "错A 邻B 中  |。",
                "A",
                "错A 邻B 中  A。",
                Some(true),
            ),
            ("right", "。|中", "A", "。A中", Some(true)),
            ("entity", "&#20013;|", "A", "&#20013; A", Some(true)),
            ("astral", "𠀀|", "A", "𠀀 A", Some(true)),
            ("bold", "**A中|文**", "B", "**A中 B文**", Some(true)),
            ("replace", "中‹旧字›外", "A", "中 A外", Some(true)),
            (
                "url",
                "https://abc/a|z",
                "中",
                "https://abc/a中z",
                Some(true),
            ),
            (
                "link",
                "[a|z](<x> 'T')",
                "中",
                "[a中z](<x> 'T')",
                Some(true),
            ),
            ("code", "`a|z`", "中", "`a中z`", Some(true)),
            (
                "fence",
                "~~~~rs\n  a|z\n~~~~",
                "中",
                "~~~~rs\n  a中z\n~~~~",
                Some(true),
            ),
        ] {
            for eol in ["\n", "\r\n"] {
                run_case(
                    &json!({"id":format!("AUTO-CJK-{id}"),"source":format!("{source}{neighbour}"),"autoCjkSpacing":setting,
                    "steps":[{"text":typed,"ownUndo":true}],"bom":true,"final":format!("{expected}{neighbour}")}),
                    eol,
                );
            }
        }
    }

    #[test]
    fn official_typing_sequence_and_markdown_blocks() {
        run_case(
            &json!({"id":"AUTO-CJK-QUIET-REFERENCE","source":"用|。\n\nEND",
            "autoCjkSpacing":true,"steps":[{"text":"i"},{"text":"Phone"},{"text":"拍了3张"},{"text":" "},{"text":"a"}],
            "final":"用 iPhone 拍了 3 张 a。\n\nEND"}),
            "\r\n",
        );
        for (id, raw) in [
            ("heading", "## 邻。"),
            ("list", "- 邻。"),
            ("cell", "| H |\n| :----- |\n| 邻。 |"),
        ] {
            let byte = raw.find('。').unwrap();
            run_case(
                &json!({"id":format!("AUTO-CJK-{id}"),"source":raw,"caretByte":byte,
                "autoCjkSpacing":true,"steps":[{"text":"2","ownUndo":true}],
                "final":raw.replace('。'," 2。")}),
                "\r\n",
            );
        }
    }

    #[test]
    fn composition_publishes_once_with_typing_and_generated_gaps() {
        run_case(
            &json!({"id":"AUTO-CJK-IME","source":"A|。\n\n[邻](u 'T')","autoCjkSpacing":true,"bom":true,
            "steps":[{"composing":true,"value":"zhong","unpublished":true},{"sink":"zhong","unpublished":true},
            {"sink":"中文B文","unpublished":true},{"composing":false,"value":"","ownUndo":true,"offset":8}],
            "final":"A 中文 B 文。\n\n[邻](u 'T')"}),
            "\r\n",
        );
    }

    #[test]
    fn pasted_text_keeps_internal_han_latin_boundaries() {
        for key in ["paste", "plain-paste"] {
            run_case(
                &json!({"id":format!("AUTO-CJK-{key}"),"key":key,"source":"A|。\n\nTAIL",
                "autoCjkSpacing":true,"text":"中文B","neighbor":"TAIL","expected":"A中文B。\n\nTAIL"}),
                "\r\n",
            );
        }
    }
}
