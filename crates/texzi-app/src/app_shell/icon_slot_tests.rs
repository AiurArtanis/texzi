use super::reading_column_tests::{inspect, settle_layout};
use super::*;
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::{
    ApproxTextEngine, Color, Core, EventKind, EventPayload, Measurement, MountItem, NodeId,
    ViewProps,
    canvas::{CanvasOp, Drawing, Paint},
    element::{Environment, Root},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

const NAME: &str = "icon-slot-fixture.md";
const SOURCE: &str = concat!(
    "---\ntitle: Fixture\n---\n\n",
    "| One | Two |\n| --- | ---: |\n| A | B |\n\n",
    "$$\nx^2+y^2\n$$\n\nTail\n",
);
const ASSETS: &[(&str, &str, f32, bool)] = &[
    ("typewriter-command", "typewriter-mode", 16.0, false),
    ("spotlight-command", "spotlight-writing", 16.0, false),
    ("zen-command", "zen-focus", 16.0, false),
    ("typewriter-active", "typewriter-mode", 16.0, true),
    ("typewriter-card", "typewriter-mode", 18.0, true),
    ("spotlight-card", "spotlight-writing", 18.0, false),
    ("zen-card", "zen-focus", 18.0, false),
    ("history-result", "history", 15.0, false),
    ("file-result", FILES_ICON, 15.0, false),
    ("goto-submit", "goto-line", 16.0, false),
    ("language-button", "language-code", 14.0, false),
    ("left-align", "align-left", 14.0, false),
    ("center-align", "align-center", 14.0, false),
    ("right-align", "align-right", 14.0, false),
    ("yaml-button", "yaml-frontmatter", 14.0, false),
    ("equation-button", "formula-math", 14.0, false),
    ("workspace-owner", "workspace-folder", 18.0, false),
    ("settings-logs", "settings-logs", 16.0, false),
    ("workspace-open", "folder-open", 16.0, false),
    ("workspace-trash", "trash", 16.0, false),
    ("frame-open-file", "markdown-doc", 16.0, false),
    ("command-entry", "command", 18.0, false),
    ("command-header", "command", 16.0, false),
    ("folder-search", "search", 24.0, false),
    ("compact-search", "search", 21.0, false),
    ("settings-general", "settings-general", 16.0, false),
    ("settings-editor", "settings-editor", 16.0, false),
    ("settings-files", "settings-files", 16.0, false),
    ("settings-keyboard", "keyboard", 16.0, false),
    ("settings-appearance", "theme-palette", 16.0, false),
    ("settings-markdown", "markdown-doc", 16.0, false),
    ("settings-window", "layout-switch", 16.0, false),
    ("settings-updates", "update-download", 16.0, false),
    ("appearance-reset", "restore-draft", 14.0, false),
    ("save-as-result", "save-as", 16.0, false),
    ("quick-new", "file-plus", 16.0, false),
    ("quick-open", "file-open", 16.0, false),
    ("quick-folder", "folder-open", 16.0, false),
    ("quick-settings", "settings", 16.0, false),
    ("save-result", "save", 16.0, false),
    ("tree-collapsed", "folder", 16.0, false),
    ("tree-expanded", "folder-open", 16.0, false),
    ("tree-markdown", "markdown-doc", 15.0, false),
    ("tree-code", "file-code", 15.0, false),
    ("paged-preview", "lock-readonly", 14.0, false),
];

thread_local! {
    static FIXTURE: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
    static MENU_CONTRAST: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
    static FRAME_GLASS: Cell<Option<bool>> = const { Cell::new(None) };
}

#[component]
fn IconSlotWorkbench() -> impl IntoElement {
    if let Some(transparent) = FRAME_GLASS.with(Cell::take) {
        let set_visuals = crate::origami::VisualPreferences::install_spotlight_fixture();
        set_visuals(Some(transparent), false, None);
    }
    if let Some((text, disabled)) = MENU_CONTRAST.with(Cell::take) {
        crate::origami::VisualPreferences::install_menu_contrast_fixture(text, disabled);
    }
    let shell = Shell::new();
    let path = PathBuf::from(r"C:\texzi-test").join(NAME);
    let doc = shell.add_with_mode(NativeView::fixture(SOURCE), Some(path.clone()), Some(true));
    shell.recent.set(vec![path]);
    FIXTURE.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    view().size_full().child(render_shell(shell)).child(
        view()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .flex_row()
            .pointer_events(PointerEvents::None)
            .accessible(false)
            .children(ASSETS.iter().map(|&(reference, icon, size, active)| {
                view()
                    .test_id(reference)
                    .child(crate::origami_icons::state_glyph(icon, size, move || {
                        active
                    }))
            })),
    )
}

struct Workbench {
    core: Core<ApproxTextEngine>,
    shell: Rc<Shell>,
    doc: Rc<Document>,
    props: HashMap<NodeId, Box<ViewProps>>,
    parents: HashMap<NodeId, NodeId>,
    drawings: HashMap<NodeId, Arc<Drawing>>,
    texts: HashMap<NodeId, String>,
    java_ink: HashMap<NodeId, Color>,
    text_ink: HashMap<NodeId, Option<Color>>,
    inputs: HashMap<NodeId, String>,
    scroll_content: HashMap<NodeId, Size<Points>>,
    autofocus: HashSet<NodeId>,
    _runtime: tokio::runtime::Runtime,
}

impl Workbench {
    fn new(width: f32) -> Self {
        Self::mount(width, true)
    }

    fn mount(width: f32, reduce_motion: bool) -> Self {
        let size = Size::new(px(width), px(720.0));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            reduce_motion,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<IconSlotWorkbench>(|| ()));
        let mut items = Vec::new();
        settle_layout(&mut core, |item| items.push(item));
        let (shell, doc) = FIXTURE.with(|fixture| fixture.take().expect("mounted workbench"));
        drop(_entered);
        let mut mounted = Self {
            core,
            shell,
            doc,
            props: HashMap::new(),
            parents: HashMap::new(),
            drawings: HashMap::new(),
            texts: HashMap::new(),
            java_ink: HashMap::new(),
            text_ink: HashMap::new(),
            inputs: HashMap::new(),
            scroll_content: HashMap::new(),
            autofocus: HashSet::new(),
            _runtime: runtime,
        };
        for item in items {
            mounted.observe(item);
        }
        mounted
    }

    fn observe(&mut self, item: MountItem) {
        match item {
            MountItem::ViewProps { id, props } => {
                self.props.insert(id, props);
            }
            MountItem::AccessibilityLabel { id, label } => {
                if let Some(props) = self.props.get_mut(&id) {
                    props.accessibility.label = label;
                }
            }
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::Remove { id } => {
                self.parents.remove(&id);
            }
            MountItem::Delete { id } => {
                self.props.remove(&id);
                self.parents.remove(&id);
                self.drawings.remove(&id);
                self.texts.remove(&id);
                self.text_ink.remove(&id);
                self.java_ink.remove(&id);
                self.inputs.remove(&id);
                self.scroll_content.remove(&id);
                self.autofocus.remove(&id);
            }
            MountItem::Canvas { id, drawing } => {
                self.drawings.insert(id, drawing);
            }
            MountItem::ScrollContent { id, size } => {
                self.scroll_content.insert(id, size);
            }
            MountItem::Text { id, text, .. } => {
                self.java_ink.remove(&id);
                for sample in ["public class", "// Note", "\"quartz070\"", "42;"] {
                    if let Some(offset) = text.text.find(sample)
                        && let Some(span) = text.span_at(offset as u32)
                    {
                        self.java_ink.insert(id, span.style.color);
                    }
                }
                self.text_ink
                    .insert(id, text.spans.first().map(|first| first.style.color));
                self.texts.insert(id, text.visible_text().into_owned());
            }
            MountItem::Input { id, config } => {
                self.inputs.insert(id, config.placeholder.to_string());
                if config.auto_focus {
                    self.autofocus.insert(id);
                }
            }
            _ => {}
        }
    }

    fn settle(&mut self) {
        let mut items = Vec::new();
        settle_layout(&mut self.core, |item| items.push(item));
        for item in items {
            self.observe(item);
        }
    }

    fn update(&mut self, callback: impl FnOnce(Rc<Shell>, Rc<Document>) + 'static) {
        let (shell, doc) = (self.shell.clone(), self.doc.clone());
        inspect(&mut self.core, move || callback(shell, doc));
        self.settle();
    }

    fn click(&mut self, id: NodeId) {
        assert!(
            self.core
                .component_event(id, EventKind::Press, &EventPayload::None)
        );
        self.settle();
    }

    fn input(&mut self, id: NodeId, value: &str) {
        assert!(self.core.component_event(
            id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: value.into(),
                count: 1
            }
        ));
        self.settle();
    }

    fn under(&self, mut child: NodeId, owner: NodeId) -> bool {
        while let Some(&parent) = self.parents.get(&child) {
            if parent == owner {
                return true;
            }
            child = parent;
        }
        false
    }

    fn named(&self, role: AccessibilityRole, label: &str) -> NodeId {
        let nodes: Vec<_> = self
            .props
            .iter()
            .filter_map(|(&node, p)| {
                (p.accessibility.role == role
                    && p.accessibility.label.as_deref() == Some(label)
                    && self.core.measure(node).is_some())
                .then_some(node)
            })
            .collect();
        assert_eq!(nodes.len(), 1, "unique mounted {role:?} {label}: {nodes:?}");
        nodes[0]
    }

    fn field(&self, placeholder: &str) -> NodeId {
        *self
            .inputs
            .iter()
            .find(|(id, value)| value.as_str() == placeholder && self.core.measure(**id).is_some())
            .unwrap()
            .0
    }

    fn owner_of_text(&self, title: &str) -> NodeId {
        let titles: Vec<_> = self
            .texts
            .iter()
            .filter_map(|(&node, value)| {
                (value == title && self.core.measure(node).is_some()).then_some(node)
            })
            .collect();
        assert_eq!(titles.len(), 1, "unique text {title}: {titles:?}");
        self.parents[&titles[0]]
    }

    fn category_button(&mut self, title: &str) -> NodeId {
        let scroller = self.props.iter().find_map(|(&id, props)| {
            (props.test_id.as_deref() == Some(settings_view::CATEGORY_SCROLL_ID)).then_some(id)
        });
        let Some(scroller) = scroller else {
            let button = self.named(AccessibilityRole::Button, title);
            self.assert_category_caption(button, title);
            return button;
        };
        let viewport = self.core.measure(scroller).expect("compact category strip");
        let width = viewport.frame.size.width.0;
        assert!(width > 0.0);
        let last_offset = (self.scroll_content[&scroller].width.0 - width).max(0.0);
        let mut offset = 0.0_f32;
        loop {
            // The native platform normally reports this after the strip scrolls.
            // Core materializes clipped text and art once the button is in view.
            self.core
                .set_scroll_offset(scroller, point(px(offset), px(0.0)), u32::MAX);
            self.settle();
            let matches: Vec<_> = self
                .props
                .iter()
                .filter_map(|(&id, props)| {
                    if props.accessibility.role != AccessibilityRole::Button
                        || props.accessibility.label.as_deref() != Some(title)
                        || !self.under(id, scroller)
                    {
                        return None;
                    }
                    let frame = self.core.measure(id)?;
                    let left = viewport.page.x.0;
                    let right = frame.page.x.0 + frame.frame.size.width.0;
                    (frame.page.x.0 >= left - 0.5 && right <= left + width + 0.5).then_some(id)
                })
                .collect();
            match matches.as_slice() {
                [id] => {
                    self.assert_category_caption(*id, title);
                    return *id;
                }
                [] if offset < last_offset => offset = (offset + width / 2.0).min(last_offset),
                _ => panic!("unique visible settings category {title}: {matches:?}"),
            }
        }
    }

    fn assert_category_caption(&self, button: NodeId, title: &str) {
        let captions = self
            .texts
            .iter()
            .filter(|&(&node, value)| {
                value == title && self.under(node, button) && self.core.measure(node).is_some()
            })
            .count();
        assert_eq!(captions, 1, "visible text of settings category {title}");
    }

    fn open_frame_menu(&mut self) {
        use nsh_core::{ContextMenuEvent, keymap::Modifiers};

        let (&trigger, _) = self
            .props
            .iter()
            .find(|(_, props)| props.test_id.as_deref() == Some("texzi.frame.title"))
            .unwrap();
        let bounds = self.core.measure(trigger).unwrap();
        let point = Point::new(
            bounds.frame.size.width * 0.5,
            bounds.frame.size.height * 0.5,
        );
        assert!(self.core.component_event(
            trigger,
            EventKind::ContextMenu,
            &EventPayload::ContextMenu(ContextMenuEvent::new(
                point,
                bounds.page + point,
                Modifiers::default(),
                None,
            )),
        ));
        self.settle();
    }

    fn open_workspace_menu(&mut self) {
        let triggers: Vec<_> = self
            .props
            .iter()
            .filter_map(|(&id, props)| {
                (props.accessibility.label.as_deref() == Some("工作区菜单")
                    && self.core.measure(id).is_some())
                .then_some(id)
            })
            .collect();
        let [trigger] = triggers.as_slice() else {
            panic!("expected one mounted workspace trigger, got {triggers:?}");
        };
        self.click(*trigger);
    }

    fn drawings_in(&self, owner: NodeId) -> Vec<(NodeId, Measurement, &Drawing)> {
        self.drawings
            .iter()
            .filter_map(|(&node, drawing)| {
                self.under(node, owner)
                    .then(|| {
                        self.core
                            .measure(node)
                            .map(|frame| (node, frame, drawing.as_ref()))
                    })
                    .flatten()
            })
            .collect()
    }

    fn check_icon(&self, checks: &mut Vec<String>, owner: NodeId, reference: &str) {
        let (&expected, _) = self
            .props
            .iter()
            .find(|(_, props)| props.test_id.as_deref() == Some(reference))
            .expect("mounted reference slot");
        let expected_drawings = self.drawings_in(expected);
        let [(_, bounds, expected)] = expected_drawings.as_slice() else {
            panic!(
                "reference {reference} has {} drawings",
                expected_drawings.len()
            );
        };
        let expected_art = ink(expected);
        assert!(!expected_art.is_empty(), "{reference} reference must draw");
        let actual = self.drawings_in(owner);
        let matches = actual
            .iter()
            .filter(|(_, measured, drawing)| {
                measured.frame.size == bounds.frame.size && ink(drawing) == expected_art
            })
            .count();
        eprintln!(
            "icon slot {reference}: expected {:?}, actual {:?}, matching {matches}",
            bounds.frame.size,
            actual
                .iter()
                .map(|(_, frame, _)| frame.frame.size)
                .collect::<Vec<_>>()
        );
        if matches != 1 {
            checks.push(format!("{reference}: {matches} matching drawings"));
        }
    }
}

