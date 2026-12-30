//! Real rich-editor Slash picker mount and keyboard input, without a window.
use super::*;
use crate::app_shell::reading_column_tests::settle_layout;
use nsh_core::{
    AccessibilityRole, AttributedText, Color, LiveRegion, Measurement, PaintStyle, ViewProps,
    canvas::{CanvasOp, Drawing},
};

const LABEL: &str = "Markdown 插入命令";
const UNFILTERED: &[&str] = &[
    "一级标题",
    "二级标题",
    "三级标题",
    "四级标题",
    "五级标题",
    "六级标题",
    "有序列表",
    "无序列表",
    "任务",
    "代码块",
    "引用",
    "分隔线",
    "链接",
    "图片",
];

struct Mounted {
    core: Core<ApproxTextEngine>,
    document: Rc<Document>,
    input: NodeId,
    props: HashMap<NodeId, Box<ViewProps>>,
    parents: HashMap<NodeId, NodeId>,
    order: Vec<NodeId>,
    text: HashMap<NodeId, Arc<AttributedText>>,
    icons: HashMap<NodeId, Arc<Drawing>>,
    keymap: Option<Arc<Keymap>>,
}

impl Mounted {
    fn new(runtime: &tokio::runtime::Runtime) -> Self {
        let size = Size::new(px(900.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.set_tree_order_tracking(true);
        core.mount_root(&Root::new::<SlashWorkbench>(|| ()));
        let mut controls = Controls::default();
        controls.settle(&mut core);
        let document = DOCUMENT.with(|slot| slot.take().expect("mounted document"));
        let input = controls.first_input.expect("rich editor input");
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let mut mounted = Self {
            core,
            document,
            input,
            props: HashMap::new(),
            parents: HashMap::new(),
            order: Vec::new(),
            text: HashMap::new(),
            icons: HashMap::new(),
            keymap: controls.keymap,
        };
        mounted.settle();
        mounted
    }

    fn settle(&mut self) {
        settle_layout(&mut self.core, |item| match item {
            MountItem::TreeOrder(order) => self.order = order,
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::Remove { id } => {
                self.parents.remove(&id);
            }
            MountItem::Delete { id } => {
                self.parents.remove(&id);
                self.props.remove(&id);
                self.text.remove(&id);
                self.icons.remove(&id);
            }
            MountItem::ViewProps { id, props } => {
                self.props.insert(id, props);
            }
            MountItem::AccessibilityLabel { id, label } => {
                if let Some(props) = self.props.get_mut(&id) {
                    props.accessibility.label = label;
                }
            }
            MountItem::Text { id, text, .. } => {
                self.text.insert(id, text);
            }
            MountItem::Canvas { id, drawing } => {
                self.icons.insert(id, drawing);
            }
            MountItem::Keymap(keymap) => self.keymap = Some(keymap),
            _ => {}
        });
    }

    fn input(&mut self, value: &str) {
        assert!(self.core.component_event(
            self.input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: value.into(),
                count: 1
            },
        ));
        self.settle();
    }

    fn key(&mut self, key: &str) {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let binding = self
            .keymap
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .expect("focus-scoped rich editor binding");
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64)),
        ));
        self.settle();
    }

    fn list(&self) -> Option<NodeId> {
        let lists: Vec<_> = self
            .props
            .iter()
            .filter_map(|(&id, props)| {
                (props.accessibility.role == AccessibilityRole::Listbox
                    && props.accessibility.label.as_deref() == Some(LABEL))
                .then_some(id)
            })
            .collect();
        assert!(lists.len() <= 1, "one Slash picker listbox");
        lists.first().copied()
    }

    fn beneath(&self, mut id: NodeId, owner: NodeId) -> bool {
        while let Some(&parent) = self.parents.get(&id) {
            if parent == owner {
                return true;
            }
            id = parent;
        }
        false
    }

    fn rows(&self) -> Vec<(NodeId, &str, bool)> {
        let list = self.list().expect("visible Slash picker");
        self.order
            .iter()
            .filter_map(|&id| {
                let props = self.props.get(&id)?;
                if props.accessibility.role != AccessibilityRole::Option || !self.beneath(id, list)
                {
                    return None;
                }
                assert_eq!(props.focusable, Some(false));
                Some((
                    id,
                    props.accessibility.label.as_deref().expect("named Option"),
                    props.accessibility.state.selected,
                ))
            })
            .collect()
    }

    fn assert_options(&self, labels: &[&str], selected: Option<&str>) {
        let rows = self.rows();
        assert_eq!(
            rows.iter().map(|&(_, label, _)| label).collect::<Vec<_>>(),
            labels
        );
        assert_eq!(
            rows.iter()
                .filter_map(|&(_, label, marked)| marked.then_some(label))
                .collect::<Vec<_>>(),
            selected.into_iter().collect::<Vec<_>>()
        );
    }

    fn measure(&self, id: NodeId) -> Measurement {
        self.core
            .measure(id)
            .unwrap_or_else(|| panic!("unmeasured mounted node {id}"))
    }

    fn source(&self) -> String {
        self.document.source.snapshot().unwrap().rope.to_string()
    }
}

