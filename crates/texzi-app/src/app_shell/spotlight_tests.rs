//! The rendered workbench's real Command keymap and controlled query.
use super::{QuickScope, SPOTLIGHT_LABEL, Shell, render_shell};
use crate::editor_owner::NativeView;
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId,
    PayloadValue, ROOT_ID, Size,
    element::{Environment, Root},
    keymap::{KeyMatch, Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

const QUERY: &str = "scope-key-fixture";
const FIRST: &str = "scope-key-fixture-a.txt";
const SECOND: &str = "scope-key-fixture-b.txt";

thread_local! {
    static OBSERVER: RefCell<Option<Observation>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct State {
    scope: QuickScope,
    panel: String,
    query: String,
    current: Option<String>,
    split: Option<bool>,
    settings: bool,
}

type Observation = Rc<RefCell<Option<State>>>;

#[component]
fn SpotlightKeyboardFixture() -> impl IntoElement {
    let shell = Shell::new();
    let first = shell.add_with_mode(
        NativeView::fixture("first file"),
        Some(format!("C:/texzi-test/{FIRST}").into()),
        Some(false),
    );
    shell.add_with_mode(
        NativeView::fixture("second file"),
        Some(format!("C:/texzi-test/{SECOND}").into()),
        Some(false),
    );
    shell.activate_primary(first.id);
    let observer = OBSERVER.with(|slot| slot.borrow_mut().take().unwrap());
    let observed_shell = shell.clone();
    effect(move || {
        *observer.borrow_mut() = Some(State {
            scope: observed_shell.quick_scope.get(),
            panel: observed_shell.panel.get(),
            query: observed_shell.palette_query.get(),
            current: observed_shell.current().map(|doc| doc.name()),
            split: observed_shell
                .split
                .with(|doc| doc.as_ref().map(|_| observed_shell.split_down.get())),
            settings: observed_shell.settings_active(),
        });
    });
    render_shell(shell)
}

struct Harness {
    core: Core<ApproxTextEngine>,
    observation: Observation,
    keys: Option<Arc<Keymap>>,
    trigger: Option<NodeId>,
    input: Option<NodeId>,
    results: Option<(NodeId, u32)>,
}

impl Harness {
    fn new() -> Self {
        let size = Size::new(px(800.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        core.set_environment(environment);
        let observation = Rc::new(RefCell::new(None));
        OBSERVER.with(|slot| *slot.borrow_mut() = Some(observation.clone()));
        core.mount_root(&Root::new::<SpotlightKeyboardFixture>(|| ()));
        let mut harness = Self {
            core,
            observation,
            keys: None,
            trigger: None,
            input: None,
            results: None,
        };
        harness.settle();
        harness.reopen();
        harness
    }

    fn state(&self) -> State {
        self.observation.borrow().as_ref().unwrap().clone()
    }

    fn settle(&mut self) {
        for _ in 0..6 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::ViewProps { id, props }
                            if props.accessibility.role == AccessibilityRole::Button
                                && props.accessibility.label.as_deref()
                                    == Some(SPOTLIGHT_LABEL) =>
                        {
                            self.trigger = Some(id);
                        }
                        MountItem::Input { id, config }
                            if config.placeholder == "搜索文件、命令或设置…" =>
                        {
                            self.input = Some(id);
                        }
                        MountItem::Delete { id } if self.input == Some(id) => self.input = None,
                        MountItem::Text { id, text, .. } => {
                            if let Some(count) = text
                                .visible_text()
                                .strip_suffix(" 项结果")
                                .and_then(|count| count.parse().ok())
                            {
                                self.results = Some((id, count));
                            }
                        }
                        MountItem::Delete { id }
                            if self.results.is_some_and(|(label, _)| id == label) =>
                        {
                            self.results = None;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn input_event(&mut self, kind: EventKind, payload: EventPayload) {
        assert!(self.core.component_event(
            self.input.expect("Spotlight's native input"),
            kind,
            &payload
        ));
        self.settle();
    }

    fn focus_query(&mut self) {
        self.input_event(EventKind::Focus, EventPayload::None);
    }

    fn query(&mut self, text: &str) {
        self.input_event(
            EventKind::ChangeText,
            EventPayload::Text {
                text: text.into(),
                count: 1,
            },
        );
    }

    fn composition(&mut self, composing: bool) {
        self.input_event(
            EventKind::CompositionChange,
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                (
                    "text",
                    PayloadValue::Str(if composing {
                        "ni".into()
                    } else {
                        String::new()
                    }),
                ),
            ]),
        );
    }

    fn press(&mut self, key: &str) -> KeyMatch {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let matched = self
            .keys
            .as_ref()
            .map_or(KeyMatch::None, |keymap| keymap.find(stroke, true, false));
        if let Some(id) = matched.fired() {
            assert!(self.core.component_event(
                ROOT_ID,
                EventKind::KeyCommand,
                &EventPayload::Value(PayloadValue::Number(id as f64)),
            ));
            self.settle();
        }
        matched
    }

    fn reopen(&mut self) {
        assert!(self.core.component_event(
            self.trigger.expect("Spotlight's title trigger"),
            EventKind::Press,
            &EventPayload::None
        ));
        self.settle();
        self.focus_query();
    }
}

#[test]
fn spotlight_cycles_both_ways_and_keeps_the_query_and_ime_target() {
    let mut harness = Harness::new();
    let input = harness.input;
    harness.query(QUERY);
    assert_eq!(harness.state().scope, QuickScope::All);
    for (key, expected) in [
        ("tab", QuickScope::Commands),
        ("tab", QuickScope::Files),
        ("tab", QuickScope::Settings),
        ("tab", QuickScope::All),
        ("shift+tab", QuickScope::Settings),
        ("shift+tab", QuickScope::Files),
        ("shift+tab", QuickScope::Commands),
        ("shift+tab", QuickScope::All),
    ] {
        assert!(harness.press(key).consumed());
        assert_eq!(harness.state().scope, expected);
        assert_eq!(harness.input, input);
        assert_eq!(harness.state().query, QUERY);
        let count = if matches!(expected, QuickScope::All | QuickScope::Files) {
            2
        } else {
            0
        };
        assert_eq!(harness.results.map(|(_, shown)| shown), Some(count));
        if count == 0 {
            assert!(harness.press("enter").consumed());
            assert_eq!(harness.state().panel, "spotlight");
        }
    }

    harness.input_event(EventKind::Blur, EventPayload::None);
    // The shell's passive Zen observer may notify. Native focus navigation
    // must still own Tab once the Spotlight input has blurred.
    assert!(!harness.press("tab").consumed());
    harness.focus_query();
    harness.composition(true);
    assert!(harness.press("tab").consumed());
    assert!(harness.press("shift+tab").consumed());
    assert!(harness.press("down").consumed());
    assert!(!harness.press("enter").consumed());
    assert!(!harness.press("escape").consumed());
    assert_eq!(harness.state().panel, "spotlight");
    assert_eq!(harness.state().scope, QuickScope::All);
    assert_eq!(harness.state().query, QUERY);
    assert_eq!(harness.input, input);

    harness.composition(false);
    assert!(harness.press("tab").consumed());
    assert_eq!(harness.state().scope, QuickScope::Commands);
    assert!(harness.press("escape").consumed());
    assert!(harness.state().query.is_empty());
    assert_eq!(harness.state().panel, "spotlight");
    assert!(harness.press("escape").consumed());
    assert!(harness.state().panel.is_empty());
    assert!(!harness.press("tab").consumed());
}

#[test]
fn spotlight_applies_arrow_and_enter_to_real_scoped_results() {
    let mut harness = Harness::new();
    assert_eq!(harness.state().current.as_deref(), Some(FIRST));
    harness.query(QUERY);
    assert!(harness.press("shift+tab").consumed()); // Settings
    assert!(harness.press("shift+tab").consumed()); // Files
    assert_eq!(harness.state().scope, QuickScope::Files);
    assert!(harness.press("up").consumed());
    assert!(harness.press("down").consumed());
    assert!(harness.press("down").consumed());
    assert!(harness.press("enter").consumed());
    assert_eq!(harness.state().current.as_deref(), Some(SECOND));
    assert!(harness.state().panel.is_empty());

    harness.reopen();
    assert_eq!(harness.state().scope, QuickScope::All);
    harness.query("texzi.group.split");
    // Both directions exist in All and Commands. Scope paging must reset
    // the Down-selected second result even though its ID still exists.
    assert!(harness.press("down").consumed());
    assert!(harness.press("tab").consumed());
    assert!(harness.press("enter").consumed());
    assert_eq!(harness.state().split, Some(false));
    assert!(harness.state().panel.is_empty());

    harness.reopen();
    harness.query("appearance.theme");
    assert!(harness.press("shift+tab").consumed());
    assert!(harness.press("enter").consumed());
    assert!(harness.state().settings);
}
