use super::{EventKind, EventPayload, Harness, rich_origin::checked};
use crate::{app_shell::Document, editor_owner::NativeView, rich_projection::Projection};
use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorApi};
use std::{fs, path::PathBuf, rc::Rc, time::SystemTime};

const INDENT: &str = "texzi.edit.indent";
const OUTDENT: &str = "texzi.edit.outdent";
const LEFT: &str = "Unchanged other group.\n";

struct File(PathBuf);

impl File {
    fn new(contents: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("texzi-indent-{}-{nonce}.md", std::process::id()));
        fs::write(&path, contents).unwrap();
        Self(path)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn caret(doc: &Rc<Document>, needle: &str) {
    let source = doc.source.snapshot().unwrap().rope.to_string();
    let state = doc.gate.session().state();
    let projection = Projection::parse(state.schema(), source.clone()).unwrap();
    let position = projection
        .rich_position(source.find(needle).unwrap() + 1)
        .unwrap() as u32;
    doc.rich_reference
        .api::<RichEditorApi>()
        .unwrap()
        .set_selection(position, position);
}

fn open_command(harness: &mut Harness, id: &str) {
    harness.run("texzi.commandPalette.open");
    harness.focus_query();
    harness.query(id);
}

fn pair(harness: &mut Harness, path: PathBuf) {
    checked(harness, move |shell| {
        let left = shell.add_with_mode(
            NativeView::fixture(LEFT),
            Some("rich-indent-other.md".into()),
            Some(true),
        );
        let right = shell.add_with_mode(
            NativeView::open_file(&path).unwrap(),
            Some(path),
            Some(true),
        );
        shell.activate_primary(left.id);
        let right_view = shell.secondary_document_view(&right).unwrap();
        right_view.gate.to_rich();
        shell.split.set(Some(right_view));
        shell
            .shelf_pair
            .set(Some(crate::app_shell::split_tabs::ShelfPair::new(
                left.id, right.id, false,
            )));
        shell.second_active.set(true);
    });
}

#[test]
fn rich_list_indent_spotlight_commands_save_only_the_active_group_and_undo_once() {
    for (id, caption, original, changed) in [
        (
            INDENT,
            "增加缩进",
            "\u{feff}09) first\r\n10) second甲\n\n<custom>KEEP</custom>\r\n",
            "\u{feff}09) first\r\n    1) second甲\n\n<custom>KEEP</custom>\r\n",
        ),
        (
            OUTDENT,
            "减少缩进",
            "\u{feff}* first\n  * second甲\r\n\n<custom>KEEP</custom>\n",
            "\u{feff}* first\n* second甲\r\n\n<custom>KEEP</custom>\n",
        ),
    ] {
        let file = File::new(original);
        let mut harness = Harness::new();
        assert!(harness.press("escape").consumed());
        pair(&mut harness, file.0.clone());
        checked(&mut harness, |shell| {
            caret(&shell.current().unwrap(), "second")
        });

        open_command(&mut harness, id);
        let _ = harness.option_row(caption, false);
        assert!(harness.press("enter").consumed());
        assert!(harness.state().panel.is_empty());

        let path = file.0.clone();
        let runtime = harness._runtime.handle().clone();
        checked(&mut harness, move |shell| {
            let target = shell.current().unwrap();
            let left = shell.primary().unwrap();
            assert!(shell.second_active.get() && target.displayed_rich());
            assert!(shell.notice.get().is_empty(), "{}", shell.notice.get());
            assert_eq!(left.source.snapshot().unwrap().rope.to_string(), LEFT);
            assert_eq!(left.gate.selection_view().can_history(), (false, false));
            assert_eq!(target.gate.selection_view().can_history(), (true, false));

            runtime
                .block_on(target.source.save_file(path.clone(), true, false))
                .unwrap();
            let edited = fs::read(&path).unwrap();
            assert_eq!(String::from_utf8_lossy(&edited), changed);
            let reopened = NativeView::open_file(&path).unwrap();
            assert_eq!(
                reopened.snapshot().unwrap().rope.to_string(),
                changed.trim_start_matches('\u{feff}').replace("\r\n", "\n")
            );

            shell.run("texzi.edit.undo");
            runtime
                .block_on(target.source.save_file(path.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
            assert_eq!(target.gate.selection_view().can_history(), (false, true));
            eprintln!("rich list {id} active right, saved exact bytes, one Undo restored");
        });
    }
}

#[test]
fn rich_list_indent_spotlight_blocks_non_list_readonly_ime_and_stale_carets() {
    const BODY: &str = "Paragraph.\n\n| Head |\n| --- |\n| Cell |\n\n* first\n* second\n* third\n";
    let file = File::new(BODY);
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    pair(&mut harness, file.0.clone());
    for needle in ["Paragraph", "Cell"] {
        checked(&mut harness, move |shell| {
            caret(&shell.current().unwrap(), needle)
        });
        open_command(&mut harness, INDENT);
        harness.option_row("增加缩进 · 请先把光标或选区放在同一列表内", false);
        harness.press("enter");
        assert_eq!(harness.state().panel, "spotlight");
        assert!(harness.press("escape").consumed());
    }

    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        caret(&doc, "second");
        doc.gate.session().set_editable(false);
    });
    open_command(&mut harness, INDENT);
    harness.option_row("增加缩进 · 当前文档为只读，不能调整列表缩进", false);
    assert!(harness.press("escape").consumed());
    checked(&mut harness, |shell| {
        shell.current().unwrap().gate.session().set_editable(true)
    });

    open_command(&mut harness, INDENT);
    harness.option_row("增加缩进", false);
    checked(&mut harness, |shell| {
        shell.current().unwrap().source.set_composing(true)
    });
    harness.option_row(
        "增加缩进 · 请先完成或取消中文组合，再执行 Markdown 命令",
        false,
    );
    checked(&mut harness, |shell| {
        shell.current().unwrap().source.set_composing(false)
    });
    assert!(harness.press("escape").consumed());

    open_command(&mut harness, INDENT);
    harness.option_row("增加缩进", false);
    checked(&mut harness, |shell| {
        caret(&shell.current().unwrap(), "third")
    });
    assert!(harness.press("enter").consumed());
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        assert!(shell.second_active.get() && doc.displayed_rich());
        assert_eq!(
            shell.notice.get(),
            "列表所在的编辑视图已变化，请重新打开命令面板。"
        );
        assert_eq!(doc.source.snapshot().unwrap().rope.to_string(), BODY);
        assert_eq!(doc.gate.selection_view().can_history(), (false, false));
    });
    assert_eq!(fs::read(&file.0).unwrap(), BODY.as_bytes());
}

