use super::*;
use crate::app_shell::reading_column_tests::inspect;
use nsh_core::{
    ApproxTextEngine, Command, Core, MountItem, NodeId, PayloadValue, PressEvent, ROOT_ID,
    Transform,
    desktop::{DesktopCommand, MenuItem, Shortcut, WindowState},
    element::{Environment, JsEvent, Root},
    keymap::{Keymap, Keystroke},
    platform::Os,
    time::{Clock, Instant, now},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

const TOGGLE: &str = "texzi.view.toggleZen";
const EXIT: &str = "texzi.view.exitZen";
const FOLDER_SEARCH: &str = "texzi.find.inFolder";
const FOLDER_QUERY: &str = "enough words";
const CLEAR_FOLDER_QUERY: &str = "清空搜索文字";
const OUTLINE_SURFACE: &str = "texzi.editor.accessory.surface";

thread_local! {
    static ZEN_TEST_SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    static ZEN_SHORT_SOURCE: Cell<bool> = const { Cell::new(false) };
    static ZEN_WRAPPED_BLOCKS: Cell<Option<usize>> = const { Cell::new(None) };
}

#[component]
fn ZenClockWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let zen = shell.zen;
    ZEN_TEST_SHELL.with(|slot| slot.replace(Some(shell.clone())));
    view()
        .element_ref(&shell.draft_dialog_host)
        .child(animate_chrome(view(), &shell, Chrome::Title))
        .child(animate_chrome(view(), &shell, Chrome::Activity))
        .child(animate_chrome(view(), &shell, Chrome::Sidebar))
        .child(animate_chrome(view(), &shell, Chrome::Status))
        .child(animate_chrome(view(), &shell, Chrome::Prose))
        .child(when(move || zen.get(), move || exit_pill(shell.clone())))
}

#[component]
fn ZenLayoutWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let source = if let Some(blocks) = ZEN_WRAPPED_BLOCKS.take() {
        (0..blocks)
            .map(|index| {
                format!(
                    "Paragraph {index:03}. {}",
                    "This line wraps at the reading width using ordinary words and spaces. "
                        .repeat(3)
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    } else if ZEN_SHORT_SOURCE.replace(false) {
        "Short writing line.\n".repeat(100)
    } else {
        "A line with enough words for the split reading column to wrap.\n\n".repeat(36)
    };
    let left = shell.add_with_mode(
        NativeView::fixture(&source),
        Some("left.md".into()),
        Some(true),
    );
    let right = shell.add_with_mode(
        NativeView::fixture(&source),
        Some("right.md".into()),
        Some(true),
    );
    shell.activate_primary(left.id);
    let second = shell.secondary_document_view(&right).unwrap();
    second.gate.to_rich();
    shell.split.set(Some(second));
    shell
        .shelf_pair
        .set(Some(split_tabs::ShelfPair::new(left.id, right.id, false)));
    ZEN_TEST_SHELL.with(|slot| slot.replace(Some(shell.clone())));
    render_shell(shell)
}

#[derive(Debug)]
struct Sample {
    time: Duration,
    zen: bool,
    motion: Option<f32>,
    busy: bool,
    fractions: [f32; 6],
}

struct Workbench {
    core: Core<ApproxTextEngine>,
    shell: Rc<Shell>,
    clock: Clock,
    start: Instant,
    frame: u64,
    native: Arc<Mutex<Vec<(bool, Duration)>>>,
    focus: Vec<NodeId>,
    autofocus: Vec<NodeId>,
    capsule: Option<NodeId>,
    folder_clear: Option<NodeId>,
    view_paint: HashMap<NodeId, (f32, bool)>,
    keys: Option<Arc<Keymap>>,
    f11_action: Option<u32>,
    outline_surfaces: HashSet<NodeId>,
    handoff_widths: Option<(f32, f32)>,
    hold_native_task: bool,
    column_layout: ColumnLayout,
    acknowledge_scroll: bool,
}

#[derive(Default)]
struct ColumnLayout {
    columns: HashSet<NodeId>,
    editor_chrome: HashMap<NodeId, &'static str>,
    parents: HashMap<NodeId, NodeId>,
    transforms: HashMap<NodeId, Transform>,
    scroll_contents: HashMap<NodeId, Size<Points>>,
}

impl ColumnLayout {
    fn observe(&mut self, item: &MountItem) {
        match item {
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("texzi.editor.reading-column") =>
            {
                self.columns.insert(*id);
            }
            MountItem::ViewProps { id, props } => {
                for name in [
                    workbench_chrome::OMNIBAR_ID,
                    "texzi.rich.sticky-toolbar",
                    "texzi.editor.mode-toggle",
                ] {
                    if props.test_id.as_deref() == Some(name) {
                        self.editor_chrome.insert(*id, name);
                    }
                }
            }
            MountItem::Insert { child, parent, .. } => {
                self.parents.insert(*child, *parent);
            }
            MountItem::ViewStyle { id, style } => {
                self.transforms.insert(*id, style.transform);
            }
            MountItem::ScrollContent { id, size } => {
                self.scroll_contents.insert(*id, *size);
            }
            MountItem::Delete { id } => {
                self.columns.remove(id);
                self.editor_chrome.remove(id);
                self.parents.remove(id);
                self.transforms.remove(id);
                self.scroll_contents.remove(id);
            }
            _ => {}
        }
    }
}

impl Workbench {
    fn new(clock: Clock, reduced: bool) -> Self {
        Self::mount(clock, reduced, &Root::of::<ZenClockWorkbench>())
    }

    fn mount(clock: Clock, reduced: bool, root: &Root) -> Self {
        let environment = Self::environment(reduced);
        let mut core = Core::new(ApproxTextEngine, environment.window);
        core.set_environment(environment);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            core.set_task_runtime(runtime);
        }
        core.mount_root(root);
        // Opening search reuses an already mounted normal-layout sidebar.
        // Its paint may only be reported in this initial batch.
        let mut keys = None;
        let mut f11_action = None;
        let mut outline_surfaces = HashSet::new();
        let mut column_layout = ColumnLayout::default();
        let view_paint = core
            .commit()
            .into_iter()
            .flat_map(|batch| batch.items)
            .filter_map(|item| {
                column_layout.observe(&item);
                match item {
                    MountItem::ViewStyle { id, style } => Some((id, (style.opacity, style.hidden))),
                    MountItem::Keymap(map) => {
                        keys = Some(map);
                        None
                    }
                    MountItem::Command {
                        id: ROOT_ID,
                        command: Command::Desktop(command),
                    } => {
                        record_f11(&command, &mut f11_action);
                        None
                    }
                    MountItem::ViewProps { id, props } if is_outline_surface(&props) => {
                        outline_surfaces.insert(id);
                        None
                    }
                    _ => None,
                }
            })
            .collect();
        let shell = ZEN_TEST_SHELL.with(|slot| slot.take().expect("mounted Zen workbench"));
        let start = now();
        let native = Arc::new(Mutex::new(Vec::new()));
        shell.zen_window.native_probe.replace(Some({
            let native = native.clone();
            Arc::new(move |enter| {
                native.lock().unwrap().push((enter, now() - start));
                (None, Ok(None))
            })
        }));
        let mut workbench = Self {
            core,
            shell,
            clock,
            start,
            frame: 0,
            native,
            focus: Vec::new(),
            autofocus: Vec::new(),
            capsule: None,
            folder_clear: None,
            view_paint,
            keys,
            f11_action,
            outline_surfaces,
            handoff_widths: None,
            hold_native_task: false,
            column_layout,
            acknowledge_scroll: false,
        };
        workbench.pump();
        workbench
    }

    fn environment(reduced: bool) -> Environment {
        Environment {
            os: Os::Windows,
            window: size(px(1100.0), px(720.0)),
            reduce_motion: reduced,
            ..Default::default()
        }
    }

    fn set_environment(&mut self, environment: Environment) {
        let reduced = environment.reduce_motion;
        self.core.set_environment(environment);
        assert_eq!(
            inspect(&mut self.core, nsh_core::element::reduce_motion),
            reduced,
            "the mounted environment must report the new preference"
        );
    }

    fn pump(&mut self) {
        for _ in 0..4 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                let mut scrolls = Vec::new();
                for item in batch.items {
                    self.column_layout.observe(&item);
                    match item {
                        MountItem::Keymap(map) => self.keys = Some(map),
                        MountItem::Command {
                            id: ROOT_ID,
                            command: Command::Desktop(command),
                        } => record_f11(&command, &mut self.f11_action),
                        MountItem::ViewProps { id, props } if is_outline_surface(&props) => {
                            self.outline_surfaces.insert(id);
                        }
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus.push(id),
                        MountItem::Command {
                            id,
                            command: Command::ScrollTo { x, y, .. },
                        } if self.acknowledge_scroll => scrolls.push((id, point(x, y))),
                        MountItem::Input { id, config } if config.auto_focus => {
                            self.autofocus.push(id);
                        }
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref() == Some("退出禅模式") =>
                        {
                            self.capsule = Some(id);
                        }
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref() == Some(CLEAR_FOLDER_QUERY) =>
                        {
                            self.folder_clear = Some(id);
                        }
                        MountItem::ViewStyle { id, style } => {
                            self.view_paint.insert(id, (style.opacity, style.hidden));
                        }
                        MountItem::Delete { id } => {
                            if self.capsule == Some(id) {
                                self.capsule = None;
                            }
                            if self.folder_clear == Some(id) {
                                self.folder_clear = None;
                            }
                            self.outline_surfaces.remove(&id);
                            self.view_paint.remove(&id);
                        }
                        _ => {}
                    }
                }
                for (id, requested) in scrolls {
                    let Some(&content) = self.column_layout.scroll_contents.get(&id) else {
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
                            .clamp(0.0, (content.width - size.width).0.max(0.0))),
                        px(requested
                            .y
                            .0
                            .clamp(0.0, (content.height - size.height).0.max(0.0))),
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
            let tasks = if self.hold_native_task {
                Vec::new()
            } else {
                self.core.take_main_thread_tasks()
            };
            for task in tasks {
                let before = self
                    .handoff_widths
                    .map(|_| self.native.lock().unwrap().len());
                task.run();
                if let (Some((enter_width, exit_width)), Some(before)) =
                    (self.handoff_widths, before)
                {
                    let enter = self.native.lock().unwrap().get(before).map(|call| call.0);
                    if let Some(enter) = enter {
                        // Model WM_SIZE during the native transition, before the
                        // component task can consume the handoff's reply.
                        let (width, mode) = if enter {
                            (enter_width, WindowMode::FullScreen)
                        } else {
                            (exit_width, WindowMode::Normal)
                        };
                        self.set_client(width, mode);
                    }
                }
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
                        | EventKind::FocusOut),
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

    fn command(&mut self, command: &'static str) {
        let shell = self.shell.clone();
        inspect(&mut self.core, move || shell.run(command));
        self.pump();
    }

    fn set_client(&mut self, width: f32, mode: WindowMode) {
        let window = size(px(width), px(720.0));
        let bounds = Bounds::new(point(px(0.0), px(0.0)), window);
        let normal_bounds = self.handoff_widths.map_or(bounds, |(_, normal_width)| {
            Bounds::new(bounds.origin, size(px(normal_width), window.height))
        });
        let mut state = WindowState::new(bounds, WindowPlacement::new(mode, normal_bounds));
        state.focused = true;
        self.core.set_viewport(window);
        self.core.set_environment(Environment {
            window,
            window_state: Some(state),
            ..Self::environment(false)
        });
    }

    fn f11(&mut self) {
        let action = self.f11_action.expect("mounted native F11 accelerator");
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::Menu,
            &EventPayload::Map(vec![("id", PayloadValue::Number(action as f64))]),
        ));
        self.pump();
    }

    fn next(&mut self) -> Sample {
        self.frame += 1;
        let at = self.start + Duration::from_nanos(self.frame * 1_000_000_000 / 60);
        self.tick(at, true)
    }

    fn tick(&mut self, at: Instant, deliver: bool) -> Sample {
        self.clock.advance_to(at);
        if deliver {
            self.core.run_frame(at);
        }
        self.pump();
        self.sample()
    }

    fn sample(&mut self) -> Sample {
        let time = now() - self.start;
        let shell = self.shell.clone();
        inspect(&mut self.core, move || {
            let zen = shell.zen.get();
            let motion = shell.zen_window.motion.get();
            let capsule = match (zen, motion) {
                (false, _) => 0.0,
                (true, None) => 1.0,
                (true, Some(_)) => 1.0 - visible_fraction(&shell, Chrome::Exit)(),
            };
            Sample {
                time,
                zen,
                motion,
                busy: shell.writing_modes.changing_layout.get(),
                fractions: [
                    visible_fraction(&shell, Chrome::Title)(),
                    visible_fraction(&shell, Chrome::Activity)(),
                    visible_fraction(&shell, Chrome::Sidebar)(),
                    visible_fraction(&shell, Chrome::Status)(),
                    shell.zen_inactive_pane_concealment(),
                    capsule,
                ],
            }
        })
    }

    fn frames(&mut self, count: usize) -> Vec<Sample> {
        (0..count).map(|_| self.next()).collect()
    }
}

#[derive(Debug)]
struct FolderSearchFrame {
    sidebar: Option<NodeId>,
    input: Option<NodeId>,
    width: f32,
    opacity: f32,
    hidden: bool,
    hits_clear: bool,
    editor_width: f32,
    workspace_width: f32,
}

impl FolderSearchFrame {
    fn concealed(&self) -> bool {
        self.width <= 2.0 && (self.hidden || self.opacity == 0.0) && !self.hits_clear
    }

    fn open(&self) -> bool {
        self.width > 2.0 && !self.hidden && self.opacity == 1.0 && self.hits_clear
    }
}

fn folder_search_frame(workbench: &mut Workbench) -> FolderSearchFrame {
    let shell = workbench.shell.clone();
    let (sidebar, input, editor, workspace, root) = inspect(&mut workbench.core, move || {
        assert_eq!(shell.search_query.get(), FOLDER_QUERY);
        assert!(!find_panel::owns_open_panel(&shell));
        (
            shell.sidebar_host.node(),
            shell.folder_search_input.node(),
            shell
                .current()
                .unwrap()
                .body
                .node()
                .expect("mounted active editor"),
            shell.tab_drag.body.node().expect("mounted editor area"),
            shell.draft_dialog_host,
        )
    });
    let core = &mut workbench.core;
    let width = sidebar
        .and_then(|id| core.measure(id))
        .map_or(0.0, |bounds| bounds.frame.size.width.0);
    let (opacity, hidden) = sidebar.map_or((0.0, true), |id| workbench.view_paint[&id]);
    let editor_width = core.measure(editor).unwrap().frame.size.width.0;
    let workspace_width = core.measure(workspace).unwrap().frame.size.width.0;
    let hits_clear = workbench.folder_clear.is_some_and(|clear| {
        let Some(bounds) = core.measure(clear) else {
            return false;
        };
        let page_position = point(
            bounds.page.x + bounds.frame.size.width * 0.5,
            bounds.page.y + bounds.frame.size.height * 0.5,
        );
        inspect(core, move || {
            drop(root.press_at(PressEvent {
                page_position,
                clicks: 1,
                ..Default::default()
            }));
        });
        let _ = core.commit();
        let mut events = Vec::new();
        core.take_events(&mut events);
        // The Core resolved a real coordinate hit in the mounted tree. Observing
        // the event without dispatching it keeps the query and focus intact.
        events
            .into_iter()
            .any(|event| matches!(event, JsEvent::Event(id, EventKind::Press, _) if id == clear))
    });
    FolderSearchFrame {
        sidebar,
        input,
        width,
        opacity,
        hidden,
        hits_clear,
        editor_width,
        workspace_width,
    }
}

fn workbench_with_folder_search(clock: Clock) -> Workbench {
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.command(FOLDER_SEARCH);
    let shell = workbench.shell.clone();
    let input = inspect(&mut workbench.core, move || {
        assert_eq!(shell.panel.get(), "folder");
        shell
            .folder_search_input
            .node()
            .expect("mounted search field")
    });
    workbench.core.input_changed(input, FOLDER_QUERY, 1);
    assert!(workbench.core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: FOLDER_QUERY.into(),
            count: 1
        }
    ));
    workbench.pump();
    workbench
}

