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
fn rich_text_joins_keep_link_targets_and_utf16_coordinates() {
    use nsh_base::rich_editor::model::{Fragment, Slice};

    let schema = manager().schema().clone();
    for (a, b) in [
        ("甲𠀀e", "\u{301}文"),
        ("👩🏽", "\u{200d}💻a"),
        ("אב🇨", "🇳ع\u{200f}"),
    ] {
        for dest in ["#x", "#y"] {
            let raw = format!("[{a}](#x)😀[{b}]({dest})");
            let doc = Projection::parse(&schema, raw).unwrap().doc;
            let p = doc.child(0);
            assert_eq!(p.child_count(), 3);
            let (left, right) = (p.child(0), p.child(2));
            assert_eq!(left.same_markup(right), dest == "#x");
            let lhs = Fragment::from(left.clone());
            let rhs = Fragment::from(right.clone());
            let joined = lhs.append(&rhs);
            let seam = a.encode_utf16().count();
            let deleted = doc.replace(seam + 1, seam + 3, &Slice::empty()).unwrap();
            deleted.check().unwrap();
            let expected = if dest == "#x" {
                format!("[{a}{b}](#x)")
            } else {
                format!("[{a}](#x)[{b}]({dest})")
            };
            let cold = Projection::parse(&schema, expected).unwrap().doc;
            assert_eq!(deleted, cold);
            for runs in [&joined, deleted.child(0).content()] {
                assert_eq!(runs, cold.child(0).content());
                assert_eq!(runs.size(), seam + b.encode_utf16().count());
                if dest == "#x" {
                    let run = runs.child(0);
                    assert_eq!(run.utf16_len(), runs.size());
                    assert_eq!(&run.cut(0, seam), left);
                    assert_eq!(&run.cut(seam, runs.size()), right);
                } else {
                    assert_eq!(runs.child_count(), 2);
                    assert!(runs.child(0).ptr_eq(left));
                    assert!(runs.child(1).ptr_eq(right));
                }
            }
        }
    }
}

#[test]
fn empty_surrogate_prefix_keeps_the_original_right_run_on_delete() {
    use nsh_base::rich_editor::model::Slice;

    // Model-only boundary: the low half of the first pair rounds down.
    // The empty left piece cannot replace the surviving right node's identity.
    let schema = manager().schema().clone();
    let doc = Projection::parse(&schema, "[𠀀](#x)中[A](#x)".into())
        .unwrap()
        .doc;
    let right = doc.child(0).child(2);
    let result = doc.replace(2, 4, &Slice::empty()).unwrap();
    result.check().unwrap();
    assert_eq!(result.child(0).child_count(), 1);
    assert!(result.child(0).child(0).ptr_eq(right));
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
