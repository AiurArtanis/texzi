use super::*;
use nsh_core::{
    Measurement, MouseEvent, PointerType, ROOT_ID, TouchEvent, TouchPhase, TouchPoint,
    platform::{Idiom, InputModality},
};

const CLOSE: &str = "关闭文字工具箱";

thread_local! {
    static SIDEBAR: RefCell<Option<(Rc<Shell>, Rc<Document>, ElementRef)>> = const { RefCell::new(None) };
}

fn fixture_document() -> (Rc<Shell>, ElementRef) {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(LEFT),
        Some(r"C:\texzi-test\sidebar-drag.md".into()),
        Some(true),
    );
    let root = element_ref();
    SIDEBAR.with(|slot| slot.replace(Some((shell.clone(), doc, root))));
    (shell, root)
}

#[component]
fn FullSidebarWorkbench() -> impl IntoElement {
    let (shell, root) = fixture_document();
    view()
        .element_ref(&root)
        .size_full()
        .child(super::super::super::render_shell(shell))
}

#[component]
fn SidebarDragFixture() -> impl IntoElement {
    let (shell, root) = fixture_document();
    view()
        .element_ref(&root)
        .size_full()
        .flex_row()
        .child(super::super::super::file_sidebar(shell.clone(), false))
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .child(super::super::super::groups(shell)),
        )
}

struct Workbench {
    core: Core<ApproxTextEngine>,
    labels: Labels,
    shell: Rc<Shell>,
    doc: Rc<Document>,
    root: ElementRef,
    host: NodeId,
    time: f64,
}

struct Drag {
    node: NodeId,
    page: Point<Points>,
    width: f32,
    path: Vec<NodeId>,
}

fn near(a: f32, b: f32, site: &str) {
    assert!(
        (a - b).abs() <= 0.65,
        "{site}: observed {a} DIP, expected {b} DIP"
    );
}

fn environment(width: f32) -> Environment {
    Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size(px(width), px(700.0)),
        ..Default::default()
    }
}

