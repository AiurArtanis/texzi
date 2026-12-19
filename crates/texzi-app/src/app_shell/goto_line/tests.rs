use super::*;
use crate::{app_shell::render_shell, editor_owner::NativeView};
use nsh_base::editor::{ExternalDocument, ExternalSelections};
use nsh_core::{
    ApproxTextEngine, Command, Core, MountItem, NodeId, PayloadValue, ROOT_ID, ViewKind,
    desktop::{WindowMode, WindowPlacement, WindowState},
    element::{JsEvent, Root},
    geometry::point,
    keymap::Keymap,
    platform::Os,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

mod list_continuation;

const INPUT: &str = "目标行号或行:列";
const ACCEPT: &str = "转到指定行列";
const SELECT_FIRST: &str = "fixture group 1";
const SELECT_SECOND: &str = "fixture group 2";
const REMEMBER_FORM: &str = "fixture capture callback";
const STALE_SUBMIT: &str = "fixture dispatch captured callback";
const PREPARE_SELECTIONS: &str = "fixture set each group selection";
const OPEN_TOOLBOX: &str = "fixture open active editor toolbox";
const BODY: &str =
    "a\u{2028}b\n第二行\n第三行\n\t顶e\u{301}👍🏽尾abcdef\n5\n6\n7\n8\n9\n10\n11\n12\n13";

struct Sources {
    primary: Rc<NativeView>,
    secondary: Rc<NativeView>,
}

thread_local! {
    static SOURCES: RefCell<Option<Sources>> = const { RefCell::new(None) };
}

#[component]
fn Fixture() -> impl IntoElement {
    let shell = Shell::new();
    let source = NativeView::fixture(BODY);
    assert!(
        source
            .convert_line_endings(texzi_document::Eol::CrLf)
            .unwrap()
    );
    shell.add(source.clone(), None);
    let doc = shell.current().unwrap();
    let sibling = shell.mount_split(&doc, false).unwrap();
    let prepare = source.clone();
    let prepare_sibling = sibling.source.clone();
    SOURCES.with(|sources| {
        *sources.borrow_mut() = Some(Sources {
            primary: source,
            secondary: sibling.source.clone(),
        });
    });
    let first = shell.clone();
    let second = shell.clone();
    let remember = shell.clone();
    let submit = shell.clone();
    let toolbar = shell.clone();
    let captured = stored(None::<Rc<Target>>);
    let chrome_focus = shell.goto_line.chrome_focus();
    view()
        .size_full()
        .child(
            view()
                .element_ref(&chrome_focus)
                .flex_row()
                .child(
                    nsh_base::button()
                        .accessibility_label(SELECT_FIRST)
                        .on_press(move |_: &()| first.focus_group(1)),
                )
                .child(
                    nsh_base::button()
                        .accessibility_label(SELECT_SECOND)
                        .on_press(move |_: &()| second.focus_group(2)),
                )
                .child(
                    nsh_base::button()
                        .accessibility_label(OPEN_TOOLBOX)
                        .on_press(move |_: &()| toolbar.toggle_toolbox()),
                )
                .child(
                    nsh_base::button()
                        .accessibility_label(PREPARE_SELECTIONS)
                        .on_press(move |_: &()| {
                            let start = BODY.find('顶').unwrap();
                            let end = BODY.find('尾').unwrap();
                            for (view, ranges) in [
                                (
                                    &prepare,
                                    vec![(0, 1), (start, end), (BODY.len(), BODY.len())],
                                ),
                                (&prepare_sibling, vec![(end, start)]),
                            ] {
                                let snapshot = view.snapshot().unwrap();
                                view.select(
                                    snapshot.revision,
                                    snapshot.view_epoch,
                                    ExternalSelections { primary: 0, ranges },
                                )
                                .unwrap();
                            }
                        }),
                )
                .child(
                    nsh_base::button()
                        .accessibility_label(REMEMBER_FORM)
                        .on_press(move |_: &()| {
                            captured.replace(remember.goto_line.target.get());
                        }),
                )
                .child(
                    nsh_base::button()
                        .accessibility_label(STALE_SUBMIT)
                        .on_press(move |_: &()| {
                            confirm(&submit, &captured.get().unwrap(), "1:3");
                        }),
                ),
        )
        .child(render_shell(shell))
}

struct Mounted {
    core: Core<ApproxTextEngine>,
    labels: BTreeMap<NodeId, String>,
    dialogs: Vec<(u32, String, Vec<String>)>,
    dialog_grouping: BTreeMap<NodeId, Option<bool>>,
    gutter_descriptions: BTreeMap<NodeId, String>,
    drawn_text: BTreeMap<NodeId, String>,
    keys: Option<Arc<Keymap>>,
    focus: Vec<NodeId>,
    autofocus: Vec<NodeId>,
    source: Option<Sources>,
    inputs: BTreeSet<NodeId>,
    outlines: BTreeMap<NodeId, f32>,
    reading_columns: BTreeSet<NodeId>,
    native_view_events: bool,
    scroll_content: BTreeMap<NodeId, Size<nsh_core::geometry::Points>>,
}

impl Mounted {
    fn new() -> Self {
        Self::with_width(335.0)
    }

    fn with_width(width: f32) -> Self {
        let root = Root::new::<Fixture>(|| ()).tokens(crate::origami::initial_tokens());
        let mut this = Self::mount(width, &root, None);
        this.source = SOURCES.with(|sources| sources.borrow_mut().take());
        assert!(this.source.is_some(), "workbench fixture did not mount");
        this
    }

    fn mount(width: f32, root: &Root, runtime: Option<tokio::runtime::Handle>) -> Self {
        let size = Size::new(px(width), px(630.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size);
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        window.visible = true;
        environment.window_state = Some(window);
        core.set_environment(environment);
        let native_view_events = runtime.is_some();
        if let Some(runtime) = runtime {
            core.set_task_runtime(runtime);
        }
        core.mount_root(root);
        let mut this = Self {
            core,
            labels: BTreeMap::new(),
            dialogs: Vec::new(),
            dialog_grouping: BTreeMap::new(),
            gutter_descriptions: BTreeMap::new(),
            drawn_text: BTreeMap::new(),
            keys: None,
            focus: Vec::new(),
            autofocus: Vec::new(),
            source: None,
            inputs: BTreeSet::new(),
            outlines: BTreeMap::new(),
            reading_columns: BTreeSet::new(),
            native_view_events,
            scroll_content: BTreeMap::new(),
        };
        this.pump();
        this
    }

    fn pump(&mut self) {
        self.settle(true);
    }

    fn settle(&mut self, run_frames: bool) {
        for _ in 0..6 {
            self.core.run_component_tasks();
            if run_frames {
                self.core.run_frame(Instant::now());
            }
            if let Some(batch) = self.core.commit() {
                let mut scrolls = Vec::new();
                for item in batch.items {
                    match item {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => {
                            self.inputs.insert(id);
                        }
                        MountItem::ViewStyle { id, style } if self.inputs.contains(&id) => {
                            self.outlines.insert(id, style.outline.width.0);
                        }
                        MountItem::ViewProps { id, props } => {
                            if props.accessibility.role == AccessibilityRole::Dialog {
                                self.dialog_grouping
                                    .insert(id, props.accessibility.accessible);
                            }
                            if props.test_id.as_deref() == Some("texzi.editor.reading-column") {
                                self.reading_columns.insert(id);
                            }
                            if props.test_id.as_deref() == Some("rich-editor-source-line") {
                                self.gutter_descriptions.insert(
                                    id,
                                    props
                                        .accessibility
                                        .label
                                        .as_deref()
                                        .unwrap_or_default()
                                        .into(),
                                );
                            }
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(description) = self.gutter_descriptions.get_mut(&id) {
                                *description = label.as_deref().unwrap_or_default().into();
                            }
                            if let Some(label) = label {
                                self.labels.insert(id, label.to_string());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::Text { id, text, .. } => {
                            let visible = text.visible_text().into_owned();
                            self.drawn_text.insert(id, visible.clone());
                            self.labels.insert(id, visible);
                        }
                        MountItem::Delete { id } => {
                            self.gutter_descriptions.remove(&id);
                            self.drawn_text.remove(&id);
                            self.labels.remove(&id);
                            self.dialog_grouping.remove(&id);
                            self.inputs.remove(&id);
                            self.reading_columns.remove(&id);
                            self.scroll_content.remove(&id);
                        }
                        MountItem::ScrollContent { id, size } => {
                            self.scroll_content.insert(id, size);
                        }
                        MountItem::Command {
                            id,
                            command:
                                Command::ScrollTo {
                                    x,
                                    y,
                                    animated: false,
                                },
                        } if x.0 > 0. => scrolls.push((id, point(x, y))),
                        MountItem::Command {
                            command: Command::Dialog(dialog),
                            ..
                        } => {
                            self.dialogs.push((
                                dialog.id,
                                dialog.title.as_deref().unwrap_or_default().to_owned(),
                                dialog
                                    .buttons
                                    .iter()
                                    .map(|button| button.text.clone())
                                    .collect(),
                            ));
                        }
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus.push(id),
                        MountItem::Input { id, config } if config.auto_focus => {
                            self.autofocus.push(id);
                        }
                        _ => {}
                    }
                }
                // Native horizontal scrolling clamps the position after layout,
                // before the editor receives the actual offset.
                for (id, requested) in scrolls {
                    let Some(&content) = self.scroll_content.get(&id) else {
                        continue;
                    };
                    let Some(view) = self.core.measure(id) else {
                        continue;
                    };
                    let size = view.frame.size;
                    let offset = point(
                        px(requested
                            .x
                            .0
                            .clamp(0., (content.width - size.width).0.max(0.))),
                        px(requested
                            .y
                            .0
                            .clamp(0., (content.height - size.height).0.max(0.))),
                    );
                    eprintln!(
                        "scroll {id:?}: requested {requested:?}, applied {offset:?}, view {size:?}, content {content:?}"
                    );
                    self.core.set_scroll_offset(id, offset, u32::MAX);
                    self.core.component_event(
                        id,
                        EventKind::Scroll,
                        &EventPayload::Map(vec![
                            ("offset", PayloadValue::Point(offset)),
                            ("contentSize", PayloadValue::Size(content)),
                            ("size", PayloadValue::Size(size)),
                        ]),
                    );
                }
            }
            if self.native_view_events {
                // The workbench hands presentation queries and other main-
                // thread callbacks to its host. Service them without Win32
                // windows so the real mode transition can leave its await.
                for task in self.core.take_main_thread_tasks() {
                    task.run();
                }
                let mut events = Vec::new();
                self.core.take_events(&mut events);
                for event in events {
                    match event {
                        JsEvent::Event(
                            id,
                            kind @ (EventKind::Layout
                            | EventKind::TextLayout
                            | EventKind::FocusIn
                            | EventKind::FocusOut
                            | EventKind::Show
                            | EventKind::Dismiss),
                            payload,
                        ) => {
                            self.core.component_event(id, kind, &payload);
                        }
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => {
                            self.core.component_layout(host, id, &listener, frame);
                        }
                        _ => {}
                    }
                }
            }
        }
        self.labels.retain(|id, _| self.core.measure(*id).is_some());
    }

    fn node(&self, label: &str) -> Option<NodeId> {
        self.labels
            .iter()
            .find_map(|(id, string)| (string == label).then_some(*id))
    }

    fn click(&mut self, label: &str) {
        let node = self
            .node(label)
            .unwrap_or_else(|| panic!("missing {label:?} in {:?}", self.labels));
        self.event(node, EventKind::Press, EventPayload::None);
    }

    fn event(&mut self, node: NodeId, kind: EventKind, payload: EventPayload) {
        assert!(self.core.component_event(node, kind, &payload));
        self.pump();
    }

    fn input_event(&mut self, kind: EventKind, input: &str) {
        self.event(
            self.node(INPUT).expect("go to line input"),
            kind,
            EventPayload::Text {
                text: input.into(),
                count: 1,
            },
        );
    }

    fn composition(&mut self, composing: bool) {
        self.event(
            self.node(INPUT).expect("go to line input"),
            EventKind::CompositionChange,
            EventPayload::Map(vec![("composing", PayloadValue::Bool(composing))]),
        );
    }

    fn key(&mut self, key: &str) {
        self.key_in(key, false);
    }

    fn key_in(&mut self, key: &str, text_focused: bool) {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let id = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, text_focused, false)
            .fired()
            .unwrap_or_else(|| panic!("no binding for {key} with text_focused={text_focused}"));
        self.event(
            ROOT_ID,
            EventKind::KeyCommand,
            EventPayload::Value(PayloadValue::Number(id as f64)),
        );
    }

    fn escape_from_button(&mut self, label: &str) {
        let button = self.node(label).unwrap();
        let key = Keystroke::parse_with("escape", false).unwrap();
        assert!(self.core.key_captured(button, Some(&key)));
        let mut event = KeyEvent::default();
        event.key = "Escape".into();
        event.default_prevented = true;
        let payload = EventPayload::Key(event);
        let mut path = Vec::new();
        self.core.key_path(button, &mut path);
        let mut handled = false;
        for node in path {
            if self.core.listens(node, EventKind::KeyDown) {
                handled |= self
                    .core
                    .component_event(node, EventKind::KeyDown, &payload);
            }
        }
        assert!(handled);
        self.pump();
    }

    fn carets(&self) -> [usize; 2] {
        let source = self.source.as_ref().unwrap();
        [&source.primary, &source.secondary].map(|source| {
            let snapshot = source.snapshot().unwrap();
            let (anchor, head) = snapshot.selections.ranges[snapshot.selections.primary];
            assert_eq!(anchor, head);
            head
        })
    }

    fn editor_bounds(&self) -> Vec<Bounds<Points>> {
        self.reading_columns
            .iter()
            .map(|id| {
                let measure = self.core.measure(*id).expect("attached reading column");
                Bounds::new(measure.page, measure.frame.size)
            })
            .collect()
    }
}

#[test]
fn narrow_cursor_feedback_follows_the_selected_editor_group() {
    let mut mounted = Mounted::new();
    mounted.click(PREPARE_SELECTIONS);
    let first = "3 个光标，共选中 4 个字符，快捷键 Ctrl+G";
    assert!(mounted.node(first).is_some());
    assert!(mounted.node("3 光标·选4").is_some());

    mounted.click(SELECT_SECOND);
    assert!(mounted.node(first).is_none());
    let second = "转到行与列，当前第 4 行第 2 列，已选中 3 个字符，快捷键 Ctrl+G";
    assert!(mounted.node(second).is_some());
    assert!(mounted.node("4:2 · 选3").is_some());

    mounted.click(SELECT_FIRST);
    assert!(mounted.node(second).is_none());
    assert!(mounted.node(first).is_some());
}

#[test]
fn toolbox_routes_find_to_the_active_group_without_stealing_focus_when_the_overlay_changes() {
    for width in [335.0, 960.0] {
        let mut mounted = Mounted::with_width(width);
        mounted.click(SELECT_SECOND);
        let carets = mounted.carets();
        mounted.click(OPEN_TOOLBOX);
        assert!(mounted.node("关闭文字工具箱").is_some());
        for name in ["撤销与重做", "剪贴板与选区", "文内查找替换"] {
            assert!(mounted.node(name).is_some(), "missing toolbox group {name}");
        }
        let undo = mounted.node("撤销").expect("toolbox undo");
        mounted.autofocus.clear();
        mounted.focus.clear();
        mounted.click("查找");
        assert_eq!(mounted.node("撤销"), (width == 960.0).then_some(undo));
        let input = mounted.node("查找文字").expect("active group find input");
        assert!(mounted.autofocus.contains(&input));
        assert!(!mounted.focus.contains(&undo));
        mounted.focus.clear();
        mounted.key("escape");
        assert!(mounted.node("查找文字").is_none());
        assert_eq!(mounted.node("撤销"), (width == 960.0).then_some(undo));
        assert!(!mounted.focus.contains(&undo));
        assert_eq!(mounted.carets(), carets);
    }
}

#[test]
fn toolbox_undo_and_redo_use_the_mounted_active_document_history() {
    let bytes = |view: &NativeView| {
        view.inspect(|store, id| {
            store
                .snapshot(store.view(id).unwrap().doc)
                .unwrap()
                .body
                .to_utf8()
        })
    };
    for width in [335.0, 960.0] {
        let mut mounted = Mounted::with_width(width);
        mounted.click(SELECT_SECOND);
        let (source, sibling) = mounted
            .source
            .as_ref()
            .map(|views| (views.primary.clone(), views.secondary.clone()))
            .unwrap();
        let crlf = BODY.replace('\n', "\r\n");
        assert_eq!(bytes(&source), crlf.as_bytes());
        mounted.click(OPEN_TOOLBOX);
        mounted.click("撤销");
        assert_eq!(bytes(&source), BODY.as_bytes());
        assert_eq!(bytes(&sibling), BODY.as_bytes());
        if width == 335.0 {
            mounted.click(OPEN_TOOLBOX);
        }
        mounted.click("重做");
        assert_eq!(bytes(&source), crlf.as_bytes());
        assert_eq!(bytes(&sibling), crlf.as_bytes());
    }
}

#[test]
fn rich_cursor_feedback_counts_rendered_characters_and_hard_breaks() {
    use crate::rich_owner::ModeGate;
    use nsh_base::rich_editor::state::TextSelection;

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture("**河e\u{301}** [猫](https://example.test)  \r\n👩🏽‍💻");
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    let state = session.state();
    let mut transaction = state.tr();
    transaction.set_selection(TextSelection::create(
        state.doc(),
        1,
        Some(state.doc().content().size() - 1),
    ));
    session.dispatch(transaction).unwrap();
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    assert!(
        gate.rich_cursor_feedback()
            .unwrap()
            .accessibility_label()
            .contains("已选中 6 个字符")
    );
}

#[test]
fn delayed_panel_focus_does_not_override_a_control_focused_in_the_same_editor_group() {
    let mut mounted = Mounted::new();
    for accept in [true, false] {
        mounted.key("ctrl+g");
        if accept {
            mounted.input_event(EventKind::ChangeText, "4:9");
            let button = mounted.node(ACCEPT).unwrap();
            assert!(
                mounted
                    .core
                    .component_event(button, EventKind::Press, &EventPayload::None)
            );
        } else {
            let input = mounted.node(INPUT).unwrap();
            let payload = EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]);
            assert!(
                mounted
                    .core
                    .component_event(input, EventKind::KeyPress, &payload)
            );
        }
        mounted.settle(false);
        assert!(mounted.node(INPUT).is_none());
        let outside = mounted.node(REMEMBER_FORM).unwrap();
        mounted
            .core
            .set_states(outside, nsh_core::tailwind::state::FOCUSED);
        mounted.settle(false);
        mounted.focus.clear();
        mounted.pump();
        assert!(
            mounted.focus.is_empty(),
            "deferred focus replaced the new control"
        );
        mounted.core.set_states(outside, 0);
        mounted.pump();
    }
}

#[test]
fn go_to_line_status_and_confirm_use_graphemes_and_keep_ime_and_errors_inline() {
    let mut mounted = Mounted::new();
    let label = "转到行与列，当前第 1 行第 1 列，快捷键 Ctrl+G";
    let button = mounted.core.measure(mounted.node(label).unwrap()).unwrap();
    assert!(button.page.x.0 >= 0.0);
    assert!(button.page.x.0 + button.frame.size.width.0 <= 335.0);
    mounted.click(label);
    assert!(mounted.node(ACCEPT).is_some());
    assert!(mounted.node("取消转到行列").is_none());
    let unchanged = mounted.carets();

    mounted.input_event(EventKind::SubmitEditing, "14");
    assert!(mounted.node("行号超出文档").is_some());
    let dialog = mounted.node(CARD_TITLE).unwrap();
    assert_eq!(mounted.dialog_grouping.get(&dialog), Some(&None));
    assert_eq!(mounted.carets(), unchanged);
    assert!(mounted.focus.contains(&mounted.node(INPUT).unwrap()));

    mounted.input_event(EventKind::ChangeText, "1：3");
    assert!(mounted.node("行号超出文档").is_none());
    mounted.composition(true);
    mounted.input_event(EventKind::SubmitEditing, "1:3");
    assert_eq!(mounted.carets(), unchanged);
    assert!(mounted.node(INPUT).is_some());
    mounted.composition(false);
    mounted.click(ACCEPT);
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(mounted.carets(), [BODY.find('b').unwrap(), unchanged[1]]);
    assert!(
        mounted
            .node("转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G")
            .is_some()
    );

    mounted.click(SELECT_SECOND);
    mounted.key("ctrl+g");
    mounted.input_event(EventKind::SubmitEditing, "4,9");
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(
        mounted.carets(),
        [BODY.find('b').unwrap(), BODY.find("def").unwrap()]
    );
    assert!(
        mounted
            .node("转到行与列，当前第 4 行第 9 列，快捷键 Ctrl+G")
            .is_some()
    );
    mounted.key("ctrl+g");
    mounted.input_event(EventKind::SubmitEditing, "13");
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(
        mounted.carets(),
        [BODY.find('b').unwrap(), BODY.rfind("13").unwrap()]
    );
}

#[test]
fn go_to_line_old_callbacks_do_not_refocus_a_returned_group_or_close_a_new_form() {
    let mut mounted = Mounted::new();
    mounted.key("ctrl+g");
    let card = mounted.node(CARD_TITLE).unwrap();
    let height = mounted.core.measure(card).unwrap().frame.size.height;
    mounted.click(REMEMBER_FORM);
    mounted.click(SELECT_SECOND);
    mounted.click(SELECT_FIRST);
    assert!(mounted.node(STALE_TARGET).is_some());
    assert_eq!(
        mounted.core.measure(card).unwrap().frame.size.height,
        height
    );
    let before = mounted.carets();
    mounted.focus.clear();
    mounted.click(STALE_SUBMIT);
    assert!(mounted.node(INPUT).is_none());
    assert!(mounted.focus.is_empty());
    assert_eq!(mounted.carets(), before);

    mounted.key("ctrl+g");
    assert!(mounted.node(STALE_TARGET).is_none());
    mounted.click(STALE_SUBMIT);
    assert!(mounted.node(INPUT).is_some());
    assert_eq!(mounted.carets(), before);

    mounted.escape_from_button(ACCEPT);
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(mounted.carets(), before);

    mounted.key("ctrl+g");
    let input = mounted.node(INPUT).unwrap();
    mounted.event(
        input,
        EventKind::KeyPress,
        EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
    );
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(mounted.carets(), before);
}

#[test]
fn go_to_line_input_only_shows_a_keyboard_focus_ring_and_submit_has_no_text() {
    use nsh_core::{platform::InputModality, tailwind::state::FOCUSED};
    for width in [335.0, 960.0] {
        let mut ui = Mounted::with_width(width);
        // Replay the host's keyboard/pointer hint requests as well as layout.
        ui.native_view_events = true;
        ui.key("ctrl+g");
        let input = ui.node(INPUT).unwrap();
        let submit = ui.node(ACCEPT).unwrap();
        assert_eq!(
            ui.core.measure(submit).unwrap().frame.size,
            Size::new(px(28.0), px(28.0))
        );
        assert!(!ui.drawn_text.values().any(|s| s == "跳转"));
        for (mode, width) in [
            (InputModality::Pointer, 0.0),
            (InputModality::Keyboard, 2.0),
            (InputModality::Pointer, 0.0),
        ] {
            ui.core.set_states(input, 0);
            ui.pump();
            ui.core.set_input_modality(mode);
            ui.core.set_states(input, FOCUSED);
            ui.pump();
            assert_eq!(ui.outlines[&input], width);
        }
    }
}

#[test]
fn go_to_line_floats_without_resizing_either_editor_and_only_expands_for_errors() {
    for width in [335.0_f32, 960.0] {
        let mut mounted = Mounted::with_width(width);
        mounted.focus.clear();
        mounted.click(SELECT_SECOND);
        let origin = *mounted.focus.last().expect("second editor receives focus");
        let before = mounted.editor_bounds();
        assert_eq!(before.len(), 2);
        let carets = mounted.carets();

        mounted.key("ctrl+g");
        let card = mounted.node(CARD_TITLE).expect("accessible floating card");
        let frame = mounted.core.measure(card).unwrap();
        let card_width = 368.0_f32.min(width - 24.0);
        assert!((frame.frame.size.width.0 - card_width).abs() < 0.1);
        assert!((frame.page.x.0 - (width - card_width) / 2.0).abs() < 0.1);
        assert!((frame.page.y.0 - 44.0).abs() < 0.1);
        let compact_height = frame.frame.size.height;
        assert!(mounted.autofocus.contains(&mounted.node(INPUT).unwrap()));
        assert!(mounted.node(INVALID_POSITION).is_none());
        assert_eq!(mounted.editor_bounds(), before);

        mounted.input_event(EventKind::ChangeText, "abc");
        assert_eq!(
            mounted.core.measure(card).unwrap().frame.size.height,
            compact_height
        );
        mounted.click(ACCEPT);
        assert!(mounted.node(INVALID_POSITION).is_some());
        assert!(mounted.core.measure(card).unwrap().frame.size.height > compact_height);
        assert_eq!(mounted.editor_bounds(), before);
        assert_eq!(mounted.carets(), carets);

        mounted.input_event(EventKind::ChangeText, "4:9");
        assert!(mounted.node(INVALID_POSITION).is_none());
        assert_eq!(
            mounted.core.measure(card).unwrap().frame.size.height,
            compact_height
        );
        mounted.focus.clear();
        mounted.escape_from_button(ACCEPT);
        assert!(mounted.node(CARD_TITLE).is_none());
        assert!(mounted.focus.contains(&origin));
        assert_eq!(mounted.editor_bounds(), before);
        assert_eq!(mounted.carets(), carets);
    }
}