fn ink(drawing: &Drawing) -> Vec<&CanvasOp> {
    drawing
        .ops
        .iter()
        .filter(|op| {
            matches!(
                op,
                CanvasOp::Fill(Some(_), _)
                    | CanvasOp::Stroke(Some(_))
                    | CanvasOp::FillRect(_)
                    | CanvasOp::StrokeRect(_)
                    | CanvasOp::Path(_)
            )
        })
        .collect()
}

#[test]
fn modern_title_empty_scroll_viewport_does_not_steal_the_caption() {
    // The 4 DIP margin next to + is a different hit. Start inside the
    // actual scroll viewport, well past the last tab and before that margin.
    let mut app = Workbench::new(960.0);
    let strip = app.shell.tab_drag.strip;
    let viewport = inspect(&mut app.core, move || strip.node().unwrap());
    let title = app
        .props
        .iter()
        .find_map(|(&id, p)| (p.test_id.as_deref() == Some("texzi.frame.title")).then_some(id))
        .unwrap();
    // Shell::new already adds an untitled tab. Select the close button
    // by the last document's actual drag anchor, not by label alone.
    let shell = app.shell.clone();
    let target = tab_actions::Target::Document(app.doc.id);
    let tab = inspect(&mut app.core, move || {
        tab_drag::mounted_anchor(&shell, target).node().unwrap()
    });
    let close = app
        .props
        .iter()
        .find_map(|(&id, props)| {
            (app.under(id, tab)
                && props.accessibility.role == AccessibilityRole::Button
                && props.accessibility.label.as_deref() == Some("关闭此标签"))
            .then_some(id)
        })
        .unwrap();
    let plus = app.named(AccessibilityRole::Button, "新建标签");
    let overlay = std::iter::successors(Some(plus), |id| app.parents.get(id).copied())
        .find(|&id| app.under(viewport, id))
        .unwrap();
    let frame = |node| {
        let rect = app.core.measure(node).unwrap();
        Bounds::new(rect.page, rect.frame.size)
    };
    let row = frame(viewport);
    let last = frame(tab);
    let left = last.origin.x + last.size.width + px(24.0);
    let right = row.origin.x + row.size.width - px(24.0);
    assert!(right > left + px(100.0), "viewport={row:?} tab={last:?}");
    assert!(app.under(close, viewport) && app.core.listens(close, EventKind::Press));
    assert_eq!(app.props[&close].pointer_events, PointerEvents::Auto);
    assert_eq!(app.props[&title].window_drag, Some(true));
    assert!(app.core.listens(title, EventKind::ContextMenu));
    for x in [left, (left + right) * 0.5, right] {
        let p = Point::new(x, row.origin.y + row.size.height * 0.5);
        assert!(row.contains(&p) && frame(title).contains(&p));
        // A default View has no ViewProps mount record and is still a
        // pointer target. Check the full ancestry, not only explicit props.
        for id in std::iter::successors(Some(viewport), |id| app.parents.get(id).copied()) {
            let events = app
                .props
                .get(&id)
                .map_or(PointerEvents::Auto, |v| v.pointer_events);
            assert_eq!(
                events,
                PointerEvents::BoxNone,
                "node {id:?} blocks title at {p:?}, viewport={row:?}"
            );
            if id == overlay {
                break;
            }
        }
        for (&id, props) in &app.props {
            if app.under(id, overlay)
                && app
                    .core
                    .measure(id)
                    .is_some_and(|m| Bounds::new(m.page, m.frame.size).contains(&p))
            {
                assert!(
                    matches!(
                        props.pointer_events,
                        PointerEvents::BoxNone | PointerEvents::None
                    ),
                    "unexpected foreground target {id:?} at {p:?}"
                );
            }
        }
    }
}