fn zen_30hz_frame(workbench: &mut Workbench, start: Instant, frame: u64) -> Sample {
    workbench.tick(
        start + Duration::from_nanos(frame * 1_000_000_000 / 30),
        true,
    )
}

fn folder_search_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn zen_folder_sidebar_stays_concealed_after_the_entry_terminal_frame() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = workbench_with_folder_search(clock);
    let normal = folder_search_frame(&mut workbench);
    assert!(
        normal.open() && (normal.width - 232.0).abs() <= 1.0,
        "{normal:?}"
    );
    let start = now();
    workbench.command(TOGGLE);

    for frame in 1..10 {
        zen_30hz_frame(&mut workbench, start, frame);
    }
    let sample = zen_30hz_frame(&mut workbench, start, 10);
    assert!(
        sample.zen && sample.busy && sample.motion == Some(1.0),
        "{sample:?}"
    );
    let terminal = folder_search_frame(&mut workbench);
    let sample = zen_30hz_frame(&mut workbench, start, 11);
    assert!(
        sample.zen && !sample.busy && sample.motion.is_none(),
        "{sample:?}"
    );
    let steady = folder_search_frame(&mut workbench);

    for frame in [&terminal, &steady] {
        if frame.sidebar.is_some() {
            assert_eq!((frame.sidebar, frame.input), (normal.sidebar, normal.input));
        }
    }
    eprintln!("folder search normal={normal:?} terminal={terminal:?} steady={steady:?}");
    assert!(terminal.concealed() && terminal.workspace_width > normal.workspace_width + 100.0);
    assert!(terminal.editor_width > normal.editor_width);
    assert!(
        steady.concealed()
            && (steady.workspace_width - terminal.workspace_width).abs() <= 1.0
            && (steady.editor_width - terminal.editor_width).abs() <= 1.0,
        "the pre-entry sidebar reappeared during Zen: {steady:?}"
    );
}

#[test]
fn zen_folder_sidebar_escape_exits_and_restores_the_pre_entry_search() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = workbench_with_folder_search(clock);
    let normal = folder_search_frame(&mut workbench);
    assert!(normal.open());
    workbench.command(TOGGLE);
    workbench.frames(28);
    let steady = workbench.sample();
    assert!(steady.zen && !steady.busy && steady.motion.is_none());

    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.handle_escape());
    workbench.pump();
    workbench.frames(28);
    assert!(
        !workbench.sample().zen,
        "the concealed search consumed Escape"
    );
    let restored = folder_search_frame(&mut workbench);
    assert!(restored.open() && (restored.width - normal.width).abs() <= 1.0);
}

#[test]
fn zen_folder_sidebar_explicit_open_keeps_escape_with_the_visible_panel() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = workbench_with_folder_search(clock);
    // No pre-entry sidebar to restore in this arm. The explicit open below
    // must still reach the same search surface and keep the normal Esc order.
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.close_panel());
    workbench.pump();
    workbench.command(TOGGLE);
    workbench.frames(28);
    assert!(workbench.sample().zen);
    workbench.command(FOLDER_SEARCH);
    assert!(folder_search_frame(&mut workbench).open());

    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.handle_escape());
    workbench.pump();
    workbench.frames(28);
    assert!(workbench.sample().zen);
    assert!(folder_search_frame(&mut workbench).concealed());
}