#[test]
fn rich_list_indent_format_menu_and_source_spotlight_use_their_own_paths() {
    const RAW: &str = "* first\n* second\n";
    let file = File::new(RAW);
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    pair(&mut harness, file.0.clone());
    checked(&mut harness, |shell| {
        caret(&shell.current().unwrap(), "second")
    });
    let button = harness
        .format_buttons
        .iter()
        .copied()
        .filter_map(|id| harness.core.measure(id).map(|frame| (id, frame.page.x.0)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .expect("mounted right format button")
        .0;
    assert!(
        harness
            .core
            .component_event(button, EventKind::Press, &EventPayload::None)
    );
    harness.settle();
    let mut entries: Vec<_> = harness
        .menu_nodes
        .iter()
        .filter_map(|(&id, item)| {
            matches!(
                item.role,
                nsh_core::AccessibilityRole::Menuitem
                    | nsh_core::AccessibilityRole::MenuItemCheckbox
            )
            .then_some((id, item.label.as_deref()?, item.state.disabled))
        })
        .collect();
    entries.sort_by_key(|(id, _, _)| harness.core.measure(*id).map(|m| m.page.y.0 as i32));
    let actual: Vec<_> = entries.iter().map(|(_, label, _)| *label).collect();
    assert_eq!(
        actual,
        [
            "粗体",
            "斜体",
            "删除线",
            "行内代码",
            "段落样式",
            "当前块操作",
            "插入或编辑链接",
            "图片属性",
            "表格操作",
            "代码语言",
            "退出代码块",
            "缩进",
            "反缩进",
            "整理本文中英文空格",
            "上移 Markdown 块",
            "下移 Markdown 块",
            "复制为 Markdown（未选文字时复制整篇）",
        ]
    );
    let action = entries
        .iter()
        .find(|(_, label, disabled)| *label == "缩进" && !*disabled)
        .expect("enabled list indent in the actual popup")
        .0;
    assert!(harness.core.component_event(
        action,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent {
            position: Default::default(),
            page_position: Default::default(),
            modifiers: Default::default(),
            clicks: 1
        })
    ));
    harness.settle();
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        assert!(shell.second_active.get() && doc.displayed_rich());
        assert_eq!(
            doc.source.snapshot().unwrap().rope.to_string(),
            "* first\n  * second\n"
        );
        assert_eq!(doc.gate.selection_view().can_history(), (true, false));
    });

    let mut source = Harness::new();
    assert!(source.press("escape").consumed());
    checked(&mut source, |shell| {
        shell.add_with_mode(
            NativeView::fixture("alpha\nbeta\n"),
            Some("indent-source.md".into()),
            Some(false),
        );
    });
    open_command(&mut source, INDENT);
    source.option_row("增加缩进", false);
    assert!(source.press("enter").consumed());
    checked(&mut source, |shell| {
        let doc = shell.current().unwrap();
        assert!(!doc.displayed_rich());
        let body = doc.source.snapshot().unwrap().rope.to_string();
        assert_ne!(body, "alpha\nbeta\n");
        assert_eq!(body.trim_start(), "alpha\nbeta\n");
    });
    open_command(&mut source, OUTDENT);
    source.option_row("减少缩进", false);
    assert!(source.press("enter").consumed());
    checked(&mut source, |shell| {
        let doc = shell.current().unwrap();
        assert!(!doc.displayed_rich());
        assert_eq!(
            doc.source.snapshot().unwrap().rope.to_string(),
            "alpha\nbeta\n"
        );
    });
}