#[test]
fn wide_modern_tab_bar_leaves_its_unoccupied_caption_gap_hittable() {
    let controls = |app: &mut Workbench| {
        let plus = app.named(AccessibilityRole::Button, "新建标签");
        let strip = app.shell.tab_drag.strip;
        let track = inspect(&mut app.core, move || strip.node().unwrap());
        let overlay = std::iter::successors(Some(plus), |node| app.parents.get(node).copied())
            .find(|&node| app.under(track, node))
            .unwrap();
        (plus, track, overlay)
    };

    let mut app = Workbench::new(960.0);
    let (plus, track, overlay) = controls(&mut app);
    let (&title, _) = app
        .props
        .iter()
        .find(|(_, props)| props.test_id.as_deref() == Some("texzi.frame.title"))
        .unwrap();
    let frame = |node| {
        let measurement = app.core.measure(node).unwrap();
        Bounds::new(measurement.page, measurement.frame.size)
    };
    let (plus_frame, track_frame, overlay_frame, title_frame) =
        (frame(plus), frame(track), frame(overlay), frame(title));
    let track_right = track_frame.origin.x + track_frame.size.width;
    let y = plus_frame.origin.y + plus_frame.size.height * 0.5;
    assert!(track_right < plus_frame.origin.x);
    let gap = Point::new((track_right + plus_frame.origin.x) * 0.5, y);
    assert!(overlay_frame.contains(&gap) && title_frame.contains(&gap));
    assert!(!track_frame.contains(&gap) && !plus_frame.contains(&gap));
    assert!(!app.under(title, overlay));
    assert_eq!(app.props[&title].window_drag, Some(true));
    assert!(app.core.listens(title, EventKind::ContextMenu));
    assert!(app.core.listens(title, EventKind::Touch));

    assert_eq!(app.props[&overlay].pointer_events, PointerEvents::BoxNone);
    assert_eq!(app.props[&overlay].window_drag, Some(false));
    for (&node, props) in &app.props {
        if app.under(node, overlay)
            && app.core.measure(node).is_some_and(|measurement| {
                Bounds::new(measurement.page, measurement.frame.size).contains(&gap)
            })
        {
            assert!(
                matches!(
                    props.pointer_events,
                    PointerEvents::BoxNone | PointerEvents::None
                ),
                "an overlay child blocks the caption gap: {node:?}",
            );
        }
    }
    assert_eq!(app.props[&track].pointer_events, PointerEvents::BoxNone);
    assert_eq!(app.props[&plus].pointer_events, PointerEvents::Auto);
    assert_eq!(app.props[&plus].hit_slop.left, px(0.0));
    assert!(app.core.listens(plus, EventKind::Press));

    let overlay_right = overlay_frame.origin.x + overlay_frame.size.width;
    let title_right = title_frame.origin.x + title_frame.size.width;
    assert!(overlay_right < title_right);
    let reserved = Point::new((overlay_right + title_right) * 0.5, y);
    assert!(title_frame.contains(&reserved) && !overlay_frame.contains(&reserved));

    let mut compact = Workbench::new(335.0);
    let (_, _, compact_bar) = controls(&mut compact);
    assert_eq!(
        compact.props[&compact_bar].pointer_events,
        PointerEvents::Auto
    );
    assert_eq!(compact.props[&compact_bar].window_drag, Some(false));
}