#[test]
fn zen_folder_sidebar_retains_the_compact_drawer_and_restores_the_previous_focus() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let resize = |workbench: &mut Workbench, width| {
        let window = size(px(width), px(720.0));
        workbench.core.set_viewport(window);
        workbench.set_environment(Environment {
            window,
            ..Workbench::environment(false)
        });
        workbench.pump();
    };
    for search_was_focused in [false, true] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        let mut workbench = workbench_with_folder_search(clock);
        resize(&mut workbench, 560.0);
        workbench.command(FOLDER_SEARCH);
        let original = folder_search_frame(&mut workbench);
        let drawer_open = |workbench: &mut Workbench| {
            let drawer = workbench.shell.compact_drawer;
            inspect(&mut workbench.core, move || drawer.get())
        };
        let has_sidebar_focus = |workbench: &mut Workbench| {
            let focus = workbench.shell.sidebar_focus;
            inspect(&mut workbench.core, move || focus.get())
        };
        assert!(
            original.open() && drawer_open(&mut workbench),
            "{original:?}"
        );
        let original_input = original.input.expect("compact search input");
        let shell = workbench.shell.clone();
        inspect(&mut workbench.core, move || shell.focus_group(2));
        workbench.pump();
        let editor_focus = *workbench.focus.last().expect("right editor focus");
        let focused = if search_was_focused {
            original_input
        } else {
            editor_focus
        };
        workbench
            .core
            .set_states(focused, nsh_core::tailwind::state::FOCUSED);
        workbench.pump();
        assert_eq!(has_sidebar_focus(&mut workbench), search_was_focused);

        workbench.command(TOGGLE);
        workbench.frames(28);
        assert!(workbench.sample().zen && folder_search_frame(&mut workbench).concealed());
        resize(&mut workbench, 1100.0);
        assert!(!drawer_open(&mut workbench));
        workbench.focus.clear();
        workbench.autofocus.clear();

        let shell = workbench.shell.clone();
        inspect(&mut workbench.core, move || shell.handle_escape());
        workbench.pump();
        resize(&mut workbench, 560.0);
        workbench.frames(28);
        assert!(!workbench.sample().zen, "the first Escape must exit Zen");
        let restored = folder_search_frame(&mut workbench);
        assert!(
            restored.open() && drawer_open(&mut workbench),
            "{restored:?}"
        );
        let restored_input = restored.input.expect("remounted compact search input");
        assert_ne!(restored_input, original_input);
        assert!(!workbench.autofocus.contains(&restored_input));
        let restored_focus = if search_was_focused {
            restored_input
        } else {
            editor_focus
        };
        assert_eq!(workbench.focus.last(), Some(&restored_focus));
        workbench
            .core
            .set_states(restored_focus, nsh_core::tailwind::state::FOCUSED);
        workbench.pump();
        assert_eq!(has_sidebar_focus(&mut workbench), search_was_focused);
    }
}

#[test]
fn zen_folder_sidebar_leaves_escape_bound_over_the_focused_source_editor() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = workbench_with_folder_search(clock);
    let shell = workbench.shell.clone();
    let doc = inspect(&mut workbench.core, move || {
        shell.add_with_mode(
            NativeView::fixture("cat cat"),
            Some("scope.txt".into()),
            Some(false),
        )
    });
    workbench.pump();
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.focus_active_page());
    workbench.pump();
    let editor = *workbench.focus.last().expect("mounted source editor focus");
    workbench
        .core
        .set_states(editor, nsh_core::tailwind::state::FOCUSED);
    workbench.pump();
    workbench.command(TOGGLE);
    workbench.frames(28);
    assert!(workbench.sample().zen && folder_search_frame(&mut workbench).concealed());

    let escape = Keystroke::parse_with("escape", false).unwrap();
    let has_zen_escape = |workbench: &Workbench| {
        let keys = workbench.keys.as_ref().expect("mounted keymap");
        keys.bindings()
            .iter()
            .any(|binding| binding.keystroke == escape && binding.over_focused)
    };
    let select = |workbench: &mut Workbench, end| {
        let doc = doc.clone();
        inspect(&mut workbench.core, move || {
            let (snapshot, epoch) = doc.source.search_snapshot().unwrap();
            doc.source
                .select(
                    snapshot.revision.0,
                    epoch,
                    nsh_base::editor::ExternalSelections {
                        primary: 0,
                        ranges: vec![(0, end)],
                    },
                )
                .unwrap();
        });
        workbench.pump();
    };
    assert!(
        has_zen_escape(&workbench),
        "a hidden sidebar must leave the source Escape binding active"
    );
    select(&mut workbench, 3);
    assert!(
        !has_zen_escape(&workbench),
        "Escape must still be available to collapse a selection"
    );
    select(&mut workbench, 0);
    let keys = workbench.keys.as_ref().unwrap();
    let binding = keys
        .find(escape, true, false)
        .fired()
        .expect("focused source Escape binding");
    assert!(
        keys.bindings()
            .iter()
            .any(|entry| entry.id == binding && entry.over_focused)
    );
    assert!(workbench.core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(binding as f64)),
    ));
    workbench.pump();
    workbench.frames(28);
    assert!(!workbench.sample().zen);
    assert!(folder_search_frame(&mut workbench).open());
}

#[test]
fn zen_folder_sidebar_preserves_current_file_selection_scope() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    let shell = workbench.shell.clone();
    let document = inspect(&mut workbench.core, move || {
        shell.add_with_mode(
            NativeView::fixture("cat cat"),
            Some("scope.txt".into()),
            Some(false),
        )
    });
    workbench.pump();
    let doc = document.clone();
    inspect(&mut workbench.core, move || {
        let (snapshot, epoch) = doc.source.search_snapshot().unwrap();
        doc.source
            .select(
                snapshot.revision.0,
                epoch,
                nsh_base::editor::ExternalSelections {
                    primary: 0,
                    ranges: vec![(0, 3)],
                },
            )
            .unwrap();
    });
    workbench.pump();
    workbench.command(FOLDER_SEARCH);
    let shell = workbench.shell.clone();
    let input = inspect(&mut workbench.core, move || {
        assert!(shell.folder_search_visible());
        shell
            .folder_search_input
            .node()
            .expect("mounted search field")
    });
    workbench.core.input_changed(input, "cat", 1);
    assert!(workbench.core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "cat".into(),
            count: 1,
        },
    ));
    workbench.pump();
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || {
        let (scoped, available, _) = find_panel::sidebar_scope(&shell);
        assert!(!scoped && available);
        find_panel::sidebar_toggle(&shell, find_panel::Toggle::Selection);
    });

    let read = |workbench: &mut Workbench| {
        let shell = workbench.shell.clone();
        let doc = document.clone();
        inspect(&mut workbench.core, move || {
            assert!(
                shell
                    .current()
                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
            );
            assert_eq!(shell.search_query.get(), "cat");
            assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(0, 3)]);
            let (scoped, available, _) = find_panel::sidebar_scope(&shell);
            assert!(scoped && available, "the selected search scope was lost");
            let ranges = find_panel::sidebar_rows(&shell).map(|(hits, _)| {
                hits.into_iter()
                    .map(|hit| hit.source_match)
                    .collect::<Vec<_>>()
            });
            (shell.folder_search_input.node(), ranges)
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        workbench.next();
        if let (_, Some(ranges)) = read(&mut workbench) {
            assert_eq!(ranges, [0..3]);
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the search index did not complete"
        );
        std::thread::yield_now();
    }
    workbench.command(TOGGLE);
    workbench.frames(28);
    assert!(workbench.sample().zen);
    assert_eq!(read(&mut workbench), (None, Some(vec![0..3])));

    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.handle_escape());
    workbench.pump();
    workbench.frames(28);
    assert!(!workbench.sample().zen);
    let (restored_input, ranges) = read(&mut workbench);
    assert!(restored_input.is_some());
    assert_eq!(ranges, Some(vec![0..3]));
}

#[test]
fn zen_clock_enter_staggers_chrome_and_reaches_its_target_by_360_ms() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    let frames = workbench.frames(28);
    let check = &frames[1];
    assert!(check.fractions[0] < check.fractions[1]);
    assert!(check.fractions[1] < check.fractions[2]);
    assert!(check.fractions[0] < check.fractions[3]);
    assert_eq!(check.fractions[4], 0.0);
    assert_eq!(check.fractions[5], 0.0);
    let native = workbench.native.lock().unwrap().clone();
    let [(true, switched)] = native.as_slice() else {
        panic!("expected one native entry");
    };
    let settled = frames
        .iter()
        .find(|frame| frame.zen && matches!(frame.motion, None | Some(1.0)))
        .unwrap();
    eprintln!("enter native={switched:?} visual_target={:?}", settled.time);
    assert!(*switched > Duration::ZERO && *switched < settled.time);
    assert!((Duration::from_millis(260)..=Duration::from_millis(360)).contains(&settled.time));
}

#[test]
fn zen_clock_exit_reverses_the_capsule_before_restoring_the_window() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    workbench.frames(28);
    let start = workbench.sample().time;
    workbench.command(EXIT);
    let frames = workbench.frames(27);
    let native = workbench.native.lock().unwrap().clone();
    assert_eq!(
        native.iter().map(|entry| entry.0).collect::<Vec<_>>(),
        [true, false]
    );
    let switched = native[1].1;
    eprintln!("exit native_at={:?}", switched - start);
    assert!(
        frames.iter().any(|frame| {
            frame.zen
                && frame.time < switched
                && frame.fractions[5] > 0.0
                && frame.fractions[5] < 1.0
        }),
        "capsule must fade on the fullscreen layout before restoring the window"
    );
    let end = frames
        .iter()
        .find(|frame| !frame.zen && matches!(frame.motion, None | Some(0.0)))
        .unwrap();
    assert!(
        frames
            .iter()
            .any(|frame| { !frame.zen && frame.fractions[2] > 0.0 && frame.fractions[0] == 0.0 }),
        "the sidebar must start returning before the title"
    );
    eprintln!("exit visual_target={:?}", end.time - start);
    assert!(
        (Duration::from_millis(260)..=Duration::from_millis(360)).contains(&(end.time - start))
    );
}

#[test]
fn zen_clock_reduced_motion_switches_with_no_animation_frame() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, true);
    workbench.command(TOGGLE);
    let entered = workbench.sample();
    assert!(entered.zen);
    assert_eq!(entered.time, Duration::ZERO);
    assert!(entered.motion.is_none());
    workbench.next(); // Let the committed layout restore focus.
    let start = workbench.sample().time;
    workbench.command(EXIT);
    let exited = workbench.sample();
    assert!(!exited.zen);
    assert_eq!(exited.time, start);
    assert!(exited.motion.is_none());
    assert_eq!(
        *workbench.native.lock().unwrap(),
        [(true, Duration::ZERO), (false, start)]
    );
    eprintln!(
        "reduced-motion enter=0ns exit_delta={:?}",
        exited.time - start
    );
}

