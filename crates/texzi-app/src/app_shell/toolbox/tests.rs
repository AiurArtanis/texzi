use super::*;
use crate::{editor_owner::NativeView, table_controls::cell_position};
use nsh_base::{
    editor::ExternalEditKind,
    rich_editor::state::{KeyEvent as RichKeyEvent, TextSelection},
};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Op,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::{
    collections::BTreeMap,
    fs,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "windows")]
mod header_dwrite;
mod hover;
mod real_drag;

const LEFT: &str = concat!(
    "First paragraph.\r\n\r\n",
    "| A | B | C |\r\n| :--- | ---: | --- |\r\n",
    "| A1 | B1 | C1 |\r\n| A2 | B2 | C2 |\r\n\r\n",
    "Between tables.\n\n",
    "| X | Y |\n| --- | --- |\n| X1 | Y1 |\n\nLast paragraph.\n",
);
const RIGHT: &str = "Only the right pane's paragraph.\n";

thread_local! {
    static PANES: RefCell<Option<(Rc<Shell>, Rc<Document>, Rc<Document>)>> =
        const { RefCell::new(None) };
    static TOOLBOX_WIDTH: Cell<Option<Signal<f32>>> = const { Cell::new(None) };
}

#[component]
fn ToolWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let right = shell.add_with_mode(
        NativeView::fixture(RIGHT),
        Some(r"C:\texzi-test\right.md".into()),
        Some(true),
    );
    let left = shell.add_with_mode(
        NativeView::fixture(LEFT),
        Some(r"C:\texzi-test\left.md".into()),
        Some(true),
    );
    let right = shell.mount_split(&right, false).unwrap();
    right.gate.to_rich();
    shell.toolbox_open.set(true);
    let width = signal(226.0);
    TOOLBOX_WIDTH.set(Some(width));
    PANES.with(|panes| panes.replace(Some((shell.clone(), left, right))));
    view()
        .size_full()
        .flex_row()
        .child(
            view()
                .w(move || px(width.get()))
                .flex_shrink_0()
                .child(panel(shell.clone())),
        )
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .child(super::super::groups(shell)),
        )
}

#[derive(Debug)]
struct ButtonState {
    disabled: bool,
    hint: Option<String>,
    description: Option<String>,
}

#[derive(Default)]
struct Labels {
    styles: BTreeMap<NodeId, Box<nsh_core::ViewStyle>>,
    keys: Option<std::sync::Arc<nsh_core::keymap::Keymap>>,
    names: BTreeMap<NodeId, String>,
    buttons: BTreeMap<NodeId, ButtonState>,
    visible_text: BTreeMap<NodeId, String>,
    parents: BTreeMap<NodeId, NodeId>,
    icons: BTreeMap<NodeId, Arc<nsh_core::canvas::Drawing>>,
    menu: Arc<[nsh_core::desktop::MenuItem]>,
}

impl Labels {
    fn one(&self, label: &str) -> NodeId {
        let matches: Vec<_> = self
            .names
            .iter()
            .filter(|(_, value)| *value == label)
            .collect();
        assert_eq!(matches.len(), 1, "{label}: {:?}", self.names);
        *matches[0].0
    }

    fn lacks(&self, label: &str) -> bool {
        !self.names.values().any(|value| value == label)
    }

    fn button_state(&self, id: NodeId) -> &ButtonState {
        self.buttons.get(&id).expect("mounted button ViewProps")
    }

    /// The ink of the icon inside `button`.
    fn ink(&self, button: NodeId) -> nsh_core::Color {
        use nsh_core::canvas::{CanvasOp, Paint};
        let inside = |id: NodeId| {
            std::iter::successors(Some(id), |id| self.parents.get(id).copied())
                .any(|id| id == button)
        };
        let icons: Vec<_> = self.icons.iter().filter(|(id, _)| inside(**id)).collect();
        assert_eq!(icons.len(), 1, "one icon");
        let mut strokes = icons[0].1.ops.iter().filter_map(|op| match op {
            CanvasOp::StrokeStyle(Paint::Color(ink)) => Some(*ink),
            _ => None,
        });
        let ink = strokes.next().unwrap();
        assert!(strokes.all(|other| other == ink), "one ink");
        ink
    }

    fn renders(&self, value: &str) -> bool {
        self.visible_text.values().any(|text| text == value)
    }
}

fn settle(core: &mut Core<ApproxTextEngine>, labels: &mut Labels) {
    settle_events(core, labels, Instant::now, |_, _| {});
}

