use super::*;
use crate::editor_owner::NativeView;
use nsh_core::{
    ApproxTextEngine, Bounds, Command, Core, EventKind, EventPayload, MountItem, NodeId,
    PayloadValue, ROOT_ID, Size,
    desktop::{DesktopCommand, MenuItem, Shortcut, WindowMode, WindowPlacement, WindowState},
    element::{Environment, Root},
    keymap::{Keymap, Keystroke},
    platform::Os,
};
use std::{collections::HashMap, time::Instant};

struct Observed {
    source: Rc<NativeView>,
    composing: Cell<bool>,
    rich: Cell<bool>,
    second: Cell<bool>,
}

thread_local! {
    static PROBE: RefCell<Option<Rc<Observed>>> = const { RefCell::new(None) };
}

#[component]
fn CountingWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let blank = shell.current().unwrap();
    let linked = shell.add_with_mode(
        NativeView::fixture("[湖](https://hidden.example/a/b/c)"),
        Some("zen-count.md".into()),
        Some(true),
    );
    assert!(linked.displayed_rich());
    shell.activate_primary(blank.id);
    let probe = Rc::new(Observed {
        source: blank.source.clone(),
        composing: Cell::new(false),
        rich: Cell::new(false),
        second: Cell::new(false),
    });
    PROBE.with(|slot| *slot.borrow_mut() = Some(probe.clone()));
    let observed = shell.clone();
    effect(move || {
        probe.composing.set(probe.source.is_composing());
        probe.second.set(observed.second_active.get());
        probe
            .rich
            .set(observed.current().is_some_and(|doc| doc.displayed_rich()));
    });
    render_shell(shell)
}

#[derive(Default)]
struct Screen {
    keys: Option<Arc<Keymap>>,
    zen_action: Option<u32>,
    editor: Option<NodeId>,
    spotlight: Option<NodeId>,
    footer: Option<(NodeId, String)>,
    controls: HashMap<String, NodeId>,
    focus: Vec<NodeId>,
    input_updates: HashMap<NodeId, String>,
    published: Vec<String>,
}

impl Screen {
    fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if props.accessibility.label.as_deref()
                                == Some(crate::app_shell::SPOTLIGHT_LABEL)
                                && props.accessibility.role != nsh_core::AccessibilityRole::Button
                            {
                                self.spotlight = Some(id);
                            }
                            if let Some(label) = props.accessibility.label
                                && matches!(
                                    label.as_ref(),
                                    "退出禅模式"
                                        | "格式命令"
                                        | "切换到纯文本"
                                        | "查找文字"
                                        | "显示或收起替换"
                                        | "替换为"
                                        | "关闭文内查找"
                                )
                            {
                                self.controls.insert(label.to_string(), id);
                            }
                        }
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus.push(id),
                        MountItem::Command {
                            id: ROOT_ID,
                            command: Command::Desktop(command),
                        } => {
                            if let DesktopCommand::SetMenu(items) = *command {
                                let f11 = Shortcut::parse("f11", false).unwrap();
                                self.zen_action = items
                                    .as_deref()
                                    .and_then(|items| MenuItem::find_shortcut(items, &f11))
                                    .map(|action| action.id);
                            }
                        }
                        MountItem::Input { id, config } if config.multiline => {
                            self.editor = Some(id)
                        }
                        MountItem::InputValue { id, text, .. } => {
                            self.input_updates.insert(id, text);
                        }
                        MountItem::Text { id, text, .. } => {
                            let value = text.text.as_str();
                            if value == "正在统计…"
                                || value
                                    .strip_suffix(" 字")
                                    .is_some_and(|n| n.parse::<u64>().is_ok())
                            {
                                self.published.push(value.into());
                                self.footer = Some((id, value.into()));
                            }
                        }
                        MountItem::Delete { id } => {
                            if self.footer.as_ref().is_some_and(|(node, _)| *node == id) {
                                self.footer = None;
                            }
                            self.controls.retain(|_, node| *node != id);
                            self.input_updates.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn key(&mut self, core: &mut Core<ApproxTextEngine>, name: &str) {
        let stroke = Keystroke::parse_with(name, false).unwrap();
        let binding = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .unwrap_or_else(|| panic!("no focused binding for {name}"));
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64))
        ));
        self.pump(core);
    }

    fn toggle_zen(&mut self, core: &mut Core<ApproxTextEngine>) {
        let zen = self.zen_action.expect("installed native Zen accelerator");
        assert!(core.component_event(
            ROOT_ID,
            EventKind::Menu,
            &EventPayload::Map(vec![("id", PayloadValue::Number(zen as f64))]),
        ));
        self.pump(core);
    }

    fn enter_zen(&mut self, core: &mut Core<ApproxTextEngine>) {
        self.spotlight = None;
        self.key(core, "ctrl+k");
        let target = self.spotlight.expect("mounted Spotlight query");
        assert!(core.component_event(target, EventKind::Focus, &EventPayload::None));
        self.pump(core);
        self.toggle_zen(core);
        assert!(
            core.measure(target).is_none(),
            "Zen dismisses the search layer"
        );
    }

    fn focus_input(&mut self, core: &mut Core<ApproxTextEngine>, id: NodeId) {
        core.set_states(id, nsh_core::tailwind::state::FOCUSED);
        core.component_event(id, EventKind::Focus, &EventPayload::None);
        self.pump(core);
    }

    fn display_frame(&mut self, core: &mut Core<ApproxTextEngine>) {
        core.run_frame(Instant::now());
        self.pump(core);
    }

    fn wait_for(&mut self, core: &mut Core<ApproxTextEngine>, value: &str) {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            self.pump(core);
            if self.footer.as_ref().is_some_and(|(id, s)| {
                s == value
                    && core
                        .measure(*id)
                        .is_some_and(|m| m.frame.size.height.0 > 0.0)
            }) {
                return;
            }
            let now = Instant::now();
            assert!(now < deadline, "expected {value}, saw {:?}", self.published);
            // Follow Core's actual timer. Only the mounted result settles the assertion.
            let wake = core.next_task_timer().unwrap_or(deadline).min(deadline);
            std::thread::park_timeout(wake.saturating_duration_since(now));
        }
    }
}