#[derive(Clone, Copy, Debug)]
struct ReadingFrame {
    column: NodeId,
    body: NodeId,
    left: f32,
    width: f32,
    body_top: f32,
    header_space: f32,
    center_error: f32,
    prose_transform: Transform,
}

fn reading_frame(workbench: &mut Workbench, doc: &Rc<Document>) -> ReadingFrame {
    let mut columns = workbench.column_layout.columns.iter().copied();
    let column = columns.next().expect("mounted reading column");
    assert!(columns.next().is_none(), "one active reading column");
    let prose = workbench.column_layout.parents[&column];
    let body = inspect(&mut workbench.core, {
        let doc = doc.clone();
        move || doc.body.node().expect("mounted editor body")
    });
    let column_frame = workbench.core.measure(column).unwrap();
    let prose_frame = workbench.core.measure(prose).unwrap();
    let body_frame = workbench.core.measure(body).unwrap();
    let width = column_frame.frame.size.width.0;
    ReadingFrame {
        column,
        body,
        left: column_frame.page.x.0,
        width,
        body_top: body_frame.page.y.0,
        header_space: (body_frame.page.y - column_frame.page.y).0,
        center_error: (column_frame.page.x - prose_frame.page.x).0
            + (width - prose_frame.frame.size.width.0) * 0.5,
        prose_transform: workbench
            .column_layout
            .transforms
            .get(&prose)
            .copied()
            .unwrap_or_default(),
    }
}

fn one_reading_column(workbench: &mut Workbench, rich: bool) -> Rc<Document> {
    let shell = workbench.shell.clone();
    let doc = inspect(&mut workbench.core, move || {
        shell.leave_second_group();
        let doc = shell.primary().unwrap();
        if !rich {
            doc.gate.to_source();
        }
        doc
    });
    workbench.frames(8);
    let mounted = doc.clone();
    assert!(inspect(&mut workbench.core, move || {
        mounted.displayed_rich() == rich
            && if rich {
                mounted.rich_reference.api::<RichEditorApi>().is_some()
            } else {
                mounted.source_editor_laid_out.get()
                    && mounted.reference.api::<EditorApi>().is_some()
            }
    }));
    doc
}

#[test]
fn zen_reading_column_source_is_continuous_at_both_native_handoffs() {
    reading_column_handoffs(false);
}

#[test]
fn zen_reading_column_rich_is_continuous_at_both_native_handoffs() {
    reading_column_handoffs(true);
}

fn reading_column_handoffs(rich: bool) {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.handoff_widths = Some((1100.0, 1100.0));
    workbench.set_client(1100.0, WindowMode::Normal);
    let doc = one_reading_column(&mut workbench, rich);
    let original = doc.source.snapshot().unwrap();
    let normal = reading_frame(&mut workbench, &doc);
    assert_document_chrome_visibility(&workbench, false, rich);
    let mut seams = Vec::new();
    let mut trajectories = Vec::new();

    for (i, enter) in [true, false].into_iter().enumerate() {
        let start = workbench.sample().time;
        let mut trajectory = vec![reading_frame(&mut workbench, &doc)];
        workbench.hold_native_task = true;
        workbench.f11();
        trajectory.push(reading_frame(&mut workbench, &doc));
        let before_state = (0..24)
            .find_map(|_| {
                let sample = workbench.next();
                trajectory.push(reading_frame(&mut workbench, &doc));
                (sample.motion == Some(FRAME_SWITCH)).then_some(sample)
            })
            .expect("the outgoing layout must reach the native handoff");
        assert_ne!(before_state.zen, enter);
        assert_eq!(workbench.native.lock().unwrap().len(), i);
        let before = reading_frame(&mut workbench, &doc);
        if enter {
            assert_document_chrome_visibility(&workbench, true, rich);
        }
        workbench.hold_native_task = false;
        workbench.pump();
        let after = reading_frame(&mut workbench, &doc);
        let after_state = workbench.sample();
        assert_eq!(before_state.time, after_state.time);
        assert_eq!(before_state.motion, after_state.motion);
        assert_eq!(after_state.zen, enter);
        assert_eq!(
            workbench.native.lock().unwrap()[i],
            (enter, after_state.time)
        );
        eprintln!(
            "reading column rich={rich} enter={enter} at {:?}: before={before:?} after={after:?}",
            after_state.time - start,
        );
        seams.push((before, after));
        trajectory.push(after);

        if !enter {
            assert_document_chrome_visibility(&workbench, true, rich);
        }
        let mut reached = None;
        for _ in 0..24 {
            let sample = workbench.next();
            trajectory.push(reading_frame(&mut workbench, &doc));
            if reached.is_none()
                && (sample.motion.is_none() || sample.motion == Some(if enter { 1.0 } else { 0.0 }))
            {
                reached = Some(sample.time - start);
            }
        }
        let reached = reached.expect("terminal geometry within the existing budget");
        assert!((Duration::from_millis(260)..=Duration::from_millis(360)).contains(&reached));
        let final_frame = reading_frame(&mut workbench, &doc);
        assert_eq!(final_frame.column, normal.column);
        assert_eq!(final_frame.body, normal.body);
        assert!(final_frame.center_error.abs() <= 1.0);
        if enter {
            let shell = workbench.shell.clone();
            let current = doc.clone();
            let width = inspect(&mut workbench.core, move || {
                shell
                    .zen_reading_width(&current, rich, current.page_zoom.scale())
                    .0
                    + nsh_base::rich_editor::view::source_gutter_width(
                        if rich && shell.preference(settings::LINE_NUMBERS) == true {
                            current.gate.source_line_marks().0
                        } else {
                            0
                        },
                    )
            });
            assert!((final_frame.width - width).abs() <= 1.0);
        } else {
            assert!((final_frame.width - normal.width).abs() <= 1.0);
            assert!((final_frame.body_top - normal.body_top).abs() <= 1.0);
        }
        let widths: Vec<_> = trajectory.iter().map(|frame| frame.width).collect();
        let title_gaps: Vec<_> = trajectory.iter().map(|frame| frame.header_space).collect();
        eprintln!(
            "reading column rich={rich} enter={enter} terminal={final_frame:?} widths={widths:?} title_gaps={title_gaps:?}"
        );
        trajectories.push((widths, title_gaps));
    }
    assert_document_chrome_visibility(&workbench, false, rich);
    let restored = doc.source.snapshot().unwrap();
    assert_eq!(restored.rope, original.rope);
    assert_eq!(restored.selections.ranges, original.selections.ranges);

    assert!(
        seams.iter().all(|(before, after)| {
            before.column == after.column
                && before.body == after.body
                && (before.width - after.width).abs() <= 1.0
                && (before.left - after.left).abs() <= 1.0
                && (before.body_top - after.body_top).abs() <= 1.0
                && (before.header_space - after.header_space).abs() <= 1.0
                && before.prose_transform == after.prose_transform
        }),
        "mounted reading geometry jumped within a native handoff frame: {seams:?}"
    );
    for (widths, title_gaps) in trajectories {
        assert_progresses_across_frames("reading width", &widths);
        assert_progresses_across_frames("title space", &title_gaps);
    }
}

fn assert_document_chrome_visibility(workbench: &Workbench, hidden: bool, rich: bool) {
    for name in [
        workbench_chrome::OMNIBAR_ID,
        "texzi.rich.sticky-toolbar",
        "texzi.editor.mode-toggle",
    ] {
        let mut nodes = workbench
            .column_layout
            .editor_chrome
            .iter()
            .filter(|(_, current)| **current == name);
        if name == "texzi.rich.sticky-toolbar" && !rich {
            assert!(
                nodes.next().is_none(),
                "source mode reserves no rich toolbar"
            );
            continue;
        }
        let (node, _) = nodes.next().unwrap_or_else(|| panic!("one mounted {name}"));
        assert!(nodes.next().is_none());
        let wrapper = if name == "texzi.editor.mode-toggle" {
            *node
        } else {
            workbench.column_layout.parents[node]
        };
        assert_eq!(
            workbench
                .view_paint
                .get(&wrapper)
                .is_some_and(|paint| paint.1),
            hidden,
            "{name} must be hidden from the native focus and accessibility trees when collapsed"
        );
    }
}

fn assert_progresses_across_frames(geometry: &str, values: &[f32]) {
    let (first, last) = (values[0], values[values.len() - 1]);
    let span = (last - first).abs();
    assert!(span > 20.0, "{geometry} must meaningfully differ at rest");
    // Chrome can enlarge the usable width before the reading column narrows in Zen.
    let (min, max) = values.iter().fold((first, first), |(min, max), &value| {
        (min.min(value), max.max(value))
    });
    assert!(
        values.iter().any(|value| {
            let portion = (value - first) / (last - first);
            (0.2..=0.8).contains(&portion)
        }) && values
            .windows(2)
            .all(|pair| (pair[1] - pair[0]).abs() <= 0.45 * (max - min) + 1.0),
        "{geometry} must pass through an intermediate value without a single-frame jump: {values:?}"
    );
}