fn settle_events(
    core: &mut Core<ApproxTextEngine>,
    labels: &mut Labels,
    at: impl Fn() -> Instant,
    mut observe: impl FnMut(NodeId, EventKind),
) {
    for _ in 0..12 {
        core.run_component_tasks();
        core.run_frame(at());
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewStyle { id, style } => {
                        labels.styles.insert(id, style);
                    }
                    MountItem::AccessibilityLabel { id, label } => {
                        if let Some(label) = label {
                            labels.names.insert(id, label.to_string());
                        } else {
                            labels.names.remove(&id);
                        }
                    }
                    MountItem::Keymap(keys) => labels.keys = Some(keys),
                    MountItem::Canvas { id, drawing } => {
                        labels.icons.insert(id, drawing);
                    }
                    MountItem::Command {
                        command: nsh_core::Command::Desktop(command),
                        ..
                    } => {
                        if let nsh_core::desktop::DesktopCommand::PopupMenu { items, .. } = *command
                        {
                            labels.menu = items;
                        }
                    }
                    MountItem::ViewProps { id, props } => {
                        if let Some(label) = props
                            .accessibility
                            .label
                            .as_deref()
                            .or(props.test_id.as_deref())
                        {
                            labels.names.insert(id, label.to_owned());
                        } else {
                            labels.names.remove(&id);
                        }
                        let accessibility = props.accessibility;
                        if accessibility.role == AccessibilityRole::Button {
                            labels.buttons.insert(
                                id,
                                ButtonState {
                                    disabled: accessibility.state.disabled,
                                    hint: accessibility.hint.as_deref().map(str::to_owned),
                                    description: accessibility
                                        .description
                                        .as_deref()
                                        .map(str::to_owned),
                                },
                            );
                        } else {
                            labels.buttons.remove(&id);
                        }
                    }
                    MountItem::Delete { id } => {
                        labels.styles.remove(&id);
                        labels.names.remove(&id);
                        labels.buttons.remove(&id);
                        labels.visible_text.remove(&id);
                        labels.parents.remove(&id);
                        labels.icons.remove(&id);
                    }
                    MountItem::Insert { parent, child, .. } => {
                        labels.parents.insert(child, parent);
                    }
                    MountItem::Remove { id } => {
                        labels.parents.remove(&id);
                    }
                    MountItem::Text { id, text, .. } => {
                        labels.visible_text.insert(id, text.text.clone());
                    }
                    _ => {}
                }
            }
        }
        let mut events = Vec::new();
        core.take_events(&mut events);
        for event in events {
            match event {
                JsEvent::Event(
                    id,
                    kind @ (EventKind::Layout
                    | EventKind::TextLayout
                    | EventKind::MouseEnter
                    | EventKind::MouseLeave
                    | EventKind::Show
                    | EventKind::Dismiss),
                    payload,
                ) => {
                    observe(id, kind);
                    core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => {
                    core.component_layout(host, id, &listener, frame);
                }
                _ => {}
            }
        }
    }
}

thread_local! {
    static ACCELERATOR_TIER: Cell<Option<Signal<f32>>> = const { Cell::new(None) };
}

#[component]
fn ToolboxAcceleratorFixture() -> impl IntoElement {
    let width = signal(226.0);
    let tier = signal(ToolboxTier::Full);
    let measured = Cell::new(None::<ToolboxTier>);
    ACCELERATOR_TIER.set(Some(width));
    let registry = crate::native_menu::commands();
    let cut = registry
        .iter()
        .find(|command| command.id == "texzi.edit.cut")
        .and_then(displayed_key)
        .unwrap();
    let with_key = element_ref();
    let no_key = element_ref();
    view()
        .w(move || px(width.get()))
        .on_layout(move |bounds: &Bounds<Points>| {
            let mode = ToolboxTier::measure(bounds.size.width.0, measured.get());
            measured.set(Some(mode));
            tier.set(mode);
        })
        .child(
            toolbox_grid(tier, true)
                .child(
                    toolbox_button("剪切", "cut", Some(cut), tier, computed(|| None))
                        .element_ref(&with_key)
                        .on_layout(toolbox_accelerator(with_key, Some(Arc::from(cut)))),
                )
                .child(
                    toolbox_button("删除当前行", "row-delete", None, tier, computed(|| None))
                        .element_ref(&no_key)
                        .on_layout(toolbox_accelerator(no_key, None)),
                ),
        )
}