macro_rules! outline {
    ($id:literal) => {
        include_str!(concat!(
            "../../../assets/origami-icons/outline/",
            $id,
            ".svg"
        ))
    };
}

fn expected_outline(label: &str) -> &str {
    match label {
        "文本" => outline!("markdown-doc"),
        "一级标题" | "二级标题" | "三级标题" | "四级标题" | "五级标题" | "六级标题" =>
        {
            outline!("heading")
        }
        "有序列表" => outline!("list-ordered"),
        "无序列表" => outline!("list-unordered"),
        "任务" => {
            include_str!("../../../assets/origami-icons/motion/task-checkbox-outline.frames")
                .split("\n\n")
                .nth(2)
                .unwrap()
                .lines()
                .last()
                .unwrap()
        }
        "代码块" => outline!("code-block"),
        "引用" => outline!("quote"),
        "分隔线" => outline!("divider-hr"),
        "链接" => outline!("link"),
        "图片" => outline!("image"),
        "表格" => outline!("table-grid"),
        _ => panic!("unexpected Slash command {label}"),
    }
}

#[test]
fn slash_options_draw_their_origami_glyphs_inside_the_same_accessible_row() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut missing = Vec::new();
    let mut task_art = Vec::new();
    for query in ["", "text", "h5", "h6", "common", "table"] {
        let mut mounted = Mounted::new(&runtime);
        mounted.input("/");
        if !query.is_empty() {
            mounted.input(&format!("/{query}"));
        }
        match query {
            "text" => mounted.assert_options(&["文本"], Some("文本")),
            "h5" => mounted.assert_options(&["五级标题"], Some("五级标题")),
            "h6" => mounted.assert_options(&["六级标题"], Some("六级标题")),
            "common" => mounted.assert_options(&["任务", "链接", "图片", "表格"], Some("任务")),
            "table" => mounted.assert_options(&["表格"], Some("表格")),
            _ => {
                // The scroller mounts two viewports of 7 rows. 表格 is row 15.
                mounted.assert_options(UNFILTERED, Some("一级标题"));
                let list = mounted.measure(mounted.list().unwrap()).frame.size;
                assert_eq!(list.height, px(28.0 * 7.0));
                assert!(list.width <= px(260.0));
            }
        }
        let rows = mounted.rows();
        let mut first_label_offset = None;
        for (row, label, selected) in rows {
            let bounds = mounted.measure(row);
            assert_eq!(bounds.frame.size.height, px(28.0), "{label}");
            let glyphs: Vec<_> = mounted
                .icons
                .iter()
                .filter(|(node, _)| mounted.beneath(**node, row))
                .collect();
            eprintln!(
                "slash row {label} query={query:?} selected={selected} height={} icons={}",
                bounds.frame.size.height.0,
                glyphs.len()
            );
            if glyphs.is_empty() {
                missing.push((query, label.to_owned()));
                continue;
            }
            let [(id, drawing)] = glyphs.as_slice() else {
                panic!("one glyph under {label}")
            };
            let glyph = mounted.measure(**id);
            let props = &mounted.props[id];
            assert_eq!(glyph.frame.size, Size::new(px(16.0), px(16.0)));
            assert_eq!(glyph.page.x - bounds.page.x, px(8.0));
            assert_eq!(glyph.page.y - bounds.page.y, px(6.0));
            assert_eq!(props.accessibility.accessible, Some(false));
            assert_eq!(props.accessibility.label, None);
            assert_ne!(props.focusable, Some(true));

            let (label_node, ink) = mounted
                .text
                .iter()
                .find_map(|(&id, text)| {
                    (text.text == label && mounted.beneath(id, row))
                        .then(|| (id, text.spans[0].style.color))
                })
                .expect("painted Option title");
            let label_info = mounted.measure(label_node);
            let offset = label_info.page.x - bounds.page.x;
            assert!(offset >= px(24.0), "{label} title must follow its icon");
            let first = first_label_offset.get_or_insert(offset);
            assert_eq!(offset, *first, "consistent title start");
            // Headings share one icon in the ink of their level.
            let ink = ["一", "二", "三", "四", "五", "六"]
                .iter()
                .position(|name| label.strip_suffix("级标题") == Some(*name))
                .map_or(ink, |level| {
                    let name = format!("outline-h{}", level + 1);
                    crate::origami::initial_tokens()
                        .color(&name)
                        .unwrap()
                        .light
                        .into()
                });
            let expected = nsh_core::svg::drawing(expected_outline(label))
                .unwrap()
                .painted(
                    &PaintStyle::default(),
                    ink,
                    Color::TRANSPARENT,
                    &[],
                    glyph.frame.size,
                );
            if label == "任务" {
                let strokes = drawing
                    .ops
                    .iter()
                    .filter(|op| matches!(op, CanvasOp::Stroke(Some(_))))
                    .count();
                let matches_unchecked = drawing.as_ref() == &expected;
                eprintln!(
                    "slash task art selected={selected} strokes={strokes} matches_unchecked={matches_unchecked}"
                );
                task_art.push((selected, strokes, matches_unchecked));
            } else {
                assert_eq!(
                    drawing.as_ref(),
                    &expected,
                    "{label} must paint its Origami outline in its ink"
                );
            }
        }
    }
    assert!(
        missing.is_empty(),
        "mounted Slash rows without their Origami glyph: {missing:?}"
    );
    assert_eq!(
        task_art,
        [(false, 1, true), (true, 1, true)],
        "the mounted task icon must draw the unchecked box without a second stroke, independent of Option selection"
    );
}