#[test]
fn zen_reading_column_reflows_wrapped_documents_around_the_virtualization_threshold() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    // The rich editor switches to a viewport-sized block window above 300 blocks.
    for blocks in [300, 301] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        ZEN_WRAPPED_BLOCKS.set(Some(blocks));
        let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
        let mut workbench = Workbench::mount(clock, false, &root);
        workbench.handoff_widths = Some((1100.0, 1100.0));
        workbench.set_client(1100.0, WindowMode::Normal);
        workbench.acknowledge_scroll = true;
        let doc = one_reading_column(&mut workbench, true);
        let caret = doc.source.snapshot().unwrap();
        let history = || {
            doc.source
                .inspect(|store, view| store.history_depth(store.view(view).unwrap().doc).unwrap())
        };
        let initial_history = history();
        let reading = |workbench: &mut Workbench| {
            let doc = doc.clone();
            inspect(&mut workbench.core, move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                (
                    api.scroll_top(),
                    api.reading_anchor()
                        .map(|anchor| (anchor.position(), anchor.viewport_offset())),
                    api.paragraph_viewport()
                        .map(|(top, bottom, _)| bottom - top),
                )
            })
        };
        let source = doc.clone();
        inspect(&mut workbench.core, move || {
            source
                .rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_scroll_top(720.0);
        });
        workbench.frames(6);
        let normal = reading(&mut workbench);
        assert!(
            normal.0 > 700.0 && normal.1.is_some() && normal.2.is_some(),
            "{normal:?}"
        );
        for enter in [true, false] {
            workbench.f11();
            let mut frames = Vec::new();
            for _ in 0..24 {
                workbench.next();
                let before_pump = reading(&mut workbench);
                workbench.pump();
                let after_pump = reading(&mut workbench);
                frames.push((after_pump.0, after_pump.1, before_pump != after_pump));
            }
            let settled = reading(&mut workbench);
            eprintln!(
                "wrapped rich blocks={blocks} enter={enter}: before={normal:?} after={settled:?} frames={frames:?}"
            );
            assert_eq!(workbench.sample().zen, enter);
            assert!(!workbench.sample().busy && workbench.sample().motion.is_none());
            assert!(settled.1.is_some());
            assert_eq!(frames.last().map(|frame| frame.2), Some(false));
            if enter {
                assert!(
                    settled.2.unwrap() > normal.2.unwrap(),
                    "the same paragraph must wrap further at 68ch"
                );
            } else {
                assert!((settled.0 - normal.0).abs() <= 1.0);
                assert_eq!(settled.1, normal.1);
                assert_eq!(settled.2, normal.2);
            }
        }
        let restored = doc.source.snapshot().unwrap();
        assert_eq!(restored.rope, caret.rope);
        assert_eq!(restored.selections, caret.selections);
        assert_eq!(history(), initial_history);
    }
}

#[test]
fn zen_reading_column_reduced_motion_commits_instant_endpoints() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, true, &root);
    let doc = one_reading_column(&mut workbench, false);
    let normal = reading_frame(&mut workbench, &doc);
    let now = workbench.sample().time;
    workbench.f11();
    let instant = workbench.sample();
    let entered = reading_frame(&mut workbench, &doc);
    assert!(instant.zen && instant.motion.is_none() && instant.time == now);
    assert_eq!(entered.body, normal.body);
    assert!(entered.prose_transform.is_identity());
    assert!(entered.width < normal.width - 20.0);
    assert!(entered.header_space > normal.header_space + 60.0);
    workbench.frames(3);
    let now = workbench.sample().time;
    workbench.f11();
    let instant = workbench.sample();
    let normal_again = reading_frame(&mut workbench, &doc);
    assert!(!instant.zen && instant.motion.is_none() && instant.time == now);
    assert_eq!(normal_again.body, normal.body);
    assert!((normal_again.width - normal.width).abs() <= 1.0);
    assert!((normal_again.body_top - normal.body_top).abs() <= 1.0);
}

fn source_typewriter_workbench(clock: Clock) -> (Workbench, Rc<Document>) {
    use nsh_base::editor::{EditorPosition, EditorSelection};

    ZEN_SHORT_SOURCE.set(true);
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.acknowledge_scroll = true;
    let doc = one_reading_column(&mut workbench, false);
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.focus_active_page());
    workbench.pump();
    let editor = *workbench.focus.last().expect("source focus request");
    workbench
        .core
        .set_states(editor, nsh_core::tailwind::state::FOCUSED);
    assert!(
        workbench
            .core
            .component_event(editor, EventKind::Focus, &EventPayload::None)
    );
    workbench.pump();
    let source = doc.clone();
    inspect(&mut workbench.core, move || {
        assert_eq!(source.editing_focus.get(), Some(false));
        source
            .reference
            .api::<EditorApi>()
            .unwrap()
            .set_selections(vec![EditorSelection::caret(EditorPosition::new(37, 2))]);
    });
    (workbench, doc)
}

#[test]
fn zen_source_typewriter_enabled_during_entry_centers_the_existing_caret() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let (mut workbench, doc) = source_typewriter_workbench(clock);
    let source = doc.clone();
    inspect(&mut workbench.core, move || {
        source
            .reference
            .api::<EditorApi>()
            .unwrap()
            .set_scroll_offset(point(px(0.0), px(729.0)));
    });
    workbench.pump();
    let scroll = |workbench: &mut Workbench| {
        let source = doc.clone();
        inspect(&mut workbench.core, move || {
            source
                .reference
                .api::<EditorApi>()
                .unwrap()
                .scroll_offset()
                .y
                .0
        })
    };
    let before = scroll(&mut workbench);
    assert!((before - 729.0).abs() <= 1.0);
    let caret = doc.source.snapshot().unwrap().selections.ranges.clone();
    workbench.hold_native_task = true;
    workbench.f11();
    let _ = (0..24)
        .find(|_| workbench.next().motion == Some(FRAME_SWITCH))
        .expect("the real F11 route reached the native handoff");
    assert!(workbench.native.lock().unwrap().is_empty());
    workbench.command(crate::native_menu::TYPEWRITER_COMMAND);
    assert!((scroll(&mut workbench) - before).abs() <= 1.0);
    workbench.hold_native_task = false;
    workbench.pump();
    workbench.frames(20);
    assert!(workbench.sample().zen && !workbench.sample().busy);
    let centered = scroll(&mut workbench);
    assert_eq!(doc.source.snapshot().unwrap().selections.ranges, caret);
    eprintln!("typewriter enabled at the handoff: {before} -> {centered} DIP");
    assert!(
        centered < before - 40.0,
        "enabling the typewriter during Zen entry must still center the original caret"
    );
}

#[test]
fn zen_source_typewriter_does_not_scroll_again_after_entry_settles() {
    use nsh_base::editor::{EditorPosition, EditorSelection};

    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let (mut workbench, doc) = source_typewriter_workbench(clock);
    workbench.command(crate::native_menu::TYPEWRITER_COMMAND);
    workbench.frames(6);
    let source = doc.clone();
    inspect(&mut workbench.core, move || {
        let editor = source.reference.api::<EditorApi>().unwrap();
        let current = editor.scroll_offset();
        editor.set_scroll_offset(point(current.x, current.y + px(115.0)));
    });
    workbench.pump();
    let read = |workbench: &mut Workbench| {
        let source = doc.clone();
        inspect(&mut workbench.core, move || {
            let editor = source.reference.api::<EditorApi>().unwrap();
            let snapshot = source.source.snapshot().unwrap();
            (
                editor.scroll_offset().y.0,
                editor.viewport_caret_top(),
                snapshot.selections.ranges.clone(),
            )
        })
    };
    let before = read(&mut workbench);
    assert!(before.0 > 100.0 && before.1.is_some_and(|top| top > 24.0));
    let start = now();
    workbench.f11();
    let frames: Vec<_> = (1..=13)
        .map(|frame| {
            let sample = zen_30hz_frame(&mut workbench, start, frame);
            (sample, read(&mut workbench))
        })
        .collect();
    for (frame, (sample, position)) in frames.iter().enumerate().skip(9).take(3) {
        eprintln!(
            "source typewriter entry frame {} {sample:?}: {position:?}",
            frame + 1
        );
    }
    assert!(frames[11].0.zen && !frames[11].0.busy);
    assert!(
        frames.iter().all(|(_, measured)| {
            (measured.0 - before.0).abs() <= 1.0 && measured.2 == before.2
        }),
        "Zen entry caused a second typewriter scroll from {before:?}"
    );
    let source = doc.clone();
    inspect(&mut workbench.core, move || {
        source
            .reference
            .api::<EditorApi>()
            .unwrap()
            .set_selections(vec![EditorSelection::caret(EditorPosition::new(58, 2))]);
    });
    for frame in 14..=18 {
        zen_30hz_frame(&mut workbench, start, frame);
    }
    let after_move = read(&mut workbench);
    assert_ne!(after_move.2, before.2);
    assert!(
        after_move.0 > before.0 + 40.0,
        "a caret move must still engage the typewriter: {after_move:?}"
    );
}

#[test]
fn zen_clock_live_reduce_motion_before_handoffs_uses_the_same_generation() {
    for enter in [true, false] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        let mut workbench = Workbench::new(clock, false);
        if !enter {
            workbench.command(TOGGLE);
            workbench.frames(28);
        }
        let started = now();
        workbench.command(if enter { TOGGLE } else { EXIT });
        let before = workbench.frames(4).pop().unwrap();
        let progress = before
            .motion
            .expect("interpolation before the native switch");
        assert!(if enter {
            progress > 0.0 && progress < FRAME_SWITCH
        } else {
            progress < 1.0 && progress > FRAME_SWITCH
        });
        let mut native = workbench.native.lock().unwrap().clone();
        assert_eq!(native.len(), usize::from(!enter));
        let frame = now();
        assert!(frame - started < if enter { ENTER_HANDOFF } else { EXIT_HANDOFF });
        workbench.set_environment(Workbench::environment(true));
        assert_eq!(workbench.sample().motion, before.motion);
        let switched = workbench.tick(frame, true);
        eprintln!("live-reduce before handoff enter={enter}: {switched:?}");
        assert!(
            switched.zen == enter && switched.motion.is_none(),
            "live reduction did not switch and clear interpolation on the first delivered frame"
        );
        assert_eq!(switched.time, before.time);
        assert!(
            switched.busy,
            "the new layout still needs its committed frame"
        );
        native.push((enter, before.time));
        assert_eq!(*workbench.native.lock().unwrap(), native);
        let settled = workbench.tick(frame, true);
        assert!(settled.zen == enter && !settled.busy && settled.motion.is_none());
        assert_eq!(settled.time, before.time);
        assert_eq!(*workbench.native.lock().unwrap(), native);
    }
}

#[test]
fn zen_clock_live_reduce_motion_aborts_a_guarded_pending_handoff() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    let before = workbench.frames(4).pop().unwrap();
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.modal.set(true));
    workbench.set_environment(Workbench::environment(true));
    let guarded = workbench.tick(now(), true);
    eprintln!("live-reduce guarded handoff: {guarded:?}");
    assert!(
        !guarded.zen && !guarded.busy && guarded.motion.is_none(),
        "live reduction did not retire the guarded transition on the delivered frame"
    );
    assert_eq!(guarded.time, before.time);
    assert!(workbench.native.lock().unwrap().is_empty());
    assert_eq!(workbench.shell.zen_window.transition_target.get(), None);
}

