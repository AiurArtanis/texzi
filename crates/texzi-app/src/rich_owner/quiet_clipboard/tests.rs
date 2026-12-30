use super::*;
use crate::{editor_owner::NativeView, rich_owner::RichOwner, rich_projection::Projection};
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};
use nsh_core::prelude::signal;
use serde_json::json;
use std::{
    fs,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn mounted_markdown_replaces_selection_and_preserves_surrounding_source() {
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_case(
            &json!({
                "id":"quiet-clipboard-marked", "source":"前‹旧›后\n\n邻 &amp; 文", "key":"paste",
                "text":"**新**", "expected":"前**新**后\n\n邻 &amp; 文", "neighbor":"邻 &amp; 文"
            }),
            eol,
        );
    }
}

#[test]
fn mounted_escaped_markdown_stays_literal_after_quiet_has_parsed_it() {
    crate::quiet_input_tests::run_case(
        &json!({
            "id":"quiet-clipboard-escaped", "source":"A‹old›B\n\n邻 &amp; 文", "key":"paste",
            "text":r"\*\*新\*\*", "expected":r"A\*\*新\*\*B".to_string()+"\n\n邻 &amp; 文", "neighbor":"邻 &amp; 文"
        }),
        "\n",
    );
}
#[test]
fn mounted_empty_body_parses_block_markdown() {
    crate::quiet_input_tests::run_case(
        &json!({
            "id":"quiet-clipboard-heading", "source":"|", "key":"paste",
            "text":"# 剪贴", "kind":"heading", "expected":"# 剪贴", "neighbor":""
        }),
        "\n",
    );
}

#[test]
fn nested_nonempty_bullet_accepts_inline_quiet_paste() {
    crate::quiet_input_tests::run_case(
        &json!({
            "id":"quiet-clipboard-list", "source":"- A‹old›B\n\n邻 &amp; 文", "key":"paste",
            "text":"**新**", "expected":"- A**新**B\n\n邻 &amp; 文", "neighbor":"邻 &amp; 文"
        }),
        "\r\n",
    );
}
#[test]
fn mounted_code_keeps_leading_blank_and_literal_markers() {
    crate::quiet_input_tests::run_case(
        &json!({
            "id":"quiet-clipboard-code", "source":"```txt\nA|B\n```\n\n邻 &amp; 文", "key":"paste",
            "text":"\r\n# 原样", "expected":"```txt\nA\n# 原样B\n```\n\n邻 &amp; 文", "neighbor":"邻 &amp; 文"
        }),
        "\r\n",
    );
}

#[test]
fn external_html_wins_when_it_adds_formatting_and_text_wins_when_restated() {
    for (text, html, expected) in [
        ("别处", "<p><b>新</b></p>", "A**新**B"),
        ("**新**", "<span>**新**</span>", "A**新**B"),
    ] {
        crate::quiet_input_tests::run_case(
            &json!({
                "id":"quiet-clipboard-mime", "source":"A‹old›B\n\n邻 &amp; 文", "key":"paste",
                "text":text, "html":html, "expected":format!("{expected}\n\n邻 &amp; 文"), "neighbor":"邻 &amp; 文"
            }),
            "\r\n",
        );
    }
}

#[test]
fn file_and_image_events_do_not_overwrite_selection_with_their_html_fallback() {
    for (resource, html) in [
        ("file", "<p><b>wrong</b></p>"),
        ("image", "<p>wrong</p>"),
        (
            "image",
            r#"<img src="https://example.com/placeholder.png">"#,
        ),
    ] {
        crate::quiet_input_tests::run_case(
            &json!({
                "id":"quiet-clipboard-resource", "source":"A‹old›B\n\n邻 &amp; 文",
                "key":"paste", "text":"wrong", "html":html, "pasteResource":resource
            }),
            "\r\n",
        );
    }
}

#[test]
fn bitmap_with_rich_content_preserves_marks_and_code_pastes_literal_text() {
    for eol in ["\n", "\r\n"] {
        for (id, body, html, expected) in [
            ("formatted", "A‹old›B", "<p><b>新</b></p>", "A**新**B"),
            (
                "internal",
                "A‹old›B",
                r#"<p data-pm-slice="1 1 []"><em>新</em></p>"#,
                "A*新*B",
            ),
            (
                "code",
                "```txt\nA‹old›B\n```",
                "<p><b>新</b></p>",
                "```txt\nArawB\n```",
            ),
        ] {
            crate::quiet_input_tests::run_case(
                &json!({
                    "id":format!("bitmap-content-{id}"), "source":format!("{body}\n\n邻 &amp; 文"),
                    "key":"paste", "text":"raw", "html":html, "pasteResource":"image",
                    "expected":format!("{expected}\n\n邻 &amp; 文"), "neighbor":"邻 &amp; 文"
                }),
                eol,
            );
        }
    }
}