#[test]
fn delayed_format_menu_yields_to_the_mounted_source_editor() {
    use crate::app_shell::rich_toolbar::SelectionTarget;
    use nsh_base::editor::EditorApi;
    use std::{cell::RefCell, time::Instant};

    const RAW: &str = "* first\n* second\n";
    let file = File::new(RAW);
    let mut h = Harness::new();
    let rt = h._runtime.handle().clone();
    let _guard = rt.enter();
    assert!(h.press("escape").consumed());
    pair(&mut h, file.0.clone());
    let saved = Rc::new(RefCell::new(None));
    let capture = saved.clone();
    checked(&mut h, move |s| {
        let d = s.current().unwrap();
        caret(&d, "second");
        capture.replace(Some(SelectionTarget::capture(&d)));
    });
    let target = saved.take().unwrap();
    let button = h
        .format_buttons
        .iter()
        .copied()
        .filter_map(|id| h.core.measure(id).map(|m| (id, m.page.x.0)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
        .0;
    assert!(
        h.core
            .component_event(button, EventKind::Press, &EventPayload::None)
    );
    h.settle();
    let action = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.label.as_deref() == Some("粗体") && !item.state.disabled).then_some(id)
        })
        .expect("enabled Bold from the right format menu");
    // A queued command can reach the engine before the native popup result.
    // Ctrl+D transfers the same document to Source and selects the current word.
    h.pump_editor_layout = true;
    assert!(h.press("mod+d").consumed());
    h.core.run_frame(Instant::now());
    h.settle();
    h.focus_request = None;
    checked(&mut h, |s| {
        let d = s.current().unwrap();
        assert!(s.second_active.get() && !d.displayed_rich());
        assert!(d.pending_mode.get().is_none() && d.source_editor_laid_out.get());
        assert!(d.rich_reference.api::<RichEditorApi>().is_none());
        assert!(d.reference.api::<EditorApi>().is_some());
        assert_eq!(d.source.snapshot().unwrap().selections.ranges, [(10, 16)]);
        s.focus_active_page();
    });
    let sink = h.focus_request.expect("Source focus target");
    h.core.set_states(sink, nsh_core::tailwind::state::FOCUSED);
    h.core
        .component_event(sink, EventKind::Focus, &EventPayload::None);
    h.settle();
    h.focus_log.clear();
    // The retired row no longer accepts late presses after unmount.
    assert!(!h.core.component_event(
        action,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent {
            position: Default::default(),
            page_position: Default::default(),
            modifiers: Default::default(),
            clicks: 1
        })
    ));
    h.settle();
    h.core.run_frame(Instant::now());
    h.settle();
    assert!(h.focus_log.is_empty());
    checked(&mut h, move |s| {
        let d = s.current().unwrap();
        assert!(s.second_active.get() && !d.displayed_rich());
        assert_eq!(d.editing_focus.get(), Some(false));
        let snapshot = d.source.snapshot().unwrap();
        assert_eq!(snapshot.rope.to_string(), RAW);
        assert_eq!(snapshot.selections.ranges, [(10, 16)]);
        assert_eq!(d.source.can_history(), (false, false));
        let neighbor = s.primary().unwrap();
        assert_eq!(neighbor.source.snapshot().unwrap().rope.to_string(), LEFT);
        assert_eq!(neighbor.source.can_history(), (false, false));
        // Core catches panic in a menu handler. Check the same predicate
        // separately so a swallowed unwind cannot pass as a stale rejection.
        assert!(!target.still_matches(&d));
    });
    assert_eq!(fs::read(&file.0).unwrap(), RAW.as_bytes());
}

