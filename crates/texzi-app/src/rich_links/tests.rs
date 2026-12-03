use super::*;
use nsh_base::rich_editor::state::{DecorationKind, EditorStateConfig, TextSelection};
use serde_json::json;

fn model(content: Value) -> Node {
    let manager = crate::rich_projection::manager();
    Node::from_json(manager.schema(), &json!({"type":"doc", "content":content})).unwrap()
}

fn keep_mark(_: &Node, _: usize, target: LinkTarget) -> Option<LinkTarget> {
    Some(target)
}

#[test]
fn only_http_with_a_host_is_found_and_chinese_punctuation_is_excluded() {
    let text = "甲https://例子.测试/路径?q=3#角， (https://a.test/(one)?q=two)！ \
        [HTTPS://[::1]:8080/a] https://b.test/a(foo)))； \
        ftp://a.test a.test xhttps://a.test javascript:https://evil.test \
        http:// https:///no-host https://last.test/end...";
    let mut found = Vec::new();
    scan_urls(text, |range, url| {
        assert_eq!(&text[range], url);
        found.push(url.to_owned());
    });
    assert_eq!(
        found,
        [
            "https://例子.测试/路径?q=3#角",
            "https://a.test/(one)?q=two",
            "HTTPS://[::1]:8080/a",
            "https://b.test/a(foo)",
            "https://last.test/end",
        ]
    );
}

#[test]
fn rich_spans_are_utf16_and_leave_explicit_link_and_code_atoms_alone() {
    let url = "https://visible.test/页";
    let doc = model(json!([
        {"type":"paragraph", "content":[
            {"type":"text", "text":"甲💡https://visible."},
            {"type":"text", "text":"test/页", "marks":[{"type":"bold"}]},
            {"type":"text", "text":"，"},
            {"type":"text", "text":"https://label.test", "marks":[
                {"type":"link", "attrs":{"href":"https://target.test"}}
            ]},
            {"type":"text", "text":"https://code.test", "marks":[{"type":"code"}]}
        ]},
        {"type":"codeBlock", "content":[{"type":"text", "text":"https://fence.test"}]}
    ]));
    let decorated = decorate(&doc, &|_| false, &keep_mark);
    let spans = decorated.find(None, None);
    assert_eq!(spans.len(), 1);
    let one = spans[0];
    let from = 1 + "甲💡".encode_utf16().count();
    let end = from + url.encode_utf16().count();
    assert_eq!((one.from, one.to), (from, end));
    assert_eq!(target_at(&doc, from + 2).unwrap().href, url);
    assert!(target_at(&doc, from - 1).is_none());
    assert!(target_at(&doc, end).is_none());
    let explicit = target_at(&doc, end + 2).unwrap();
    assert_eq!(explicit.href, "https://target.test");
    assert_eq!(explicit.label.as_deref(), Some("https://label.test"));
    assert!(target_at(&doc, explicit.range.end + 1).is_none());

    let with_hints = decorate(&doc, &|target| target.validated_url().is_ok(), &keep_mark);
    let spans = with_hints.find(None, None);
    assert_eq!(spans.len(), 2);
    let explicit_hint = spans
        .iter()
        .find(|span| span.from == explicit.range.start)
        .unwrap();
    assert_eq!(explicit_hint.to, explicit.range.end);
    let DecorationKind::Inline { attrs, .. } = &explicit_hint.kind else {
        panic!("text range")
    };
    assert!(!attrs.contains_key("class"));
    assert_eq!(attrs["aria-label"], json!(explicit.accessible_name()));
}