#[test]
fn mounted_edition_changes_pilot_ink_in_place_and_reuses_line_for_save_as() {
    let mut app = Workbench::new(960.0);
    let snapshot = |app: &Workbench, slot: &str| {
        let (&owner, _) = app
            .props
            .iter()
            .find(|(_, p)| p.test_id.as_deref() == Some(slot))
            .unwrap();
        let drawings = app.drawings_in(owner);
        assert_eq!(drawings.len(), 1);
        let id = drawings[0].0;
        (id, app.drawings[&id].clone())
    };
    let draw = |app: &Workbench| {
        [
            "workspace-owner",
            "tree-collapsed",
            "settings-logs",
            "tree-expanded",
            "save-as-result",
        ]
        .map(|slot| snapshot(app, slot))
    };
    let fluid = draw(&app);
    app.update(|shell, _| {
        assert!(
            shell
                .settings
                .apply(settings::ICON_EDITION, None, Some("line".into()))
        )
    });
    let line = draw(&app);
    app.update(|shell, _| {
        assert!(
            shell
                .settings
                .apply(settings::ICON_EDITION, None, Some("outline".into()))
        )
    });
    let outline = draw(&app);
    for i in 0..fluid.len() {
        assert_eq!(fluid[i].0, line[i].0);
        assert_eq!(line[i].0, outline[i].0);
        assert!(line[i].1 != outline[i].1, "line/outline slot {i}");
        assert_eq!(fluid[i].1 == line[i].1, i == 4, "fallback slot {i}");
    }
    app.update(|shell, _| assert!(shell.settings.apply(settings::ICON_EDITION, None, None)));
    assert!(draw(&app) == fluid);
}

#[test]
fn scaled_settings_keep_folder_tabs_and_edits_independent() {
    const WEST: &str = r"D:\west\notes";
    const EAST: &str = r"D:\east\notes";
    let mut app = Workbench::new(960.0);
    let _entered = app._runtime.handle().clone();
    let _guard = _entered.enter();
    app.update(|shell, _| {
        assert!(
            shell
                .settings
                .apply(settings::UI_ZOOM, None, Some(205.into()))
        );
        shell.show_settings();
    });
    let shell = app.shell.clone();
    let root = inspect(&mut app.core, move || {
        assert!((shell.content_width() * 2.05 - 960.0).abs() < 0.01);
        assert!((shell.rich_body_font_size() * 2.05 - font_size("richBody")).abs() < 0.01);
        assert!((shell.source_font_size() * 2.05 - 16.0).abs() < 0.01);
        shell.draft_dialog_host.node().unwrap()
    });
    let extent = app.core.measure(root).unwrap();
    assert!(
        (extent.frame.size.width.0 * 2.05 - 960.0).abs() < 2.1,
        "{extent:?}"
    );
    let button = app.category_button("文件夹");
    app.click(button);
    assert!(
        app.texts
            .values()
            .any(|s| s == crate::i18n::text("folders.empty"))
    );
    app.update(|shell, _| shell.workspace_history.set(vec![WEST.into()]));
    let west = app.named(AccessibilityRole::Tab, WEST);
    assert!(app.props[&west].accessibility.state.selected);
    app.update(|shell, _| shell.workspace_history.set(vec![WEST.into(), EAST.into()]));
    let scroll = *app
        .props
        .iter()
        .find(|(_, p)| p.test_id.as_deref() == Some("texzi.settings.scroll"))
        .unwrap()
        .0;
    let height = app.core.measure(scroll).unwrap().frame.size.height.0;
    assert!(height >= 60.0, "settings viewport {height}");
    let offset = |app: &mut Workbench, y: f32| {
        app.core
            .set_scroll_offset(scroll, point(px(0.0), px(y)), u32::MAX);
        app.settle();
    };
    let edit = |app: &mut Workbench, value: &str| {
        let mut pos = 0.0;
        loop {
            offset(app, pos);
            if let Some((&input, _)) = app
                .props
                .iter()
                .find(|(_, p)| p.test_id.as_deref() == Some("folders.limit"))
            {
                app.input(input, value);
                break;
            }
            assert!(
                pos + height < app.scroll_content[&scroll].height.0,
                "no scan limit"
            );
            pos += height / 2.0;
        }
        offset(app, 0.);
    };
    let save = |app: &mut Workbench| {
        offset(app, app.scroll_content[&scroll].height.0 - height);
        app.click(app.owner_of_text("保存此目录规则"));
        offset(app, 0.);
    };
    edit(&mut app, "3000");
    app.click(app.named(AccessibilityRole::Tab, EAST));
    edit(&mut app, "4000");
    save(&mut app);
    app.click(app.named(AccessibilityRole::Tab, WEST));
    save(&mut app);
    app.update(|shell, _| {
        assert_eq!(
            shell.settings.folder_rules(Path::new(WEST)).max_scan_files,
            3000
        );
        assert_eq!(
            shell.settings.folder_rules(Path::new(EAST)).max_scan_files,
            4000
        );
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
    });
    assert!(app.core.measure(root).is_some());
    app.category_button("常用");
}