#[test]
fn toolbar_dropdowns_keep_block_requests_inside_the_workbench() {
    for (trigger, expected) in [("段落样式", "标题 6"), ("当前块操作", "有序列表")] {
        let mut h = Harness::new();
        h.pump_editor_layout = true;
        assert!(h.press("escape").consumed());
        checked(&mut h, |shell| {
            shell.add_with_mode(
                NativeView::fixture("before\n\nbody\n"),
                Some("format-toolbar.md".into()),
                Some(true),
            );
        });
        checked(&mut h, |shell| caret(&shell.current().unwrap(), "body"));
        let button = h
            .control_labels
            .iter()
            .find_map(|(&id, label)| (label == trigger).then_some(id))
            .expect("mounted toolbar trigger");
        assert!(
            h.core
                .component_event(button, EventKind::Press, &EventPayload::None)
        );
        h.settle();
        h.core.run_frame(std::time::Instant::now());
        h.settle();
        assert!(h.popup_items.is_empty());
        assert!(
            h.menu_nodes
                .values()
                .any(|item| item.label.as_deref() == Some(expected) && !item.state.disabled),
            "{trigger}: {expected}"
        );
        let (&popup_id, _) = h
            .menu_nodes
            .iter()
            .find(|(_, item)| item.role == nsh_core::AccessibilityRole::Menu)
            .expect("menu");
        let popup = h.core.measure(popup_id).expect("menu bounds");
        let anchor = h.core.measure(button).unwrap();
        assert!(
            (popup.page.x.0 - anchor.page.x.0).abs() <= 1.,
            "{trigger} left alignment"
        );
        assert!(
            (popup.page.y.0 - anchor.page.y.0 - anchor.frame.size.height.0 - 4.).abs() <= 1.,
            "{trigger} vertical anchor"
        );
        if trigger == "当前块操作" {
            let mut labels = h
                .menu_nodes
                .iter()
                .filter_map(|(&id, item)| {
                    if !h.is_exposed_within(id, popup_id) {
                        return None;
                    }
                    let y = h.core.measure(id)?.page.y.0;
                    Some((y, item.label.as_deref()?))
                })
                .collect::<Vec<_>>();
            labels.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert_eq!(
                labels.iter().map(|v| v.1).collect::<Vec<_>>(),
                [
                    "有序列表",
                    "无序列表",
                    "任务列表",
                    "引用",
                    "代码块",
                    "上移 Markdown 块",
                    "下移 Markdown 块"
                ]
            );
        }
        checked(&mut h, |shell| {
            assert_eq!(
                shell
                    .current()
                    .unwrap()
                    .source
                    .snapshot()
                    .unwrap()
                    .rope
                    .to_string(),
                "before\n\nbody\n"
            )
        });
    }
}

// A menu button is a keyboard stop, unlike the text receiver for Harness::press.
fn toolbar_key(h: &mut Harness, key: &str) {
    let stroke = super::Keystroke::parse_with(key, false).unwrap();
    let id = h
        .keys
        .as_ref()
        .unwrap()
        .find_at(nsh_core::ROOT_ID, stroke, false, true, false)
        .fired()
        .unwrap_or_else(|| panic!("no toolbar binding for {key}"));
    assert!(h.core.component_event(
        nsh_core::ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(nsh_core::PayloadValue::Number(id as f64))
    ));
    h.settle();
    h.core.run_frame(std::time::Instant::now());
    h.settle();
}