impl Workbench {
    fn new(width: f32, runtime: &tokio::runtime::Runtime, fixture: Root) -> Self {
        let env = environment(width);
        let mut core = Core::new(ApproxTextEngine, env.window);
        core.set_environment(env);
        core.set_input_modality(InputModality::Pointer);
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&fixture.tokens(crate::origami::initial_tokens()));
        let mut labels = Labels::default();
        settle(&mut core, &mut labels);
        let (shell, doc, root) = SIDEBAR.with(|slot| slot.take().unwrap());
        let host_ref = shell.sidebar_host;
        let host = inspect(&mut core, move || host_ref.node().unwrap());
        Self {
            core,
            labels,
            shell,
            doc,
            root,
            host,
            time: 0.0,
        }
    }

    fn layout(&self, id: NodeId) -> Measurement {
        self.core.measure(id).expect("mounted layout")
    }

    fn width(&self) -> f32 {
        self.layout(self.host).frame.size.width.0
    }

    fn handle(&self) -> NodeId {
        let mut handles = self.labels.names.iter().filter(|(_, label)| {
            matches!(label.as_str(), "调整资源管理器宽度" | "调整文字工具箱宽度")
        });
        let (&id, _) = handles.next().expect("mounted sidebar handle");
        assert!(
            handles.next().is_none(),
            "only the current sidebar owns a handle"
        );
        id
    }

    fn toolbox(&mut self) {
        let shell = self.shell.clone();
        run(&mut self.core, move || shell.toggle_toolbox());
        settle(&mut self.core, &mut self.labels);
        self.labels.one(CLOSE);
        let host = self.shell.sidebar_host;
        self.host = inspect(&mut self.core, move || host.node().unwrap());
    }

    fn resize(&mut self, width: f32) {
        let env = environment(width);
        self.core.set_viewport(env.window);
        self.core.set_environment(env);
        settle(&mut self.core, &mut self.labels);
    }

    fn move_hover(&mut self, p: Option<Point<Points>>) -> Vec<(NodeId, EventKind)> {
        let root = self.root;
        run(&mut self.core, move || {
            root.hover_at(p.map(|page_position| {
                let mut mouse = MouseEvent::default();
                mouse.page_position = page_position;
                mouse
            }));
        });
        let mut events = vec![];
        settle_events(
            &mut self.core,
            &mut self.labels,
            Instant::now,
            |id, kind| {
                events.push((id, kind));
            },
        );
        events
    }

    fn start(&mut self) -> Drag {
        let node = self.handle();
        let band = self.layout(node);
        near(band.frame.size.width.0, 5.0, "trailing handle");
        let page = point(
            band.page.x + band.frame.size.width * 0.5,
            band.page.y + px(16.0),
        );
        self.move_hover(None);
        assert!(
            self.move_hover(Some(page))
                .contains(&(node, EventKind::MouseEnter))
        );
        let mut path = vec![node];
        while let Some(parent) = self.labels.parents.get(path.last().unwrap()) {
            path.push(*parent);
        }
        assert!(
            path.contains(&self.host),
            "handle belongs to the measured sidebar"
        );
        let drag = Drag {
            node,
            page,
            width: self.width(),
            path,
        };
        self.touch(&drag, TouchPhase::Start, drag.width);
        drag
    }

    fn touch(&mut self, drag: &Drag, phase: TouchPhase, width: f32) {
        self.time += 16.0;
        let page = point(drag.page.x + px(width - drag.width), drag.page.y);
        let origin = self.layout(drag.node).page;
        let point = TouchPoint {
            id: 1,
            target: drag.node,
            path: drag.path.clone(),
            page,
            location: point(page.x - origin.x, page.y - origin.y),
            changed: true,
            pointer_type: PointerType::Mouse,
            pressure: TouchPoint::default_pressure(phase, true),
            tilt_x: 0.0,
            tilt_y: 0.0,
        };
        self.core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase,
                timestamp: self.time,
                points: vec![point],
                modifiers: Default::default(),
                activated: None,
            })),
        );
        settle(&mut self.core, &mut self.labels);
        assert_eq!(self.handle(), drag.node, "same responder until release");
    }

    fn drag_to(&mut self, to: f32) {
        let drag = self.start();
        self.touch(&drag, TouchPhase::Move, to);
        self.touch(&drag, TouchPhase::End, to);
    }

    fn two_columns(&self, a: &str, b: &str) {
        let panel = self.layout(self.labels.one("文字工具箱"));
        let handle = self.layout(self.handle());
        let left = self.layout(self.labels.one(a));
        let right = self.layout(self.labels.one(b));
        assert_eq!(left.frame.size, size(px(34.0), px(34.0)), "{a}");
        assert_eq!(left.frame.size, right.frame.size, "{a}, {b}");
        assert_eq!(left.page.y, right.page.y, "{a}, {b}");
        near(right.page.x.0 - left.page.x.0, 40.0, "tile pitch");
        let left_margin = left.page.x.0 - panel.page.x.0;
        let right_edge = right.page.x.0 + right.frame.size.width.0;
        let right_margin = panel.page.x.0 + panel.frame.size.width.0 - right_edge;
        assert!(
            left_margin >= 7.5 && right_margin >= 7.5,
            "tile margins {left_margin}, {right_margin}"
        );
        assert!(
            (left_margin - right_margin).abs() <= 1.0,
            "off-center tile margins: {left_margin}, {right_margin}"
        );
        assert!(
            right_edge <= handle.page.x.0,
            "right tile under trailing handle"
        );
        eprintln!(
            "tile pair {a}/{b} outer={} panel={panel:?} left={left:?} right={right:?} handle={handle:?}",
            self.width()
        );
    }
}

fn with_workbench(width: f32, test: impl FnOnce(&mut Workbench)) {
    with_root(width, Root::of::<SidebarDragFixture>(), test);
}

fn with_root(width: f32, root: Root, test: impl FnOnce(&mut Workbench)) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    test(&mut Workbench::new(width, &runtime, root));
}