fn mount_counting_workbench(
    runtime: &tokio::runtime::Runtime,
    size: Size<Points>,
) -> (Core<ApproxTextEngine>, Screen, Rc<Observed>) {
    let bounds = Bounds {
        origin: point(px(0.0), px(0.0)),
        size,
    };
    let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    window.focused = true;
    window.visible = true;
    let mut env = Environment::default();
    env.os = Os::Windows;
    env.window = size;
    env.window_state = Some(window);
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(env);
    core.mount_root(&Root::new::<CountingWorkbench>(|| ()));
    let mut screen = Screen::default();
    screen.pump(&mut core);
    let probe = PROBE.with(|slot| slot.borrow_mut().take().unwrap());
    (core, screen, probe)
}

#[test]
fn zen_rich_footer_keeps_each_action_and_its_focus_ring_inside_the_viewport() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for size in [
        Size::new(px(2048.0), px(1152.0)),
        Size::new(px(335.0), px(664.0)),
    ] {
        let (mut core, mut screen, probe) = mount_counting_workbench(&runtime, size);
        assert!(core.component_event(
            screen.editor.unwrap(),
            EventKind::Focus,
            &EventPayload::None
        ));
        screen.pump(&mut core);
        screen.enter_zen(&mut core);
        screen.key(&mut core, "ctrl+pagedown");
        screen.wait_for(&mut core, "1 字");
        assert!(probe.rich.get());

        let controls = ["格式命令", "切换到纯文本", "退出禅模式"].map(|label| {
            let id = screen.controls[label];
            let bounds = core.measure(id).expect("mounted footer control");
            assert!(bounds.frame.size.width.0 > 0.0 && bounds.frame.size.height.0 > 0.0);
            assert!(
                bounds.page.x.0 >= 4.0 && bounds.page.y.0 >= 4.0,
                "{label}: {bounds:?}"
            );
            assert!(
                bounds.page.x.0 + bounds.frame.size.width.0 + 4.0 <= size.width.0
                    && bounds.page.y.0 + bounds.frame.size.height.0 + 4.0 <= size.height.0,
                "{label}: {bounds:?} in {size:?}",
            );
            bounds
        });
        let [format, mode, exit] = controls;
        let format_center = format.page.y.0 + format.frame.size.height.0 / 2.0;
        let mode_center = mode.page.y.0 + mode.frame.size.height.0 / 2.0;
        assert!((format_center - mode_center).abs() <= 1.0);
        assert!(format.page.x.0 + format.frame.size.width.0 <= mode.page.x.0);
        assert!(exit.page.y.0 < 40.0 && exit.page.x.0 > size.width.0 / 2.0);
        assert!(core.component_event(
            screen.controls["退出禅模式"],
            EventKind::Press,
            &EventPayload::None
        ));
        screen.pump(&mut core);
        assert!(screen.footer.is_none());
    }
}