#[test]
fn markdown_projection_keeps_automatic_urls_as_ink_and_explicit_syntax_as_marks() {
    use crate::{editor_owner::NativeView, rich_owner::ModeGate};
    use nsh_base::editor::ExternalDocument;

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let markdown = concat!(
        "见 https://bare.test/a，或 [说明](https://explicit.test) 与 <https://angle.test>。",
        " www.legacy.test alice@example.org [www.manual.test](http://www.manual.test) ",
        "[索引][reference] [www.different.test](https://manual-target.test) ",
        "<mailto:contact@example.org> <xmpp:user@example.org>。\r\n\r\n",
        "[reference]: https://reference.test\n\n",
        "`https://code.test/`\r\n\r\n| A |\n|---|\n| https://table.test |\n",
    );
    let source = NativeView::fixture(markdown);
    let initial = source.snapshot().unwrap();
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let state = gate.session().state();
    let mut marks = Vec::new();
    state.doc().descendants(&mut |node, _, _, _| {
        marks.extend(node.marks().iter().filter_map(|mark| {
            (mark.ty.name() == "link")
                .then(|| mark.attrs().get("href")?.as_str().map(str::to_owned))
                .flatten()
        }));
        true
    });
    assert_eq!(
        marks,
        [
            "https://explicit.test",
            "https://angle.test",
            "http://www.legacy.test",
            "mailto:alice@example.org",
            "http://www.manual.test",
            "https://reference.test",
            "https://manual-target.test",
            "mailto:contact@example.org",
            "xmpp:user@example.org",
        ]
    );
    let decorations = decorate(state.doc(), &|_| false, &keep_mark);
    assert_eq!(decorations.find(None, None).len(), 2);
    for (label, allowed) in [
        ("https://bare.test/a", true),
        ("www.legacy.test", false),
        ("www.manual.test", true),
        ("www.different.test", true),
        ("索引", true),
        ("alice@example.org", false),
        ("mailto:contact@example.org", false),
        ("xmpp:user@example.org", false),
    ] {
        let session = gate.session();
        let state = session.state();
        let mut at = None;
        state.doc().descendants(&mut |node, pos, _, _| {
            if let Some(text) = node.text()
                && let Some(byte) = text.find(label)
            {
                at = Some(pos + text[..byte].encode_utf16().count() + 1);
            }
            true
        });
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), at.unwrap(), None));
        session.dispatch(select).unwrap();
        let reason = gate.current_link_block_reason();
        if reason.is_none() != allowed {
            let state = session.state();
            let projection =
                crate::rich_projection::Projection::parse(state.schema(), initial.rope.to_string())
                    .unwrap();
            let pos = state.selection().head();
            let source = projection.source_position(pos);
            let resource = projection.resource_at(pos, crate::rich_projection::ResourceKind::Link);
            panic!(
                "{label}: {reason:?}, target {:?}, source {source:?}, resource {resource:?}",
                target_at(state.doc(), pos)
            );
        }
    }

    let session = gate.session();
    let mut edit = session.state().tr();
    edit.insert_text("看", Some(1), Some(2));
    session.dispatch(edit).unwrap();
    assert_eq!(
        source.current_body().unwrap().to_utf8(),
        markdown.replacen('见', "看", 1).as_bytes(),
        "{}",
        gate.status.get()
    );
    assert!(source.is_dirty().unwrap());
    gate.shell_history(true).unwrap();
    assert_eq!(
        source.current_body().unwrap().to_utf8(),
        markdown.as_bytes()
    );
    gate.to_source();
    let final_state = source.snapshot().unwrap();
    assert!(!gate.rich_mode.get(), "{}", gate.status.get());
    assert_eq!(final_state.rope, initial.rope);
    assert!(!source.is_dirty().unwrap());
}

#[test]
fn only_deliberate_gestures_open_and_the_plugin_never_dispatches() {
    let doc = model(json!([{"type":"paragraph", "content":[
        {"type":"text", "text":"你 https://open.test/。后"}
    ]}]));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let log = opened.clone();
    let plugin = plugin(
        move |target| {
            log.lock().unwrap().push(target.href.clone());
            true
        },
        |target| target.validated_url().is_ok(),
        keep_mark,
    );
    let selection = TextSelection::create(&doc, 5, None);
    let state = EditorState::create(
        EditorStateConfig::new(doc.schema().clone())
            .selection(selection)
            .doc(doc.clone()),
    )
    .unwrap();
    let mut never_edit = |_: Transaction| panic!("link interaction dispatched a transaction");
    let mut click = ClickEvent::default();
    let ink = |start, end| start == 3 && end == 21;
    assert!(plugin.shows_link_cursor(&state, 5, &ink));
    assert!(!plugin.shows_link_cursor(&state, 5, &|_, _| false));
    assert!(!plugin.shows_link_cursor(&state, 2, &ink));
    assert_eq!(plugin.completed_click_target(&state, 5, &click, &ink), None);
    click.ctrl = true;
    assert!(!plugin.handle_precise_click(&state, 5, &click, &ink, &mut never_edit));
    assert_eq!(plugin.completed_click_target(&state, 2, &click, &ink), None);
    assert_eq!(
        plugin.completed_click_target(&state, 5, &click, &|_, _| false),
        None
    );
    let range = plugin
        .completed_click_target(&state, 5, &click, &ink)
        .unwrap();
    assert_eq!(
        plugin.completed_click_target(&state, 21, &click, &ink),
        Some(range.clone())
    );
    assert!(opened.lock().unwrap().is_empty());
    assert!(!plugin.handle_completed_click(&state, 4..21, &mut never_edit));
    assert!(plugin.handle_completed_click(&state, range, &mut never_edit));
    click.shift = true;
    assert_eq!(plugin.completed_click_target(&state, 5, &click, &ink), None);

    let mut key = KeyEvent::new("Enter");
    assert!(!plugin.handle_key_down(&state, &key, &mut never_edit));
    key.ctrl = true;
    assert!(plugin.handle_key_down(&state, &key, &mut never_edit));
    assert_eq!(
        *opened.lock().unwrap(),
        ["https://open.test/", "https://open.test/"]
    );
    assert!(state.doc().ptr_eq(&doc));
    assert_eq!(state.selection().head(), 5);
}

