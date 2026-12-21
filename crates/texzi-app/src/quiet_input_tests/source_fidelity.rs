use super::run_case;
use serde_json::json;

#[test]
fn source_rule_selection_owns_only_the_authored_line() {
    for marker in ["* * *", "---", "___", "*****"] {
        for (reverse, eol) in [(false, "\n"), (true, "\r\n")] {
            for action in [
                json!({"key":"delete"}),
                json!({"key":"backspace"}),
                json!({"text":"q"}),
            ] {
                let inserted = action["text"].as_str().unwrap_or("");
                let mut step = action.clone();
                step["ownUndo"] = true.into();
                step["save"] = true.into();
                run_case(
                    &json!({
                        "id":"source-rule","source":format!("A\n\n‹{marker}›\n\nB\n"),"switchFromSource":true,"exactKeySequence":true,
                        "reverseSelection":reverse,"bom":reverse,"requiresEdit":true,
                        "steps":[step],"final":format!("A\n\n{inserted}\n\nB\n")
                    }),
                    eol,
                );
            }
        }
    }
}

#[test]
fn source_cell_and_whole_row_edits_keep_their_original_scope() {
    for (selected, expected) in [("L‹X› | YR", "Lq | YR"), ("‹LX | YR›", " | q")] {
        run_case(
            &json!({
                "id":"complete-cells","source":format!("| A | B |\n| --- | --- |\n| {selected} |\n\nSAFE\n"),
                "switchFromSource":true,"exactKeySequence":true,"requiresEdit":true,"bom":true,
                "steps":[{"text":"q","ownUndo":true,"save":true}],
                "final":format!("| A | B |\n| --- | --- |\n| {expected} |\n\nSAFE\n")
            }),
            "\r\n",
        );
    }
}

#[test]
fn paste_balanced_url_keeps_the_entire_visible_label_and_destination() {
    for tail in ["a(文)", "abc(x)", "abc(x)y", "a(中文)中", "a(b(c)d)"] {
        let url = format!("https://a.test/{tail}");
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":"whole-url","source":"|\n\nSAFE\n","requiresEdit":true,
                    "steps":[{"matrixPaste":{"text":url},"textContent":url,"ownUndo":true,"save":true}],
                    "final":format!("[{url}](<{url}>)\n\nSAFE\n")
                }),
                eol,
            );
        }
    }
}

#[test]
fn paste_single_link_splices_before_unselected_whitespace() {
    let url = "https://a.test/file";
    for suffix in [
        " ",
        "  ",
        "\t",
        " \n\nSAFE\n",
        "  \nCD",
        " \nCD",
        "\nCD",
        "\\\nCD",
    ] {
        for (prefix, eol) in [("pre", "\n"), ("中文", "\r\n")] {
            run_case(
                &json!({
                    "id":"url-end","source":format!("{prefix}|{suffix}"),"requiresEdit":true,
                    "steps":[{"matrixPaste":{"text":url},"ownUndo":true,"save":true}],
                    "final":format!("{prefix}[{url}]({url}){suffix}")
                }),
                eol,
            );
        }
    }
}

#[test]
fn source_soft_wrap_space_does_not_disable_the_paragraph() {
    for (before, after, expected) in [
        ("", "pre \nfollowing", "xpre \nfollowing"),
        ("pre", " \nfollowing", "prex \nfollowing"),
        ("pre ", "\nfollowing", "prex \nfollowing"),
        ("pre \n", "following", "pre \nxfollowing"),
        ("a", " \nb", "ax \nb"),
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":"soft-space","source":format!("{before}|{after}\n\nSAFE\n"),
                    "switchFromSource":true,"exactKeySequence":true,"requiresEdit":true,
                    "steps":[{"text":"x","ownUndo":true,"save":true}],
                    "final":format!("{expected}\n\nSAFE\n")
                }),
                eol,
            );
        }
    }
}

#[test]
fn url_markup_is_not_inferred_in_code_or_on_unmatched_trailing_text() {
    for url in ["https://a.test/a(文))", "https://a.test/a(x)."] {
        run_case(
            &json!({
                "id":"literal-url","source":"|\n\nSAFE\n","requiresEdit":true,
                "steps":[{"matrixPaste":{"text":url},"textContent":url,"ownUndo":true,"save":true}],
                "final":format!("{url}\n\nSAFE\n")
            }),
            "\n",
        );
    }
    let url = "https://a.test/a(文)";
    run_case(
        &json!({
            "id":"code-url","source":"~~~\nX|Y\n~~~\n\nSAFE\n","requiresEdit":true,
            "steps":[{"matrixPaste":{"text":url},"ownUndo":true,"save":true}],
            "final":format!("~~~\nX{url}Y\n~~~\n\nSAFE\n")
        }),
        "\r\n",
    );
}
