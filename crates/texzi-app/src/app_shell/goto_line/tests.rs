use super::*;
use crate::{app_shell::render_shell, editor_owner::NativeView};
use nsh_base::editor::ExternalDocument;
use nsh_core::{
    ApproxTextEngine, Command, Core, MountItem, NodeId, PayloadValue, ROOT_ID,
    desktop::{WindowMode, WindowPlacement, WindowState},
    element::Root,
    geometry::point,
    keymap::Keymap,
    platform::Os,
};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc, time::Instant};

const INPUT: &str = "目标行号或行:列";
const ACCEPT: &str = "转到指定行列";
const CANCEL: &str = "取消转到行列";
const SELECT_FIRST: &str = "fixture group 1";
const SELECT_SECOND: &str = "fixture group 2";
const REMEMBER_FORM: &str = "fixture capture callback";
const STALE_SUBMIT: &str = "fixture dispatch captured callback";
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
    keys: Option<Arc<Keymap>>,
    focus: Vec<NodeId>,
    source: Option<Sources>,
}

impl Mounted {
    fn new() -> Self {
        let size = Size::new(px(335.0), px(630.0));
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
        core.mount_root(&Root::new::<Fixture>(|| ()).tokens(crate::origami::initial_tokens()));
        let mut this = Self {
            core,
            labels: BTreeMap::new(),
            keys: None,
            focus: Vec::new(),
            source: None,
        };
        this.pump();
        this.source = SOURCES.with(|sources| sources.borrow_mut().take());
        assert!(this.source.is_some(), "workbench fixture did not mount");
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
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                self.labels.insert(id, label.to_string());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::Text { id, text, .. } => {
                            self.labels.insert(id, text.visible_text().into_owned());
                        }
                        MountItem::Delete { id } => {
                            self.labels.remove(&id);
                        }
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus.push(id),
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
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let id = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, false, false)
            .fired()
            .unwrap();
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
}

#[test]
fn delayed_panel_focus_does_not_override_a_control_focused_in_the_same_editor_group() {
    let mut mounted = Mounted::new();
    for control in [ACCEPT, CANCEL] {
        mounted.key("ctrl+g");
        if control == ACCEPT {
            mounted.input_event(EventKind::ChangeText, "4:9");
        }
        let button = mounted.node(control).unwrap();
        assert!(
            mounted
                .core
                .component_event(button, EventKind::Press, &EventPayload::None)
        );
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
    let label = "转到行/列（当前：行 1，列 1）";
    let button = mounted.core.measure(mounted.node(label).unwrap()).unwrap();
    assert!(button.page.x.0 >= 0.0);
    assert!(button.page.x.0 + button.frame.size.width.0 <= 335.0);
    mounted.click(label);
    assert!(mounted.node(ACCEPT).is_some());
    assert!(mounted.node(CANCEL).is_some());
    let unchanged = mounted.carets();

    mounted.input_event(EventKind::SubmitEditing, "14");
    assert!(mounted.node("行号超出文档").is_some());
    assert_eq!(mounted.carets(), unchanged);
    assert!(mounted.focus.contains(&mounted.node(INPUT).unwrap()));

    mounted.input_event(EventKind::ChangeText, "1:3");
    assert!(mounted.node("行号超出文档").is_none());
    mounted.composition(true);
    mounted.input_event(EventKind::SubmitEditing, "1:3");
    assert_eq!(mounted.carets(), unchanged);
    assert!(mounted.node(INPUT).is_some());
    mounted.composition(false);
    mounted.click(ACCEPT);
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(mounted.carets(), [BODY.find('b').unwrap(), unchanged[1]]);
    assert!(mounted.node("转到行/列（当前：行 1，列 3）").is_some());

    mounted.click(SELECT_SECOND);
    mounted.key("ctrl+g");
    mounted.input_event(EventKind::SubmitEditing, "4:9");
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(
        mounted.carets(),
        [BODY.find('b').unwrap(), BODY.find("def").unwrap()]
    );
    assert!(mounted.node("转到行/列（当前：行 4，列 9）").is_some());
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
    mounted.click(REMEMBER_FORM);
    mounted.click(SELECT_SECOND);
    mounted.click(SELECT_FIRST);
    assert!(mounted.node(STALE_TARGET).is_some());
    let before = mounted.carets();
    mounted.focus.clear();
    mounted.click(STALE_SUBMIT);
    assert!(mounted.node(INPUT).is_none());
    assert!(mounted.focus.is_empty());
    assert_eq!(mounted.carets(), before);

    mounted.key("ctrl+g");
    mounted.click(STALE_SUBMIT);
    assert!(mounted.node(INPUT).is_some());
    assert_eq!(mounted.carets(), before);

    mounted.escape_from_button(ACCEPT);
    assert!(mounted.node(INPUT).is_none());
    assert_eq!(mounted.carets(), before);

    mounted.key("ctrl+g");
    mounted.escape_from_button(CANCEL);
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
