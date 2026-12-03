//! Style-only rewrites keep inline spelling and newline provenance outside
//! the actual Markdown delimiters. A complete reparse validates every plan.
use super::{Block, Projection};
use nsh_base::rich_editor::model::Node;
use std::ops::Range;

type Edits = Vec<(Range<usize>, String)>;

pub(super) fn edits(p: &Projection, next: &Node) -> Result<Option<Edits>, String> {
    if p.doc.child_count() != next.child_count() {
        return Ok(None);
    }
    let mut plan = Vec::new();
    let mut previous_changed = false;
    for (index, block) in p.blocks.iter().enumerate() {
        let new = next.child(index);
        let changed = &block.node != new;
        if changed {
            let Some(mut edits) = syntax_edits(&p.source, block, new)? else {
                return Ok(None);
            };
            plan.append(&mut edits);
        }
        // Adjacent headings need no blank line in Markdown. After conversion
        // two plain paragraphs would join unless we insert one separator.
        if index > 0
            && (changed || previous_changed)
            && new.ty().name() == "paragraph"
            && next.child(index - 1).ty().name() == "paragraph"
        {
            let gap_start = p.blocks[index - 1].source.end;
            let gap = &p.source[gap_start..block.source.start];
            if let Some((before, after)) = gap.split_once('\n')
                && [before, after]
                    .into_iter()
                    .all(|s| s.trim_matches([' ', '\t']).is_empty())
            {
                let at = gap_start + before.len();
                plan.push((at..at, "\n".into()));
            }
        }
        previous_changed = changed;
    }
    if plan.is_empty() {
        return Ok(None);
    }
    plan.retain(|(range, text)| p.source.get(range.clone()) != Some(text.as_str()));
    plan.sort_by_key(|(range, _)| (range.start, range.end));
    let mut candidate = String::with_capacity(p.source.len());
    let mut last = 0;
    for (range, text) in &plan {
        candidate.push_str(&p.source[last..range.start]);
        candidate.push_str(text);
        last = range.end;
    }
    candidate.push_str(&p.source[last..]);
    if !Projection::parse_live(next, candidate).is_ok_and(|parsed| &parsed.doc == next) {
        return Err("该段落样式暂不能保真往返，原文未变；可使用源码编辑".into());
    }
    Ok(Some(plan))
}

fn syntax_edits(source: &str, block: &Block, new: &Node) -> Result<Option<Edits>, String> {
    let old = &block.node;
    let (a, z) = (old.ty().name(), new.ty().name());
    if block.opaque
        || !matches!(a, "paragraph" | "heading")
        || !matches!(z, "paragraph" | "heading")
        || a == "paragraph" && z == "paragraph"
        || old.content() != new.content()
    {
        return Ok(None);
    }
    let level = if z == "heading" {
        new.attrs()
            .get("level")
            .and_then(|v| v.as_u64())
            .filter(|n| (1..=6).contains(n))
            .ok_or("标题级别必须是 H1–H6")? as usize
    } else {
        0
    };
    let raw = &source[block.source.clone()];
    let indent = raw.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return Err("该块缩进不能可靠转换段落样式，原文未变".into());
    }
    let first_end = raw.find('\n').unwrap_or(raw.len());
    let first = &raw[..first_end];
    let run = first[indent..].bytes().take_while(|b| *b == b'#').count();
    let atx = a == "heading"
        && (1..=6).contains(&run)
        && first
            .as_bytes()
            .get(indent + run)
            .is_none_or(|b| matches!(b, b' ' | b'\t'));
    let start = block.source.start;
    let mut plan: Edits = vec![];
    if a == "paragraph" {
        plan.push((
            start + indent..start + indent,
            format!("{} ", "#".repeat(level)),
        ));
    } else if atx {
        let marker_end = indent + run;
        if z == "heading" {
            plan.push((start + indent..start + marker_end, "#".repeat(level)));
        } else {
            let body_start = marker_end
                + first[marker_end..]
                    .bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count();
            plan.push((start + indent..start + body_start, String::new()));
            let content_end = first.trim_end_matches([' ', '\t']).len();
            let closing = first[..content_end]
                .bytes()
                .rev()
                .take_while(|b| *b == b'#')
                .count();
            let closing_start = content_end - closing;
            if closing > 0
                && closing_start >= body_start
                && matches!(first.as_bytes()[closing_start - 1], b' ' | b'\t')
            {
                let mut remove = closing_start;
                while remove > body_start && matches!(first.as_bytes()[remove - 1], b' ' | b'\t') {
                    remove -= 1;
                }
                plan.push((start + remove..start + first.len(), String::new()));
            }
        }
    } else {
        // The parser owns this Setext block. Keep its inline source untouched;
        // changing to ATX/P removes only the internal underline separator. The
        // original terminal EOL lies outside block.source and is never reinput.
        let at = raw
            .rfind('\n')
            .ok_or("该标题缺少可核对的语法边界，原文未变")?;
        let underline = &raw[at + 1..];
        let pad = underline.bytes().take_while(|b| *b == b' ').count();
        let marker = underline[pad..].trim_end_matches([' ', '\t']);
        if pad > 3
            || marker.is_empty()
            || !(marker.bytes().all(|b| b == b'=') || marker.bytes().all(|b| b == b'-'))
        {
            return Err("该标题的下划线边界不能可靠核对，原文未变".into());
        }
        if z == "heading" && matches!(level, 1 | 2) {
            plan.push((
                start + at + 1 + pad..start + at + 1 + pad + marker.len(),
                if level == 1 { "=" } else { "-" }.repeat(marker.len()),
            ));
        } else {
            plan.push((start + at..block.source.end, String::new()));
            if z == "heading" {
                plan.push((
                    start + indent..start + indent,
                    format!("{} ", "#".repeat(level)),
                ));
            }
        }
    }
    Ok(Some(plan))
}