#[test]
fn slash_rows_keep_filter_keyboard_dismissal_and_table_entry() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut mounted = Mounted::new(&runtime);
    mounted.input("/");
    mounted.input("/common");
    let common = &["任务", "链接", "图片", "表格"];
    mounted.assert_options(common, Some("任务"));
    mounted.key("down");
    mounted.assert_options(common, Some("链接"));
    mounted.key("up");
    mounted.assert_options(common, Some("任务"));
    let mut mounted = Mounted::new(&runtime);
    mounted.input("/");
    mounted.input("/no-such-option");
    mounted.assert_options(&[], None);
    assert!(mounted.text.iter().any(|(id, text)| {
        text.text == "没有匹配的命令"
            && mounted.props[id].accessibility.live_region == LiveRegion::Polite
    }));
    let before_escape = mounted.source();
    mounted.key("escape");
    assert!(mounted.list().is_none());
    assert_eq!(mounted.source(), before_escape);

    for sizing in [false, true] {
        let mut mounted = Mounted::new(&runtime);
        mounted.input("/");
        mounted.input("/table");
        mounted.assert_options(&["表格"], Some("表格"));
        mounted.key(if sizing { "right" } else { "enter" });
        assert!(mounted.list().is_none());
        if sizing {
            assert!(
                mounted
                    .props
                    .values()
                    .any(|props| { props.accessibility.label.as_deref() == Some("行数") })
            );
        } else {
            let state = mounted.document.gate.session().state();
            let table = state
                .doc()
                .content()
                .children()
                .iter()
                .find(|node| node.ty().name() == "table")
                .expect("default table");
            assert_eq!(table.child_count(), 3);
            assert_eq!(table.child(0).child_count(), 3);
            assert!(mounted.source().contains('|'));
            assert!(mounted.source().ends_with("保留的邻段"));
            assert!(!mounted.source().contains("/table"));
        }
    }
}