#[test]
fn mounted_title_workspace_and_modern_tab_strip_follow_visible_sidebar() {
    fn chrome(w: &mut Workbench, stage: &str, slot: f32, compact: bool) {
        let workspace_id = w.labels.one("工作区菜单");
        let host = w.shell.sidebar_host;
        let shown = inspect(&mut w.core, move || host.node().is_some());
        let toggle_id = w.labels.one(if shown {
            "收起侧边栏"
        } else {
            "展开侧边栏"
        });
        let strip_ref = w.shell.tab_drag.strip;
        let strip_id = inspect(&mut w.core, move || strip_ref.node().unwrap());
        let tab_id = w.labels.one("sidebar-drag.md（已保存）");
        let workspace = w.layout(workspace_id);
        let toggle = w.layout(toggle_id);
        let strip = w.layout(strip_id);
        let tab = w.layout(tab_id);
        let end = toggle.page.x.0 + toggle.frame.size.width.0;
        eprintln!(
            "{stage} workspace[{workspace_id}]={workspace:?} toggle[{toggle_id}]={toggle:?} strip[{strip_id}]={strip:?} tab[{tab_id}]={tab:?}"
        );
        near(workspace.page.x.0, 44.0, stage);
        near(end - workspace.page.x.0, slot, stage);
        near(strip.page.x.0, if compact { 0.0 } else { end }, stage);
        assert_eq!(strip.page.y.0 > toggle.page.y.0, compact, "{stage}");
        assert!(
            std::iter::successors(Some(tab_id), |id| w.labels.parents.get(id).copied())
                .any(|id| id == strip_id),
            "{stage}: the document tab must belong to the measured strip"
        );
        let left = tab.page.x.0.max(strip.page.x.0);
        let right = (tab.page.x + tab.frame.size.width)
            .0
            .min((strip.page.x + strip.frame.size.width).0);
        let top = tab.page.y.0.max(strip.page.y.0);
        let bottom = (tab.page.y + tab.frame.size.height)
            .0
            .min((strip.page.y + strip.frame.size.height).0);
        assert!(
            right > left && bottom > top,
            "{stage}: tab and strip must visibly overlap"
        );
    }

    fn press(w: &mut Workbench, label: &str) {
        let id = w.labels.one(label);
        assert!(
            w.core
                .component_event(id, EventKind::Press, &EventPayload::None)
        );
        settle(&mut w.core, &mut w.labels);
    }

    with_root(1100.0, Root::of::<FullSidebarWorkbench>(), |w| {
        w.drag_to(296.0);
        near(w.width(), 296.0, "wide Explorer");
        chrome(w, "wide Explorer", 296.0, false);
        w.toolbox();
        for (width, slot) in [(120.0, 150.0), (140.0, 150.0), (176.0, 176.0)] {
            w.drag_to(width);
            near(w.width(), width, "wide Toolbox");
            chrome(w, "wide Toolbox", slot, false);
        }
        press(w, "资源管理器");
        let host = w.shell.sidebar_host;
        let restored = inspect(&mut w.core, move || host.node().unwrap());
        near(
            w.layout(restored).frame.size.width.0,
            296.0,
            "restored Explorer",
        );
        chrome(w, "restored Explorer", 296.0, false);
        press(w, "收起侧边栏");
        chrome(w, "collapsed Explorer", 296.0, false);
    });
    with_root(600.0, Root::of::<FullSidebarWorkbench>(), |w| {
        w.toolbox();
        near(w.width(), 212.0, "capped Toolbox");
        chrome(w, "capped Toolbox", 212.0, false);
        w.drag_to(120.0);
        near(w.width(), 120.0, "narrow Toolbox");
        chrome(w, "narrow Toolbox", 150.0, false);
        press(w, CLOSE);
        w.resize(335.0);
        for (stage, open) in [
            ("compact drawer closed", false),
            ("compact drawer open", true),
        ] {
            let host = w.shell.sidebar_host;
            assert_eq!(
                inspect(&mut w.core, move || host.node().is_some()),
                open,
                "{stage}"
            );
            chrome(w, stage, 106.0, true);
            press(
                w,
                if open {
                    "收起侧边栏"
                } else {
                    "展开侧边栏"
                },
            );
        }
    });
}