#[test]
fn zen_footer_tracks_committed_text_undo_latest_revision_and_visible_rich_link() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (mut core, mut screen, probe) =
        mount_counting_workbench(&runtime, Size::new(px(960.0), px(640.0)));
    assert!(screen.footer.is_none());
    let sink = screen.editor.expect("mounted source editor input");
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    screen.pump(&mut core);
    screen.enter_zen(&mut core);
    screen.wait_for(&mut core, "0 字");

    let compose = |core: &mut Core<ApproxTextEngine>, composing: bool, text: &str| {
        assert!(core.component_event(
            sink,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                ("text", PayloadValue::Str(text.into()))
            ])
        ));
    };
    let change = |core: &mut Core<ApproxTextEngine>, count, text: &str| {
        assert!(core.component_event(
            sink,
            EventKind::ChangeText,
            &EventPayload::Text {
                count,
                text: text.into()
            }
        ));
    };
    let empty = probe.source.snapshot().unwrap().revision;
    let preedit = screen.published.len();
    compose(&mut core, true, "shanhe");
    change(&mut core, 1, "山河");
    screen.pump(&mut core);
    assert!(probe.composing.get());
    assert!(
        screen.zen_action.is_none(),
        "the native F11 accelerator is disabled during composition"
    );
    assert!(screen.footer.is_some());
    let held = probe.source.snapshot().unwrap();
    assert_eq!(held.revision, empty);
    assert_eq!(held.rope.len_bytes(), 0);
    assert!(screen.published[preedit..].iter().all(|s| s == "0 字"));
    screen.wait_for(&mut core, "0 字");

    compose(&mut core, false, "");
    screen.wait_for(&mut core, "2 字");
    assert!(!probe.composing.get());
    let committed = probe.source.snapshot().unwrap();
    assert!(committed.revision > empty);
    assert_eq!(committed.rope.to_string(), "山河");
    screen.key(&mut core, "ctrl+z");
    screen.wait_for(&mut core, "0 字");
    assert_eq!(probe.source.snapshot().unwrap().rope.len_bytes(), 0);

    change(&mut core, 2, "一二三");
    screen.pump(&mut core);
    let after_new_edit = screen.published.len();
    change(&mut core, 3, "一二三四");
    screen.wait_for(&mut core, "4 字");
    assert_eq!(
        probe.source.snapshot().unwrap().rope.to_string(),
        "一二三四"
    );
    assert!(
        screen.published[after_new_edit..]
            .iter()
            .all(|s| s == "正在统计…" || s == "4 字")
    );

    screen.key(&mut core, "ctrl+pagedown");
    screen.wait_for(&mut core, "1 字");
    assert!(probe.rich.get()); // only the displayed 湖 counts
    screen.key(&mut core, "ctrl+pageup");
    screen.wait_for(&mut core, "4 字");
    assert!(!probe.rich.get());

    screen.key(&mut core, "ctrl+\\");
    assert!(probe.second.get());
    screen.key(&mut core, "ctrl+1");
    assert!(!probe.second.get());
    screen.key(&mut core, "ctrl+pagedown");
    screen.wait_for(&mut core, "1 字");
    assert!(!probe.second.get() && probe.rich.get());
    screen.key(&mut core, "ctrl+2");
    screen.wait_for(&mut core, "4 字");
    assert!(probe.second.get() && !probe.rich.get());
    let before_exit = probe.source.snapshot().unwrap();
    screen.toggle_zen(&mut core);
    assert!(screen.footer.is_none());
    assert!(probe.second.get() && !probe.rich.get());
    let after_exit = probe.source.snapshot().unwrap();
    assert_eq!(after_exit.revision, before_exit.revision);
    assert_eq!(after_exit.rope.to_string(), "一二三四");
    assert_eq!(after_exit.selections, before_exit.selections);
}

