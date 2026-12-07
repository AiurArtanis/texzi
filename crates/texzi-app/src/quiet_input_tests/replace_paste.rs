use super::run_case;
use serde_json::{Value, json};

// The source shared by the expert's word and cross-paragraph recordings.
// Preserve the author spellings and the absence of a final newline.
const SOURCE: &str = "第一段 __bold__ 末尾\n\n第二段开始。\n\n选外 [ref][id]、&amp;、\\* 保留。\n\n[id]: ./本地文件.md \"标题\"";
const NEIGHBOR: &str = "\n\n选外 [ref][id]、&amp;、\\* 保留。\n\n[id]: ./本地文件.md \"标题\"";
const WORD: (&str, &str) = ("第二段", "QA85D词 Hello");
const CROSS: (&str, &str) = ("末尾\n\n第二段", "QA85D跨段 Hello");

fn replay(id: &str, selected: &str, replacement: &str, steps: Vec<Value>) {
    assert_eq!(SOURCE.len(), 120);
    let start = SOURCE.find(selected).unwrap();
    let end = start + selected.len();
    assert_eq!(SOURCE.match_indices(selected).count(), 1);
    let expected = SOURCE.replacen(selected, replacement, 1);
    let case = json!({
        "id": id,
        "source": SOURCE,
        "caretByte": start,
        "endByte": end,
        "steps": steps,
        "requiresEdit": true,
        "untouchedSuffix": NEIGHBOR,
        "finalDisk": expected,
    });
    run_case(&case, "\n");
}

#[test]
fn one_paste_replaces_the_word_and_cross_paragraph_ranges_in_one_undo() {
    for (id, (selected, replacement)) in [("85-D-word-paste", WORD), ("85-D-cross-paste", CROSS)] {
        // This fixture delivers a single PasteEvent directly to the mounted
        // editor sink. The system clipboard is not involved.
        replay(
            id,
            selected,
            replacement,
            vec![json!({"matrixPaste":{"text":replacement}, "ownUndo":true, "save":true})],
        );
    }
}

#[test]
fn one_coalesced_sink_change_and_individual_character_changes_share_the_q_boundary() {
    for (range, (selected, replacement), intermediate) in [
        ("word", WORD, "Q开始。"),
        ("cross", CROSS, "第一段 bold Q开始。"),
    ] {
        for coalesced in [true, false] {
            let delivery = if coalesced { "coalesced" } else { "sequential" };
            let mut steps = if coalesced {
                vec![json!({"sink":replacement, "save":true})]
            } else {
                let mut events = Vec::new();
                let mut text = String::new();
                for ch in replacement.chars() {
                    text.push(ch);
                    events.push(json!({"sink":text}));
                }
                events.last_mut().unwrap()["save"] = true.into();
                events
            };
            // Both transport shapes leave the first replacement as its own
            // history entry under the current ordinary typing contract.
            steps.extend([
                json!({"undo":true, "textContent":intermediate, "save":true}),
                json!({"undo":false}),
            ]);
            replay(
                &format!("85-D-{range}-{delivery}-sink"),
                selected,
                replacement,
                steps,
            );
        }
    }
}
