use crate::quiet_input_tests::run_case;
use serde_json::json;

#[test]
fn deleting_an_edge_wiki_preserves_the_visible_space_and_the_other_target() {
    for (source, expected) in [
        ("[[‹AB›]] [[AB]]\n", "&#32;[[AB]]\n"),
        ("[[AB]] [[‹AB›]]\n", "[[AB]]&#32;\n"),
        (
            "[[甲|‹AB›]] [[乙#锚|AB]]\n\n尾 __原__ &amp;\n",
            "&#32;[[乙#锚|AB]]\n\n尾 __原__ &amp;\n",
        ),
        ("[[甲|AB]] [[乙#锚|‹AB›]]\n", "[[甲|AB]]&#32;\n"),
        ("首 [[‹AB›]] [[AB]]\n", "首  [[AB]]\n"),
        ("[[‹AB›]]&#32;[[AB]]\n", "&#32;[[AB]]\n"),
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"wiki-edge-space","source":source,"bom":true,
                "reverseSelection":eol == "\r\n","steps":[{"key":"delete","ownUndo":true}],
                "final":expected}),
                eol,
            );
        }
    }
}

#[test]
fn replacing_a_wiki_label_through_its_end_keeps_the_authored_target() {
    for (source, expected) in [
        ("[[‹AB›]]", "[[AB|Ω]]"),
        ("[[A‹B›]]", "[[AB|AΩ]]"),
        (
            "[[./甲#锚|‹AB›]] [AB](quiet-wiki:./甲#锚)\n",
            "[[./甲#锚|Ω]] [AB](quiet-wiki:./甲#锚)\n",
        ),
        (
            "首 [[‹AB›]] 尾 __原__ &amp;\n",
            "首 [[AB|Ω]] 尾 __原__ &amp;\n",
        ),
        ("[[‹AB›]] [[AB]]\n", "[[AB|Ω]] [[AB]]\n"),
        ("[‹AB›](#x)", "[Ω](#x)"),
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"wiki-label-replace", "source":source, "bom":true,
                "reverseSelection":eol == "\r\n", "steps":[{"text":"Ω","ownUndo":true}],
                "final":expected}),
                eol,
            );
        }
    }
    run_case(
        &json!({"id":"wiki-label-clear","source":"[[‹AB›]]",
        "steps":[{"key":"delete","ownUndo":true}],"final":""}),
        "\n",
    );
}

#[test]
fn wiki_breaks_preserve_dialect_on_disk_and_in_single_undo_redo() {
    for (key, sep) in [("Enter", "\n\n"), ("shift+enter", "\\\n")] {
        for (id, marked, expected) in [
            (
                "alias",
                "QA [[qa-neighbor|la¦bel]]\n\n![[qa-neighbor]]\n\nQA-tail\n",
                format!(
                    "QA [[qa-neighbor|la]]{sep}[[qa-neighbor|bel]]\n\n![[qa-neighbor]]\n\nQA-tail\n"
                ),
            ),
            (
                "target",
                "前 &amp; [[./目录/ca¦t#目的]] 邻\n",
                format!(
                    "前 &amp; [[./目录/cat#目的|./目录/ca]]{sep}[[./目录/cat#目的|t#目的]] 邻\n"
                ),
            ),
            (
                "neighbors",
                "[[friend]] QA [[./qa.md|l¦abel]] [[./qa.md|other]] [explicit](quiet-wiki:./qa.md)\n",
                format!(
                    "[[friend]] QA [[./qa.md|l]]{sep}[[./qa.md|abel]] [[./qa.md|other]] [explicit](quiet-wiki:./qa.md)\n"
                ),
            ),
        ] {
            for eol in ["\n", "\r\n"] {
                run_case(
                    &json!({"id":format!("wiki-{id}-{key}"),"source":marked.replace('¦',""),"caretByte":marked.find('¦').unwrap(),"steps":[{"key":key,"ownUndo":true}],"requiresEdit":true,"final":expected}),
                    eol,
                );
            }
        }
    }
}
#[test]
fn wiki_breaks_in_authored_bold_and_explicit_links_keep_their_own_syntax() {
    for (id, key, marked, plain) in [
        (
            "bold",
            "Enter",
            "**[[p|la¦bel]]**",
            "**[[p|la]]**\n\n**[[p|bel]]**",
        ),
        (
            "bold-hard",
            "shift+enter",
            "**[[p|la¦bel]]**",
            "**[[p|la]]**\\\n**[[p|bel]]**",
        ),
        (
            "explicit",
            "Enter",
            "QA [la¦bel](quiet-wiki:p)",
            "QA [la](quiet-wiki:p)\n\n[bel](quiet-wiki:p)",
        ),
        (
            "explicit-hard",
            "shift+enter",
            "QA [la¦bel](quiet-wiki:p)",
            "QA [la](quiet-wiki:p)\\\n[bel](quiet-wiki:p)",
        ),
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":format!("wiki-{id}"),"source":format!("{}\n",marked.replace('¦',"")),"caretByte":marked.find('¦').unwrap(),"steps":[{"key":key,"ownUndo":true}],"requiresEdit":true,"final":format!("{plain}\n")}),
                eol,
            );
        }
    }
}
#[test]
fn wiki_markdown_copy_keeps_authored_and_explicit_syntax_after_splitting() {
    let split = "[[p|la]]\n\n[[p|bel]] [x](quiet-wiki:p)";
    for eol in ["\n", "\r\n"] {
        run_case(
            &json!({"id":"wiki-copy-all","source":split,"caretByte":4,"key":"copy-markdown","clipboard":split.replace('\n',eol)}),
            eol,
        );
        run_case(
            &json!({"id":"wiki-copy-part","source":"[[p|la]]\n\n[[p|b‹e›l]] [x](quiet-wiki:p)","key":"copy-markdown","clipboard":"[[p|e]]"}),
            eol,
        );
    }
}

#[test]
fn wiki_unproven_structural_export_stops_before_materializing_the_display_url() {
    use crate::rich_projection::{Projection, manager};
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
    let m = manager();
    for (spelling, authored_wiki) in [("[[p|label]]", true), ("[label](quiet-wiki:p)", false)] {
        let original = format!("head\n\nA {spelling}\n\nother\n");
        let p = Projection::parse(m.schema(), original.clone()).unwrap();
        let local = p.rich_position(original.find("bel").unwrap()).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                .unwrap();
        let mut tr = state.tr();
        tr.split(local, 1, None).unwrap();
        let next = state.apply(tr).unwrap();
        // patch has no transaction identifying which authored label was split.
        let patch = p.patch(next.doc());
        if authored_wiki {
            assert!(patch.unwrap_err().contains("Wiki"));
        } else {
            let (range, value) = patch.unwrap().unwrap();
            let mut serialized = original;
            serialized.replace_range(range, &value);
            assert_eq!(
                serialized,
                "head\n\nA [la](quiet-wiki:p)\n\n[bel](quiet-wiki:p)\n\nother\n"
            );
        }
    }
}
