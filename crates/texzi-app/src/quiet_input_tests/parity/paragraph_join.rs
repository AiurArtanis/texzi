use super::super::run_case;
use serde_json::json;

#[test]
fn joining_paragraphs_changes_only_their_separator() {
    for left in [
        "左 __保留__ here",
        "左 &amp; __保留__ here",
        r"左 \*literal\* here",
        "同名 [正文][别名] here",
    ] {
        let tail = "\n\n[别名]: <路径.md> '原题'\n\n同名 __保留__ here";
        let source = format!("前段\n\n{left}\n\n右段{tail}");
        let seam = source.find("\n\n右段").unwrap();
        let expected = source.replacen("\n\n右段", "右段", 1);
        for (key, caret) in [("backspace", seam + 2), ("delete", seam)] {
            let case = json!({
                "id":"P85-paragraph-join", "source":source, "bom":true, "caretByte":caret,
                "steps":[{"key":key,"ownUndo":true,"save":true}], "requiresEdit":true,
                "untouchedSuffix":tail, "final":expected,
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn joining_mixed_eol_paragraphs_preserves_every_other_disk_byte() {
    let original =
        "\u{feff}before\r\n\r\nA &amp; __keep__ here\n\r\nB\r\n\r\n<custom>邻</custom>\r";
    let expected = original.replacen("here\n\r\nB", "hereB", 1);
    let source = original
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let case = json!({
        "id":"P85-paragraph-join-mixed","source":source,"originalDisk":original,"finalDisk":expected,
        "caretByte":source.find("\n\nB").unwrap()+2,
        "steps":[{"key":"backspace","ownUndo":true,"save":true}],"requiresEdit":true
    });
    run_case(&case, "mixed");
}

#[test]
fn joining_equal_emphasis_keeps_the_authors_outer_delimiters() {
    let source = "Left __ab__\n\n__cd__ right\n\nTail &amp; neighbor";
    for (key, caret) in [
        ("backspace", source.find("cd").unwrap()),
        ("delete", source.find("ab").unwrap() + 2),
    ] {
        let case = json!({
            "id": "P85-paragraph-join-equal-strong", "source": source, "bom": true, "caretByte": caret,
            "steps": [{"key": key, "save": true, "ownUndo": true}], "requiresEdit": true,
            "final": "Left __abcd__ right\n\nTail &amp; neighbor",
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}