#[test]
fn same_handle_continuously_crosses_toolbox_tiers_and_minimum() {
    with_workbench(1100.0, |w| {
        w.toolbox();
        let cut = w.labels.one("剪切");
        let copy = w.labels.one("复制");
        let key = crate::native_menu::commands()
            .iter()
            .find(|command| command.id == "texzi.edit.cut")
            .and_then(displayed_key)
            .unwrap()
            .to_owned();
        let drag = w.start();
        let group = w.labels.one("文字工具箱");
        let inset = w.width() - w.layout(group).frame.size.width.0;
        for (target, expected, name, shortcut) in [
            (217.0 + inset, 217.0 + inset, true, true),
            (215.0 + inset, 215.0 + inset, true, false),
            (161.0 + inset, 161.0 + inset, true, false),
            (159.0 + inset, 159.0 + inset, false, false),
            (140.0, 140.0, false, false),
            (60.0, 120.0, false, false),
            (167.0 + inset, 167.0 + inset, false, false),
            (168.0 + inset, 168.0 + inset, true, false),
            (223.0 + inset, 223.0 + inset, true, false),
            (224.0 + inset, 224.0 + inset, true, true),
        ] {
            w.touch(&drag, TouchPhase::Move, target);
            eprintln!(
                "move {target} width {} panel {} handle {} controls {cut}/{copy}",
                w.width(),
                w.layout(group).frame.size.width.0,
                w.handle()
            );
            near(w.width(), expected, "dragged sidebar");
            assert_eq!((w.labels.one("剪切"), w.labels.one("复制")), (cut, copy));
            assert_eq!(
                (w.labels.renders("剪切"), w.labels.renders(&key)),
                (name, shortcut),
                "requested {target}, panel {}",
                w.layout(group).frame.size.width.0
            );
        }
        w.touch(&drag, TouchPhase::End, 224.0 + inset);
    });
}

#[test]
fn explorer_and_folder_search_restore_the_width_before_toolbox_drag() {
    with_workbench(1100.0, |w| {
        w.drag_to(120.0);
        near(w.width(), 160.0, "explorer keeps its own minimum");
        w.drag_to(296.0);
        near(w.width(), 296.0, "explorer manual");
        w.toolbox();
        near(w.width(), 252.0, "toolbox has its own default");
        w.drag_to(500.0);
        near(w.width(), 360.0, "toolbox maximum");
        w.drag_to(120.0);
        near(w.width(), 120.0, "manual toolbox");
        let close = w.labels.one(CLOSE);
        assert!(
            w.core
                .component_event(close, EventKind::Press, &EventPayload::None)
        );
        settle(&mut w.core, &mut w.labels);
        assert!(w.labels.renders("资源管理器"));
        near(w.width(), 296.0, "explorer restored");
        let shell = w.shell.clone();
        run(&mut w.core, move || shell.run("texzi.find.inFolder"));
        settle(&mut w.core, &mut w.labels);
        near(w.width(), 296.0, "folder search");
        let shell = w.shell.clone();
        assert_eq!(
            inspect(&mut w.core, move || shell.panel.get_untracked()),
            "folder"
        );
        w.toolbox();
        near(w.width(), 120.0, "toolbox restored");
    });
}

#[test]
fn minimum_drag_leaves_two_complete_columns_in_prose_and_table() {
    with_workbench(1100.0, |w| {
        w.toolbox();
        let drag = w.start();
        w.touch(&drag, TouchPhase::Move, 140.0);
        near(w.width(), 140.0, "prototype reference width");
        w.two_columns("剪切", "复制");
        w.touch(&drag, TouchPhase::Move, 120.0);
        w.touch(&drag, TouchPhase::End, 120.0);
        near(w.width(), 120.0, "minimum");
        w.two_columns("剪切", "复制");
        assert!(w.labels.lacks("后插一行"));
        set_cell(&mut w.core, &w.doc, 1, 1, 1);
        settle(&mut w.core, &mut w.labels);
        w.two_columns("剪切", "复制");
        w.two_columns("前插一行", "后插一行");
    });
}

#[test]
fn six_hundred_dip_auto_limit_preserves_each_manual_preference() {
    with_workbench(1100.0, |w| {
        w.toolbox();
        near(w.width(), 252.0, "toolbox default");
        w.resize(600.0);
        near(w.width(), 212.0, "automatic 600 DIP limit");
        assert!(w.labels.renders("剪切"));
        w.resize(1100.0);
        near(w.width(), 252.0, "passive resize preserved default");
        w.resize(600.0);
        w.drag_to(140.0);
        near(w.width(), 140.0, "manual 140 from capped visible width");
        assert!(!w.labels.renders("剪切"));
        w.resize(1100.0);
        near(w.width(), 140.0, "wide window preserves manual preference");
    });
}

