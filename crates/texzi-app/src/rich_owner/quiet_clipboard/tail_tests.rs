//! #85. Drive the production PasteEvent with in-memory flavors. A short HTML
//! prefix must not reach either the Markdown writer or the native fallback.
use crate::quiet_input_tests::run_case;
use serde_json::json;

const PREFIX: &str = concat!(
    "<h2>标题</h2><p><a href=\"https://example.com\">链接</a></p>",
    "<p>x² + y</p><ul><li>第一<ul><li>第二</li></ul></li></ul>",
    "<table><tr><th>列</th></tr><tr><td>值</td></tr></table>"
);
const TEXT: &str = "标题\n链接\nx² + y\n第一\n第二\n列\n值\n唯一尾段";

#[test]
fn incomplete_external_html_cannot_replace_any_part_of_the_selection() {
    for (tag, html, plain) in [
        ("one", "<p><b>新</b></p>", "新\n唯一尾段"),
        ("inline", "<p><b>新</b></p>", "新内容"),
        ("cut-line", "<p><b>新</b></p>", "新内容\n唯一尾段"),
        ("partial-word", "<p><em>Sam</em></p>", "Sample"),
        ("inline-dashes", "<p>正文</p><hr>", "正文---"),
        ("after-rule", "<p>正文</p><hr>", "正文\n---\n唯一尾段"),
        (
            "after-link",
            r#"<a href="https://example.com">链接</a>"#,
            "链接 (https://example.com)\n唯一尾段",
        ),
        (
            "table",
            "<table><tr><td>甲</td><td>乙</td></tr></table>",
            "甲\t乙\r\n唯一尾段",
        ),
        ("mixed", PREFIX, TEXT),
    ] {
        for (dest, source) in [
            ("paragraph", "A‹old›B"),
            ("cell", "| H |\n| --- |\n| A‹old›B |"),
        ] {
            for eol in ["\n", "\r\n"] {
                let raw = format!("{source}\n\nTail __keep__\n");
                run_case(
                    &json!({
                        "id":format!("85-missing-tail-{tag}-{dest}"),
                        "source":raw, "bom":true, "reverseSelection":true,
                        "steps":[{"matrixPaste":{"text":plain,"html":html},"preserveEditorState":true,"statusContains":"不能保真往返，原文未变"}],
                        "final":raw.replace(['‹','›'], "")
                    }),
                    eol,
                );
            }
        }
    }
}

#[test]
fn complete_fragment_plain_only_and_literal_destinations_keep_the_tail_in_one_edit() {
    let rich = format!("{PREFIX}<p>唯一尾段</p>");
    let literal = format!("~~~txt\nA{TEXT}B\n~~~");
    // #328: plain text keeps its single line ends.
    let plain = format!("A{TEXT}B");
    for (name, body, text, html, result) in [
        (
            "complete",
            "A‹old›B",
            TEXT,
            rich.as_str(),
            "A标题\n\n[链接](https://example.com)\n\nx² + y\n\n- 第一\n\n  - 第二\n\n| 列 |\n| --- |\n| 值 |\n\n唯一尾段B",
        ),
        (
            "inline-complete",
            "A‹old›B",
            "新内容\n唯一尾段",
            "<p><b>新内容</b></p><p>唯一尾段</p>",
            "A**新内容**\n\n唯一尾段B",
        ),
        (
            "rule",
            "A‹old›B",
            "正文\n---",
            "<p>正文</p><hr>",
            "A正文\n\n---\n\nB",
        ),
        (
            "rule-middle",
            "A‹old›B",
            "正文\r\n* * *\r\n尾",
            "<p>正文</p><hr><p>尾</p>",
            "A正文\n\n---\n\n尾B",
        ),
        (
            "rule-omitted",
            "A‹old›B",
            "正文",
            "<p>正文</p><hr>",
            "A正文\n\n---\n\nB",
        ),
        (
            "link-address",
            "A‹old›B",
            "链接 (https://example.com)",
            r#"<a href="https://example.com">链接</a>"#,
            "A[链接](https://example.com)B",
        ),
        (
            "link-address-line",
            "A‹old›B",
            "链接\nhttps://example.com",
            r#"<a href="https://example.com">链接</a>"#,
            "A[链接](https://example.com)B",
        ),
        (
            "shared-start",
            "A‹old›B",
            "新甲内容",
            "<p><b>新乙</b></p>",
            "A**新乙**B",
        ),
        ("plain", "A‹old›B", TEXT, "", plain.as_str()),
        (
            "code",
            "~~~txt\nA‹old›B\n~~~",
            TEXT,
            PREFIX,
            literal.as_str(),
        ),
        (
            "spacing",
            "A‹old›B",
            "新  \r\n\t文\n ",
            "<p><b>新文</b></p>",
            "A**新文**B",
        ),
        (
            "different",
            "A‹old›B",
            "其他\n内容",
            "<p><b>新</b></p>",
            "A**新**B",
        ),
        (
            "internal",
            "A‹old›B",
            "新\n其他",
            r#"<p data-pm-slice="1 1 []"><em>新</em></p>"#,
            "A*新*B",
        ),
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":format!("85-complete-{name}"), "source":format!("{body}\n\nTail __keep__\n"),
                    "bom":true, "requiresEdit":true,
                    "steps":[{"matrixPaste":{"text":text,"html":html},"ownUndo":true}],
                    "final":format!("{result}\n\nTail __keep__\n")
                }),
                eol,
            );
        }
    }
}
