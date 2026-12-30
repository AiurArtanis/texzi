//! Only gaps at and inside the committed input get a space. The neighbouring
//! words tell whether the input continues an address, and the host's original
//! marks go into the writeback.
use super::inline::byte_offset;
use nsh_base::rich_editor::{
    model::{Fragment, Mark, Node, Slice},
    state::{EditorState, Transaction, TransactionOrigin},
};
use texzi_markdown::spacing;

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

/// Whether one code span or one link holds both of two characters.
fn joined(left: &[Mark], right: &[Mark]) -> bool {
    let find = |marks: &[Mark], name: &str| marks.iter().find(|m| m.ty.name() == name).cloned();
    let link = |marks: &[Mark]| find(marks, "link")?.attrs.get("href").cloned();
    find(left, "code").is_some() && find(right, "code").is_some()
        || link(left).is_some_and(|href| link(right) == Some(href))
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
        .any(|(a, b)| spacing::wants_space(a, b));
    if !internal {
        if !spacing::is_han(first) && !first.is_ascii_alphanumeric() {
            return None;
        }
        let p = at.parent_offset;
        let preceding = at
            .parent()
            .text_between(p.saturating_sub(2), p, None, Some("\u{fffc}"));
        if !preceding
            .chars()
            .next_back()
            .is_some_and(|c| spacing::wants_space(c, first))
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
    let mut text = String::new();
    let mut runs = Vec::new();
    for &(run, marks) in left.iter().chain([&(typed, marks)]).chain(&right) {
        text.push_str(run);
        runs.push((text.len(), marks));
    }
    let marks_at = |at: usize| runs[runs.partition_point(|&(end, _)| end <= at)].1;
    let base: usize = left.iter().map(|(run, _)| run.len()).sum();
    let gaps = spacing::gaps(&text, |a, b| joined(marks_at(a), marks_at(b)));
    let mut gaps = gaps
        .into_iter()
        .filter(|gap| (base..base + typed.len()).contains(gap))
        .map(|gap| gap - base)
        .peekable();
    gaps.peek()?;
    // This is the only new payload. Author text outside the typed selection
    // never enters the replacement. Generated spaces drop link/code marks.
    let mut parts = Vec::new();
    let mut chunk = 0;
    for gap in gaps {
        if chunk < gap {
            parts.push(state.schema().text(&typed[chunk..gap], marks.to_vec()));
        }
        let inherited = if gap == 0 { left.last()?.1 } else { marks };
        let around = inherited
            .iter()
            .filter(|m| !matches!(m.ty.name(), "link" | "code"))
            .cloned()
            .collect();
        parts.push(state.schema().text(" ", around));
        chunk = gap;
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