#[test]
fn mounted_toolbox_keeps_pending_accelerators_across_all_three_tiers() {
    let size = Size::new(px(640.0), px(480.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<ToolboxAcceleratorFixture>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let pending = core.take_main_thread_tasks();
    assert_eq!(pending.len(), 2);
    let keyed = labels.one("剪切");
    let unkeyed = labels.one("删除当前行");
    assert!(labels.renders("Ctrl+X"));
    assert_eq!(labels.button_state(keyed).hint.as_deref(), Some("Ctrl+X"));
    assert_eq!(labels.button_state(unkeyed).hint, None);

    let width = ACCELERATOR_TIER.take().unwrap();
    for (w, keycap, caption) in [
        (196.0, false, true),
        (112.0, false, false),
        (226.0, true, true),
    ] {
        run(&mut core, move || width.set(w));
        settle(&mut core, &mut labels);
        assert!(core.take_main_thread_tasks().is_empty(), "{w} DIP");
        assert_eq!(labels.one("剪切"), keyed);
        assert_eq!(labels.one("删除当前行"), unkeyed);
        assert_eq!(labels.renders("Ctrl+X"), keycap, "{w} DIP");
        assert_eq!(labels.renders("剪切"), caption, "{w} DIP");
        assert_eq!(labels.button_state(keyed).hint.as_deref(), Some("Ctrl+X"));
        assert_eq!(labels.button_state(unkeyed).hint, None);
    }

    // An unrun engine task reports Dropped. Keep both requests alive for
    // the width changes above, then exercise the retry on the next layout.
    drop(pending);
    core.run_component_tasks();
    run(&mut core, move || width.set(196.0));
    settle(&mut core, &mut labels);
    assert_eq!(core.take_main_thread_tasks().len(), 2);
}

#[test]
fn mounted_toolbox_follows_the_sidebar_width_and_preserves_command_identity() {
    let size = Size::new(px(1280.0), px(720.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let width = TOOLBOX_WIDTH.take().unwrap();
    let cut = labels.one("剪切");
    let copy = labels.one("复制");
    // Catalog commands stay pressable, so a press can explain the reason.
    let header = labels.one("选区和光标 · 17");
    assert!(core.component_event(header, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut labels);
    let plain_only = labels.button_state(labels.one("选择上一个相同内容"));
    assert!(!plain_only.disabled && plain_only.hint.is_some());
    for id in [cut, copy] {
        let widths = &labels.styles[&id].borders.widths;
        assert_eq!(
            [widths.top, widths.right, widths.bottom, widths.left],
            [px(1.0); 4]
        );
    }
    let cut_key = crate::native_menu::commands()
        .iter()
        .find(|command| command.id == "texzi.edit.cut")
        .and_then(displayed_key)
        .unwrap()
        .to_owned();

    for (sidebar, shortcut, name) in [
        (226.0, true, true),
        (219.0, true, true),
        (216.0, true, true),
        (215.0, false, true),
        (223.0, false, true),
        (224.0, true, true),
        (160.0, false, true),
        (159.0, false, false),
        (167.0, false, false),
        (168.0, false, true),
    ] {
        run(&mut core, move || width.set(sidebar));
        settle(&mut core, &mut labels);
        assert_eq!(labels.renders(&cut_key), shortcut, "{sidebar} DIP");
        assert_eq!(labels.renders("剪切"), name, "{sidebar} DIP");
        assert_eq!(labels.one("剪切"), cut, "{sidebar} DIP");
        assert_eq!(labels.one("复制"), copy, "{sidebar} DIP");
        assert!(
            labels
                .button_state(cut)
                .hint
                .as_deref()
                .is_some_and(|hint| hint.contains(&cut_key))
        );
        if !name {
            let a = core.measure(cut).unwrap();
            let b = core.measure(copy).unwrap();
            assert_eq!(a.frame.size, Size::new(px(34.0), px(34.0)));
            assert_eq!(b.frame.size, a.frame.size);
            assert_eq!(a.page.y, b.page.y);
            assert_eq!(b.page.x - a.page.x, px(40.0));
            assert!(labels.renders("剪贴"));
        }
    }
    let (_, left, _) = PANES.with(|panes| panes.take().unwrap());
    run(&mut core, move || width.set(164.0));
    set_cell(&mut core, &left, 1, 1, 1);
    settle(&mut core, &mut labels);
    let row_source = labels.button_state(labels.one("编辑整行源码"));
    assert!(row_source.disabled);
    assert!(row_source.hint.as_deref().unwrap().contains("#330"));
    let before = core.measure(labels.one("前插一行")).unwrap();
    let after = core.measure(labels.one("后插一行")).unwrap();
    let delete = core.measure(labels.one("删除当前行")).unwrap();
    assert_eq!(before.page.y, after.page.y);
    assert!(delete.page.y > before.page.y);
    assert_eq!(
        delete.frame.size.width,
        before.frame.size.width + after.frame.size.width + px(6.0)
    );
    let caption_width = |labels: &Labels, core: &Core<ApproxTextEngine>| {
        let (id, _) = labels
            .visible_text
            .iter()
            .find(|(_, text)| text.as_str() == "前插一行")
            .unwrap();
        core.measure(*id).unwrap().frame.size.width
    };
    let medium_caption = caption_width(&labels, &core);
    run(&mut core, move || width.set(226.0));
    settle(&mut core, &mut labels);
    assert_eq!(medium_caption, caption_width(&labels, &core));
}

fn run(core: &mut Core<ApproxTextEngine>, action: impl FnOnce() + 'static) {
    inspect(core, action);
}

fn inspect<T: 'static>(
    core: &mut Core<ApproxTextEngine>,
    action: impl FnOnce() -> T + 'static,
) -> T {
    let completed = Rc::new(RefCell::new(None));
    let result = completed.clone();
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            result.replace(Some(action()));
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    completed
        .take()
        .expect("the workbench observation completed")
}

fn set_cell(
    core: &mut Core<ApproxTextEngine>,
    doc: &Rc<Document>,
    block: usize,
    row: usize,
    column: usize,
) {
    let doc = doc.clone();
    run(core, move || {
        let session = doc.gate.session();
        let state = session.state();
        let position = cell_position(state.doc(), block, row, column).unwrap();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), position, None));
        session.dispatch(tr).unwrap();
    });
}

fn bytes(doc: &Document) -> Vec<u8> {
    doc.source.inspect(|store, id| {
        store
            .snapshot(store.view(id).unwrap().doc)
            .unwrap()
            .body
            .to_utf8()
    })
}

#[test]
fn mounted_toolbox_and_ring_follow_active_cell_and_keep_the_other_group_unchanged() {
    let size = Size::new(px(1280.0), px(720.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let (shell, left, right) = PANES.with(|panes| panes.take().unwrap());
    assert!(labels.lacks("后插一行"));
    assert!(labels.lacks("texzi.table-tools.active-cell"));

    set_cell(&mut core, &left, 1, 1, 1);
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R2 · C2]");
    let ring = core
        .measure(labels.one("texzi.table-tools.active-cell"))
        .unwrap();

    let keyboard_target = left.clone();
    run(&mut core, move || {
        let session = keyboard_target.gate.session();
        let state = session.state();
        let event = RichKeyEvent::new("Enter");
        assert!(state.plugins().iter().any(|plugin| {
            plugin.handle_key_down(&state, &event, &mut |tr| session.dispatch(tr).unwrap())
        }));
    });
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R3 · C2]");
    let moved = core
        .measure(labels.one("texzi.table-tools.active-cell"))
        .unwrap();
    assert!(moved.page.y > ring.page.y);
    assert_eq!(moved.page.x, ring.page.x);

    set_cell(&mut core, &left, 3, 0, 0);
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R1 · C1]");
    assert_ne!(
        core.measure(labels.one("texzi.table-tools.active-cell"))
            .unwrap()
            .page,
        moved.page,
    );

    let group = shell.clone();
    run(&mut core, move || group.focus_group(2));
    settle(&mut core, &mut labels);
    assert!(labels.lacks("后插一行"));
    assert!(labels.lacks("texzi.table-tools.active-cell"));

    run(&mut core, move || shell.focus_group(1));
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R1 · C1]");
    let append = labels.one("后插一行");
    assert!(core.component_event(append, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut labels);
    // The new source line uses the document's dominant CRLF. The
    // existing table and neighboring LF lines must remain byte-identical.
    let expected = LEFT.replacen("| X1 | Y1 |", "|  |  |\r\n| X1 | Y1 |", 1);
    assert_eq!(bytes(&left), expected.as_bytes());
    assert_eq!(bytes(&right), RIGHT.as_bytes());

    let undo_target = left.clone();
    run(&mut core, move || {
        undo_target.gate.shell_history(true).unwrap()
    });
    assert_eq!(bytes(&left), LEFT.as_bytes());
    assert_eq!(bytes(&right), RIGHT.as_bytes());
}