#[test]
fn zen_clock_live_reduce_motion_after_enter_handoff_needs_only_the_delivered_frame() {
    for frames_after_handoff in [0, 3] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        let mut workbench = Workbench::new(clock, false);
        workbench.command(TOGGLE);
        let before = workbench.frames(12 + frames_after_handoff).pop().unwrap();
        assert!(before.zen && before.busy);
        let progress = before.motion.expect("entry is still animated");
        assert!(progress >= FRAME_SWITCH && progress < 1.0);
        let native = workbench.native.lock().unwrap().clone();
        assert!(matches!(native.as_slice(), [(true, _)]));
        let frame = now();
        assert!(frame - workbench.start < ENTER_DURATION);
        workbench.set_environment(Workbench::environment(true));
        let settled = workbench.tick(frame, true);
        eprintln!("live-reduce after entry handoff, frames={frames_after_handoff}: {settled:?}");
        assert!(
            settled.zen && !settled.busy && settled.motion.is_none(),
            "live reduction did not settle the mounted entry on the first delivered frame"
        );
        assert_eq!(settled.time, before.time);
        assert_eq!(settled.fractions[5], 1.0);
        assert_eq!(*workbench.native.lock().unwrap(), native);
    }
}

#[test]
fn zen_clock_live_reduce_motion_stops_entry_even_if_reenabled_before_native_reply() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    let before = workbench.frames(4).pop().unwrap();
    let frame = now();
    workbench.set_environment(Workbench::environment(true));
    workbench.core.run_frame(frame);
    workbench.core.run_component_tasks();
    let tasks = workbench.core.take_main_thread_tasks();
    eprintln!("live-reduce pending native handoff count={}", tasks.len());
    assert_eq!(
        tasks.len(),
        1,
        "live reduction did not dispatch the pending native handoff"
    );
    assert!(workbench.native.lock().unwrap().is_empty());
    workbench.set_environment(Workbench::environment(false));
    for task in tasks {
        task.run();
    }
    workbench.pump();
    let switched = workbench.sample();
    assert!(switched.zen && switched.busy && switched.motion.is_none());
    let settled = workbench.tick(frame, true);
    assert!(settled.zen && !settled.busy && settled.motion.is_none());
    assert_eq!(settled.time, before.time);
    assert_eq!(*workbench.native.lock().unwrap(), [(true, before.time)]);
}

#[test]
fn zen_clock_exit_requested_during_entry_is_not_lost() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    let switching = workbench.frames(14).pop().unwrap();
    assert!(switching.zen && switching.busy);
    assert!(switching.fractions[5] > 0.0);
    workbench.command(EXIT);
    workbench.command(EXIT); // Repeated explicit exit has the same intent.
    let settled = workbench.frames(48).pop().unwrap();
    let calls = workbench
        .native
        .lock()
        .unwrap()
        .iter()
        .map(|entry| entry.0)
        .collect::<Vec<_>>();
    eprintln!("early exit calls={calls:?}, settled={settled:?}");
    assert_eq!(calls, [true, false]);
    assert!(!settled.zen && !settled.busy && settled.motion.is_none());
}

#[test]
fn zen_clock_toggle_during_both_handoffs_keeps_the_latest_target() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    workbench.frames(5);
    workbench.command(TOGGLE); // Queue a return while the workbench is still normal.
    workbench.frames(20);
    let leaving = workbench.sample();
    assert!(leaving.zen && leaving.busy && leaving.fractions[5] < 1.0);
    workbench.command(TOGGLE); // Re-enter after the in-flight exit.
    let settled = workbench.frames(50).pop().unwrap();
    let calls = workbench
        .native
        .lock()
        .unwrap()
        .iter()
        .map(|entry| entry.0)
        .collect::<Vec<_>>();
    eprintln!("mid-transition toggles={calls:?}, settled={settled:?}");
    assert_eq!(calls, [true, false, true]);
    assert!(settled.zen && !settled.busy && settled.motion.is_none());
}

#[test]
fn zen_clock_late_exit_settles_on_the_first_delivered_terminal_frame() {
    for (terminal_ns, old_cleanup_ns) in [(360_017_900, 391_557_500), (385_478_400, 422_736_800)] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        let mut workbench = Workbench::new(clock, false);
        workbench.command(TOGGLE);
        workbench.frames(28);
        let exit = now();
        workbench.command(EXIT);
        workbench.frames(18);
        let tick = |workbench: &mut Workbench, ns, deliver| {
            workbench.tick(exit + Duration::from_nanos(ns), deliver)
        };
        let before = tick(&mut workbench, 316_568_300, true);
        assert!(matches!(before.motion, Some(value) if value > 0.0) && before.busy);
        assert_eq!(
            tick(&mut workbench, 360_000_000, false).motion,
            before.motion
        );
        let terminal = tick(&mut workbench, terminal_ns, true);
        let between = tick(&mut workbench, old_cleanup_ns - 1, false);
        let later = tick(&mut workbench, old_cleanup_ns, true);
        assert_eq!(terminal.fractions, [1.0, 1.0, 1.0, 1.0, 0.0, 0.0]);
        assert_eq!(later.fractions, terminal.fractions);
        eprintln!("exit at {terminal_ns}ns: {terminal:?}; later at {old_cleanup_ns}ns: {later:?}");
        assert!(!terminal.zen && !terminal.busy && terminal.motion.is_none());
        assert!(!between.busy && between.motion.is_none());
        assert_eq!(workbench.shell.zen_window.transition_target.get(), None);
        assert_eq!(workbench.native.lock().unwrap().len(), 2);
    }
}

#[test]
fn zen_clock_late_exit_replays_latest_request_without_a_cleanup_frame() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    workbench.frames(28);
    let exit = now();
    workbench.command(EXIT);
    workbench.frames(18);
    assert_eq!(
        workbench.shell.zen_window.transition_target.get(),
        Some(false)
    );
    workbench.command(TOGGLE);
    workbench.command(EXIT);
    workbench.command(TOGGLE);
    assert_eq!(workbench.shell.zen_window.queued_target.get(), Some(true));
    let landed = exit + Duration::from_nanos(385_478_400);
    workbench.tick(landed, true);
    assert_eq!(
        workbench.shell.zen_window.transition_target.get(),
        Some(true)
    );
    assert_eq!(workbench.shell.zen_window.queued_target.get(), None);
    assert_eq!(workbench.native.lock().unwrap().len(), 2);
    let mut final_view = workbench.sample();
    for frame in 1..=28 {
        final_view = workbench.tick(landed + Duration::from_nanos(frame * 16_666_667), true);
    }
    assert!(final_view.zen && !final_view.busy && final_view.motion.is_none());
    let calls: Vec<_> = workbench
        .native
        .lock()
        .unwrap()
        .iter()
        .map(|call| call.0)
        .collect();
    assert_eq!(calls, [true, false, true]);
}

#[test]
fn zen_clock_late_capsule_exit_restores_the_committed_split_layout() {
    capsule_exit_restores_the_committed_split_layout(false);
}

#[test]
fn zen_clock_live_reduce_motion_after_exit_handoff_restores_the_committed_split_layout() {
    capsule_exit_restores_the_committed_split_layout(true);
}

#[test]
fn zen_exit_scroll_precedes_delayed_native_focus_reply() {
    exit_scroll_with_native_focus_reply(ExitFocusReply::Delayed);
}

#[test]
fn zen_exit_scroll_with_immediate_native_focus_reply() {
    exit_scroll_with_native_focus_reply(ExitFocusReply::Immediate);
}

#[test]
fn zen_exit_late_native_focus_reply_preserves_new_group_and_scroll() {
    exit_scroll_with_native_focus_reply(ExitFocusReply::AfterGroupChange);
}