#[test]
fn mounted_bookshelf_settings_use_left_accent_and_group_names_without_headings() {
    let mut app = Workbench::new(960.0);
    app.update(|shell, _| {
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
        shell.sidebar.set(true);
    });
    app.update(|shell, _| shell.show_settings());
    // Shell::new contributes its initial blank document. The fixture
    // adds one named file, and the settings tab must not count as a third.
    app.update(|shell, _| assert_eq!(shell.docs.with(Vec::len), 2));
    let desk = app.named(AccessibilityRole::Group, "案头在读 · 打开的文档 (2)");
    let library = app.named(AccessibilityRole::Group, "书库目录");
    assert!(app.core.measure(desk).unwrap().page.y < app.core.measure(library).unwrap().page.y);
    assert!(
        !app.texts
            .values()
            .any(|value| value.starts_with("案头在读") || value.starts_with("书库目录"))
    );
    let setting = app.named(AccessibilityRole::Button, "设置标签");
    assert!(app.under(setting, desk));
    let parent = app.parents[&setting];
    let accents: Vec<_> = app
        .props
        .iter()
        .filter(|(id, p)| {
            p.test_id.as_deref() == Some("texzi.tab.selection") && app.under(**id, desk)
        })
        .map(|(&id, _)| id)
        .collect();
    assert_eq!(accents.len(), 1, "the open tabs share one accent");
    let mark = app.core.measure(accents[0]).unwrap();
    assert_eq!(
        mark.frame.size,
        Size::new(px(3.0), px(bookshelf::ROW_HEIGHT - 8.0))
    );
    assert_eq!(mark.page.x, app.core.measure(parent).unwrap().page.x);
}

#[test]
fn svg_file_badges_use_image_styling_without_changing_source_language() {
    let png = file_kind(Path::new("image.png")).unwrap();
    for name in ["site (B).svg", "图.SvG", "drawing.SVG"] {
        let path = Path::new(name);
        let svg = file_kind(path).unwrap();
        assert_eq!(svg.label, "SVG");
        assert_eq!(
            (svg.foreground, svg.surface, svg.tree_icon),
            (png.foreground, png.surface, png.tree_icon)
        );
        let source = source_highlight::identify(path).unwrap();
        assert_eq!(
            (source.label, source.badge, source.highlight_language),
            ("HTML", "HTML", "xml")
        );
    }
    for (name, syntax) in [
        ("index.html", "html"),
        ("site.svg.HTM", "html"),
        ("data.xml", "xml"),
    ] {
        let path = Path::new(name);
        let kind = file_kind(path).unwrap();
        assert_eq!((kind.label, kind.tree_icon), ("HTML", Some("file-code")));
        assert_eq!(
            source_highlight::identify(path).unwrap().highlight_language,
            syntax
        );
    }
}