#[test]
fn toolbar_keyboard_opens_at_its_trigger_and_applies_the_local_heading() {
    use nsh_core::{AccessibilityRole, Checked};
    let mut h = Harness::new();
    h.pump_editor_layout = true;
    assert!(h.press("escape").consumed());
    checked(&mut h, |shell| {
        shell.add_with_mode(
            NativeView::fixture("before\n\nbody\n"),
            Some("heading-menu.md".into()),
            Some(true),
        );
    });
    checked(&mut h, |shell| caret(&shell.current().unwrap(), "body"));
    let button = h
        .control_labels
        .iter()
        .find_map(|(&id, label)| (label == "段落样式").then_some(id))
        .unwrap();
    h.core
        .set_input_modality(nsh_core::platform::InputModality::Keyboard);
    h.core
        .set_states(button, nsh_core::tailwind::state::FOCUSED);
    assert!(
        h.core
            .component_event(button, EventKind::Focus, &EventPayload::None)
    );
    h.settle();
    toolbar_key(&mut h, "down");
    let first = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.label.as_deref() == Some("正文") && item.state.checked == Some(Checked::True))
                .then_some(id)
        })
        .expect("checked body paragraph");
    let menu = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.role == AccessibilityRole::Menu && h.is_exposed_within(first, id)).then_some(id)
        })
        .unwrap();
    let trigger = h.core.measure(button).unwrap();
    let popup = h.core.measure(menu).unwrap();
    assert!((popup.page.x.0 - trigger.page.x.0).abs() <= 1.);
    assert!((popup.page.y.0 - trigger.page.y.0 - trigger.frame.size.height.0 - 4.).abs() <= 1.);
    toolbar_key(&mut h, "ctrl+2");
    checked(&mut h, |shell| {
        let d = shell.current().unwrap();
        assert!(!shell.second_active.get());
        assert_eq!(
            d.source.snapshot().unwrap().rope.to_string(),
            "before\n\n## body\n"
        );
        assert_eq!(d.source.can_history(), (true, false));
    });
}

#[test]
fn narrow_more_format_menu_is_bounded_and_cancel_keeps_source() {
    use nsh_core::{AccessibilityRole, Size, prelude::px};
    let mut h = Harness::new_at(Size::new(px(335.), px(390.)));
    h.pump_editor_layout = true;
    assert!(h.press("escape").consumed());
    checked(&mut h, |s| {
        s.add_with_mode(
            NativeView::fixture("body\n"),
            Some("narrow-toolbar.md".into()),
            Some(true),
        );
    });
    checked(&mut h, |shell| caret(&shell.current().unwrap(), "body"));
    let button = h
        .format_buttons
        .iter()
        .copied()
        .find(|id| h.core.measure(*id).is_some())
        .expect("visible overflow");
    assert!(
        h.core
            .component_event(button, EventKind::Press, &EventPayload::None)
    );
    h.settle();
    h.core.run_frame(std::time::Instant::now());
    h.settle();
    let image = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.label.as_deref() == Some("图片属性") && item.state.disabled).then_some(id)
        })
        .expect("disabled image row");
    let menu = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.role == AccessibilityRole::Menu && h.is_exposed_within(image, id)).then_some(id)
        })
        .unwrap();
    let popup = h.core.measure(menu).unwrap();
    let right = popup.page.x.0 + popup.frame.size.width.0;
    let bottom = popup.page.y.0 + popup.frame.size.height.0;
    assert!(popup.page.x.0 >= 0. && right <= 335. && popup.frame.size.width.0 > 200.);
    assert!(
        popup.page.y.0 >= 0. && bottom <= 390. && popup.frame.size.height.0 > 0.,
        "popup top={} bottom={bottom}, trigger={:?}",
        popup.page.y.0,
        h.core
            .measure(button)
            .map(|m| (m.page.y.0, m.frame.size.height.0))
    );
    assert!(
        h.core
            .component_event(menu, EventKind::Cancel, &EventPayload::None)
    );
    h.settle();
    assert!(!h.is_exposed_within(image, menu));
    checked(&mut h, |s| {
        let doc = s.current().unwrap();
        assert_eq!(doc.source.snapshot().unwrap().rope.to_string(), "body\n");
        assert_eq!(doc.source.can_history(), (false, false));
    });
}