#[test]
fn zen_exit_late_native_focus_reply_does_not_refocus_an_inactive_window() {
    exit_scroll_with_native_focus_reply(ExitFocusReply::AfterDeactivation);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitFocusReply {
    Delayed,
    Immediate,
    AfterGroupChange,
    AfterDeactivation,
}

fn exit_scroll_with_native_focus_reply(focus_case: ExitFocusReply) {
    let immediate = focus_case == ExitFocusReply::Immediate;
    let switch_group = focus_case == ExitFocusReply::AfterGroupChange;
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.handoff_widths = Some((1280.0, 1100.0));
    workbench.set_client(1100.0, WindowMode::Normal);
    let shell = workbench.shell.clone();
    let docs = inspect(&mut workbench.core, move || {
        shell.focus_group(2);
        [shell.primary().unwrap(), shell.split.get().unwrap()]
    });
    if !switch_group {
        workbench.command(crate::native_menu::TYPEWRITER_COMMAND);
    }
    workbench.frames(8);
    let right_focus = *workbench.focus.last().expect("right editor focus");
    let set_scrolls = |core: &mut Core<ApproxTextEngine>, scrolls: [f32; 2]| {
        let docs = docs.clone();
        inspect(core, move || {
            for (doc, scroll) in docs.into_iter().zip(scrolls) {
                doc.rich_reference
                    .api::<RichEditorApi>()
                    .unwrap()
                    .set_scroll_top(scroll);
            }
        });
    };
    let panes = |core: &mut Core<ApproxTextEngine>| {
        let docs = docs.clone();
        let views = inspect(core, move || {
            docs.map(|doc| {
                let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
                let selection = editor.selection();
                (
                    doc.body.node().unwrap(),
                    editor.scroll_top(),
                    (selection.anchor, selection.head),
                    doc.source.text().unwrap(),
                )
            })
        });
        views.map(|(node, scroll, selection, source)| {
            (core.measure(node).unwrap(), scroll, selection, source)
        })
    };
    let assert_active = |workbench: &mut Workbench, second: bool| {
        let shell = workbench.shell.clone();
        let expected = docs[usize::from(second)].clone();
        inspect(&mut workbench.core, move || {
            assert_eq!(shell.second_active.get(), second);
            assert!(Rc::ptr_eq(&shell.current().unwrap(), &expected));
        });
    };

    let normal_scrolls = [410.0, 670.0];
    set_scrolls(&mut workbench.core, normal_scrolls);
    workbench.pump();
    let normal = panes(&mut workbench.core);
    assert_eq!(normal.each_ref().map(|pane| pane.1), normal_scrolls);
    assert_active(&mut workbench, true);
    workbench.f11();
    let entered = workbench.frames(28).pop().unwrap();
    assert!(entered.zen && !entered.busy);
    set_scrolls(&mut workbench.core, [410.0, 120.0]);
    workbench.pump();
    let zen = panes(&mut workbench.core);
    assert_ne!(zen[1].0, normal[1].0);
    assert_eq!(zen[1].1, 120.0);

    let (send, reply) = tokio::sync::oneshot::channel();
    workbench
        .shell
        .writing_modes
        .native_focus_reply
        .replace(Some(reply));
    let delayed = if immediate {
        send.send(true).unwrap();
        None
    } else {
        Some(send)
    };
    let capsule = workbench.capsule.expect("mounted exit capsule");
    assert!(
        workbench
            .core
            .component_event(capsule, EventKind::Press, &EventPayload::None)
    );
    workbench.focus.clear();
    let exit = workbench.frames(27).pop().unwrap();
    assert!(!exit.zen && exit.motion.is_none());
    assert_eq!(workbench.native.lock().unwrap().len(), 2);
    assert!(
        workbench
            .shell
            .writing_modes
            .native_focus_reply
            .borrow()
            .is_none()
    );
    assert_eq!(exit.busy, !immediate);
    assert!(workbench.focus.is_empty());
    let returned = panes(&mut workbench.core);
    assert_eq!(
        returned.each_ref().map(|pane| pane.0),
        normal.each_ref().map(|pane| pane.0)
    );
    assert_active(&mut workbench, true);

    if switch_group {
        let shell = workbench.shell.clone();
        inspect(&mut workbench.core, move || shell.focus_group(1));
        workbench.pump();
        assert_active(&mut workbench, false);
        assert!(!workbench.focus.is_empty());
        workbench.focus.clear();
        set_scrolls(&mut workbench.core, [510.0, 790.0]);
        workbench.pump();
    } else {
        assert_eq!(
            returned.each_ref().map(|pane| pane.1),
            normal_scrolls,
            "both scrolls must be restored as soon as the ordinary layout commits"
        );
        assert_eq!(returned, normal);
    }
    if focus_case == ExitFocusReply::AfterDeactivation {
        let shell = workbench.shell.clone();
        let (mut state, focus_epoch) = inspect(&mut workbench.core, move || {
            (
                shell.window.state().expect("mounted window state"),
                shell.goto_line.focus_epoch(),
            )
        });
        assert!(state.focused);
        state.focused = false;
        workbench.set_environment(Environment {
            window_state: Some(state),
            ..Workbench::environment(false)
        });
        workbench.pump();
        assert!(
            workbench.sample().busy,
            "the native reply must still be pending"
        );
        assert_active(&mut workbench, true);
        let shell = workbench.shell.clone();
        inspect(&mut workbench.core, move || {
            assert!(!shell.window.state().expect("mounted window state").focused);
            assert_eq!(shell.goto_line.focus_epoch(), focus_epoch);
        });
        assert!(workbench.focus.is_empty());
    }
    let before_reply = panes(&mut workbench.core);
    if let Some(send) = delayed {
        send.send(false).unwrap();
    }
    let finished = workbench.frames(5).pop().unwrap();
    assert!(!finished.zen && !finished.busy);
    assert_active(&mut workbench, !switch_group);
    assert_eq!(
        panes(&mut workbench.core).each_ref().map(|pane| pane.1),
        before_reply.each_ref().map(|pane| pane.1),
        "late focus reply overwrote the current scroll"
    );
    assert_eq!(panes(&mut workbench.core), before_reply);
    if focus_case == ExitFocusReply::Delayed {
        assert_eq!(workbench.focus, [right_focus]);
    } else {
        assert!(
            workbench.focus.is_empty(),
            "the late reply unexpectedly requested focus: {:?}",
            workbench.focus
        );
    }
}

fn capsule_exit_restores_the_committed_split_layout(reduce_in_flight: bool) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    for (foreground, new_focus) in [(true, false), (false, false), (true, true)] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        let mut workbench = Workbench::mount(clock, false, &root);
        workbench.frames(8);
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1100.0), px(720.0)));
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        window.visible = true;
        let mut environment = Environment {
            os: Os::Windows,
            window: bounds.size,
            window_state: Some(window),
            ..Default::default()
        };
        workbench.core.set_environment(environment.clone());
        let shell = workbench.shell.clone();
        inspect(&mut workbench.core, move || shell.focus_group(2));
        workbench.pump();
        let target = *workbench.focus.last().expect("right editor focus target");
        let shell = workbench.shell.clone();
        let docs = inspect(&mut workbench.core, move || {
            [shell.primary().unwrap(), shell.split.get().unwrap()]
        });
        let selections = [(1, 5), (9, 4)];
        let initial_scrolls = [410.0, 670.0];
        inspect(&mut workbench.core, {
            let docs = docs.clone();
            move || {
                for ((doc, (anchor, head)), scroll) in
                    docs.into_iter().zip(selections).zip(initial_scrolls)
                {
                    let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
                    editor.set_selection(anchor, head);
                    editor.set_scroll_top(scroll);
                }
            }
        });
        workbench.pump();
        let pane_views = |core: &mut Core<ApproxTextEngine>| {
            let docs = docs.clone();
            let views = inspect(core, move || {
                docs.map(|doc| {
                    let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
                    let selected = editor.selection();
                    (
                        doc.body.node().unwrap(),
                        editor.scroll_top(),
                        (selected.anchor, selected.head),
                    )
                })
            });
            views.map(|(node, scroll, selection)| (core.measure(node).unwrap(), scroll, selection))
        };
        let initial = pane_views(&mut workbench.core);
        assert_eq!(initial.map(|view| view.1), initial_scrolls);
        assert_eq!(initial.map(|view| view.2), selections);
        workbench.command(TOGGLE);
        workbench.frames(28);
        assert!(workbench.sample().zen);
        if !foreground {
            environment.window_state.as_mut().unwrap().focused = false;
            workbench.core.set_environment(environment.clone());
        }
        let shell = workbench.shell.clone();
        let right = docs[1].clone();
        inspect(&mut workbench.core, move || {
            assert!(shell.second_active.get());
            let editor = right.rich_reference.api::<RichEditorApi>().unwrap();
            editor.set_scroll_top(0.0);
            assert_eq!(editor.scroll_top(), 0.0);
        });
        let exit = now();
        let shell = workbench.shell.clone();
        let capsule = workbench.capsule.expect("mounted exit capsule button");
        assert!(
            workbench
                .core
                .component_event(capsule, EventKind::Press, &EventPayload::None)
        );
        workbench.pump();
        workbench.frames(18);
        let before = workbench.sample();
        assert!(!before.zen && before.busy && workbench.capsule.is_none());
        assert_eq!(workbench.native.lock().unwrap().len(), 2);
        if new_focus {
            let reading = shell.clone();
            let (host, epoch) = inspect(&mut workbench.core, move || {
                (
                    reading.draft_dialog_host.node().unwrap(),
                    reading.goto_line.focus_epoch(),
                )
            });
            let mut tab = KeyEvent::default();
            tab.key = "Tab".into();
            assert!(workbench.core.component_event(
                host,
                EventKind::KeyDown,
                &EventPayload::Key(tab)
            ));
            assert_ne!(
                inspect(&mut workbench.core, move || shell.goto_line.focus_epoch()),
                epoch
            );
        }
        workbench.focus.clear();
        let terminal = if reduce_in_flight {
            let frame = now();
            assert!(frame - exit < EXIT_DURATION);
            assert!(matches!(before.motion, Some(progress) if progress > 0.0));
            workbench.set_environment(Environment {
                reduce_motion: true,
                ..environment
            });
            let terminal = workbench.tick(frame, true);
            assert_eq!(terminal.time, before.time);
            terminal
        } else {
            workbench.tick(exit + Duration::from_nanos(385_478_400), true)
        };
        assert!(
            !terminal.zen && !terminal.busy && terminal.motion.is_none(),
            "exit reduce_in_flight={reduce_in_flight} did not settle the committed layout: {terminal:?}"
        );
        assert_eq!(workbench.native.lock().unwrap().len(), 2);
        assert_eq!(pane_views(&mut workbench.core), initial);
        let shell = workbench.shell.clone();
        assert!(inspect(&mut workbench.core, move || shell
            .second_active
            .get()));
        if foreground && !new_focus {
            assert_eq!(workbench.focus, [target]);
        } else {
            assert!(workbench.focus.is_empty());
        }
        eprintln!(
            "capsule exit foreground={foreground} new_focus={new_focus}: focus={:?}, scrolls={initial_scrolls:?}, selections={selections:?}",
            workbench.focus,
        );
    }
}

fn record_f11(command: &DesktopCommand, action: &mut Option<u32>) {
    if let DesktopCommand::SetMenu(items) = command {
        let f11 = Shortcut::parse("f11", false).unwrap();
        *action = items
            .as_deref()
            .and_then(|items| MenuItem::find_shortcut(items, &f11))
            .map(|entry| entry.id);
    }
}

fn is_outline_surface(props: &nsh_core::ViewProps) -> bool {
    props.test_id.as_deref() == Some(OUTLINE_SURFACE)
        && props.accessibility.label.as_deref() == Some("文档大纲")
}

fn focus_drawer_test_editor(workbench: &mut Workbench) -> (Rc<Document>, NodeId) {
    workbench.focus.clear();
    let shell = workbench.shell.clone();
    let doc = inspect(&mut workbench.core, move || {
        shell.focus_group(2);
        let doc = shell.current().expect("active right document");
        assert_eq!(doc.path.get().as_deref(), Some(Path::new("right.md")));
        assert!(doc.displayed_rich());
        doc
    });
    workbench.pump();
    let editor = *workbench.focus.last().expect("right editor focus request");
    assert!(workbench.core.measure(editor).is_some());
    workbench
        .core
        .set_states(editor, nsh_core::tailwind::state::FOCUSED);
    workbench.pump();
    assert!(inspect(&mut workbench.core, {
        let doc = doc.clone();
        move || doc.editing_focus.get() == Some(true)
    }));
    (doc, editor)
}