#[test]
fn mounted_workspace_and_settings_icons_keep_their_original_controls() {
    let mut issues = Vec::new();
    let mut app = Workbench::new(960.0);
    app.open_workspace_menu();
    let open = app.named(AccessibilityRole::Menuitem, "打开文件夹");
    let delete = app.named(AccessibilityRole::Menuitem, "删除文件夹…");
    let close = app.named(AccessibilityRole::Menuitem, "关闭工作区");
    for (row, reference) in [(open, "workspace-open"), (delete, "workspace-trash")] {
        assert_eq!(app.core.measure(row).unwrap().frame.size.height, px(31.0));
        app.check_icon(&mut issues, row, reference);
    }
    assert!(app.props[&delete].accessibility.state.disabled);
    assert!(!app.props[&open].accessibility.state.disabled);
    assert!(app.drawings_in(close).is_empty());

    let mut frame = Workbench::new(960.0);
    frame.open_frame_menu();
    let title_open = frame.named(AccessibilityRole::Menuitem, "打开文件夹…");
    frame.check_icon(&mut issues, title_open, "workspace-open");
    frame.check_icon(
        &mut issues,
        frame.named(AccessibilityRole::Menuitem, "打开文件…"),
        "frame-open-file",
    );

    for (width, height) in [(960.0, 27.0), (335.0, 28.0)] {
        let mut app = Workbench::new(width);
        app.update(|shell, _| shell.run("texzi.settings.open"));
        let left_inset = |app: &Workbench, button| {
            let drawings = app.drawings_in(button);
            let [(_, art, _)] = drawings.as_slice() else {
                panic!("one icon per category");
            };
            art.page.x - app.core.measure(button).unwrap().page.x
        };
        let keyboard = app.category_button("快捷键");
        let initial_left = left_inset(&app, keyboard);
        assert_eq!(initial_left, px(10.0));
        assert_eq!(
            app.core.measure(keyboard).unwrap().frame.size.height,
            px(height)
        );
        assert!(!app.props[&keyboard].accessibility.state.selected);
        app.check_icon(&mut issues, keyboard, "settings-keyboard");
        app.click(keyboard);
        let keyboard = app.category_button("快捷键");
        assert!(app.props[&keyboard].accessibility.state.selected);
        assert_eq!(left_inset(&app, keyboard), initial_left);
        app.check_icon(&mut issues, keyboard, "settings-keyboard");
        for (category, reference) in [
            ("常用", "settings-general"),
            ("编辑器", "settings-editor"),
            ("文件夹", "tree-collapsed"),
            ("应用日志", "settings-logs"),
            ("文件与恢复", "settings-files"),
            ("外观", "settings-appearance"),
            ("Markdown", "settings-markdown"),
            ("窗口与标签", "settings-window"),
            ("关于与更新", "settings-updates"),
        ] {
            let button = app.category_button(category);
            assert_eq!(left_inset(&app, button), initial_left, "{category}");
            app.check_icon(&mut issues, button, reference);
            assert_eq!(
                app.core.measure(button).unwrap().frame.size.height,
                px(height)
            );
        }
        let appearance = app.category_button("外观");
        app.click(appearance);
        let reset = app.named(
            AccessibilityRole::Button,
            settings_view::APPEARANCE_RESET_LABEL,
        );
        app.check_icon(&mut issues, reset, "appearance-reset");
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn mounted_command_panel_entry_and_header_share_the_command_icon() {
    let mut issues = Vec::new();
    for (width, layout) in [(960.0, "modern"), (335.0, "bookshelf")] {
        let mut app = Workbench::new(width);
        app.update(move |shell, _| {
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()));
        });
        let entry = app.named(AccessibilityRole::Button, SPOTLIGHT_LABEL);
        app.check_icon(&mut issues, entry, "command-entry");
        assert_eq!(
            app.core.measure(entry).unwrap().frame.size,
            Size::new(px(30.), px(30.))
        );
        let search = app.named(AccessibilityRole::Button, "当前文件搜索");
        let (asset, side) = if width < 480. {
            ("compact-search", 34.)
        } else {
            ("folder-search", 36.)
        };
        app.check_icon(&mut issues, search, asset);
        assert_eq!(
            app.core.measure(search).unwrap().frame.size,
            Size::new(px(side), px(side))
        );
        app.click(entry);
        let (&header, _) = app
            .props
            .iter()
            .find(|(id, props)| {
                props.test_id.as_deref() == Some("texzi.spotlight.header-icon")
                    && app.core.measure(**id).is_some()
            })
            .expect("command panel header icon");
        let input = app.field("搜索文件、命令或设置…");
        assert!(app.autofocus.contains(&input));
        app.check_icon(&mut issues, header, "command-header");
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn mounted_frame_menu_small_text_uses_the_effective_material_ink() {
    let mut mismatches = Vec::new();
    for (appearance, glass_ink) in [("light", Color(0x292d3bff)), ("dark", Color(0xdde4efff))] {
        let normal = crate::origami::sample_color("muted-readable");
        let solid_ink = if appearance == "light" {
            normal.light
        } else {
            normal.dark
        };
        for (material, transparency, contrast, expected) in [
            ("glass", Some(true), None, glass_ink),
            ("solid", Some(false), None, solid_ink.into()),
            (
                "high contrast",
                None,
                Some((0xfaf4e9, 0x98b7bb)),
                Color(0xfaf4e9ff),
            ),
        ] {
            FRAME_GLASS.set(transparency);
            MENU_CONTRAST.set(contrast);
            let mut app = Workbench::new(960.0);
            app.update(move |shell, _| {
                assert!(
                    shell
                        .settings
                        .apply(settings::THEME, None, Some(appearance.into()))
                );
            });
            app.open_frame_menu();
            let commands = app.named(AccessibilityRole::Menuitem, SPOTLIGHT_LABEL);
            let close = app.named(AccessibilityRole::Menuitem, "关闭工作区 · 没有打开的工作区");
            assert!(!app.props[&commands].accessibility.state.disabled);
            assert!(app.props[&close].accessibility.state.disabled);
            for (row, label) in [(commands, "Ctrl+K"), (close, "没有打开的工作区")] {
                let id = app
                    .texts
                    .iter()
                    .find_map(|(&id, text)| (text == label && app.under(id, row)).then_some(id))
                    .expect("frame menu row paints its description");
                let actual = app.text_ink[&id];
                eprintln!(
                    "frame menu {appearance} {material} {label}: {actual:?}, expected {expected:?}"
                );
                if actual != Some(expected) {
                    mismatches.push((appearance, material, label, actual, expected));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn mounted_save_commands_distinguish_save_as() {
    let mut app = Workbench::new(960.0);
    app.update(|shell, _| shell.open_spotlight(QuickScope::Commands));
    app.input(app.field("搜索文件、命令或设置…"), ">texzi.file.save");
    let mut issues = Vec::new();
    for (label, shortcut) in [("保存", "Ctrl+S"), ("另存为", "Ctrl+Shift+S")] {
        let row = app.named(AccessibilityRole::Option, label);
        assert!(
            app.texts
                .iter()
                .any(|(&child, text)| text == shortcut && app.under(child, row))
        );
        app.check_icon(
            &mut issues,
            row,
            if shortcut == "Ctrl+S" {
                "save-result"
            } else {
                "save-as-result"
            },
        );
    }
    assert!(issues.is_empty(), "{issues:?}");
}

const TREE_FILES: &[(&str, &[u8])] = &[
    ("source/AGENTS.md", b"# Example"),
    ("source/highlight.rs", b"fn example() {}"),
    ("source/untyped.unknown-test", b"Synthetic"),
];

struct IconFiles(PathBuf);

impl IconFiles {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("texzi-icon-slots-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        let files = Self(base);
        std::fs::create_dir(files.0.join("source")).unwrap();
        for &(path, bytes) in TREE_FILES {
            std::fs::write(files.0.join(path), bytes).unwrap();
        }
        files
    }
}

impl Drop for IconFiles {
    fn drop(&mut self) {
        for &(path, _) in TREE_FILES {
            let _ = std::fs::remove_file(self.0.join(path));
        }
        let _ = std::fs::remove_dir(self.0.join("source"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[test]
fn mounted_explorer_draws_file_kind_icons_with_the_original_badges() {
    let files = IconFiles::new();
    let mut app = Workbench::new(960.0);
    let root = files.0.clone();
    app.update(move |shell, _| {
        shell.sidebar.set(true);
        shell.root.set(Some(root));
    });
    let folder = app.named(AccessibilityRole::Button, "source");
    let mut issues = Vec::new();
    app.check_icon(&mut issues, folder, "tree-collapsed");
    app.click(folder);
    app.check_icon(
        &mut issues,
        app.named(AccessibilityRole::Button, "source"),
        "tree-expanded",
    );
    for (label, badge, reference) in [
        ("AGENTS.md", "MD", "tree-markdown"),
        ("highlight.rs", "RS", "tree-code"),
    ] {
        let file = app.named(AccessibilityRole::Button, label);
        assert!(
            app.texts
                .iter()
                .any(|(&child, text)| text == badge && app.under(child, file))
        );
        app.check_icon(&mut issues, file, reference);
    }
    assert!(
        app.drawings_in(app.named(AccessibilityRole::Button, "untyped.unknown-test"))
            .is_empty()
    );
    app.click(app.named(AccessibilityRole::Button, "source"));
    app.check_icon(
        &mut issues,
        app.named(AccessibilityRole::Button, "source"),
        "tree-collapsed",
    );
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn mounted_paged_preview_uses_its_own_read_only_mark() {
    use texzi_document::files::{Encoding, paged::FileSource};

    let files = IconFiles::new();
    let mut app = Workbench::new(335.0);
    let path = files.0.join("source/AGENTS.md");
    app.update(move |shell, _| {
        let source = Arc::new(FileSource::open(&path).unwrap());
        shell.open_large(path, source, Some(Encoding::Utf8), None, None);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !app.texts.values().any(|text| text == "只读分页") {
        assert!(
            std::time::Instant::now() < deadline,
            "the actual preview did not load"
        );
        app._runtime
            .block_on(async { tokio::time::sleep(std::time::Duration::from_millis(4)).await });
        app.settle();
    }
    let owner = app.owner_of_text("只读分页");
    let mut issues = Vec::new();
    app.check_icon(&mut issues, owner, "paged-preview");
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn mounted_recycle_menu_icon_and_label_use_the_effective_availability_ink() {
    let files = IconFiles::new();
    let label = "删除文件夹…";
    let mut failures = Vec::new();
    for contrast in [None, Some((0xfaf4e9, 0x98b7bb))] {
        let (enabled, disabled) = contrast.map_or_else(
            || {
                (
                    crate::origami::sample_color("error-fg").light.into(),
                    crate::origami::sample_color("control-disabled")
                        .light
                        .into(),
                )
            },
            |(enabled, disabled)| (Color((enabled << 8) | 255), Color((disabled << 8) | 255)),
        );
        for (with_workspace, expected) in [(false, disabled), (true, enabled)] {
            MENU_CONTRAST.with(|fixture| fixture.set(contrast));
            let mut app = Workbench::new(960.0);
            if with_workspace {
                let root = files.0.clone();
                app.update(move |shell, _| shell.root.set(Some(root)));
            }
            app.open_workspace_menu();
            let row = app.named(AccessibilityRole::Menuitem, label);
            assert_eq!(
                app.props[&row].accessibility.state.disabled,
                !with_workspace
            );
            let title = app
                .texts
                .iter()
                .find_map(|(&id, text)| {
                    (text.as_str() == label && app.under(id, row)).then_some(id)
                })
                .unwrap();
            let actual_text = app.text_ink[&title];
            let drawings = app.drawings_in(row);
            let [(_, _, drawing)] = drawings.as_slice() else {
                panic!("delete menu row owns one icon: {drawings:?}");
            };
            let mut current = None;
            let mut strokes = Vec::new();
            for op in &drawing.ops {
                match op {
                    CanvasOp::StrokeStyle(Paint::Color(color)) => current = Some(*color),
                    CanvasOp::Stroke(_) => strokes.push(current),
                    _ => {}
                }
            }
            assert!(!strokes.is_empty(), "read actual resolved stroke paints");
            eprintln!(
                "menu recycle with_root={with_workspace} contrast={contrast:?}: expected={expected:?} text={actual_text:?} strokes={strokes:?}"
            );
            if actual_text != Some(expected) || strokes.iter().any(|ink| *ink != Some(expected)) {
                failures.push((with_workspace, contrast));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn mounted_spotlight_writing_modes_and_history_use_their_icon_slots() {
    let mut app = Workbench::new(960.0);
    let mut issues = Vec::new();
    for scope in [QuickScope::All, QuickScope::Commands] {
        for (mode, reference) in writing_modes::Mode::ALL.into_iter().zip([
            "typewriter-command",
            "spotlight-command",
            "zen-command",
        ]) {
            app.update(move |shell, _| shell.open_spotlight(scope));
            app.input(app.field("搜索文件、命令或设置…"), mode.label());
            let title = match mode {
                writing_modes::Mode::Zen => "切换禅模式",
                _ => mode.label(),
            };
            let row = app.named(AccessibilityRole::Option, title);
            assert_eq!(app.core.measure(row).unwrap().frame.size.height, px(38.0));
            app.check_icon(&mut issues, row, reference);
        }
    }
    for (scope, reference) in [
        (QuickScope::History, "history-result"),
        (QuickScope::Files, "file-result"),
    ] {
        app.update(move |shell, _| {
            if scope == QuickScope::Files {
                shell.run("texzi.navigation.quickOpen");
            } else {
                shell.open_spotlight(scope);
            }
        });
        app.input(app.field("搜索文件、命令或设置…"), NAME);
        let row = app.named(AccessibilityRole::Option, NAME);
        if scope == QuickScope::Files {
            assert!(
                app.texts.iter().any(|(&node, value)| {
                    app.under(node, row)
                        && value == "icon-slot-fixture"
                        && app.core.measure(node).is_some()
                }),
                "quickOpen must show the unique stem while keeping the filename on the option"
            );
            assert!(
                app.props.iter().any(|(&node, props)| {
                    app.under(node, row)
                        && props.accessibility.label.as_deref()
                            == Some(r"C:\texzi-test\icon-slot-fixture.md")
                }),
                "the path under the result must remain accessible"
            );
        }
        app.check_icon(&mut issues, row, reference);
        for label in ["全部", "文件", "历史", "命令"] {
            let scope = app.named(AccessibilityRole::Button, &format!("搜索范围：{label}"));
            assert!(app.drawings_in(scope).is_empty());
        }
    }
    app.update(|shell, _| {
        shell.cancel_quick(false);
        shell.run(crate::native_menu::TYPEWRITER_COMMAND);
        shell.open_spotlight(QuickScope::Commands);
    });
    let mode = writing_modes::Mode::Typewriter;
    app.input(app.field("搜索文件、命令或设置…"), mode.label());
    app.check_icon(
        &mut issues,
        app.named(AccessibilityRole::Option, mode.label()),
        "typewriter-active",
    );

    app.update(|shell, _| {
        shell.cancel_quick(false);
        shell.run("texzi.settings.open");
    });
    let category = app.owner_of_text("窗口与标签");
    app.click(category);
    for (mode, reference) in
        writing_modes::Mode::ALL
            .into_iter()
            .zip(["typewriter-card", "spotlight-card", "zen-card"])
    {
        let row = app.named(AccessibilityRole::Button, mode.label());
        assert_eq!(
            app.props[&row].accessibility.state.selected,
            mode == writing_modes::Mode::Typewriter
        );
        app.check_icon(&mut issues, row, reference);
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn mounted_document_controls_keep_their_labels_and_use_origami() {
    let mut issues = Vec::new();
    for width in [960.0, 335.0] {
        let mut app = Workbench::new(width);
        let label = app
            .props
            .values()
            .filter_map(|props| props.accessibility.label.as_deref())
            .find(|label| label.starts_with("选择语言模式（当前："))
            .unwrap()
            .to_owned();
        let language = app.named(AccessibilityRole::Button, &label);
        app.check_icon(&mut issues, language, "language-button");
        assert_eq!(
            app.core.measure(language).unwrap().frame.size.height,
            px(20.0)
        );
        app.click(language);
        let input = app.field("筛选语言模式…");
        assert!(app.autofocus.contains(&input));
        app.update(|shell, _| language_picker::escape(&shell));

        let yaml = app.named(AccessibilityRole::Button, "显示只读 YAML 原文");
        app.check_icon(&mut issues, yaml, "yaml-button");
        app.click(yaml);
        let back = app.named(AccessibilityRole::Button, "返回笔记属性");
        assert!(app.props[&back].accessibility.state.selected);
        app.check_icon(&mut issues, back, "yaml-button");
        app.click(back);
        let equation = app.named(AccessibilityRole::Button, "编辑公式");
        app.check_icon(&mut issues, equation, "equation-button");
        app.click(equation);
        let doc = app.doc.clone();
        assert!(inspect(&mut app.core, move || doc
            .gate
            .equation_editor()
            .is_some()));
    }
    let mut app = Workbench::new(960.0);
    app.update(|shell, _| shell.run(goto_line::COMMAND));
    app.check_icon(
        &mut issues,
        app.named(AccessibilityRole::Button, "转到指定行列"),
        "goto-submit",
    );
    let line = app.field("例如 13 或 13:8");
    assert!(app.autofocus.contains(&line));
    app.input(line, "2:3");
    app.click(app.named(AccessibilityRole::Button, "转到指定行列"));
    let doc = app.doc.clone();
    assert_eq!(
        inspect(&mut app.core, move || doc
            .source
            .current_body()
            .unwrap()
            .to_utf8()),
        SOURCE.as_bytes()
    );
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn mounted_table_column_actions_keep_three_specific_alignment_icons() {
    let mut issues = Vec::new();
    for (label, reference, marker) in [
        ("当前列左对齐", "left-align", ":---"),
        ("当前列居中", "center-align", ":---:"),
        ("当前列右对齐", "right-align", "---:"),
    ] {
        let mut app = Workbench::new(960.0);
        app.update(|_, doc| {
            let session = doc.gate.session();
            let state = session.state();
            let block = (0..state.doc().child_count())
                .find(|&index| state.doc().child(index).ty().name() == "table")
                .unwrap();
            let at = crate::table_controls::cell_position(state.doc(), block, 1, 0).unwrap();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), at, None));
            session.dispatch(tr).unwrap();
            doc.controls.table.begin().unwrap();
        });
        let default = app.owner_of_text("当前列默认对齐");
        assert!(app.drawings_in(default).is_empty());
        let button = app.owner_of_text(label);
        app.check_icon(&mut issues, button, reference);
        app.click(button);
        let doc = app.doc.clone();
        let saved = inspect(&mut app.core, move || {
            doc.source.current_body().unwrap().to_utf8()
        });
        let expected = SOURCE.replace("| --- | ---: |", &format!("| {marker} | ---: |"));
        assert_eq!(saved, expected.as_bytes());
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn sidebar_control_describes_the_committed_layout() {
    for width in [480.0, 600.0, 960.0] {
        let mut app = Workbench::new(width);
        app.update(|shell, _| {
            shell.sidebar.set(true);
            shell.compact_drawer.set(false);
        });
        for _ in 0..2 {
            let visible = app.props.iter().any(|(&id, p)| {
                p.test_id.as_deref() == Some("texzi.workspace.sidebar")
                    && app.core.measure(id).is_some()
            });
            let button = app.named(
                AccessibilityRole::Button,
                if visible {
                    "收起侧边栏"
                } else {
                    "展开侧边栏"
                },
            );
            app.click(button);
            assert_ne!(
                visible,
                app.props.iter().any(|(&id, p)| {
                    p.test_id.as_deref() == Some("texzi.workspace.sidebar")
                        && app.core.measure(id).is_some()
                })
            );
        }
    }
}

#[test]
fn mounted_all_scope_quick_actions_use_command_art() {
    let mut app = Workbench::new(960.);
    app.update(|shell, _| shell.open_spotlight(QuickScope::All));
    let mut issues = vec![];
    for (cmd, slot) in [
        ("texzi.file.new", "quick-new"),
        ("texzi.file.open", "quick-open"),
        ("texzi.folder.open", "quick-folder"),
        ("texzi.settings.open", "quick-settings"),
    ] {
        let entry = crate::native_menu::commands()
            .into_iter()
            .find(|c| c.id == cmd)
            .unwrap();
        let row = app.named(AccessibilityRole::Option, &entry.name);
        app.check_icon(&mut issues, row, slot);
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn explorer_reverses_the_mounted_subtree_without_jumping_to_full_height() {
    use nsh_core::time::{Clock, now};
    use std::time::{Duration, SystemTime};
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let files = IconFiles::new();
    let mut app = Workbench::mount(960., false);
    let root = files.0.clone();
    app.update(move |shell, _| {
        shell.sidebar.set(true);
        shell.root.set(Some(root));
    });
    let click = |app: &mut Workbench| app.click(app.named(AccessibilityRole::Button, "source"));
    let height = |app: &Workbench| {
        app.props.iter().find_map(|(&id, p)| {
            (p.test_id.as_deref() == Some("texzi.tree.reveal"))
                .then(|| app.core.measure(id))
                .flatten()
                .map(|m| m.frame.size.height.0)
        })
    };
    let tick = |app: &mut Workbench, ms| {
        clock.advance_to(now() + Duration::from_millis(ms));
        app.settle();
    };
    click(&mut app);
    tick(&mut app, 60);
    let partial = height(&app).expect("children clipped");
    assert!(
        partial > 0. && partial < 28. * TREE_FILES.len() as f32,
        "{partial}"
    );
    click(&mut app);
    assert!((height(&app).unwrap() - partial).abs() < 1.);
    tick(&mut app, 50);
    let closing = height(&app).unwrap();
    assert!(closing > 0. && closing < partial);
    click(&mut app);
    assert!((height(&app).unwrap() - closing).abs() < 1.);
    tick(&mut app, 220);
    assert_eq!(height(&app), Some(28. * TREE_FILES.len() as f32));
    click(&mut app);
    tick(&mut app, 190);
    assert!(height(&app).is_none());
    assert!(
        !app.props
            .values()
            .any(|p| p.accessibility.label.as_deref() == Some("AGENTS.md"))
    );
}

#[test]
fn java_token_ink_survives_settings_font_change_and_reset() {
    use std::time::{Duration, Instant};
    let mut app = Workbench::new(960.);
    let runtime = app._runtime.handle().clone();
    let _entered = runtime.enter();
    let sample = concat!(
        "public class Sample {\r\n    // Note 2026\r\n    @Override\r\n",
        "    String title = \"quartz070\";\r\n    int number = 42;\r\n",
        "    boolean enabled = true;\r\n}\r\n"
    );
    app.update(move |shell, _| {
        shell.add(
            NativeView::fixture(sample),
            Some(PathBuf::from(r"C:\texzi-test\Samples.java")),
        );
    });
    let read = |app: &mut Workbench| {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            app.settle();
            let ink = [
                "public class Sample {",
                "    // Note 2026",
                "    String title = \"quartz070\";",
                "    int number = 42;",
            ]
            .map(|line| {
                app.texts.iter().find_map(|(id, text)| {
                    (text == line)
                        .then(|| app.java_ink.get(id).cloned())
                        .flatten()
                })
            });
            if ink.iter().all(Option::is_some)
                && ink[0] != ink[3]
                && ink[1] != ink[2]
                && ink[0] != ink[1]
                && ink[2] != ink[3]
            {
                break ink;
            }
            assert!(
                Instant::now() < until,
                "Java keyword, comment, string and number ink: {ink:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let original = read(&mut app);
    for family in [Some("Cascadia Mono"), None] {
        app.update(|shell, _| shell.show_settings());
        app.update(move |shell, _| {
            assert!(
                shell
                    .settings
                    .apply(settings::FONT_FAMILY, None, family.map(Into::into))
            );
        });
        app.update(|shell, _| shell.dismiss_settings(true));
        assert_eq!(read(&mut app), original, "family={family:?}");
    }
}