#[cfg(all(test, windows))]
mod tests {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;

    #[test]
    fn mixed_setext_atx_and_paragraph_selection_changes_only_heading_syntax() {
        let source = "‹A &amp; B\n\nC\n===\n\n## D› ###\n\n[keep]: <u> 'k'\n";
        for n in 1..=6 {
            let hashes = "#".repeat(n);
            let middle = match n {
                1 => "C\n===".into(),
                2 => "C\n---".into(),
                _ => format!("{hashes} C"),
            };
            let expected =
                format!("{hashes} A &amp; B\n\n{middle}\n\n{hashes} D ###\n\n[keep]: <u> 'k'\n");
            let req = json!({"id":format!("turn-mixed-h{n}"), "source":source, "bom":true,
                "steps":[{"key":format!("ctrl+alt+{n}"),"selection":[1,12],"ownUndo":true}],
                "final":expected});
            for eol in ["\n", "\r\n"] {
                run_case(&req, eol);
            }
        }
    }
    #[test]
    fn all_headings_toggle_back_to_three_paragraphs_and_keep_selection() {
        let case = json!({"id":"turn-all-back","source":"## ‹A\nB\n---\n## C›\n\nEND",
            "steps":[{"key":"ctrl+alt+2","ownUndo":true,"selection":[1,8]}],
            "final":"A\n\nB\n\nC\n\nEND"});
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
    #[test]
    fn paragraph_shortcut_preserves_existing_paragraph_and_setext_neighbors() {
        let case = json!({"id":"turn-paragraph","source":"P‹A\n\nB\n===\n\n### C› ###\n\nEND",
            "steps":[{"key":"ctrl+alt+0","ownUndo":true,"selection":[2,9]}],
            "final":"PA\n\nB\n\nC\n\nEND"});
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
    #[test]
    fn mixed_selection_first_sets_all_then_next_press_toggles_all_off() {
        use quiet_core::{
            editor::core::Core,
            model::{Block as QuietBlock, BlockKind, Document, RichText},
        };
        let heading = BlockKind::Heading {
            level: 2,
            seq_auto: false,
        };
        let blocks = vec![
            QuietBlock::new(heading.clone(), RichText::plain("A")),
            QuietBlock::new(BlockKind::Text, RichText::plain("B")),
        ];
        let ids: Vec<_> = blocks.iter().map(|b| b.id).collect();
        let mut quiet = Core::new(Document {
            blocks,
            ..Default::default()
        });
        quiet.toggle_turn_into(&ids, heading.clone());
        assert!(ids.iter().all(|id| quiet.kind_of(*id) == Some(&heading)));
        quiet.toggle_turn_into(&ids, heading);
        assert!(
            ids.iter()
                .all(|id| quiet.kind_of(*id) == Some(&BlockKind::Text))
        );
        let case = json!({"id":"turn-repeat","source":"## ‹A\n\nB›\n\nEND",
            "steps":[{"key":"ctrl+alt+2","ownUndo":true,"save":true,"selection":[1,5]},
                     {"key":"ctrl+alt+2","ownUndo":true,"selection":[1,5]}],
            "final":"A\n\nB\n\nEND"});
        run_case(&case, "\r\n");
    }
    #[test]
    fn composing_heading_key_leaves_source_and_history_intact() {
        let case = json!({"id":"turn-composing","source":"A‹a\n\nB›",
            "steps":[{"composing":true,"value":"ni","unpublished":true},
                     {"key":"ctrl+alt+2","unpublished":true},
                     {"composing":false,"value":"","unpublished":true}],
            "final":"Aa\n\nB"});
        run_case(&case, "\r\n");
    }
}