fn outline_drawer_frame(
    workbench: &mut Workbench,
    doc: Rc<Document>,
) -> (bool, Vec<(f32, f32)>, f32) {
    let shell = workbench.shell.clone();
    let (open, width) = inspect(&mut workbench.core, move || {
        assert!(shell.second_active.get());
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc));
        (outline_panel::drawer_open(&doc), shell.content_width())
    });
    let outlines = workbench
        .outline_surfaces
        .iter()
        .filter_map(|&id| workbench.core.measure(id))
        .map(|bounds| (bounds.page.x.0, bounds.frame.size.width.0))
        .collect();
    (open, outlines, width)
}

#[test]
fn zen_nonsearch_restores_the_right_outline_at_the_same_compact_width() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.set_client(420.0, WindowMode::Normal);
    workbench.pump();
    let (doc, _) = focus_drawer_test_editor(&mut workbench);

    assert_eq!(
        outline_drawer_frame(&mut workbench, doc.clone()),
        (false, vec![], 420.0)
    );
    workbench.command(crate::native_menu::OUTLINE_COMMAND);
    let normal = outline_drawer_frame(&mut workbench, doc.clone());
    let [surface] = normal.1.as_slice() else {
        panic!("expected one mounted right Outline surface: {normal:?}");
    };
    assert!(normal.0 && normal.2 == 420.0 && surface.0 > 210.0 && surface.1 > 100.0);

    workbench.f11();
    workbench.frames(28);
    let sample = workbench.sample();
    assert!(sample.zen && !sample.busy);
    let entered = outline_drawer_frame(&mut workbench, doc.clone());
    assert!(entered.1.is_empty() && entered.2 == 420.0);

    workbench.f11();
    workbench.frames(28);
    let sample = workbench.sample();
    assert!(!sample.zen && !sample.busy);
    let restored = outline_drawer_frame(&mut workbench, doc);
    eprintln!("Outline same width: normal={normal:?} Zen={entered:?} restored={restored:?}");
    assert_eq!(restored, normal, "the right Outline drawer must return");
}

fn explorer_drawer_frame(workbench: &mut Workbench, doc: Rc<Document>) -> (f32, bool, Option<f32>) {
    let shell = workbench.shell.clone();
    let (width, open, host) = inspect(&mut workbench.core, move || {
        assert!(shell.panel.get().is_empty() && !shell.toolbox_visible());
        assert!(shell.second_active.get());
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc));
        assert!(
            !shell.sidebar_focus.get(),
            "the editor owns the focus route"
        );
        (
            shell.content_width(),
            shell.compact_drawer.get(),
            shell.sidebar_host.node(),
        )
    });
    let width_of_host = host
        .and_then(|id| workbench.core.measure(id))
        .map(|bounds| bounds.frame.size.width.0);
    (width, open, width_of_host)
}

#[test]
fn zen_nonsearch_restores_the_explorer_drawer_after_crossing_the_breakpoint() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.set_client(560.0, WindowMode::Normal);
    workbench.handoff_widths = Some((1100.0, 560.0));
    workbench.pump();
    let (doc, editor) = focus_drawer_test_editor(&mut workbench);

    assert_eq!(
        explorer_drawer_frame(&mut workbench, doc.clone()),
        (560.0, false, None)
    );
    workbench.command("texzi.sidebar.toggle");
    let normal = explorer_drawer_frame(&mut workbench, doc.clone());
    assert!(normal.0 == 560.0 && normal.1 && normal.2.is_some_and(|width| width > 0.0));
    assert!(inspect(&mut workbench.core, {
        let doc = doc.clone();
        move || doc.editing_focus.get() == Some(true)
    }));

    workbench.f11();
    workbench.frames(28);
    let sample = workbench.sample();
    assert!(sample.zen && !sample.busy);
    let entered = explorer_drawer_frame(&mut workbench, doc.clone());
    assert!(entered.0 == 1100.0 && entered.2.is_none());
    assert_eq!(workbench.native.lock().unwrap().len(), 1);

    // Report a transient focused→unfocused change through the same Core focus
    // pump, so return must request the editor rather than pass on stale state.
    workbench.core.set_states(editor, 0);
    workbench.next();
    assert!(inspect(&mut workbench.core, {
        let doc = doc.clone();
        move || doc.editing_focus.get().is_none()
    }));
    workbench.focus.clear();
    workbench.f11();
    workbench.frames(28);
    let sample = workbench.sample();
    assert!(!sample.zen && !sample.busy);
    let restored = explorer_drawer_frame(&mut workbench, doc.clone());
    let calls: Vec<_> = workbench
        .native
        .lock()
        .unwrap()
        .iter()
        .map(|call| call.0)
        .collect();
    assert_eq!(calls, [true, false]);
    eprintln!(
        "Explorer resize: normal={normal:?} Zen={entered:?} restored={restored:?} focus={:?}",
        workbench.focus
    );
    assert_eq!(
        restored, normal,
        "the compact Explorer must return at 560 DIP"
    );
    assert_eq!(workbench.focus.last().copied(), Some(editor));
    workbench
        .core
        .set_states(editor, nsh_core::tailwind::state::FOCUSED);
    workbench.pump();
    assert!(inspect(&mut workbench.core, move || doc
        .editing_focus
        .get()
        == Some(true)));
}

#[test]
fn zen_nonsearch_outline_stays_hidden_for_escape_and_clears_on_group_change() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.set_client(420.0, WindowMode::Normal);
    workbench.pump();
    let (doc, _) = focus_drawer_test_editor(&mut workbench);
    workbench.command(crate::native_menu::OUTLINE_COMMAND);
    assert!(outline_drawer_frame(&mut workbench, doc.clone()).0);
    workbench.f11();
    workbench.frames(28);
    assert!(
        outline_drawer_frame(&mut workbench, doc.clone())
            .1
            .is_empty()
    );

    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.handle_escape());
    workbench.pump();
    workbench.frames(28);
    assert!(!workbench.sample().zen);
    assert!(outline_drawer_frame(&mut workbench, doc.clone()).0);

    workbench.f11();
    workbench.frames(28);
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.focus_group(1));
    workbench.pump();
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || {
        assert!(!shell.second_active.get());
        shell.focus_group(2);
    });
    workbench.pump();
    workbench.f11();
    workbench.frames(28);
    assert!(!workbench.sample().zen);
    assert!(!outline_drawer_frame(&mut workbench, doc).0);
}

#[test]
fn zen_nonsearch_explorer_keeps_normal_resize_and_explicit_search_behavior() {
    let runtime = folder_search_runtime();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    workbench.set_client(560.0, WindowMode::Normal);
    workbench.pump();
    let (doc, _) = focus_drawer_test_editor(&mut workbench);
    workbench.command("texzi.sidebar.toggle");
    assert!(explorer_drawer_frame(&mut workbench, doc.clone()).1);

    workbench.set_client(1100.0, WindowMode::Normal);
    workbench.pump();
    assert!(!explorer_drawer_frame(&mut workbench, doc.clone()).1);
    workbench.set_client(560.0, WindowMode::Normal);
    workbench.pump();
    let initially_closed = explorer_drawer_frame(&mut workbench, doc.clone());
    assert_eq!(initially_closed, (560.0, false, None));

    workbench.handoff_widths = Some((1100.0, 560.0));
    workbench.f11();
    workbench.frames(28);
    assert!(workbench.sample().zen);
    workbench.command(FOLDER_SEARCH);
    let shell = workbench.shell.clone();
    let input = inspect(&mut workbench.core, move || {
        assert!(shell.folder_search_visible());
        shell.folder_search_input.node().unwrap()
    });
    assert!(workbench.core.measure(input).is_some());

    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || shell.handle_escape());
    workbench.pump();
    workbench.frames(28);
    assert!(workbench.sample().zen);
    assert_eq!(
        explorer_drawer_frame(&mut workbench, doc.clone()),
        (1100.0, false, None)
    );

    workbench.f11();
    workbench.frames(28);
    assert!(!workbench.sample().zen);
    assert_eq!(explorer_drawer_frame(&mut workbench, doc), initially_closed);
}

#[test]
fn short_bookshelf_activity_rail_stays_at_title_edge_on_zen_start() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let root = Root::of::<ZenLayoutWorkbench>().tokens(crate::origami::initial_tokens());
    let mut workbench = Workbench::mount(clock, false, &root);
    let window = size(px(335.2), px(240.0));
    workbench.core.set_viewport(window);
    workbench.set_environment(Environment {
        window,
        pixel_ratio: 1.25,
        ..Workbench::environment(false)
    });
    let shell = workbench.shell.clone();
    inspect(&mut workbench.core, move || {
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
    });
    workbench.pump();
    let launcher = workbench.shell.library_launcher;
    let launcher = inspect(&mut workbench.core, move || {
        launcher.node().expect("activity rail")
    });
    let rail_y = |core: &Core<ApproxTextEngine>| core.measure(launcher).unwrap().page.y.0;
    let normal = rail_y(&workbench.core);
    assert!((normal - metric("title")).abs() <= 1.0);

    workbench.command(TOGGLE);
    let start = workbench.sample();
    assert!(!start.zen && start.busy && start.motion == Some(0.0));
    assert!(workbench.native.lock().unwrap().is_empty());
    let initial = rail_y(&workbench.core);
    let delivered = workbench.next();
    assert!(!delivered.zen && delivered.fractions[1] > 0.9);
    let first_frame = rail_y(&workbench.core);
    eprintln!(
        "short Bookshelf activity y: steady={normal}, zero-progress={initial}, first frame={first_frame}"
    );

    assert!(
        (initial - normal).abs() <= 0.8 && first_frame <= normal + 0.8,
        "the visible rail jumped below the title at Zen start"
    );
}