#[test]
fn tiers_hold_four_dips_on_both_sides_of_each_limit() {
    use ToolboxTier::{Full, Labels as Names, Tiles};
    for (width, previous, expected) in [
        (220.0, None, Full),
        (219.9, None, Names),
        (164.0, None, Names),
        (163.9, None, Tiles),
        (216.0, Some(Full), Full),
        (215.9, Some(Full), Names),
        (223.9, Some(Names), Names),
        (224.0, Some(Names), Full),
        (160.0, Some(Names), Names),
        (159.9, Some(Names), Tiles),
        (167.9, Some(Tiles), Tiles),
        (168.0, Some(Tiles), Names),
        (223.9, Some(Tiles), Names),
        (224.0, Some(Tiles), Full),
        (160.0, Some(Full), Names),
        (159.9, Some(Full), Tiles),
    ] {
        let tier = ToolboxTier::measure(width, previous);
        assert_eq!(tier, expected, "{width} from {previous:?}");
    }
}

#[test]
fn every_group_folds_from_its_header_and_remembers_it() {
    let size = Size::new(px(1280.0), px(2400.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let (shell, ..) = PANES.take().unwrap();
    for group in crate::toolbox_catalog::Group::ALL {
        let tools: Vec<_> = crate::toolbox_catalog::TOOLS
            .iter()
            .filter(|tool| tool.group == group)
            .collect();
        let pinned = |id| crate::toolbox_catalog::DEFAULT_PINS.contains(&id);
        let first = tools.iter().find(|tool| !pinned(tool.id)).unwrap().title();
        let header = labels.one(&format!("{} · {}", group.title(), tools.len()));
        let open = !labels.lacks(first);
        let starts_open = matches!(group.key(), "lines" | "clean");
        assert_eq!(open, starts_open, "{first}");
        assert_eq!(core.measure(header).unwrap().frame.size.height, px(28.0));
        for shown in [!open, open] {
            assert!(core.component_event(header, EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut labels);
            assert_eq!(!labels.lacks(first), shown, "{first}");
            let saved = shell.settings.clone();
            let saved = inspect(&mut core, move || saved.toolbox_expanded());
            let section = crate::settings::toolbox::Section::Group(group);
            assert_eq!(saved.contains(&section), shown, "{first}");
        }
    }
}

/// Mounts the toolbox with every command of the group of `id` in view.
fn opened(
    id: &str,
) -> (
    Core<ApproxTextEngine>,
    Labels,
    Rc<Shell>,
    tokio::runtime::Runtime,
) {
    use crate::toolbox_catalog::{TOOLS, Tier, tool_by_id};
    let size = Size::new(px(1280.0), px(2400.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    core.set_task_runtime(runtime.handle().clone());
    let mut labels = Labels::default();
    {
        let _entered = runtime.enter();
        core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
        settle(&mut core, &mut labels);
        let group = tool_by_id(id).unwrap().group;
        let tools = || TOOLS.iter().filter(|tool| tool.group == group);
        let more = tools().filter(|tool| tool.tier == Tier::More).count();
        let more = crate::i18n::format("toolbox.more", &[("count", &more)]);
        for label in [
            format!("{} · {}", group.title(), tools().count()),
            format!("{more} · {}", group.title()),
        ] {
            let button = labels.one(&label);
            assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut labels);
        }
    }
    let (shell, ..) = PANES.take().unwrap();
    (core, labels, shell, runtime)
}

#[test]
fn heading_rows_show_their_level_in_the_ink_of_the_icon() {
    let (mut core, labels, _shell, runtime) = opened("texzi.markdown.heading1");
    let _entered = runtime.enter();
    let mut seen = Vec::new();
    for level in 1..=6 {
        let id = format!("texzi.markdown.heading{level}");
        let tool = crate::toolbox_catalog::tool_by_id(&id).unwrap();
        let ink = labels.ink(labels.one(tool.title()));
        let (_, token) = crate::origami::heading_tokens(level);
        let expected = inspect(&mut core, move || crate::origami::current_color(token));
        assert_eq!(ink, expected.into(), "{id}");
        assert!(!seen.contains(&ink), "{id}");
        seen.push(ink);
    }
}

#[test]
fn only_registered_rows_offer_to_record_a_shortcut() {
    use nsh_core::{ContextMenuEvent, desktop::MenuItem};
    let item = crate::i18n::text("toolbox.setShortcut");
    // The last command is registered, but rich text cannot run it now.
    for (prefix, count) in [
        ("texzi.markdown.heading", 6),
        ("texzi.multicursor.above", 1),
    ] {
        let tools: Vec<_> = crate::toolbox_catalog::TOOLS
            .iter()
            .filter(|tool| tool.id.starts_with(prefix))
            .collect();
        assert_eq!(tools.len(), count);
        let (mut core, mut labels, shell, runtime) = opened(tools[0].id);
        let _entered = runtime.enter();
        for tool in tools {
            let row = labels.one(tool.title());
            let at = point(px(4.0), px(4.0));
            let page = core.measure(row).unwrap().page + at;
            labels.menu = Arc::default();
            assert!(core.component_event(
                row,
                EventKind::ContextMenu,
                &EventPayload::ContextMenu(ContextMenuEvent::new(
                    at,
                    page,
                    Default::default(),
                    None
                )),
            ));
            settle(&mut core, &mut labels);
            let offered = labels.menu.iter().find_map(|entry| match entry {
                MenuItem::Action(action) if action.label == item => Some(action.enabled),
                _ => None,
            });
            assert_eq!(offered, Some(tool.registered()), "{}", tool.id);
            // The same rule holds for every other way to start recording.
            let shell = shell.clone();
            let recording = inspect(&mut core, move || {
                shell.settings_view.record_at(tool.id, (0, 0));
                let recording = shell.settings_view.recording();
                shell.settings_view.cancel_recording();
                recording
            });
            assert_eq!(recording, tool.registered().then_some(tool.id));
        }
    }
}

#[test]
fn unavailable_rows_explain_themselves_and_search_finds_commands_by_pinyin() {
    let size = Size::new(px(1280.0), px(720.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let (_, left, _) = PANES.take().unwrap();
    let press = |core: &mut Core<ApproxTextEngine>, labels: &mut Labels, id| {
        assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
        settle(core, labels);
    };

    // Physical lines do not exist in rich text, so the row offers plain text.
    let reason = crate::i18n::text("tool.physicalLines");
    let header = labels.one("选区和光标 · 17");
    press(&mut core, &mut labels, header);
    let row = labels.one("在上方添加光标");
    press(&mut core, &mut labels, row);
    assert!(labels.renders(reason));
    press(&mut core, &mut labels, row);
    assert!(!labels.renders(reason));
    assert_eq!(bytes(&left), LEFT.as_bytes());
    press(&mut core, &mut labels, header);

    let field = labels.one(crate::i18n::text("toolbox.filter"));
    let mut search = |text: &str| {
        core.component_event(
            field,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: text.into(),
                count: 1,
            },
        );
        settle(&mut core, &mut labels);
        let found = |label| !labels.lacks(label);
        (
            found("去除行尾空白"),
            found("剪切"),
            labels.renders(crate::i18n::text("toolbox.noResults")),
        )
    };
    assert_eq!(search("quchu"), (true, false, false));
    assert_eq!(search("texzi.edit.cut"), (false, true, false));
    assert_eq!(search("没有这个命令"), (false, false, true));
    assert_eq!(search(" "), (true, true, false));
}

#[test]
fn mounted_toolbar_applies_two_formats_to_the_same_right_group_selection_and_opens_both_link_forms()
{
    let size = Size::new(px(1280.0), px(720.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let (shell, left, right) = PANES.with(|panes| panes.take().unwrap());

    let right_button = |core: &Core<ApproxTextEngine>, labels: &Labels, label: &str| {
        let buttons: Vec<_> = labels
            .names
            .iter()
            .filter(|(_, value)| *value == label)
            .collect();
        assert_eq!(buttons.len(), 2, "{label}: {:?}", labels.names);
        *buttons
            .into_iter()
            .max_by(|(a, _), (b, _)| {
                core.measure(**a)
                    .unwrap()
                    .page
                    .x
                    .0
                    .total_cmp(&core.measure(**b).unwrap().page.x.0)
            })
            .unwrap()
            .0
    };
    let select = |core: &mut Core<ApproxTextEngine>, head| {
        let doc = right.clone();
        run(core, move || {
            let session = doc.gate.session();
            let state = session.state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), 5, Some(head)));
            session.dispatch(tr).unwrap();
        });
    };

    select(&mut core, 1);
    settle(&mut core, &mut labels);
    for label in ["粗体", "斜体"] {
        let button = right_button(&core, &labels, label);
        assert!(core.component_event(button, EventKind::PressDown, &EventPayload::None));
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);
        let state = right.gate.session().state();
        assert_eq!(
            (state.selection().anchor(), state.selection().head()),
            (5, 1)
        );
        assert_eq!(bytes(&left), LEFT.as_bytes());
    }

    let state = right.gate.session().state();
    let marks = state.doc().child(0).child(0).marks();
    assert!(marks.iter().any(|mark| mark.ty().name() == "bold"));
    assert!(marks.iter().any(|mark| mark.ty().name() == "italic"));
    for (expected, active_marks) in [
        (RIGHT.replacen("Only", "**Only**", 1), 1),
        (RIGHT.to_owned(), 0),
    ] {
        let editing = right.clone();
        run(&mut core, move || editing.gate.shell_history(true).unwrap());
        let state = right.gate.session().state();
        assert_eq!(state.doc().child(0).child(0).marks().len(), active_marks);
        assert_eq!(bytes(&right), expected.as_bytes());
    }

    for head in [1, 5] {
        select(&mut core, head);
        settle(&mut core, &mut labels);
        let link = right_button(&core, &labels, "插入或编辑链接");
        assert!(core.component_event(link, EventKind::Press, &EventPayload::None));
        let current = shell.clone();
        let editing = right.clone();
        run(&mut core, move || {
            assert!(current.second_active.get());
            assert!(editing.controls.resources.open.get());
            editing.controls.resources.cancel();
        });
        assert_eq!(bytes(&right), RIGHT.as_bytes());
    }
}

const RESTORED_SOURCE: &str = "Only this word is selected.\r\n\r\n同段后方与混合行尾保留。\n";
const RESTORED_NEIGHBOR: &str = "\u{feff}# 邻档\r\n\r\n不参与此场编辑。\n";
const TARGET_FILE: &str = "QA96 格式原稿.md";
const NEIGHBOR_FILE: &str = "QA96 独立邻档.md";
const BOLD_COMMAND: &str = "texzi.markdown.bold";
const ITALIC_COMMAND: &str = "texzi.markdown.italic";

thread_local! {
    static TOOLBAR_FOLDER: RefCell<Option<(PathBuf, bool)>> = const { RefCell::new(None) };
    static RESTORED_TOOLBAR: RefCell<Option<RestoredDocuments>> = const { RefCell::new(None) };
}

struct RestoredDocuments {
    shell: Rc<Shell>,
    target: Rc<Document>,
    neighbor: Rc<Document>,
}

#[component]
fn RestoredToolbarWorkbench() -> impl IntoElement {
    use super::super::{render_shell, session_recovery::EditorView, tab_actions, tab_drag};

    let (folder, split) = TOOLBAR_FOLDER.with(|value| value.take().unwrap());
    let shell = Shell::new();
    assert!(
        shell
            .settings
            .apply(settings::AUTO_SAVE, None, Some("off".into()),)
    );
    shell.sidebar.set(false);
    let neighbor = shell
        .open_canonical_with_view(
            folder.join(NEIGHBOR_FILE),
            Some(EditorView::for_pending(true, None)),
        )
        .unwrap();
    let recovery: EditorView = serde_json::from_value(serde_json::json!({
        "rich": true,
        "wrap": null,
        "tabs": null,
        "scroll": null,
        "selection": [[[4, 0]], 0]
    }))
    .unwrap();
    let target = shell
        .open_canonical_with_view(folder.join(TARGET_FILE), Some(recovery))
        .unwrap();
    if split {
        shell.request_tab_split(
            tab_actions::Target::Document(neighbor.id),
            tab_drag::Edge::Left,
        );
    }
    RESTORED_TOOLBAR.with(|value| {
        value.replace(Some(RestoredDocuments {
            shell: shell.clone(),
            target,
            neighbor,
        }))
    });
    render_shell(shell)
}

struct DiskFixture(PathBuf);

impl DiskFixture {
    fn setup() -> Self {
        let file = std::env::temp_dir().join(format!(
            "texzi-toolbar-recovery-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&file).unwrap();
        let temporary = Self(file.canonicalize().unwrap());
        fs::write(temporary.0.join(TARGET_FILE), RESTORED_SOURCE.as_bytes()).unwrap();
        fs::write(
            temporary.0.join(NEIGHBOR_FILE),
            RESTORED_NEIGHBOR.as_bytes(),
        )
        .unwrap();
        temporary
    }
}

impl Drop for DiskFixture {
    fn drop(&mut self) {
        for filename in [TARGET_FILE, NEIGHBOR_FILE] {
            let _ = fs::remove_file(self.0.join(filename));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

#[derive(Debug)]
struct FormatContext {
    source_revision: u64,
    rich_revision: u64,
    same_tree: Option<bool>,
    selected: (usize, usize),
    direct: BTreeMap<&'static str, Result<(), String>>,
    status: String,
}

fn format_context(
    core: &mut Core<ApproxTextEngine>,
    shell: &Rc<Shell>,
    doc: &Rc<Document>,
) -> FormatContext {
    let shell = shell.clone();
    let doc = doc.clone();
    inspect(core, move || {
        assert!(
            shell
                .current()
                .is_some_and(|shown| Rc::ptr_eq(&shown, &doc))
        );
        assert!(!shell.second_active.get());
        assert!(doc.displayed_rich());
        let snapshot = doc.source.snapshot().unwrap();
        let state = doc.gate.session().state();
        FormatContext {
            source_revision: snapshot.revision,
            rich_revision: state.revision(),
            same_tree: doc
                .gate
                .with_visible_projection(snapshot.revision, |projection| {
                    state.doc() == &projection.doc
                }),
            selected: (state.selection().anchor(), state.selection().head()),
            direct: crate::rich_commands::availability_all(
                &doc.gate,
                &doc.source,
                doc.editable_body_ready(),
                &[BOLD_COMMAND, ITALIC_COMMAND],
            ),
            status: doc.gate.status.get(),
        }
    })
}

fn history(doc: &Document) -> (usize, usize) {
    doc.source
        .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap())
}

fn save_toolbar_file(
    core: &mut Core<ApproxTextEngine>,
    labels: &mut Labels,
    shell: &Rc<Shell>,
    doc: &Document,
    path: &Path,
    expected: &[u8],
) {
    let action = shell.clone();
    run(core, move || action.run("texzi.file.save"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        settle(core, labels);
        if fs::read(path).is_ok_and(|saved| saved == expected) && !doc.source.is_dirty().unwrap() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Save did not publish clean bytes: {:?}",
            fs::read(path)
        );
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn mount_restored_toolbar(
    fixture: &DiskFixture,
    split: bool,
    runtime: &tokio::runtime::Runtime,
) -> (Core<ApproxTextEngine>, Labels, RestoredDocuments) {
    TOOLBAR_FOLDER.with(|value| value.replace(Some((fixture.0.clone(), split))));
    let size = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<RestoredToolbarWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let documents = RESTORED_TOOLBAR.with(|value| value.take().expect("restored workbench"));
    (core, labels, documents)
}

#[test]
fn restored_selection_keeps_mounted_format_buttons_enabled_for_two_semantic_presses() {
    let fixture = DiskFixture::setup();
    let file = fixture.0.join(TARGET_FILE);
    let neighbor = fixture.0.join(NEIGHBOR_FILE);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let (mut core, mut labels, documents) = mount_restored_toolbar(&fixture, false, &runtime);
    let RestoredDocuments {
        shell, target: doc, ..
    } = documents;

    let expected = |markdown: &str| RESTORED_SOURCE.replacen("Only", markdown, 1).into_bytes();
    assert_eq!(history(&doc), (0, 0));

    let anchors = ["粗体", "斜体"].map(|label| {
        let button = labels.one(label);
        (button, core.measure(button).unwrap().page.x)
    });
    for (label, command, spelling, depth) in [
        ("粗体", BOLD_COMMAND, "**Only**", 1),
        ("斜体", ITALIC_COMMAND, "***Only***", 2),
    ] {
        let button = labels.one(label);
        let mounted = labels.button_state(button);
        let context = format_context(&mut core, &shell, &doc);
        eprintln!("{label} before Press: {mounted:?}; {context:?}");
        assert_eq!(context.same_tree, Some(true), "{context:?}");
        assert_eq!(context.selected, (5, 1));
        assert_eq!(context.direct[command], Ok(()), "{context:?}");
        assert!(
            !mounted.disabled && mounted.hint.is_none() && mounted.description.is_none(),
            "native {label} cannot be invoked: {mounted:?}; {context:?}"
        );

        // UIA Invoke supplies Press without a paired pointer-down event.
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);
        for (node, x) in anchors {
            assert_eq!(core.measure(node).expect("same toolbar button").page.x, x);
        }
        let after = format_context(&mut core, &shell, &doc);
        eprintln!("{label} after Press: {after:?}");
        assert_eq!(after.selected, (5, 1), "{after:?}");
        assert!(
            after.source_revision > context.source_revision
                && after.rich_revision > context.rich_revision
                && after.same_tree == Some(true),
            "{after:?}"
        );
        assert_eq!(after.status, "", "{after:?}");
        assert_eq!(history(&doc), (depth, 0));
        assert_eq!(bytes(&doc), expected(spelling));
        assert_eq!(fs::read(&file).unwrap(), RESTORED_SOURCE.as_bytes());
        assert_eq!(fs::read(&neighbor).unwrap(), RESTORED_NEIGHBOR.as_bytes());
    }

    save_toolbar_file(
        &mut core,
        &mut labels,
        &shell,
        &doc,
        &file,
        &expected("***Only***"),
    );
    for (spelling, depth) in [("**Only**", (1, 1)), ("Only", (0, 2))] {
        let action = shell.clone();
        run(&mut core, move || action.run("texzi.edit.undo"));
        settle(&mut core, &mut labels);
        assert_eq!(history(&doc), depth);
        assert_eq!(bytes(&doc), expected(spelling));
        let restored = format_context(&mut core, &shell, &doc);
        assert_eq!(restored.same_tree, Some(true), "{restored:?}");
        for (label, command) in [("粗体", BOLD_COMMAND), ("斜体", ITALIC_COMMAND)] {
            assert_eq!(restored.direct[command], Ok(()), "{restored:?}");
            assert!(!labels.button_state(labels.one(label)).disabled, "{label}");
        }
        save_toolbar_file(
            &mut core,
            &mut labels,
            &shell,
            &doc,
            &file,
            &expected(spelling),
        );
        assert_eq!(fs::read(&neighbor).unwrap(), RESTORED_NEIGHBOR.as_bytes());
    }
}

fn pane_button(
    core: &Core<ApproxTextEngine>,
    labels: &Labels,
    label: &str,
    second: bool,
) -> NodeId {
    let mut buttons: Vec<_> = labels
        .names
        .iter()
        .filter_map(|(&id, name)| (name == label).then(|| (core.measure(id).unwrap().page.x.0, id)))
        .collect();
    buttons.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    assert_eq!(buttons.len(), 2, "{label}: {buttons:?}");
    assert!(buttons[0].0 < buttons[1].0, "{label}: {buttons:?}");
    buttons[usize::from(second)].1
}

fn rich_selection(core: &mut Core<ApproxTextEngine>, doc: &Rc<Document>) -> (usize, usize) {
    let doc = doc.clone();
    inspect(core, move || {
        let state = doc.gate.session().state();
        (state.selection().anchor(), state.selection().head())
    })
}

#[test]
fn delayed_toolbar_press_rejects_external_revision_and_group_switch() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for external_revision in [true, false] {
        let fixture = DiskFixture::setup();
        let original_file = fixture.0.join(TARGET_FILE);
        let neighbor_file = fixture.0.join(NEIGHBOR_FILE);
        let (mut core, mut labels, documents) = mount_restored_toolbar(&fixture, true, &runtime);
        let RestoredDocuments {
            shell,
            target: right,
            neighbor: left,
        } = documents;
        let (window, neighbor, target) = (shell.clone(), left.clone(), right.clone());
        run(&mut core, move || {
            assert!(Rc::ptr_eq(&window.primary().unwrap(), &neighbor));
            assert!(Rc::ptr_eq(&window.visible_split().unwrap(), &target));
            let session = neighbor.gate.session();
            let state = session.state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), 3, Some(1)));
            session.dispatch(tr).unwrap();
            window.focus_group(2);
        });
        settle(&mut core, &mut labels);
        let selection_before = (
            rich_selection(&mut core, &left),
            rich_selection(&mut core, &right),
        );
        assert_eq!(selection_before, ((3, 1), (5, 1)));
        assert_eq!((history(&left), history(&right)), ((0, 0), (0, 0)));

        let held = pane_button(&core, &labels, "粗体", true);
        assert!(!labels.button_state(held).disabled);
        assert!(core.component_event(held, EventKind::PressDown, &EventPayload::None));
        let expected_right = if external_revision {
            let target = right.clone();
            run(&mut core, move || {
                let other_view = target.source.sibling_source().unwrap();
                let old = other_view.snapshot().unwrap();
                let at = old.rope.to_string().find("保留").unwrap();
                let update = other_view
                    .edit(
                        old.revision,
                        old.view_epoch,
                        vec![(at..at + "保留".len(), "原样".into())],
                        old.selections,
                        ExternalEditKind::Other,
                    )
                    .unwrap();
                assert!(update.snapshot.revision > old.revision);
                other_view.notify();
            });
            RESTORED_SOURCE.replacen("保留", "原样", 1)
        } else {
            let window = shell.clone();
            run(&mut core, move || window.focus_group(1));
            RESTORED_SOURCE.to_owned()
        };
        settle(&mut core, &mut labels);
        assert_eq!(pane_button(&core, &labels, "粗体", true), held);
        assert!(!labels.button_state(held).disabled);
        assert!(core.component_event(held, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);

        let active = if external_revision { &right } else { &left };
        let (window, wanted) = (shell.clone(), active.clone());
        run(&mut core, move || {
            assert_eq!(window.second_active.get(), external_revision);
            assert!(Rc::ptr_eq(&window.current().unwrap(), &wanted));
        });
        assert_eq!(
            (
                rich_selection(&mut core, &left),
                rich_selection(&mut core, &right)
            ),
            selection_before
        );
        assert_eq!(history(&left), (0, 0));
        assert_eq!(history(&right), (usize::from(external_revision), 0));
        assert_eq!(
            bytes(&left),
            RESTORED_NEIGHBOR
                .strip_prefix('\u{feff}')
                .unwrap()
                .as_bytes()
        );
        assert_eq!(bytes(&right), expected_right.as_bytes());
        assert_eq!(
            fs::read(&neighbor_file).unwrap(),
            RESTORED_NEIGHBOR.as_bytes()
        );
        assert_eq!(
            fs::read(&original_file).unwrap(),
            RESTORED_SOURCE.as_bytes()
        );

        let fresh = pane_button(&core, &labels, "粗体", external_revision);
        assert!(!labels.button_state(fresh).disabled);
        assert!(core.component_event(fresh, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);
        let (left_after, right_after, new_depth, saved_file) = if external_revision {
            (
                RESTORED_NEIGHBOR.to_owned(),
                expected_right.replacen("Only", "**Only**", 1),
                ((0, 0), (2, 0)),
                &original_file,
            )
        } else {
            (
                RESTORED_NEIGHBOR.replacen("邻档", "**邻档**", 1),
                expected_right,
                ((1, 0), (0, 0)),
                &neighbor_file,
            )
        };
        assert_eq!((history(&left), history(&right)), new_depth);
        assert_eq!(
            bytes(&left),
            left_after.strip_prefix('\u{feff}').unwrap().as_bytes()
        );
        assert_eq!(bytes(&right), right_after.as_bytes());
        assert_eq!(
            (
                rich_selection(&mut core, &left),
                rich_selection(&mut core, &right)
            ),
            selection_before
        );
        let expected_saved = if external_revision {
            right_after
        } else {
            left_after
        };
        save_toolbar_file(
            &mut core,
            &mut labels,
            &shell,
            active,
            saved_file,
            expected_saved.as_bytes(),
        );
        let (untouched_file, untouched_contents) = if external_revision {
            (&neighbor_file, RESTORED_NEIGHBOR)
        } else {
            (&original_file, RESTORED_SOURCE)
        };
        assert_eq!(
            fs::read(untouched_file).unwrap(),
            untouched_contents.as_bytes()
        );
    }
}

#[test]
fn delayed_toolbar_press_after_two_external_rebuilds() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let fixture = DiskFixture::setup();
    let (mut core, mut labels, docs) = mount_restored_toolbar(&fixture, true, &runtime);
    let window = docs.shell.clone();
    run(&mut core, move || window.focus_group(2));
    settle(&mut core, &mut labels);
    let right = docs.target;
    let rebuild = |core: &mut Core<ApproxTextEngine>, before: &'static str, after: &'static str| {
        let target = right.clone();
        inspect(core, move || {
            let sibling = target.source.sibling_source().unwrap();
            let old = sibling.snapshot().unwrap();
            let at = old.rope.to_string().find(before).unwrap();
            let update = sibling
                .edit(
                    old.revision,
                    old.view_epoch,
                    vec![(at..at + before.len(), after.into())],
                    old.selections,
                    ExternalEditKind::Other,
                )
                .unwrap();
            sibling.notify();
            update.snapshot.revision
        })
    };
    let first = rebuild(&mut core, "保留", "原样");
    settle(&mut core, &mut labels);
    let target = right.clone();
    let session = inspect(&mut core, move || target.gate.session());
    let anchor = session.state();
    assert_eq!(anchor.revision(), 0);
    assert_eq!(rich_selection(&mut core, &right), (5, 1));
    let held = pane_button(&core, &labels, "粗体", true);
    assert!(!labels.button_state(held).disabled);
    assert!(core.component_event(held, EventKind::PressDown, &EventPayload::None));
    let second = rebuild(&mut core, "原样", "另存");
    settle(&mut core, &mut labels);
    assert!(second > first);
    assert_eq!(pane_button(&core, &labels, "粗体", true), held);
    assert!(!labels.button_state(held).disabled);
    let target = right.clone();
    let next = inspect(&mut core, move || target.gate.session());
    assert!(next == session);
    let state = next.state();
    assert_eq!(state.revision(), 0);
    assert!(state.selection() == anchor.selection());
    let expected = RESTORED_SOURCE.replacen("保留", "另存", 1);
    assert_eq!(bytes(&right), expected.as_bytes());
    let prior = history(&right);
    assert!(core.component_event(held, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut labels);
    assert_eq!(history(&right), prior);
    assert_eq!(bytes(&right), expected.as_bytes());
    assert!(core.component_event(held, EventKind::PressDown, &EventPayload::None));
    assert!(core.component_event(held, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut labels);
    assert_eq!(history(&right), (prior.0 + 1, 0));
    assert_eq!(
        bytes(&right),
        expected.replacen("Only", "**Only**", 1).as_bytes()
    );
}