#[test]
fn clipped_right_column_can_be_pressed_after_vertical_scroll_alone() {
    with_workbench(1100.0, |w| {
        let mut env = environment(1100.0);
        env.window.height = px(240.0);
        w.core.set_viewport(env.window);
        w.core.set_environment(env);
        settle(&mut w.core, &mut w.labels);
        w.toolbox();
        w.drag_to(120.0);
        near(w.width(), 120.0, "short viewport minimum");
        set_cell(&mut w.core, &w.doc, 3, 0, 0);
        settle(&mut w.core, &mut w.labels);

        let group = w.labels.one("文字工具箱");
        let scroller = w.labels.parents[&group];
        let viewport = w.layout(scroller);
        let content = w.layout(group);
        // Rows far below the viewport mount only once they come near it.
        let heading = w.labels.one("表格操作 [R1 · C1]");
        let original = w.layout(heading);
        let bottom = viewport.page.y + viewport.frame.size.height;
        assert!(original.page.y >= bottom, "row command starts offscreen");
        let max_y = content.frame.size.height - viewport.frame.size.height;
        let y = (original.page.y - viewport.page.y) - viewport.frame.size.height * 0.25;
        assert!(
            y > px(0.0) && y <= max_y,
            "valid vertical scroll {y:?}/{max_y:?}"
        );
        // Reflect the offset reported by a platform scroll on the mounted Scroll.
        // Core uses this same offset for rendering coordinates and point hit tests.
        w.core
            .set_scroll_offset(scroller, point(px(0.0), y), u32::MAX);
        settle(&mut w.core, &mut w.labels);
        let revealed = w.layout(heading);
        near(
            original.page.y.0 - revealed.page.y.0,
            y.0,
            "actual vertical displacement",
        );
        assert_eq!(
            original.page.x, revealed.page.x,
            "no horizontal displacement"
        );
        let right = w.labels.one("后插一行");
        assert!(!w.labels.button_state(right).disabled);
        let revealed = w.layout(right);
        assert!(
            revealed.page.y >= viewport.page.y
                && revealed.page.y + revealed.frame.size.height <= bottom
        );
        w.two_columns("前插一行", "后插一行");

        // Resolve the right edge by page position, using the whole workbench's
        // clipping / z order. Looking up the ID and pressing it directly would
        // also activate a button hidden outside the scroll viewport.
        let at = point(
            revealed.page.x + revealed.frame.size.width - px(1.0),
            revealed.page.y + revealed.frame.size.height * 0.5,
        );
        let root = w.root;
        run(&mut w.core, move || {
            let _answer = root.press_at(nsh_core::PressEvent {
                page_position: at,
                ..Default::default()
            });
        });
        let _ = w.core.commit();
        let mut events = vec![];
        w.core.take_events(&mut events);
        let mut hits = vec![];
        for event in events {
            if let JsEvent::Event(id, EventKind::Press, payload) = event {
                hits.push(id);
                assert_eq!(id, right, "wrong control at {at:?}");
                assert!(w.core.component_event(id, EventKind::Press, &payload));
            }
        }
        assert_eq!(hits, [right], "exactly one hit on the revealed tile");
        settle(&mut w.core, &mut w.labels);
        let expected = LEFT.replacen("| X1 | Y1 |", "|  |  |\r\n| X1 | Y1 |", 1);
        assert_eq!(bytes(&w.doc), expected.as_bytes());
        let doc = w.doc.clone();
        run(&mut w.core, move || doc.gate.shell_history(true).unwrap());
        assert_eq!(bytes(&w.doc), LEFT.as_bytes());
        eprintln!(
            "toolbox scroll group={group} scroll={scroller} content={content:?} window={viewport:?} original={original:?} offset=(0,{y:?}) revealed={revealed:?} hit={at:?} target={right}"
        );
    });
}

#[test]
fn explorer_and_untouched_toolbox_never_share_a_width() {
    with_workbench(1100.0, |w| {
        w.drag_to(260.0);
        w.toolbox();
        near(w.width(), 252.0, "toolbox default beside a wider explorer");
        let drag = w.start();
        w.touch(&drag, TouchPhase::End, drag.width);
        let close = w.labels.one(CLOSE);
        assert!(
            w.core
                .component_event(close, EventKind::Press, &EventPayload::None)
        );
        settle(&mut w.core, &mut w.labels);
        assert!(w.labels.renders("资源管理器"));
        w.drag_to(296.0);
        near(w.width(), 296.0, "new explorer preference");
        w.toolbox();
        near(
            w.width(),
            252.0,
            "an unmoved handle keeps the toolbox default",
        );
    });
}
