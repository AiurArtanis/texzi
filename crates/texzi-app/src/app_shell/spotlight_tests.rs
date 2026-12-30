//! The rendered workbench's real Command keymap and controlled query.
#[cfg(windows)]
mod blitz_origin;
mod custom_shortcuts;
mod frame_menu;
mod list_indent;
mod live_material;
mod native_mode_checks;
mod rich_origin;
mod selection_commands;
mod wiki_link;

use super::{QuickScope, SPOTLIGHT_LABEL, Shell, render_shell};
use crate::editor_owner::NativeView;
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Command, Core, EventKind, EventPayload, Measurement,
    MountItem, NodeId, Op, PayloadValue, ROOT_ID, Size,
    desktop::{DesktopCommand, MenuItem},
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    keymap::{KeyMatch, Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

mod shared_document;

const QUERY: &str = "scope-key-fixture";
const FIRST: &str = "scope-key-fixture-a.txt";
const SECOND: &str = "scope-key-fixture-b.txt";

thread_local! {
    static OBSERVER: RefCell<Option<Observation>> = const { RefCell::new(None) };
    static TEST_SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    static PAIR: Cell<bool> = const { Cell::new(false) };
    static CARD_VISUALS: Cell<Option<(bool, bool, Option<[u32; 4]>)>> = const { Cell::new(None) };
}

#[derive(Clone)]
struct State {
    scope: QuickScope,
    panel: String,
    query: String,
    current: Option<String>,
    current_path: Option<PathBuf>,
    pair: Option<super::split_tabs::ShelfPair>,
    split: Option<bool>,
    settings: bool,
}

type Observation = Rc<RefCell<Option<State>>>;

#[component]
fn SpotlightKeyboardFixture() -> impl IntoElement {
    if let Some((transparency, mica, contrast)) = CARD_VISUALS.with(Cell::take) {
        crate::origami::VisualPreferences::install_spotlight_fixture()(
            Some(transparency),
            mica,
            contrast,
        );
    }
    let shell = Shell::new();
    TEST_SHELL.with(|slot| slot.replace(Some(shell.clone())));
    let paired = PAIR.with(|paired| paired.replace(false));
    let first_name = if paired { "west/同名.md" } else { FIRST };
    let second_name = if paired { "east/同名.md" } else { SECOND };
    let first = shell.add_with_mode(
        NativeView::fixture("first file"),
        Some(format!("C:/texzi-test/{first_name}").into()),
        Some(false),
    );
    let second = shell.add_with_mode(
        NativeView::fixture("second file"),
        Some(format!("C:/texzi-test/{second_name}").into()),
        Some(false),
    );
    shell.activate_primary(first.id);
    if paired {
        let secondary = shell.secondary_document_view(&second).unwrap();
        shell.split.set(Some(secondary));
        shell.shelf_pair.set(Some(super::split_tabs::ShelfPair::new(
            first.id, second.id, false,
        )));
        shell.second_active.set(false);
    }
    let observer = OBSERVER.with(|slot| slot.borrow_mut().take().unwrap());
    let observed_shell = shell.clone();
    effect(move || {
        *observer.borrow_mut() = Some(State {
            scope: observed_shell.quick_scope.get(),
            panel: observed_shell.panel.get(),
            query: observed_shell.palette_query.get(),
            current: observed_shell.current().map(|doc| doc.name()),
            current_path: observed_shell.current().and_then(|doc| doc.path.get()),
            pair: observed_shell.shelf_pair.get(),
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
    shell: Option<Rc<Shell>>,
    keys: Option<Arc<Keymap>>,
    focus_request: Option<NodeId>,
    focus_log: Vec<NodeId>,
    passive_menu: Option<NodeId>,
    query_auto_focus: bool,
    pump_editor_layout: bool,
    control_labels: HashMap<NodeId, String>,
    drawer_close: Option<NodeId>,
    first_tab: Option<NodeId>,
    second_tab: Option<NodeId>,
    trigger: Option<NodeId>,
    input: Option<NodeId>,
    find_input: Option<NodeId>,
    scope_buttons: HashMap<String, NodeId>,
    results: Option<(NodeId, u32)>,
    list: Option<NodeId>,
    list_layout: Option<Bounds<Points>>,
    options: BTreeMap<NodeId, String>,
    option_nodes: HashSet<NodeId>,
    parents: HashMap<NodeId, NodeId>,
    hidden: HashSet<NodeId>,
    active_descendants: HashMap<NodeId, NodeId>,
    texts: BTreeMap<NodeId, String>,
    text_inks: HashMap<NodeId, Option<nsh_core::Color>>,
    drawings: HashMap<NodeId, String>,
    list_scroll: Option<Point<Points>>,
    frame_regions: HashMap<String, NodeId>,
    styles: HashMap<NodeId, nsh_core::ViewStyle>,
    menu_nodes: HashMap<NodeId, nsh_core::Accessibility>,
    format_buttons: HashSet<NodeId>,
    installed_menu: Option<Arc<[MenuItem]>>,
    popup_items: Arc<[MenuItem]>,
    _runtime: tokio::runtime::Runtime,
}

impl Harness {
    fn new() -> Self {
        Self::new_at(Size::new(px(800.0), px(640.0)))
    }

    fn new_at(size: Size<Points>) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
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
            shell: None,
            keys: None,
            focus_request: None,
            focus_log: vec![],
            passive_menu: None,
            query_auto_focus: false,
            pump_editor_layout: false,
            control_labels: HashMap::new(),
            drawer_close: None,
            first_tab: None,
            second_tab: None,
            trigger: None,
            input: None,
            find_input: None,
            scope_buttons: HashMap::new(),
            results: None,
            list: None,
            list_layout: None,
            options: BTreeMap::new(),
            option_nodes: HashSet::new(),
            parents: HashMap::new(),
            hidden: HashSet::new(),
            active_descendants: HashMap::new(),
            texts: BTreeMap::new(),
            text_inks: HashMap::new(),
            drawings: HashMap::new(),
            list_scroll: None,
            frame_regions: HashMap::new(),
            styles: HashMap::new(),
            menu_nodes: HashMap::new(),
            format_buttons: HashSet::new(),
            installed_menu: None,
            popup_items: Arc::default(),
            _runtime: runtime,
        };
        harness.settle();
        harness.shell = TEST_SHELL.with(|slot| slot.borrow_mut().take());
        harness.reopen();
        harness
    }

    fn run(&mut self, command: &str) {
        let command = command.to_owned();
        self.with_shell(move |shell| shell.run(&command));
    }

    fn with_shell(&mut self, update: impl FnOnce(&Rc<Shell>) + 'static) {
        let shell = self
            .shell
            .as_ref()
            .expect("mounted Spotlight shell")
            .clone();
        self.core
            .apply(Op::Rust(RustOp {
                call: 100,
                run: RustCall::Op(Box::new(move |_| {
                    shell.owner.run(|| update(&shell));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
        self.settle();
    }

    fn state(&self) -> State {
        self.observation.borrow().as_ref().unwrap().clone()
    }

    fn settle(&mut self) {
        for _ in 0..6 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    if let MountItem::ViewProps { id, props } = &item {
                        let a11y = &props.accessibility;
                        if a11y.label.as_deref() == Some("菜单") {
                            self.passive_menu = (!props.focus_stop(true)).then_some(*id);
                        }
                        if let Some(label) = a11y.label.as_deref() {
                            self.control_labels.insert(*id, label.to_owned());
                        } else {
                            self.control_labels.remove(id);
                        }
                        if a11y.role == AccessibilityRole::Button
                            && a11y.label.as_deref() == Some("关闭资源管理器")
                        {
                            self.drawer_close = Some(*id);
                        }
                        if a11y.role == AccessibilityRole::Button
                            && let Some((name, _)) = a11y
                                .label
                                .as_deref()
                                .and_then(|label| label.split_once('（'))
                        {
                            match name {
                                FIRST => self.first_tab = Some(*id),
                                SECOND => self.second_tab = Some(*id),
                                _ => {}
                            }
                        }
                        if let Some(area) = props.test_id.as_deref().filter(|id| {
                            *id == "texzi.blitz"
                                || id.starts_with("texzi.blitz.")
                                || id.starts_with("texzi.frame.")
                                || id.starts_with("texzi.spotlight.")
                        }) {
                            self.frame_regions.insert(area.to_owned(), *id);
                        }
                        if matches!(
                            a11y.role,
                            AccessibilityRole::Menu
                                | AccessibilityRole::Menuitem
                                | AccessibilityRole::MenuItemCheckbox
                                | AccessibilityRole::MenuItemRadio
                        ) {
                            self.menu_nodes.insert(*id, a11y.clone());
                        }
                        if a11y.role == AccessibilityRole::Option {
                            self.option_nodes.insert(*id);
                            if let Some(label) = a11y.label.as_deref() {
                                self.options.insert(*id, label.to_owned());
                            } else {
                                self.options.remove(id);
                            }
                        } else {
                            self.option_nodes.remove(id);
                            self.options.remove(id);
                        }
                        if a11y.hidden {
                            self.hidden.insert(*id);
                        } else {
                            self.hidden.remove(id);
                        }
                        if let Some(active) = a11y.active_descendant {
                            self.active_descendants.insert(*id, active);
                        } else {
                            self.active_descendants.remove(id);
                        }
                    }
                    match item {
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label.as_deref() {
                                self.control_labels.insert(id, label.to_owned());
                                if self.option_nodes.contains(&id) {
                                    self.options.insert(id, label.to_owned());
                                }
                            } else {
                                self.control_labels.remove(&id);
                                self.options.remove(&id);
                            }
                        }
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::ViewStyle { id, style } => {
                            self.styles.insert(id, *style);
                        }
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => {
                            self.focus_request = Some(id);
                            self.focus_log.push(id);
                        }
                        MountItem::Command {
                            command: Command::Desktop(command),
                            id,
                        } => match *command {
                            DesktopCommand::OpenWindow(ref w) if w.options.id == "texzi-blitz" => {
                                self.frame_regions.insert("blitz-window".into(), id);
                            }
                            DesktopCommand::SetMenu(items) => self.installed_menu = items,
                            DesktopCommand::PopupMenu { items, .. } => self.popup_items = items,
                            _ => {}
                        },
                        MountItem::ViewProps { id, props }
                            if props.accessibility.role == AccessibilityRole::Button
                                && props.accessibility.label.as_deref() == Some("格式命令") =>
                        {
                            self.format_buttons.insert(id);
                        }
                        MountItem::ViewProps { id, props }
                            if props.accessibility.role == AccessibilityRole::Button
                                && props.accessibility.label.as_deref()
                                    == Some(SPOTLIGHT_LABEL) =>
                        {
                            self.trigger = Some(id);
                        }
                        MountItem::ViewProps { id, props }
                            if props
                                .accessibility
                                .label
                                .as_deref()
                                .is_some_and(|label| label.starts_with("搜索范围：")) =>
                        {
                            self.scope_buttons
                                .insert(props.accessibility.label.unwrap().to_string(), id);
                        }
                        MountItem::Input { id, config }
                            if config.placeholder == "查找文字" && config.auto_focus =>
                        {
                            self.find_input = Some(id);
                        }
                        MountItem::Input { id, config }
                            if config.placeholder == "搜索文件、命令或设置…" =>
                        {
                            self.input = Some(id);
                            self.query_auto_focus = config.auto_focus;
                        }
                        MountItem::ViewProps { id, props }
                            if props.accessibility.role == AccessibilityRole::Listbox
                                && props.accessibility.label.as_deref()
                                    == Some("文件、命令或设置搜索结果") =>
                        {
                            self.list = Some(id);
                        }
                        MountItem::Command {
                            id,
                            command: Command::ScrollTo { x, y, .. },
                        } if self.list == Some(id) => {
                            self.report_scroll(id, Point::new(x, y));
                        }
                        MountItem::ScrollBy { id, dx, dy } if self.list == Some(id) => {
                            let offset = self.list_scroll.unwrap_or(Point::new(px(0.0), px(0.0)));
                            self.report_scroll(id, Point::new(offset.x + dx, offset.y + dy));
                        }
                        MountItem::Canvas { id, drawing } => {
                            self.drawings.insert(id, format!("{drawing:?}"));
                        }
                        MountItem::Text { id, text, .. } => {
                            self.text_inks.insert(id, text.uniform_color());
                            let text = text.visible_text();
                            if let Some(count) = text
                                .strip_suffix(" 项结果")
                                .and_then(|count| count.parse().ok())
                            {
                                self.results = Some((id, count));
                            }
                            self.texts.insert(id, text.to_string());
                        }
                        MountItem::Insert { parent, child, .. } => {
                            self.parents.insert(child, parent);
                        }
                        MountItem::Remove { id } => {
                            self.parents.remove(&id);
                        }
                        MountItem::Delete { id } => {
                            self.control_labels.remove(&id);
                            if self.drawer_close == Some(id) {
                                self.drawer_close = None;
                            }
                            self.format_buttons.remove(&id);
                            if self.list == Some(id) {
                                self.list = None;
                                self.list_layout = None;
                                self.list_scroll = None;
                            }
                            if self.input == Some(id) {
                                self.input = None;
                            }
                            if self.find_input == Some(id) {
                                self.find_input = None;
                            }
                            if self.results.is_some_and(|(label, _)| id == label) {
                                self.results = None;
                            }
                            self.scope_buttons.retain(|_, node| *node != id);
                            self.options.remove(&id);
                            self.option_nodes.remove(&id);
                            self.parents.remove(&id);
                            self.hidden.remove(&id);
                            self.active_descendants.remove(&id);
                            self.texts.remove(&id);
                            self.text_inks.remove(&id);
                            self.drawings.remove(&id);
                            self.styles.remove(&id);
                            self.frame_regions.retain(|_, node| *node != id);
                            self.menu_nodes.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        self.core.component_layout(host, id, &listener, frame);
                    }
                    JsEvent::Event(id, EventKind::Layout, EventPayload::Layout(frame))
                        if self.list == Some(id) =>
                    {
                        assert!(self.core.component_event(
                            id,
                            EventKind::Layout,
                            &EventPayload::Layout(frame),
                        ));
                        self.list_layout = Some(frame);
                    }
                    // Anchored menus derive their scroll viewport from the actual overlay room.
                    JsEvent::Event(id, EventKind::Position, payload) if self.pump_editor_layout => {
                        self.core.component_event(id, EventKind::Position, &payload);
                    }
                    JsEvent::Event(id, EventKind::Layout, payload) if self.pump_editor_layout => {
                        self.core.component_event(id, EventKind::Layout, &payload);
                    }
                    JsEvent::Event(id, kind @ EventKind::ViewableItemsChange, payload) => {
                        self.core.component_event(id, kind, &payload);
                    }
                    _ => {}
                }
            }
        }
    }

    fn is_exposed_within(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        loop {
            if self.hidden.contains(&id) {
                return false;
            }
            let Some(parent) = self.parents.get(&id).copied() else {
                return false;
            };
            if parent == ancestor {
                return !self.hidden.contains(&ancestor);
            }
            id = parent;
        }
    }

    fn option_row(&self, label: &str, allow_offscreen: bool) -> (NodeId, Measurement) {
        let list = self.list.expect("current mounted Spotlight Listbox");
        let viewport = self
            .core
            .measure(list)
            .expect("current Spotlight Listbox bounds");
        let nodes: Vec<_> = self
            .options
            .iter()
            .map(|(&id, name)| {
                let exposed = self.is_exposed_within(id, list);
                let frame = self.core.measure(id);
                let intersects = exposed
                    && frame.as_ref().is_some_and(|frame| {
                        frame.page.y.0 < viewport.page.y.0 + viewport.frame.size.height.0
                            && frame.page.y.0 + frame.frame.size.height.0 > viewport.page.y.0
                            && frame.page.x.0 < viewport.page.x.0 + viewport.frame.size.width.0
                            && frame.page.x.0 + frame.frame.size.width.0 > viewport.page.x.0
                    });
                (
                    id,
                    name.as_str(),
                    self.parents.get(&id).copied(),
                    exposed,
                    frame,
                    intersects,
                )
            })
            .collect();
        let found: Vec<_> = nodes
            .iter()
            .filter_map(|&(id, name, _, exposed, frame, intersects)| {
                if name == label && exposed {
                    frame.map(|frame| (id, frame, intersects))
                } else {
                    None
                }
            })
            .collect();
        let visible: Vec<_> = found.iter().filter(|row| row.2).copied().collect();
        if let [(id, frame, _)] = visible.as_slice() {
            return (*id, *frame);
        }
        if visible.is_empty()
            && allow_offscreen
            && let [(id, frame, _)] = found.as_slice()
        {
            return (*id, *frame);
        }
        let active = self.input.and_then(|id| self.active_descendants.get(&id));
        panic!(
            "expected a unique {} option {label:?} in Listbox {list} {viewport:?}; layout {:?}, scroll {:?}, active {active:?}; nodes (id, label, parent, exposed in current list, frame, intersects): {nodes:?}",
            if allow_offscreen {
                "located"
            } else {
                "visible"
            },
            self.list_layout,
            self.list_scroll,
        );
    }

    fn result_text(&self, row: NodeId, text: &str) -> Measurement {
        let matches: Vec<_> = self
            .texts
            .iter()
            .filter_map(|(&id, value)| {
                if value == text && self.is_exposed_within(id, row) {
                    self.core.measure(id)
                } else {
                    None
                }
            })
            .collect();
        let [frame] = matches.as_slice() else {
            panic!("expected one mounted {text:?} in result {row}, got {matches:?}");
        };
        *frame
    }

    fn assert_two_item_footer(&self, count: u32) {
        let help = "Tab / Shift+Tab 切换范围";
        let count_label = format!("{count} 项结果");
        let (result_count, observed_count) = self.results.expect("result count in the footer");
        assert_eq!(observed_count, count);
        let footer = self.parents[&result_count];
        let contents = self.parents[&footer];
        let mut labels: Vec<_> = self
            .texts
            .iter()
            .filter_map(|(&id, label)| self.is_exposed_within(id, footer).then_some(label.as_str()))
            .collect();
        labels.sort_unstable();
        assert_eq!(labels, [count_label.as_str(), help]);
        assert!(!self.texts.iter().any(|(&id, label)| {
            self.is_exposed_within(id, contents)
                && (label.starts_with("扫描结束")
                    || label.starts_with("未打开文件夹")
                    || label == "取消目录扫描"
                    || label == "目录扫描详情")
        }));
        let count = self.result_text(footer, &count_label);
        let hint = self.result_text(footer, help);
        assert!(count.page.x.0 + count.frame.size.width.0 <= hint.page.x.0);
        assert!((center_y(&count) - center_y(&hint)).abs() <= 1.0);
    }

    fn report_scroll(&mut self, id: NodeId, offset: Point<Points>) {
        self.core.set_scroll_offset(id, offset, u32::MAX);
        self.list_scroll = Some(offset);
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
fn spotlight_hides_only_the_tab_strip_and_restores_both_tabs_on_close() {
    for layout in ["modern", "bookshelf"] {
        let mut harness = Harness::new_at(Size::new(px(960.0), px(640.0)));
        assert!(harness.press("escape").consumed());
        harness.with_shell(move |shell| {
            assert!(shell.settings.apply(
                crate::settings::WORKBENCH_LAYOUT,
                None,
                Some(layout.into())
            ));
            shell.sidebar.set(true);
        });
        let first = harness.first_tab.unwrap();
        let second = harness.second_tab.unwrap();
        for tab in [first, second] {
            assert!(
                harness.is_exposed_within(tab, ROOT_ID),
                "{layout} before open"
            );
        }

        harness.reopen();
        harness.query(QUERY);
        assert!(harness.press("tab").consumed());
        assert_eq!(harness.state().scope, QuickScope::Files);
        let trigger = harness.trigger.unwrap();
        assert!(harness.is_exposed_within(trigger, ROOT_ID));
        assert!(harness.is_exposed_within(harness.input.unwrap(), ROOT_ID));
        for tab in [first, second] {
            assert!(harness.parents.contains_key(&tab), "keep the mounted tab");
            assert!(
                !harness.is_exposed_within(tab, ROOT_ID),
                "{layout} under scrim"
            );
        }

        harness.focus_request = None;
        assert!(
            harness
                .core
                .component_event(trigger, EventKind::Press, &EventPayload::None)
        );
        harness.settle();
        assert!(harness.state().panel.is_empty());
        assert!(
            harness.focus_request.is_some(),
            "restore the origin on close"
        );
        for tab in [first, second] {
            assert!(
                harness.is_exposed_within(tab, ROOT_ID),
                "{layout} after close"
            );
        }
        assert!(
            harness
                .core
                .component_event(second, EventKind::Press, &EventPayload::None)
        );
        harness.settle();
        assert_eq!(harness.state().current.as_deref(), Some(SECOND));
    }
}

#[test]
fn spotlight_isolates_document_actions_and_restores_the_rich_status_controls() {
    use nsh_base::rich_editor::view::RichEditorApi;

    for (layout, width) in [
        ("modern", 960.0),
        ("bookshelf", 960.0),
        ("bookshelf", 420.0),
    ] {
        let mut harness = Harness::new_at(Size::new(px(width), px(640.0)));
        assert!(harness.press("escape").consumed());
        rich_origin::checked(&mut harness, move |shell| {
            assert!(shell.settings.apply(
                crate::settings::WORKBENCH_LAYOUT,
                None,
                Some(layout.into())
            ));
            shell.add_with_mode(
                NativeView::fixture("alpha\n\nbeta\n"),
                Some(std::env::temp_dir().join("covered-document.md")),
                Some(true),
            );
        });
        harness.focus_request = None;
        rich_origin::checked(&mut harness, |shell| {
            let doc = shell.current().unwrap();
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_selection(3, 3);
            shell.focus_active_page();
        });
        let editor = harness.focus_request.expect("Rich origin");
        let mut labels = vec![
            "转换换行符（当前：LF）",
            "转到行与列，当前第 1 行第 3 列",
            "选择语言模式（当前：",
        ];
        if layout == "modern" {
            labels.extend(["新建标签", "切换到书架布局"]);
        } else {
            labels.extend(["打开的文件", "浏览：covered-document.md"]);
            if width > 500.0 {
                labels.push("切换到现代布局");
            }
        }
        let controls = |h: &Harness, exposed: bool| {
            labels
                .iter()
                .map(|&label| {
                    let ids: Vec<_> = h
                        .control_labels
                        .iter()
                        .filter_map(|(&id, name)| {
                            (name.starts_with(label) && h.parents.contains_key(&id)).then_some(id)
                        })
                        .collect();
                    assert_eq!(ids.len(), 1, "{layout} {width} {label}: {ids:?}");
                    assert_eq!(
                        h.is_exposed_within(ids[0], ROOT_ID),
                        exposed,
                        "{layout} {width} {label}"
                    );
                    ids[0]
                })
                .collect::<Vec<_>>()
        };
        let before = controls(&harness, true);
        harness.reopen();
        let input = harness.input.unwrap();
        harness.focus_request = None;
        harness.query(QUERY);
        assert!(harness.press("tab").consumed());
        assert_eq!(harness.state().scope, QuickScope::Files);
        assert_eq!(harness.state().query, QUERY);
        assert_eq!(harness.input, Some(input));
        assert!(harness.focus_request.is_none_or(|id| id == input));
        let trigger = harness.trigger.unwrap();
        assert!(harness.is_exposed_within(input, ROOT_ID));
        assert!(harness.is_exposed_within(trigger, ROOT_ID));
        controls(&harness, false);
        // Retained IDs must also be hidden or detached if the status fields remount.
        for id in before {
            assert!(!harness.is_exposed_within(id, ROOT_ID));
        }
        harness.focus_request = None;
        assert!(
            harness
                .core
                .component_event(trigger, EventKind::Press, &EventPayload::None)
        );
        harness.settle();
        assert!(harness.state().panel.is_empty());
        assert_eq!(harness.focus_request, Some(editor));
        rich_origin::checked(&mut harness, |shell| {
            let doc = shell.current().unwrap();
            let caret = doc
                .rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .selection();
            assert_eq!((caret.anchor, caret.head), (3, 3));
        });
        let ending = controls(&harness, true)[0];
        assert!(
            harness
                .core
                .component_event(ending, EventKind::Press, &EventPayload::None)
        );
        harness.settle();
        assert_eq!(harness.state().panel, super::line_endings::PANEL);
    }
}

#[test]
fn spotlight_covers_the_zen_exit_pill_until_dismissal() {
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    harness.with_shell(|shell| shell.zen.set(true));
    let exit = *harness
        .control_labels
        .iter()
        .find(|(_, name)| name.as_str() == "退出禅模式")
        .unwrap()
        .0;
    assert!(harness.is_exposed_within(exit, ROOT_ID));
    harness.run("texzi.navigation.spotlight");
    harness.focus_query();
    assert!(harness.is_exposed_within(harness.input.unwrap(), ROOT_ID));
    assert!(!harness.is_exposed_within(exit, ROOT_ID));
    assert!(harness.press("escape").consumed());
    assert!(harness.is_exposed_within(exit, ROOT_ID));
}

#[test]
fn spotlight_isolates_the_compact_drawer_and_returns_focus_to_the_same_rich_input() {
    let mut harness = Harness::new_at(Size::new(px(420.0), px(640.0)));
    assert!(harness.press("escape").consumed());
    rich_origin::checked(&mut harness, |shell| {
        assert!(shell.settings.apply(
            crate::settings::WORKBENCH_LAYOUT,
            None,
            Some("bookshelf".into()),
        ));
        shell.add_with_mode(
            NativeView::fixture("# drawer proof\n"),
            Some("A.md".into()),
            Some(true),
        );
    });
    harness.focus_request = None;
    rich_origin::checked(&mut harness, |shell| {
        assert!(shell.current().unwrap().displayed_rich());
        shell.focus_active_page();
    });
    let editor = harness.focus_request.expect("mounted Rich input");
    harness.run("texzi.sidebar.toggle");
    let close = harness.drawer_close.expect("compact Explorer close button");
    assert!(harness.is_exposed_within(close, ROOT_ID));

    harness.reopen();
    harness.query(QUERY);
    let trigger = harness.trigger.unwrap();
    let input = harness.input.unwrap();
    assert!(harness.is_exposed_within(trigger, ROOT_ID));
    assert!(harness.is_exposed_within(input, ROOT_ID));
    assert!(harness.press("tab").consumed());
    assert_eq!(harness.state().scope, QuickScope::Files);
    assert_eq!(harness.input, Some(input));
    assert_eq!(harness.drawer_close, Some(close));
    assert!(harness.parents.contains_key(&close));
    assert!(!harness.is_exposed_within(close, ROOT_ID));

    harness.focus_request = None;
    assert!(
        harness
            .core
            .component_event(trigger, EventKind::Press, &EventPayload::None)
    );
    harness.settle();
    assert!(harness.state().panel.is_empty());
    assert_eq!(harness.focus_request, Some(editor));
    assert_eq!(harness.drawer_close, Some(close));
    assert!(harness.is_exposed_within(close, ROOT_ID));
    rich_origin::checked(&mut harness, |shell| {
        assert!(shell.navigation_drawer_open())
    });
}

#[test]
fn invoking_the_current_tab_behind_spotlight_keeps_focus_in_the_query() {
    let mut harness = Harness::new();
    let input = harness.input.unwrap();
    harness
        .core
        .set_states(input, nsh_core::tailwind::state::FOCUSED);
    harness.query(QUERY);
    let tab = harness.first_tab.expect("active document tab");
    harness.focus_request = None;
    assert!(
        harness
            .core
            .component_event(tab, EventKind::Press, &EventPayload::None)
    );
    harness.settle();
    assert_eq!(harness.state().panel, super::SPOTLIGHT_PANEL);
    assert_eq!(harness.state().query, QUERY);
    assert_eq!(harness.input, Some(input));
    assert!(harness.focus_request.is_none_or(|id| id == input));
    assert!(harness.press("tab").consumed());
    assert_eq!(harness.state().scope, QuickScope::Files);
}

#[test]
fn spotlight_scrim_covers_the_workbench_and_dismisses_to_the_editor() {
    use super::spotlight::{CARD_ID, SCRIM_ID};

    use nsh_base::editor::{ExternalDocument, ExternalSelections};

    // Resolve the hit without invoking the underlying action in the control pass.
    fn hit(h: &mut Harness, page_position: Point<Points>) -> (NodeId, EventPayload) {
        let root = h.shell.as_ref().unwrap().draft_dialog_host;
        h.core
            .apply(Op::Rust(RustOp {
                call: 101,
                run: RustCall::Op(Box::new(move |_| {
                    drop(root.press_at(nsh_core::PressEvent {
                        page_position,
                        clicks: 1,
                        ..Default::default()
                    }));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
        let _ = h.core.commit();
        let mut events = Vec::new();
        h.core.take_events(&mut events);
        let mut hits = events.into_iter().filter_map(|event| match event {
            JsEvent::Event(node, EventKind::Press, payload) => Some((node, payload)),
            _ => None,
        });
        let only = hits.next().expect("coordinate hit");
        assert!(hits.next().is_none());
        only
    }
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    let editor = harness.focus_request.expect("origin editor receives focus");
    assert!(!harness.frame_regions.contains_key(SCRIM_ID));

    let selection = ExternalSelections {
        ranges: vec![(6, 2)],
        primary: 0,
    };
    let before = selection.clone();
    rich_origin::checked(&mut harness, move |s| {
        let doc = s.current().unwrap();
        let snap = doc.source.snapshot().unwrap();
        doc.source
            .select(snap.revision, snap.view_epoch, before)
            .unwrap();
    });
    let origin = harness.state();
    let (&button, _) = harness
        .control_labels
        .iter()
        .find(|(id, name)| name.starts_with("转换换行符") && harness.parents.contains_key(*id))
        .expect("EOL control");
    let b = harness.core.measure(button).unwrap();
    let page = point(
        b.page.x + b.frame.size.width * 0.5,
        b.page.y + b.frame.size.height * 0.5,
    );
    assert_eq!(hit(&mut harness, page).0, button);

    harness.reopen();
    let scrim = harness.frame_regions[SCRIM_ID];
    let card = harness.frame_regions[CARD_ID];
    let mask_box = harness.core.measure(scrim).unwrap();
    let card_box = harness.core.measure(card).unwrap();
    assert_eq!(mask_box.page, Point::new(px(0.0), px(0.0)));
    assert_eq!(mask_box.frame.size, Size::new(px(800.0), px(640.0)));
    assert_eq!(card_box.page.y.0, 44.0);
    assert_eq!(card_box.frame.size.width.0, 540.0);
    harness.focus_request = None;
    assert!(
        Bounds {
            origin: mask_box.page,
            size: mask_box.frame.size
        }
        .contains(&page)
    );
    assert!(
        !Bounds {
            origin: card_box.page,
            size: card_box.frame.size
        }
        .contains(&page)
    );
    let (node, payload) = hit(&mut harness, page);
    assert_eq!(node, scrim);
    assert!(
        harness
            .core
            .component_event(node, EventKind::Press, &payload)
    );
    harness.settle();
    assert_eq!(harness.focus_request, Some(editor));
    assert!(harness.state().panel.is_empty());
    assert!(harness.input.is_none());
    assert!(!harness.frame_regions.contains_key(SCRIM_ID));
    assert!(!harness.frame_regions.contains_key(CARD_ID));

    assert_eq!(harness.state().current_path, origin.current_path);
    assert_eq!(harness.state().split, origin.split);
    rich_origin::checked(&mut harness, move |s| {
        assert_eq!(
            s.current().unwrap().source.snapshot().unwrap().selections,
            selection
        );
    });
    assert_eq!(hit(&mut harness, page).0, button);

    for legacy in ["files", "commands"] {
        harness.with_shell(move |shell| shell.panel.set(legacy.into()));
        assert!(!harness.frame_regions.contains_key(SCRIM_ID));
        assert!(!harness.frame_regions.contains_key(CARD_ID));
    }
}

#[test]
fn spotlight_selected_file_path_uses_the_secondary_ink_on_glass() {
    use nsh_core::{Color, platform::Appearance};
    for (appearance, transparency, mica, expected) in [
        (Appearance::Light, true, true, Color(0x52596bff)),
        (Appearance::Light, true, false, Color(0x4c5364ff)),
        (Appearance::Light, false, false, Color(0x52596bff)),
        (Appearance::Dark, true, true, Color(0xa4aebfff)),
        (Appearance::Dark, true, false, Color(0xa4aebfff)),
    ] {
        CARD_VISUALS.with(|fixture| fixture.set(Some((transparency, mica, None))));
        PAIR.with(|paired| paired.set(true));
        let mut h = Harness::new();
        h.core.set_appearance(appearance);
        h.settle();
        h.query("east");
        assert!(h.press("tab").consumed());
        assert_eq!(h.state().scope, QuickScope::Files);
        assert_eq!(h.results.map(|(_, count)| count), Some(1));
        let active = h.active_descendants[&h.input.unwrap()];
        let paths: Vec<_> = h
            .texts
            .iter()
            .filter_map(|(&id, text)| {
                (Path::new(text) == Path::new("C:/texzi-test/east")
                    && h.is_exposed_within(id, active))
                .then(|| h.text_inks[&id])
            })
            .collect();
        assert_eq!(paths, [Some(expected)]);
    }
}

#[test]
fn spotlight_high_contrast_paths_follow_the_highlighted_file() {
    use nsh_core::Color;
    let system = [0x193553, 0xeff1ec, 0xff9359, 0x17110d];
    CARD_VISUALS.with(|fixture| fixture.set(Some((true, true, Some(system)))));
    PAIR.with(|paired| paired.set(true));
    let mut h = Harness::new();
    h.query("同名");
    assert!(h.press("tab").consumed());
    assert_eq!(h.results.map(|(_, count)| count), Some(2));
    let selected = |h: &Harness| {
        let active = h.active_descendants[&h.input.unwrap()];
        let list = h.list.unwrap();
        let mut selected = Vec::new();
        let mut idle = Vec::new();
        for (&id, text) in &h.texts {
            if !h.is_exposed_within(id, list)
                || !["east", "west"]
                    .iter()
                    .any(|dir| Path::new(text) == Path::new("C:/texzi-test").join(dir))
            {
                continue;
            }
            if h.is_exposed_within(id, active) {
                assert_eq!(h.text_inks[&id], Some(Color(0x17110dff)));
                selected.push(text.clone());
            } else {
                assert_eq!(h.text_inks[&id], Some(Color(0xeff1ecff)));
                idle.push(text.clone());
            }
        }
        assert_eq!((selected.len(), idle.len()), (1, 1));
        selected.pop().unwrap()
    };
    let first = selected(&h);
    assert!(h.press("down").consumed());
    assert_ne!(selected(&h), first);
}

#[test]
fn spotlight_selection_bar_is_carried_by_the_highlighted_result() {
    let mut h = Harness::new();
    let carried = |h: &Harness| {
        let active = h.active_descendants[&h.input.unwrap()];
        let bar = h.frame_regions["texzi.spotlight.selection"];
        assert!(h.is_exposed_within(bar, active), "{bar} in {active}");
        active
    };
    let first = carried(&h);
    assert!(h.press("down").consumed());
    let second = carried(&h);
    assert_ne!(first, second);
    assert!(h.press("up").consumed());
    assert_eq!(carried(&h), first);
    // A new list places the bar with its first result.
    h.query("save");
    carried(&h);
    assert!(h.press("tab").consumed());
    assert!(h.press("tab").consumed());
    assert!(h.press("tab").consumed());
    carried(&h);
}

#[test]
fn spotlight_heading_commands_draw_their_icon_in_the_ink_of_the_level() {
    let mut h = Harness::new();
    h.query("级标题");
    let tokens = crate::origami::initial_tokens();
    for (name, level) in ["一", "二", "三", "四", "五", "六"].into_iter().zip(1..) {
        let label = format!("设为{name}级标题 · 此命令只适用于所见即所得正文，请先切换模式");
        let (row, _) = h.option_row(&label, true);
        let icons: Vec<_> = h
            .drawings
            .iter()
            .filter(|&(&id, _)| h.is_exposed_within(id, row))
            .map(|(_, drawing)| drawing)
            .collect();
        let ink = tokens.color(&format!("outline-h{level}")).unwrap().light;
        let ink = format!("{:?}", nsh_core::Color::from(ink));
        assert_eq!(icons.len(), 1, "H{level}");
        assert!(icons[0].contains(&ink), "H{level} {ink}: {}", icons[0]);
    }
}

#[test]
fn spotlight_material_tracks_native_backdrop_and_transparency_preferences() {
    use super::spotlight::{CARD_ID, SCRIM_ID};
    use nsh_core::{Filter, platform::Appearance};

    for (transparency, mica, dark, mask_alpha, paper_alpha) in [
        (true, true, false, 112, 219),
        (true, true, true, 122, 224),
        (true, false, false, 51, 219),
        (false, true, false, 51, 255),
    ] {
        CARD_VISUALS.with(|fixture| fixture.set(Some((transparency, mica, None))));
        let mut harness = Harness::new();
        harness.core.set_appearance(if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        });
        harness.settle();
        let mask = &harness.styles[&harness.frame_regions[SCRIM_ID]];
        let card = &harness.styles[&harness.frame_regions[CARD_ID]];
        for (style, alpha) in [(mask, mask_alpha), (card, paper_alpha)] {
            assert!(((style.background_color.0 & 0xff) as i32 - alpha).abs() <= 1);
        }
        assert_eq!(card.border_radius.0, 13.0);
        assert_eq!(
            card.borders.widths.top.0,
            if transparency { 1.0 } else { 1.5 }
        );
        let mask_filters = mask
            .effects
            .as_ref()
            .map_or(&[][..], |effects| effects.backdrop_filters.as_slice());
        let card_filters = card
            .effects
            .as_ref()
            .map_or(&[][..], |effects| effects.backdrop_filters.as_slice());
        if transparency && mica {
            assert_eq!(
                mask_filters,
                &[Filter::Blur(px(1.2)), Filter::Saturate(1.06)]
            );
            assert_eq!(card_filters, &[Filter::Blur(px(14.0))]);
        } else {
            assert!(mask_filters.is_empty());
            assert!(card_filters.is_empty());
        }
    }
}

#[test]
fn spotlight_cycles_both_ways_and_keeps_the_query_and_ime_target() {
    let mut harness = Harness::new();
    let input = harness.input;
    harness.query(QUERY);
    assert_eq!(harness.state().scope, QuickScope::All);
    for (key, expected) in [
        ("tab", QuickScope::Files),
        ("tab", QuickScope::History),
        ("tab", QuickScope::Commands),
        ("tab", QuickScope::All),
        ("shift+tab", QuickScope::Commands),
        ("shift+tab", QuickScope::History),
        ("shift+tab", QuickScope::Files),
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
    assert_eq!(harness.state().scope, QuickScope::Files);
    assert!(harness.press("escape").consumed());
    assert!(harness.state().panel.is_empty());
    assert_eq!(harness.state().current.as_deref(), Some(FIRST));
    assert!(!harness.press("tab").consumed());
}

#[test]
fn spotlight_immediate_reopen_owns_a_new_query_input() {
    let mut h = Harness::new();
    let old = h.input.unwrap();
    h.query("old-query");
    assert!(h.press("escape").consumed());
    assert!(h.input.is_none());
    h.reopen();
    assert_ne!(h.input.unwrap(), old);
    h.query("appearance.palette");
    assert_eq!(h.state().query, "appearance.palette");
    assert_eq!(h.state().panel, "spotlight");
}

#[test]
fn spotlight_horizontal_navigation_preserves_parent_and_primary_action() {
    let mut h = Harness::new();
    h.query("appearance.palette");
    assert!(!h.press("right").consumed());
    assert!(!h.press("shift+right").consumed());
    assert!(h.press("down").consumed());
    h.composition(true);
    assert!(!h.press("right").consumed());
    h.composition(false);
    for back in ["left", "escape"] {
        assert!(h.press("right").consumed());
        assert!(h.frame_regions.contains_key("texzi.spotlight.branch"));
        assert!(h.press("down").consumed());
        assert!(h.press(back).consumed());
        assert!(!h.frame_regions.contains_key("texzi.spotlight.branch"));
        assert_eq!(h.state().query, "appearance.palette");
        assert_eq!(h.state().panel, "spotlight");
    }
    assert!(h.press("enter").consumed());
    assert!(h.state().settings);
}

#[test]
fn spotlight_horizontal_setting_uses_numeric_option_and_boolean_without_retargeting_enter() {
    use crate::settings::{FONT_SIZE, LINE_NUMBERS, TAB_DISPLAY_WIDTH};
    let mut h = Harness::new();
    let input = h.input.expect("mounted command field");
    h.query(FONT_SIZE);
    assert!(h.press("down").consumed());
    assert!(!h.press("right").consumed());

    h.with_shell(|s| {
        assert!(s.settings.apply(LINE_NUMBERS, None, Some(false.into())));
        assert!(s.settings.apply(TAB_DISPLAY_WIDTH, None, Some(2.into())));
    });
    assert_eq!(h.input, Some(input), "settings replaced the focused field");
    h.query(LINE_NUMBERS);
    assert!(h.press("down").consumed());
    for expected in [true, false] {
        assert!(h.press("right").consumed());
        h.with_shell(move |s| assert_eq!(s.settings.effective(LINE_NUMBERS, None).0, expected));
        assert_eq!(h.input, Some(input), "inline toggle replaced the field");
        assert_eq!(h.state().query, LINE_NUMBERS);
        assert!(!h.frame_regions.contains_key("texzi.spotlight.branch"));
    }

    h.query(TAB_DISPLAY_WIDTH);
    assert!(h.press("down").consumed());
    assert!(h.press("right").consumed());
    assert!(h.frame_regions.contains_key("texzi.spotlight.branch"));
    assert!(h.press("down").consumed());
    assert!(h.press("enter").consumed());
    assert!(h.state().panel.is_empty());
    h.with_shell(|s| assert_eq!(s.settings.effective(TAB_DISPLAY_WIDTH, None).0, 4));
}

#[test]
fn spotlight_horizontal_child_preserves_scrolled_active_result_and_input() {
    let mut h = Harness::new_at(Size::new(px(335.), px(240.)));
    h.query("appearance.");
    let input = h.input.unwrap();
    let list = h.list.unwrap();
    let row = (0..12)
        .find_map(|_| {
            assert!(h.press("down").consumed());
            let active = *h.active_descendants.get(&input)?;
            let label = h.options.get(&active)?;
            (label.ends_with("appearance.iconEdition")
                && h.list_scroll.is_some_and(|offset| offset.y.0 > 0.))
            .then_some(active)
        })
        .expect("scrolled icon edition result");
    let offset = h.list_scroll.unwrap();
    let y = h.core.measure(row).unwrap().page.y;
    for key in ["left", "escape"] {
        assert!(h.press("right").consumed());
        assert!(h.frame_regions.contains_key("texzi.spotlight.branch"));
        h.query("delayed edit");
        assert_eq!(h.state().query, "appearance.");
        assert!(h.press("down").consumed());
        assert!(h.press(key).consumed());
        assert_eq!(h.input, Some(input));
        assert_eq!(h.list, Some(list));
        assert_eq!(h.active_descendants.get(&input), Some(&row));
        assert_eq!(h.list_scroll, Some(offset));
        assert_eq!(h.core.measure(row).unwrap().page.y, y);
        assert_eq!(h.focus_request, Some(input));
    }
}

#[test]
fn spotlight_horizontal_toggle_ignores_repeat_and_keeps_query() {
    let mut h = Harness::new();
    let id = crate::native_menu::TYPEWRITER_COMMAND;
    h.query(id);
    assert!(h.press("down").consumed());
    for expected in [true, false] {
        assert!(h.press("right").consumed());
        assert!(
            h.keys
                .as_ref()
                .unwrap()
                .find(Keystroke::parse_with("right", false).unwrap(), true, true)
                .fired()
                .is_none()
        );
        rich_origin::checked(&mut h, move |s| {
            assert_eq!(
                s.writing_mode_active(super::writing_modes::Mode::Typewriter),
                expected
            )
        });
        assert_eq!(h.state().query, id);
        assert_eq!(h.state().panel, "spotlight");
    }
}

#[test]
fn spotlight_applies_arrow_and_enter_to_real_scoped_results() {
    let mut harness = Harness::new();
    assert_eq!(harness.state().current.as_deref(), Some(FIRST));
    harness.query(QUERY);
    assert!(harness.press("tab").consumed()); // Files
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
    assert!(harness.press("shift+tab").consumed());
    assert!(harness.press("enter").consumed());
    assert_eq!(harness.state().split, Some(false));
    assert!(harness.state().panel.is_empty());

    harness.reopen();
    harness.query("appearance.theme");
    assert!(harness.press("shift+tab").consumed());
    assert!(harness.press("enter").consumed());
    assert!(harness.state().settings);
}

#[test]
fn former_command_and_file_entries_reuse_spotlight_with_no_recursive_result() {
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    harness.run("texzi.commandPalette.open");
    assert_eq!(
        (harness.state().panel.as_str(), harness.state().scope),
        ("spotlight", QuickScope::Commands)
    );
    harness.focus_query();
    let input = harness.input;
    for command in ["texzi.commandPalette.open", "texzi.navigation.quickOpen"] {
        harness.query(command);
        assert_eq!(harness.results.map(|(_, count)| count), Some(0));
    }
    harness.run("texzi.commandPalette.open");
    assert_eq!(harness.input, input);
    assert_eq!(harness.state().query, "texzi.navigation.quickOpen");

    harness.run("texzi.navigation.quickOpen");
    assert_eq!(
        (harness.state().panel.as_str(), harness.state().scope),
        ("spotlight", QuickScope::Files)
    );
    harness.focus_query();
    harness.query(QUERY);
    assert_eq!(harness.results.map(|(_, count)| count), Some(2));
    let input = harness.input;
    harness.run("texzi.navigation.quickOpen");
    assert_eq!(harness.input, input);
    assert_eq!(harness.state().query, QUERY);
    assert!(harness.press("escape").consumed());
    assert!(harness.press("mod+k").consumed());
    assert_eq!(
        (harness.state().panel.as_str(), harness.state().scope),
        ("spotlight", QuickScope::All)
    );
}

#[test]
fn spotlight_keeps_all_scope_buttons_in_a_240_dip_client() {
    let mut harness = Harness::new();
    harness.core.set_viewport(Size::new(px(335.0), px(240.0)));
    harness.settle();
    assert_eq!(harness.scope_buttons.len(), 4);
    let input = harness.core.measure(harness.input.unwrap()).unwrap();
    for key in ["全部", "文件", "历史", "命令"] {
        let id = harness.scope_buttons[&format!("搜索范围：{key}")];
        let rect = harness.core.measure(id).unwrap();
        assert!(rect.page.y.0 >= input.page.y.0 + input.frame.size.height.0);
        assert!(
            rect.page.y.0 + rect.frame.size.height.0 <= 240.0,
            "{key} overlaps the client edge"
        );
    }
}

fn center_y(node: &Measurement) -> f32 {
    node.page.y.0 + node.frame.size.height.0 * 0.5
}

fn right(node: &Measurement) -> f32 {
    node.page.x.0 + node.frame.size.width.0
}

#[test]
fn spotlight_all_discovers_only_after_a_committed_local_miss() {
    let mut harness = Harness::new_at(Size::new(px(960.0), px(640.0)));
    let shell = harness.shell.clone().unwrap();
    let job = || shell.quick_cancel.borrow().clone();
    let root = std::env::temp_dir().join(format!("texzi-spotlight-missing-{}", std::process::id()));
    let scope = root.clone();
    harness.with_shell(move |shell| shell.root.set(Some(scope.clone())));
    assert!(job().is_none());
    for query in ["   ", "打字机模式", "appearance.theme", QUERY] {
        harness.query(query);
        assert!(job().is_none(), "{query}");
    }
    assert_eq!(harness.results.map(|(_, count)| count), Some(2));
    harness.with_shell(move |shell| {
        let name = "scope-key-fixture-c.txt";
        shell.quick_files.set(vec![crate::quick_open::Candidate {
            path: root.join(name),
            display: name.into(),
        }]);
    });
    assert_eq!(harness.results.map(|(_, count)| count), Some(3));
    assert!(job().is_none());
    harness.focus_query();
    harness.composition(true);
    harness.query("cold-file-no-match");
    assert!(job().is_none());
    harness.composition(false);
    harness.query("cold-file-no-match");
    let first = job().expect("an All miss must request disk results");
    harness.query("cold-file-no-match-continued");
    assert!(Arc::ptr_eq(&first, &job().unwrap()));
    harness.query(QUERY);
    assert!(first.load(std::sync::atomic::Ordering::Relaxed));
    assert!(job().is_none());
    harness.query("different-cold-file-no-match");
    let second = job().expect("local hits must not suppress future discovery");
    assert!(!Arc::ptr_eq(&first, &second));
    harness.query(">missing-command");
    assert_eq!(harness.state().scope, QuickScope::Commands);
    assert!(second.load(std::sync::atomic::Ordering::Relaxed));
    assert!(job().is_none());
}

#[test]
fn spotlight_shows_the_current_scan_limit_only_with_file_results() {
    use crate::quick_open::{ScanLimits, ScanReport};
    use std::sync::atomic::AtomicBool;

    const LIMITED: &str = "部分结果未列出";
    let mut harness = Harness::new_at(Size::new(px(335.0), px(240.0)));
    let has_limit = |harness: &Harness| {
        let (count, _) = harness.results.expect("result count in the footer");
        let footer = harness.parents[&count];
        harness.texts.iter().any(|(&id, label)| {
            label == LIMITED
                && harness.is_exposed_within(id, footer)
                && harness.core.measure(id).is_some()
        })
    };
    assert!(!has_limit(&harness));

    let root = std::env::temp_dir().join(format!("texzi-spotlight-limit-{}", std::process::id()));
    let scope = root.clone();
    harness.with_shell(move |shell| shell.root.set(Some(scope)));
    let first = Arc::new(AtomicBool::new(false));
    let scan = first.clone();
    let scope = root.clone();
    harness.with_shell(move |shell| {
        shell.quick_cancel.replace(Some(scan.clone()));
        shell.finish_quick_scan(
            scope,
            &scan,
            ScanLimits::default(),
            Ok(ScanReport {
                limited: true,
                ..Default::default()
            }),
        );
    });
    assert!(has_limit(&harness));
    let (count, _) = harness.results.unwrap();
    let footer = harness.parents[&count];
    let count = harness.core.measure(count).unwrap();
    let footer_box = harness.core.measure(footer).unwrap();
    let warning = harness.result_text(footer, LIMITED);
    assert!(right(&count) <= warning.page.x.0 && right(&warning) <= right(&footer_box));
    assert!(warning.page.y.0 >= footer_box.page.y.0);
    assert!(warning.page.y.0 + warning.frame.size.height.0 <= 240.0);

    harness.query(QUERY);
    assert!(
        has_limit(&harness),
        "typing only filters the same incomplete index"
    );
    for (scope, label, visible) in [
        (QuickScope::Files, "文件", true),
        (QuickScope::History, "历史", false),
        (QuickScope::Commands, "命令", false),
        (QuickScope::All, "全部", true),
    ] {
        let id = harness.scope_buttons[&format!("搜索范围：{label}")];
        assert!(
            harness
                .core
                .component_event(id, EventKind::Press, &EventPayload::None)
        );
        harness.settle();
        assert_eq!(harness.state().scope, scope);
        assert_eq!(has_limit(&harness), visible, "{scope:?}");
    }
    for expected in [true, false] {
        if !expected {
            harness.with_shell(|shell| {
                shell.limited_scan.borrow_mut().as_mut().unwrap().1 -=
                    std::time::Duration::from_secs(60);
            });
            harness.reopen();
        }
        assert!(harness.press("escape").consumed());
        harness.reopen();
        assert!(has_limit(&harness));
        harness.with_shell(|shell| assert!(shell.quick_cancel.borrow().is_none()));
        harness.query(">打字机模式");
        assert!(harness.press("enter").consumed());
        harness.with_shell(move |shell| {
            assert_eq!(
                shell.writing_mode_active(super::writing_modes::Mode::Typewriter),
                expected
            )
        });
    }
    harness.reopen();
    let scope = root.clone();
    harness.with_shell(move |shell| {
        // No watcher could be established for this synthetic missing root.
        // Command-only entries above must not rescan it. Explicit Files after
        // the fallback interval must invalidate even a capped snapshot.
        assert!(
            !shell
                .discovery_watch
                .borrow()
                .as_ref()
                .is_some_and(super::directory_watch::Watch::active)
        );
        shell.resume_quick(Some(scope.clone()));
        assert!(shell.quick_cancel.borrow().is_some());
        assert!(shell.limited_scan.borrow().is_none());
        shell.finish_quick_scan(
            scope,
            &first,
            ScanLimits::default(),
            Ok(ScanReport {
                limited: true,
                ..Default::default()
            }),
        );
        assert!(
            shell.quick_scanning.get_untracked(),
            "the replaced scan cannot complete the new job"
        );
    });
    assert!(
        !has_limit(&harness),
        "restarting the same folder clears the old limit"
    );
    harness.with_shell(move |shell| {
        let scan = shell.quick_cancel.borrow().as_ref().unwrap().clone();
        shell.finish_quick_scan(
            root,
            &scan,
            ScanLimits::default(),
            Ok(ScanReport::default()),
        );
    });
    assert!(
        !has_limit(&harness),
        "complete scans leave only the usual footer"
    );
}

#[test]
fn spotlight_aligns_command_titles_keycaps_and_its_two_footer_items_in_both_layouts() {
    for layout in ["modern", "bookshelf"] {
        let mut harness = Harness::new_at(Size::new(px(960.0), px(640.0)));
        assert!(harness.press("escape").consumed());
        harness.with_shell(move |shell| {
            assert!(shell.settings.apply(
                crate::settings::WORKBENCH_LAYOUT,
                None,
                Some(layout.into())
            ));
            shell.quick_notice.set("扫描结束 · 3 个候选".into());
        });
        harness.reopen();
        harness.with_shell(|shell| shell.quick_notice.set("扫描结束 · 3 个候选".into()));
        harness.query(">texzi.file.save");
        harness.assert_two_item_footer(3);

        let mut columns = Vec::new();
        for (label, key) in [("保存", "Ctrl+S"), ("另存为", "Ctrl+Shift+S")] {
            let (id, row) = harness.option_row(label, false);
            let title = harness.result_text(id, label);
            let keycap = harness.result_text(id, key);
            assert_eq!(row.frame.size.height.0, 38.0);
            assert!(
                (center_y(&row) - center_y(&title)).abs() <= 1.0,
                "{layout} {label}: title {title:?}, row {row:?}"
            );
            assert!(
                (center_y(&row) - center_y(&keycap)).abs() <= 1.0,
                "{layout} {key}: keycap {keycap:?}, row {row:?}"
            );
            columns.push((title.page.x.0, right(&keycap)));
        }
        assert!(
            (columns[0].0 - columns[1].0).abs() <= 1.0,
            "{layout} title column"
        );
        assert!(
            (columns[0].1 - columns[1].1).abs() <= 1.0,
            "{layout} keycap column"
        );
        harness.query("texzi.find.replaceOpen");
        harness.assert_two_item_footer(0);
        assert!(
            harness
                .texts
                .iter()
                .any(|(&id, value)| value == "没有匹配结果" && harness.core.measure(id).is_some())
        );
        harness.query("texzi.find.open");
        harness.assert_two_item_footer(2);
        let (id, row) = harness.option_row("查找", false);
        let find = harness.result_text(id, "查找");
        let shortcut = harness.result_text(id, "Ctrl+F");
        assert!(shortcut.frame.size.width.0 > 0.0);
        assert!((center_y(&row) - center_y(&shortcut)).abs() <= 1.0);
        let label = "将搜索结果打开为文档";
        let (results_id, results_row) = harness.option_row(label, false);
        let title = harness.result_text(results_id, label);
        assert_ne!(id, results_id);
        assert!((title.page.x.0 - find.page.x.0).abs() <= 1.0);
        assert!((center_y(&results_row) - center_y(&title)).abs() <= 1.0);
        assert!(!harness.texts.iter().any(|(&node, value)| {
            value == "Ctrl+F" && harness.is_exposed_within(node, results_id)
        }));

        harness.query("texzi.find.openResultsAsDocument");
        harness.assert_two_item_footer(1);
        harness.option_row(label, false);
    }
}

fn assert_short_filtered_save(queries: &[&str], scroll_before_query: bool) {
    let mut harness = Harness::new_at(Size::new(px(335.0), px(240.0)));
    let list = harness.list.expect("Spotlight list");
    let initial_viewport = harness.core.measure(list).unwrap();
    assert_eq!(
        harness.list_layout.map(|rect| rect.size),
        Some(initial_viewport.frame.size),
        "the real Listbox reported its client geometry to Command"
    );
    let (_, first) = harness.option_row("新建文本", false);
    let bottom = |m: &nsh_core::Measurement| m.page.y.0 + m.frame.size.height.0;
    assert!(
        first.page.y.0 >= initial_viewport.page.y.0 - 0.5
            && bottom(&first) <= bottom(&initial_viewport) + 0.5,
        "opened at 335×240: first row {first:?}, result viewport {initial_viewport:?}, layout {:?}, scroll {:?}",
        harness.list_layout,
        harness.list_scroll
    );
    harness.with_shell(|shell| shell.quick_notice.set("扫描结束 · 1 个候选".into()));
    let field = harness.input;
    let previous_list = harness.list.expect("Spotlight list before the query");
    assert_eq!(harness.state().scope, QuickScope::All);
    if scroll_before_query {
        harness.report_scroll(previous_list, Point::new(px(0.0), px(80.0)));
        harness.settle();
    }

    for query in queries {
        harness.query(query);
    }
    assert_eq!(harness.input, field);
    assert_eq!(harness.state().scope, QuickScope::Commands);
    assert_eq!(harness.state().query, "texzi.file.save");
    harness.assert_two_item_footer(3);
    let list = harness.list.expect("Spotlight list for the command scope");
    assert_ne!(list, previous_list, "the old result viewport is discarded");
    assert!(harness.core.measure(previous_list).is_none());
    let viewport = harness.core.measure(list).expect("current list bounds");
    assert!(viewport.frame.size.height.0 >= 38.0);
    let (save_id, row) = harness.option_row("保存", false);
    let visible = |m: &nsh_core::Measurement| {
        m.page.y.0 >= viewport.page.y.0 - 0.5 && bottom(m) <= bottom(&viewport) + 0.5
    };
    assert_eq!(row.frame.size.height.0, 38.0);
    assert!(
        visible(&row),
        "filtered Save row {row:?}, result viewport {viewport:?}, scroll {:?}",
        harness.list_scroll
    );
    let keycap = harness.result_text(save_id, "Ctrl+S");
    assert!(
        keycap.page.x.0 >= row.page.x.0
            && right(&keycap) <= right(&row)
            && keycap.page.y.0 >= row.page.y.0
            && bottom(&keycap) <= bottom(&row),
        "the Ctrl+S label sits inside the visible result"
    );

    harness.focus_query();
    let offset = harness.list_scroll.expect("first result scroll").y.0;
    harness.report_scroll(list, Point::new(px(0.0), px(offset + 28.0)));
    harness.settle();
    harness.query(">texzi.file.save");
    assert_eq!(
        harness.list,
        Some(list),
        "the same scope and query keep the scroller"
    );
    let (_, manually_scrolled) = harness.option_row("保存", true);
    assert!(
        manually_scrolled.page.y.0 < viewport.page.y.0 - 0.5,
        "same query unexpectedly moved {manually_scrolled:?} within {viewport:?}"
    );
    assert!(harness.press("down").consumed());
    assert!(harness.press("up").consumed());
    let (_, by_keyboard) = harness.option_row("保存", false);
    assert!(
        visible(&by_keyboard),
        "keyboard-revealed Save row {by_keyboard:?}, result viewport {viewport:?}, scroll {:?}",
        harness.list_scroll
    );
}

#[test]
fn spotlight_short_pasted_save_keeps_the_first_row_and_shortcut_visible() {
    assert_short_filtered_save(&[">texzi.file.save"], false);
}

#[test]
fn spotlight_short_filtered_save_keeps_the_first_row_and_shortcut_visible() {
    assert_short_filtered_save(&[">", ">texzi.file.", ">texzi.file.save"], true);
}

#[test]
fn spotlight_horizontal_file_branch_retains_query_and_opens_the_exact_peer() {
    PAIR.with(|paired| paired.set(true));
    let mut h = Harness::new();
    h.query("east");
    assert!(h.press("tab").consumed());
    assert!(h.press("down").consumed());
    assert!(h.press("right").consumed());
    assert!(h.frame_regions.contains_key("texzi.spotlight.branch"));
    assert!(h.press("escape").consumed());
    assert_eq!(h.state().query, "east");
    assert_eq!(h.state().scope, QuickScope::Files);
    assert_eq!(
        h.state().current_path.as_deref(),
        Some(Path::new("C:/texzi-test/west/同名.md"))
    );
    assert!(h.press("right").consumed());
    assert!(h.press("enter").consumed());
    assert!(h.state().panel.is_empty());
    assert!(h.state().pair.unwrap().second_active);
    assert_eq!(
        h.state().current_path.as_deref(),
        Some(Path::new("C:/texzi-test/east/同名.md"))
    );
}

#[test]
fn spotlight_file_result_focuses_second_same_named_tab_without_dismantling_pair() {
    PAIR.with(|paired| paired.set(true));
    let mut harness = Harness::new();
    let pair = harness.state().pair.unwrap();
    assert_eq!(
        harness.state().current_path.as_deref(),
        Some(Path::new("C:/texzi-test/west/同名.md"))
    );
    harness.query("east");
    assert!(harness.press("tab").consumed());
    assert_eq!(harness.state().scope, QuickScope::Files);
    assert_eq!(harness.results.map(|(_, count)| count), Some(1));
    let row = harness.active_descendants[&harness.input.unwrap()];
    assert!(
        harness.texts.iter().any(|(&id, value)| {
            value == "同名.md  east" && harness.is_exposed_within(id, row)
        })
    );
    assert!(harness.press("down").consumed());
    assert!(harness.press("enter").consumed());
    let after = harness.state();
    assert!(after.panel.is_empty());
    assert_eq!(
        after.current_path.as_deref(),
        Some(Path::new("C:/texzi-test/east/同名.md"))
    );
    let after_pair = after.pair.unwrap();
    assert_eq!(
        (
            after_pair.primary,
            after_pair.secondary,
            after_pair.suspended
        ),
        (pair.primary, pair.secondary, false)
    );
    assert!(after_pair.second_active);
}

#[test]
fn ui_language_switches_in_place_with_native_menus_and_accessible_labels() {
    use nsh_base::editor::{ExternalDocument, ExternalSelections};
    let mut h = Harness::new_at(Size::new(px(1100.0), px(720.0)));
    assert!(h.press("escape").consumed());
    assert_eq!(h.state().current.as_deref(), Some(FIRST));
    let original = ExternalSelections {
        ranges: vec![(6, 2)],
        primary: 0,
    };
    let selection = original.clone();
    rich_origin::checked(&mut h, move |shell| {
        let doc = shell.current().unwrap();
        let snap = doc.source.snapshot().unwrap();
        doc.source
            .select(snap.revision, snap.view_epoch, selection)
            .unwrap();
    });
    h.run("texzi.settings.open");
    let general = h
        .control_labels
        .iter()
        .find_map(|(&id, label)| (label == "常用").then_some(id))
        .expect("General category");
    assert!(
        h.core
            .component_event(general, EventKind::Press, &EventPayload::None)
    );
    h.settle();
    for (button, heading, group, menu, name) in [
        (
            "English",
            "Interface Language",
            "General",
            "&File",
            "New Text File",
        ),
        ("简体中文", "界面语言", "常用", "文件(&F)", "新建文本"),
    ] {
        let target = h
            .control_labels
            .iter()
            .find_map(|(&id, label)| (label == button).then_some(id))
            .unwrap_or_else(|| panic!("missing {button}: {:?}", h.control_labels.values()));
        assert!(
            h.core
                .component_event(target, EventKind::Press, &EventPayload::None)
        );
        h.settle();
        assert!(
            h.texts.values().any(|s| s == heading),
            "missing {heading}: {:?}",
            h.texts.values()
        );
        assert!(h.control_labels.values().any(|s| s == group));
        assert!(h.installed_menu.as_ref().unwrap().iter().any(|entry| matches!(entry,
            MenuItem::Submenu { label,items,.. } if label == menu && items.iter().any(|entry| matches!(entry,MenuItem::Action(a) if a.label.starts_with(name))))));
        assert!(h.state().settings);
        let selection = original.clone();
        rich_origin::checked(&mut h, move |shell| {
            let doc = shell.selected_document().unwrap();
            assert_eq!(doc.name(), FIRST);
            assert_eq!(doc.source.snapshot().unwrap().selections, selection);
            assert!(!doc.source.is_dirty().unwrap());
            assert!(!doc.gate.rich_mode.get());
        });
    }
}
