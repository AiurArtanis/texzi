//! A word inside the only literal line cannot change the block grammar.
//! Use a fresh Markdown import as the oracle, including invisible suffixes.
use super::*;
use crate::rich_projection::text_map::VERBATIM_UNITS;

#[test]
fn rich_text_cuts_match_utf16_slices_and_keep_marked_run_identity() {
    let schema = manager().schema().clone();
    let underline = schema.mark("underline", None).unwrap();
    for raw in [
        "𠀀a中\r\ne\u{301}👩🏽‍💻ש\u{5b8}ع\u{200f}🇨🇳",
        "A👩B😀C",
        "👩",
        "a",
    ] {
        let units: Vec<_> = raw.encode_utf16().collect();
        // The model floors a split surrogate, even within a grapheme.
        let floor = |pos: usize| {
            let pos = pos.min(units.len());
            if matches!(units.get(pos).copied(), Some(0xdc00..=0xdfff)) {
                pos - 1
            } else {
                pos
            }
        };
        for marks in [vec![], vec![underline.clone()]] {
            let leaf = schema.text(raw, marks);
            let positions = (0..=units.len() + 1).chain([usize::MAX]);
            for from in positions.clone() {
                for to in positions.clone() {
                    let start = floor(from);
                    let end = floor(to).max(start);
                    let expected = String::from_utf16(&units[start..end]).unwrap();
                    let cut = leaf.cut(from, to);
                    assert_eq!(cut.text(), Some(expected.as_str()), "{from}..{to}");
                    assert_eq!(cut.utf16_len(), end - start);
                    assert_eq!(cut.node_size(), end - start);
                    assert_eq!(cut.ptr_eq(&leaf), expected == raw);
                    assert!(cut.same_markup(&leaf));
                }
            }
        }
    }
}

#[test]
fn single_line_word_changes_preserve_the_whole_tree_and_every_boundary() {
    let schema = manager().schema().clone();
    for tail in ["", "  ", "\n", "  \r\n"] {
        let mut raw = format!("甲🙂 ab乙 | é 字 👩‍💻{tail}");
        let mut live = Projection::parse(&schema, raw.clone()).unwrap();
        for (old, new) in [
            ("", "K"),
            ("K", ""),
            ("", "中"),
            ("", "𠀀"),
            ("", "e\u{301}"),
        ] {
            let at = raw.find('a').unwrap() + 1;
            assert_eq!(raw.get(at..at + old.len()), Some(old));
            let state =
                EditorState::create(EditorStateConfig::new(schema.clone()).doc(live.doc.clone()))
                    .unwrap();
            let from = live.rich_position(at).unwrap();
            let to = live.rich_position(at + old.len()).unwrap();
            let mut tr = state.tr();
            tr.insert_text(new, Some(from), Some(to));
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            let before = VERBATIM_UNITS.get();
            let (edit, updated) = project(&live, tr.doc(), step).expect("one literal word");
            assert_eq!(edit, (at..at + old.len(), new.to_owned()));
            assert_eq!(VERBATIM_UNITS.get(), before);
            raw.replace_range(edit.0, new);
            let cold = Projection::parse(&schema, raw.clone()).unwrap();
            compare(&updated, &cold);
            live = updated;
        }
    }
}

#[test]
fn mounted_single_line_keeps_bom_line_endings_and_history() {
    let raw = "中😀 word  \n";
    let byte = raw.find("ord").unwrap();
    let case = serde_json::json!({
        "id":"one-line-word", "source":raw, "caretByte":byte, "bom":true,
        "exactKeySequence":true,
        "steps":[
            {"text":"𠀀","raw":"中😀 w𠀀ord  \n","ownUndo":true,"save":true},
            {"key":"backspace","raw":raw,"ownUndo":true,"save":true}
        ],
        "final":raw
    });
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_observed_case(
            &case,
            eol,
            nsh_core::platform::Os::Windows,
            Some(|_, _, step, full| {
                if matches!(step, 1 | 2) {
                    assert_eq!(full, 0);
                }
            }),
        );
    }
}

#[test]
fn a_cached_paragraph_cannot_authorize_a_different_target_or_spelling() {
    let schema = manager().schema().clone();
    let mut p = Projection::parse(&schema, "ab | word  ".into()).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
    let mut tr = state.tr();
    tr.insert_text("K", Some(2), Some(2));
    let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
    assert!(project(&p, tr.doc(), step).is_some());
    for different in [
        "aKb | worX",
        "aKb | **word**",
        "# aKb | word",
        "aKb | word\n\ntail",
    ] {
        let stale = Projection::parse(&schema, different.into()).unwrap();
        assert!(project(&p, &stale.doc, step).is_none(), "{different}");
    }
    p.source = "ab | worX  ".into();
    assert!(project(&p, tr.doc(), step).is_none());
}