#[test]
fn focused_plain_paste_key_uses_text_only_and_discards_an_answer_after_blur() {
    for blur in [false, true] {
        crate::quiet_input_tests::run_case(
            &json!({
                "id":"quiet-clipboard-shortcut", "source":"A‹old›B\n\n邻 &amp; 文", "key":"plain-paste",
                "text":"# 原样", "blurBeforeClipboard":blur,
                "expected":"A# 原样B\n\n邻 &amp; 文", "neighbor":"邻 &amp; 文"
            }),
            "\r\n",
        );
    }
}
struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn roundtrip(action: impl FnOnce(&Rc<RichOwner>), expected: &str) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _async = rt.enter();
    let fixture = Fixture(std::env::temp_dir().join(format!(
            "texzi-quiet-clipboard-{}-{}.md",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    let original = "AoldB\r\n\r\n邻 &amp; 文";
    fs::write(&fixture.0, original).unwrap();
    let source = NativeView::open_file(&fixture.0).unwrap();
    let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
    owner.activate().unwrap();
    let state = owner.session.state();
    let before = state.doc().clone();
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(state.doc(), 2, Some(5)));
    owner.session.dispatch(tr).unwrap();
    action(&owner);
    assert!(owner.status.get().is_empty(), "{}", owner.status.get());
    assert_eq!(
        source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap().0),
        1
    );
    let check = |bytes: &str| {
        rt.block_on(source.save_file(fixture.0.clone(), true, false))
            .unwrap();
        assert_eq!(fs::read(&fixture.0).unwrap(), bytes.as_bytes());
        let opened = NativeView::open_file(&fixture.0).unwrap();
        let projection =
            Projection::parse(state.schema(), opened.snapshot().unwrap().rope.to_string()).unwrap();
        assert_eq!(owner.session.state().doc(), &projection.doc);
    };
    check(expected);
    owner.history(true);
    check(original);
    assert_eq!(owner.session.state().doc(), &before);
}

#[test]
fn html_text_and_markup_save_and_undo_with_safe_links() {
    roundtrip(
        |owner| {
            assert!(owner.session.paste_html("<p><strong>新</strong><a href='javascript:void(0)'>链</a><script>ignored()</script></p>"));
        },
        "A**新**链B\r\n\r\n邻 &amp; 文",
    );
}

#[test]
fn explicit_plain_keeps_asterisks_literal_and_undoes_in_one_edit() {
    roundtrip(
        |owner| {
            assert!(owner.session.paste_text("**新**"));
            assert_eq!(
                owner.session.state().doc().child(0).text_content(),
                "A**新**B"
            );
        },
        "A\\*\\*新\\*\\*B\r\n\r\n邻 &amp; 文",
    );
}

#[test]
fn plain_copy_uses_quiet_selection_and_keeps_host_internal_html() {
    crate::quiet_input_tests::run_case(
        &json!({
            "id":"quiet-clipboard-copy", "source":"‹前**新**后›\n\n邻 &amp; 文", "key":"copy", "text":"前新后"
        }),
        "\n",
    );
}
#[test]
fn late_clipboard_result_cannot_edit_a_changed_selection_or_another_view() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let native = NativeView::fixture("前 old 后");
    let first = RichOwner::new(native.sibling().unwrap(), signal(String::new())).unwrap();
    let other = RichOwner::new(native.sibling().unwrap(), signal(String::new())).unwrap();
    first.activate().unwrap();
    other.activate().unwrap();
    first.session.set_focused(true);
    let view_switch = PasteDestination::capture(first.id).unwrap();
    first.session.set_focused(false);
    other.session.set_focused(true);
    assert!(!view_switch.apply("stale"));
    other.session.set_focused(false);
    first.session.set_focused(true);
    let moved = PasteDestination::capture(first.id).unwrap();
    let state = first.session.state();
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(state.doc(), 2, None));
    first.session.dispatch(tr).unwrap();
    assert!(!moved.apply("stale"));
    let edited = PasteDestination::capture(first.id).unwrap();
    assert!(first.session.paste_text("新"));
    assert!(!edited.apply("stale"));
    assert_eq!(native.snapshot().unwrap().rope.to_string(), "前新 old 后");
}
#[test]
fn large_flat_html_remains_eligible_and_deep_markdown_retains_its_text() {
    let html = "<p>line</p>".repeat(300);
    let clip = Clip::read(&html).unwrap().markdown(4).unwrap();
    assert_eq!(clip.lines().filter(|line| *line == "line").count(), 300);
    let deep = format!("{}<b>x</b>", "<div>".repeat(300));
    assert!(Clip::read(&deep).is_none());

    let nested = (0..80)
        .map(|i| format!("{}- L{i}", "  ".repeat(i)))
        .collect::<Vec<_>>()
        .join("\n");
    let manager = crate::rich_projection::manager();
    let parsed = MarkdownFormat::default().parse_fragment(manager.schema(), &nested);
    let plain = parsed
        .unwrap()
        .iter()
        .map(Node::text_content)
        .collect::<String>();
    assert!(plain.contains("L0") && plain.contains("L79"), "{plain}");
}