#[test]
fn zen_keeps_mounted_find_and_replace_inputs_focused() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    for label in ["查找文字", "替换为"] {
        let (mut core, mut screen, _) =
            mount_counting_workbench(&runtime, Size::new(px(960.0), px(640.0)));
        screen.key(&mut core, "ctrl+f");
        if label == "替换为" {
            assert!(core.component_event(
                screen.controls["显示或收起替换"],
                EventKind::Press,
                &EventPayload::None,
            ));
            screen.display_frame(&mut core);
        }
        let field = screen.controls[label];
        screen.focus_input(&mut core, field);
        let content = "当前搜索";
        core.input_changed(field, content, 1);
        assert!(core.component_event(
            field,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: content.into(),
                count: 1
            },
        ));
        screen.display_frame(&mut core);
        screen.input_updates.remove(&field);
        for enter in [true, false] {
            screen.focus.clear();
            screen.toggle_zen(&mut core);
            screen.display_frame(&mut core);
            assert_eq!(screen.footer.is_some(), enter);
            assert_eq!(
                screen.controls.get(label),
                Some(&field),
                "{label} stays mounted"
            );
            assert!(core.measure(field).is_some());
            assert!(
                screen
                    .input_updates
                    .get(&field)
                    .is_none_or(|text| text == content)
            );
            assert!(
                screen.focus.is_empty(),
                "Zen redirected focus from {label}: {:?}",
                screen.focus
            );
        }
    }
}

#[test]
fn zen_leaves_a_find_panel_opened_during_zen_and_respects_new_focus_intent() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let (mut core, mut screen, probe) =
        mount_counting_workbench(&runtime, Size::new(px(960.0), px(640.0)));
    screen.key(&mut core, "ctrl+\\");
    assert!(probe.second.get());

    screen.toggle_zen(&mut core);
    screen.key(&mut core, "ctrl+f");
    let query = screen.controls["查找文字"];
    screen.focus_input(&mut core, query);
    screen.focus.clear();
    screen.display_frame(&mut core);
    assert!(
        screen.focus.is_empty(),
        "opening find superseded deferred body focus"
    );

    screen.toggle_zen(&mut core);
    screen.display_frame(&mut core);
    assert_eq!(screen.controls.get("查找文字"), Some(&query));
    assert!(screen.focus.is_empty());
    assert!(probe.second.get());

    // The open panel can also coexist with an active editor caret.
    core.set_states(query, 0);
    core.component_event(query, EventKind::Blur, &EventPayload::None);
    let editor = screen.editor.unwrap();
    screen.focus_input(&mut core, editor);
    screen.focus.clear();
    screen.toggle_zen(&mut core);
    screen.display_frame(&mut core);
    assert_eq!(screen.controls.get("查找文字"), Some(&query));
    assert!(
        screen.focus.is_empty(),
        "Zen did not redirect the existing editor focus"
    );

    screen.toggle_zen(&mut core);
    screen.key(&mut core, "ctrl+1");
    screen.focus.clear();
    screen.display_frame(&mut core);
    assert!(!probe.second.get());
    assert!(!screen.controls.contains_key("查找文字"));
    assert!(
        screen.focus.is_empty(),
        "Zen did not refocus after switching groups"
    );

    screen.toggle_zen(&mut core);
    screen.key(&mut core, "ctrl+f");
    let dismissed = screen.controls["查找文字"];
    screen.focus_input(&mut core, dismissed);
    screen.toggle_zen(&mut core);
    let close = screen.controls["关闭文内查找"];
    assert!(core.component_event(close, EventKind::Press, &EventPayload::None));
    screen.display_frame(&mut core);
    assert!(core.measure(dismissed).is_none());
    assert!(
        !screen.focus.contains(&dismissed),
        "Zen did not reopen a dismissed search input"
    );
}
