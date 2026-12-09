use super::reading_column_tests::{inspect, settle_layout};
use super::*;
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, Measurement, MountItem, NodeId, ViewProps,
    canvas::{CanvasOp, Drawing},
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
    ("goto-title", "goto-line", 16.0, false),
    ("language-button", "language-code", 14.0, false),
    ("left-align", "align-left", 14.0, false),
    ("center-align", "align-center", 14.0, false),
    ("right-align", "align-right", 14.0, false),
    ("yaml-button", "yaml-frontmatter", 14.0, false),
    ("equation-button", "formula-math", 14.0, false),
];

thread_local! {
    static FIXTURE: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
}

#[component]
fn IconSlotWorkbench() -> impl IntoElement {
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
    inputs: HashMap<NodeId, String>,
    autofocus: HashSet<NodeId>,
    _runtime: tokio::runtime::Runtime,
}

impl Workbench {
    fn new(width: f32) -> Self {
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
            reduce_motion: true,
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
            inputs: HashMap::new(),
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
                self.inputs.remove(&id);
                self.autofocus.remove(&id);
            }
            MountItem::Canvas { id, drawing } => {
                self.drawings.insert(id, drawing);
            }
            MountItem::Text { id, text, .. } => {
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
        app.update(move |shell, _| shell.open_spotlight(scope));
        app.input(app.field("搜索文件、命令或设置…"), NAME);
        let row = app.named(AccessibilityRole::Option, NAME);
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
    app.check_icon(&mut issues, app.owner_of_text("转到行/列"), "goto-title");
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