#[test]
fn adjacent_equal_marks_do_not_grant_a_bare_www_the_explicit_links_source() {
    use crate::{
        editor_owner::NativeView,
        rich_owner::ModeGate,
        rich_projection::{Projection, manager},
    };
    let raw = "[site](http://www.example.com)**www.example.com**";
    let manager = manager();
    let projection = Projection::parse(manager.schema(), raw.into()).unwrap();
    let doc = projection.doc.clone();
    assert_eq!(
        target_at(&doc, 2).unwrap().range,
        target_at(&doc, 6).unwrap().range
    );
    let projection = Arc::new(Mutex::new(projection));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let log = opened.clone();
    let plugin = plugin(
        move |target| {
            if let Ok(url) = target.validated_url() {
                log.lock().unwrap().push(url.to_owned());
                true
            } else {
                false
            }
        },
        |target| target.validated_url().is_ok(),
        move |doc, pos, target| {
            projection
                .lock()
                .unwrap()
                .link_from_source(doc, pos, target)
        },
    );
    let state_at = |pos| {
        EditorState::create(
            EditorStateConfig::new(doc.schema().clone())
                .doc(doc.clone())
                .selection(TextSelection::create(&doc, pos, None)),
        )
        .unwrap()
    };
    let mut gesture = ClickEvent::default();
    gesture.ctrl = true;
    let mut key = KeyEvent::new("Enter");
    key.ctrl = true;
    let mut never_edit = |_: Transaction| panic!("activation edited the document");
    let site = state_at(2);
    let bare = state_at(6);
    let site_ink = |from, to| from == 1 && to == 5;
    let bare_ink = |from, to| from == 5 && to == 5 + "www.example.com".len();
    assert!(plugin.shows_link_cursor(&site, 2, &site_ink));
    assert!(!plugin.shows_link_cursor(&bare, 6, &bare_ink));
    assert_eq!(plugin.decorations(&site).unwrap().find(None, None)[0].to, 5);
    let click = plugin
        .completed_click_target(&site, 2, &gesture, &site_ink)
        .unwrap();
    assert_eq!(click, 1..5);
    assert!(plugin.handle_completed_click(&site, click, &mut never_edit));
    let click = plugin
        .completed_click_target(&bare, 6, &gesture, &bare_ink)
        .unwrap();
    assert_eq!(click, 5..20);
    assert!(!plugin.handle_completed_click(&bare, click, &mut never_edit));
    assert!(plugin.handle_key_down(&site, &key, &mut never_edit));
    assert!(plugin.handle_key_down(&bare, &key, &mut never_edit));
    assert_eq!(
        *opened.lock().unwrap(),
        ["http://www.example.com", "http://www.example.com"]
    );

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture(raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    for (pos, allowed) in [(2, true), (6, false)] {
        let state = session.state();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), pos, None));
        session.dispatch(select).unwrap();
        assert_eq!(gate.current_link_block_reason().is_none(), allowed);
    }
    assert_eq!(source.current_body().unwrap().to_utf8(), raw.as_bytes());
    assert!(!source.is_dirty().unwrap());
}

#[test]
fn attaching_a_mark_to_a_bare_url_is_one_explicit_reversible_edit() {
    use crate::{
        editor_owner::NativeView, rich_controls::ResourceControls, rich_owner::ModeGate,
        rich_projection::ResourceKind,
    };
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let raw = "见 https://bare.test/a，后文\r\n";
    let source = NativeView::fixture(raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    let session = gate.session();
    let state = session.state();
    let mut select = state.tr();
    select.set_selection(TextSelection::create(state.doc(), 6, None));
    session.dispatch(select).unwrap();

    let controls = ResourceControls::new(gate.clone(), source.clone());
    controls.begin(ResourceKind::Link).unwrap();
    assert!(controls.creating.get());
    assert_eq!(controls.url.get(), "https://bare.test/a");
    assert_eq!(controls.text.get(), "https://bare.test/a");
    assert_eq!(source.current_body().unwrap().to_utf8(), raw.as_bytes());
    controls.apply().unwrap();
    assert_eq!(
        source.current_body().unwrap().to_utf8(),
        "见 [https://bare.test/a](<https://bare.test/a>)，后文\r\n".as_bytes()
    );
    gate.shell_history(true).unwrap();
    assert_eq!(source.current_body().unwrap().to_utf8(), raw.as_bytes());
    assert!(!source.is_dirty().unwrap());
}

#[test]
fn validation_rejects_non_web_and_malformed_addresses_before_opening() {
    for href in [
        "javascript:alert(1)",
        "file:///C:/test",
        "relative.md",
        "ftp://a.test",
    ] {
        assert_eq!(validate_url(href), Err(OpenError::Protocol));
    }
    for href in [
        "http:///test",
        "https://",
        "https://a.test/path\thidden",
        "https://a.test\\b",
    ] {
        assert_eq!(validate_url(href), Err(OpenError::Address));
    }
    let href = "HTTPS://例子.测试/path?q=1#a";
    assert_eq!(validate_url(href), Ok(href));
}
