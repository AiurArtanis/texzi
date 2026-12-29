use super::*;
use crate::mermaid::{DiagramTheme, Request, budget, is_static_svg};

fn preview(body: &str, theme: impl Into<DiagramTheme>) -> (Scene, String) {
    let fence = format!("~~~mermaid\r\n{body}\r\n~~~");
    let theme = theme.into();
    let r = Request::new(&fence, 11, 17, theme).unwrap();
    let source = &r.fence[r.body.clone()];
    let (scene, svg, _) = r
        .preview_output(budget::preflight(source).unwrap(), source)
        .unwrap();
    assert!(r.matches(&fence, 11, 17, theme));
    assert_eq!(r.source_range(), 11..11 + fence.len());
    assert!(is_static_svg(svg.as_bytes()));
    (scene, svg)
}

fn words(i: &Item) -> String {
    i.label
        .as_ref()
        .map_or(String::new(), |p| p.label.text().replace('\n', ""))
}

fn role<'a>(scene: &'a Scene, role: &'a str) -> impl Iterator<Item = &'a Item> {
    scene
        .items
        .iter()
        .filter(move |it| it.role.as_str() == role)
}

#[test]
fn foreground_and_semantic_lines_contrast_on_the_three_ground_levels() {
    let modes = [
        "soft-ribbon",
        "indigo-sea",
        "autumn-glow",
        "burgundy-amber",
        "mist-white",
    ]
    .into_iter()
    .flat_map(|name| [false, true].map(|dark| DiagramTheme::palette(name, dark)));
    for mode in modes.chain([
        DiagramTheme::high_contrast(0xffffff, 0, 0x00009f),
        DiagramTheme::high_contrast(0, 0xffffff, 0x1aebff),
        DiagramTheme::high_contrast(0x081024, 0xffffaa, 0x0a1510),
    ]) {
        let t = mode.colors();
        for paper in [t.bg, t.surface, t.surface_alt] {
            for ink in [t.fg, t.muted, t.accent, t.critical] {
                assert!(contrast(ink, paper) >= 4.5, "{mode:?} {ink:?}");
            }
            for pen in [t.line, t.border].into_iter().chain(t.series) {
                assert!(contrast(pen, paper) >= 3., "{mode:?} {pen:?}");
            }
        }
    }
}

#[test]
fn classdef_preserves_readable_opaque_ink_and_repairs_the_rest() {
    let graph = "flowchart LR\n A[甲]:::demo -->|批准| B\n classDef demo ";
    let paint =
        "fill:#123abc,color:#123abc,stroke:#090970,stroke-width:3px,stroke-dasharray:5 3,opacity:0";
    let source = format!("{graph}{paint}");
    for dark in [false, true] {
        let (_, base) = preview("graph LR\nA --> B", dark);
        assert!(!base.contains("limu-flowchart-casing"));
        let (scene, svg) = preview(&source, dark);
        let a = role(&scene, flowchart::NODE).next().unwrap();
        assert_eq!(a.style.fill, Some(Paint::own(Color::hex("#123abc"))));
        assert_eq!(a.style.text, Some(Paint::own(Color::hex("#ffffff"))));
        assert_eq!(a.style.stroke_width, Some(3.));
        assert_eq!(a.style.dash, Some(vec![5., 3.]));
        assert!(svg.contains("fill=\"#123abc\"") && !svg.contains("opacity=\"0\""));
        let edge = role(&scene, flowchart::EDGE).next().unwrap();
        let casing = role(&scene, flowchart::CASING).next().unwrap();
        assert_eq!(
            casing.style.stroke_width,
            Some(edge.style.stroke_width.unwrap() + 3.4)
        );
        assert_eq!(casing.parts[0].outline, edge.parts[0].outline);
        assert!(svg.find("limu-flowchart-casing") < svg.find("limu-flowchart-edge"));
        let hc = if dark {
            DiagramTheme::high_contrast(0, 0xffffff, 0x1aebff)
        } else {
            DiagramTheme::high_contrast(0xffffff, 0, 0x00009f)
        };
        let (contrast, xml) = preview(&source, hc);
        assert!(!xml.contains("#123abc") && !xml.contains("#090970") && !xml.contains("-casing"));
        assert!(
            role(&contrast, flowchart::NODE).all(|i| i.style.fill == Some(Paint::BG)
                && i.style.stroke == Some(Paint::FG)
                && i.style.stroke_width.unwrap() >= 1.5
                && i.style.dash.is_none())
        );
    }
    let (_, clean) = preview(
        &format!("{graph}fill:#fed421,color:#001133,stroke-width:999px"),
        false,
    );
    assert!(clean.contains("#001133") && !clean.contains("width=\"999\""));
    let (unchanged, _) = preview(
        &format!("{graph}fill:#123abc44,stroke-width:0.8px,stroke-dasharray:4 18,rx:35,opacity:0"),
        false,
    );
    let node = role(&unchanged, flowchart::NODE).next().unwrap();
    assert_eq!(node.style.fill, Some(Paint::SURFACE));
    assert_eq!(node.style.radius, Some(8.));
    assert_eq!(node.style.stroke_width, Some(1.5));
    assert!(node.style.dash.is_none());
    let (yellow, _) = preview(
        &format!("{graph}fill:#fed421,color:#fed421,stroke:#090970"),
        true,
    );
    let node = role(&yellow, flowchart::NODE).next().unwrap();
    assert_eq!(node.style.text, Some(Paint::own(Color::hex("#181B25"))));
    assert_eq!(node.style.stroke, Some(Paint::BORDER));
    for css in [
        "fill:url(https://example.invalid/x)",
        "stroke:URL (x)",
        "@import 'x'",
        "font-size:900px",
        "color:javascript:x",
    ] {
        assert_eq!(
            budget::preflight(&format!("{graph}{css}")),
            Err(Diagnostic::Unsafe)
        );
    }
}

#[test]
fn nested_generic_and_visibility_survive_member_wrapping() {
    let (scene, svg) = preview(
        "classDiagram\n class Tool {\n  #cache: Map~String, List~RenderItem~~\n  ~visible\n  +get() Map~String, List~类型~~\n  -name: 未配对~\n }\n note for Tool \"我是~普通~文字\"",
        false,
    );
    let class_box = role(&scene, class::CLASS).next().unwrap().bounds;
    let attrs: Vec<_> = role(&scene, class::ATTRIBUTE).collect();
    assert_eq!(words(attrs[0]), "#cache: Map<String, List<RenderItem>>");
    assert_eq!(words(attrs[1]), "~visible");
    assert_eq!(words(attrs[2]), "-name: 未配对~");
    assert_eq!(
        words(role(&scene, class::METHOD).next().unwrap()),
        "+get() : Map<String, List<类型>>"
    );
    assert!(svg.contains("我是~普通~文字") && svg.contains("Map&lt;String,"));
    assert!(attrs[0].label.as_ref().unwrap().label.lines.len() > 1);
    for item in attrs.iter().copied().chain(role(&scene, class::METHOD)) {
        let b = item.label_bounds();
        assert!(
            b.x >= class_box.x
                && b.x + b.w <= class_box.x + class_box.w
                && b.y >= class_box.y
                && b.y + b.h <= class_box.y + class_box.h
        );
    }
}

#[test]
fn pie_outside_percentage_retains_its_own_wedge_and_complete_legend() {
    let (scene, svg) = preview(
        "pie\n \"甲\" : 70\n \"乙\" : 24\n \"丙\" : 5\n \"丁\" : 1",
        true,
    );
    assert_eq!(role(&scene, "pie.leader").count(), 1);
    assert!(role(&scene, pie::LEGEND).any(|i| words(i) == "丁 [1]"));
    assert!(
        role(&scene, pie::SLICE_LABEL).any(|i| words(i) == "1%" && i.style.halo == Some(Paint::BG))
    );
    assert!(svg.find("limu-pie-leader") < svg.find("limu-pie-slice-label"));
    let (tiny, _) = preview("pie\n \"占多数\" : 1000\n \"极少量\" : 1", false);
    assert!(role(&tiny, pie::LEGEND).any(|i| words(i) == "极少量 [1]"));
    let body = (1..=17).fold("pie".to_owned(), |s, n| format!("{s}\n \"组{n}\" : 10"));
    let (many, _) = preview(&body, false);
    assert_eq!(role(&many, "pie.legend-key").count(), 17);
    assert_eq!(role(&many, "pie.leader").count(), 9);
    assert_eq!(role(&many, "pie.hatching").count(), 9);
    for n in [9, 17] {
        assert!(role(&many, pie::SLICE_LABEL).any(|i| words(i).ends_with(&format!(" S{n}"))));
        assert!(role(&many, pie::LEGEND).any(|i| words(i) == format!("组{n} [10] S{n}")));
    }
}

#[test]
fn mindmap_depth_journey_keys_and_schedule_status_have_non_color_cues() {
    let (map, _) = preview("mindmap\n root((根))\n  甲\n   乙\n    丙\n  丁", false);
    let edges: Vec<_> = role(&map, mindmap::EDGE).collect();
    assert!(
        edges[0].style.stroke_width > edges[1].style.stroke_width
            && edges[1].style.stroke_width > edges[2].style.stroke_width
    );
    assert_ne!(edges[0].style.dash, edges[3].style.dash);
    let branches = (1..=9).fold("mindmap\n root((中心))".to_owned(), |s, n| {
        format!("{s}\n  分支{n}")
    });
    let (repeat, _) = preview(&branches, true);
    assert_eq!(
        role(&repeat, "mindmap.branch-key")
            .map(words)
            .collect::<Vec<_>>(),
        ["S9"]
    );
    let (journey, _) = preview(
        "journey\n section 开始\n 起草: 5: 甲,乙\n 复查: 1: 甲",
        true,
    );
    let actors: Vec<_> = role(&journey, journey::ACTOR).collect();
    assert_eq!(actors.len(), 3);
    assert_eq!(role(&journey, journey::LEGEND).count(), 2);
    assert_eq!(role(&journey, journey::FACE).count(), 2);
    for a in actors {
        let key = role(&journey, journey::LEGEND)
            .find(|k| k.id == a.id)
            .unwrap();
        assert_eq!(a.style.stroke, key.style.stroke);
    }
    let (time, _) = preview(
        "gantt\n dateFormat YYYY-MM-DD\n section 排期\n 完成 :done, d, 2026-12-24, 2d\n 审核 :active, crit, a, after d, 1d\n 交付 :milestone, m, after a, 0d",
        true,
    );
    assert_eq!(role(&time, "gantt.status").count(), 2);
    assert_eq!(role(&time, gantt::TASK).count(), 3);
    assert!(role(&time, "gantt.task-label").any(|l| words(l) == "审核"));
    assert!(role(&time, gantt::TICK).count() > 1);
}

#[test]
fn c4_dynamic_keeps_the_authored_number_only_when_it_matches_the_ordinal() {
    let body = "Component(a, \"编辑器\")\n Component(b, \"渲染器\")\n Rel(a,b,\"1. 推送\")\n Rel(b,a,\"3. 确认\")";
    let (dynamic, _) = preview(&format!("C4Dynamic\n {body}"), false);
    let messages: Vec<_> = role(&dynamic, c4::REL_LABEL).map(words).collect();
    assert_eq!(messages, ["1. 推送", "2: 3. 确认"]);
    let (other, _) = preview(
        "C4Component\n Component(a, \"编辑器\")\n Component(b, \"渲染器\")\n Rel(a,b,\"1: 1. 推送\")",
        false,
    );
    assert_eq!(
        words(role(&other, c4::REL_LABEL).next().unwrap()),
        "1: 1. 推送"
    );
}

#[test]
fn label_backing_clears_class_diamonds_and_fork_size_does_not_depend_on_zoom() {
    let (class_diagram, _) = preview("classDiagram\n A \"1\" *-- \"0..*\" B : 组合", false);
    let edge = role(&class_diagram, class::RELATION)
        .next()
        .unwrap()
        .edge()
        .unwrap();
    assert_eq!(role(&class_diagram, class::CARDINALITY).count(), 2);
    let diamond = edge.ends.iter().flatten().next().unwrap();
    for label in
        role(&class_diagram, class::CARDINALITY).chain(role(&class_diagram, class::EDGE_LABEL))
    {
        assert_eq!(label.style.fill, Some(Paint::BG));
        let b = label.bounds;
        assert!(
            diamond.at.x + 8. <= b.x
                || b.x + b.w <= diamond.at.x - 8.
                || diamond.at.y + 8. <= b.y
                || b.y + b.h <= diamond.at.y - 8.
        );
    }
    let (states, _) = preview(
        "stateDiagram-v2\n state F <<fork>>\n state J <<join>>\n [*] --> F\n F --> A\n F --> B\n A --> J\n B --> J\n J --> [*]",
        true,
    );
    for name in [state::FORK, state::JOIN] {
        let bar = role(&states, name).next().unwrap();
        let Outline::Box { rect, .. } = &bar.parts[0].outline else {
            panic!("missing bar")
        };
        assert_eq!(rect.w.min(rect.h), 6.);
    }
}

#[test]
fn selectors_do_not_enable_css_and_comments_do_not_select_a_member_type() {
    for name in ["image-set", "font-size", "font-family"] {
        let graph = format!("flowchart LR\n A[甲]:::{name}\n classDef {name} fill:#123abc");
        assert!(preview(&graph, false).1.contains("#123abc"));
        assert_eq!(
            budget::preflight(&format!("{graph},stroke:url(http://example.invalid/image)")),
            Err(Diagnostic::Unsafe)
        );
    }
    let body = "classDiagram\n %% Map~String, List<RenderItem~>\n class A {\n #cache: Map~String, List~RenderItem~~\n }\n class B {\n #cache: Map~String, List<RenderItem~>\n }";
    let (scene, _) = preview(body, true);
    let member = role(&scene, class::ATTRIBUTE)
        .find(|i| i.id.as_deref() == Some("A"))
        .unwrap();
    assert_eq!(words(member), "#cache: Map<String, List<RenderItem>>");
}

#[test]
fn dynamic_ordinal_uses_the_same_header_as_the_parser() {
    for prefix in ["", "\u{feff}", "\u{feff}%% details\r"] {
        for eol in ["\r", "\n", "\r\n"] {
            let body = format!(
                "{prefix}C4Dynamic{eol} Component(a, \"甲\"){eol} Component(b, \"乙\"){eol} Rel(a,b,\"1. 推送\")"
            );
            let (scene, _) = preview(&body, false);
            assert_eq!(
                words(role(&scene, c4::REL_LABEL).next().unwrap()),
                "1. 推送"
            );
        }
    }
}

#[test]
fn forced_pie_still_uses_canvas_between_slices_and_keeps_tiny_values() {
    for theme in [
        DiagramTheme::high_contrast(0, 0xffffff, 0x1aebff),
        DiagramTheme::high_contrast(0xffffff, 0, 0x00009f),
    ] {
        let th = theme.colors();
        let (scene, _) = preview(
            "pie showData\n \"甲\":70\n \"乙\":24\n \"丙\":5\n \"丁\":1",
            theme,
        );
        assert_eq!(role(&scene, pie::SLICE).count(), 4);
        for part in role(&scene, pie::SLICE) {
            assert_eq!(part.style.stroke_width, Some(1.8));
            assert_eq!(part.style.stroke, Some(Paint::BG));
            assert!(contrast(part.style.fill.unwrap().color(&th), th.bg) >= 3.);
        }
        for (prefix, name) in [
            ("title 分布 {A}", "少量 {B}"),
            ("%% {A}", "少量 {B}"),
            ("accDescr {\n \"少量\" : 77\n }", "少量"),
        ] {
            let body = format!("pie\n {prefix}\n \"主要\":1000\n \"{name}\":1\n \"{name}\":2");
            let (scene, _) = preview(&body, theme);
            assert!(role(&scene, pie::LEGEND).any(|i| words(i) == format!("{name} [1]")));
        }
        // The first closing brace ends accDescr, even within this apparent
        // pseudo-entry. The remaining text must still fail the real parser.
        let malformed = "pie\n accDescr {\n \"少量 {B}\" : 77\n }\n \"主要\":1000\n \"少量 {B}\":1";
        assert_eq!(
            crate::mermaid::parse(malformed).err(),
            Some(Diagnostic::Invalid)
        );
    }
}

#[test]
fn c4_callouts_do_not_cover_unrelated_routes_or_each_other() {
    let src = "C4Container\n System_Boundary(b1, \"本地进程\") {\n Container(ui, \"编辑器\", \"NSH\")\n Container(md, \"渲染\", \"limu\")\n ContainerDb(fs, \"存储\", \"磁盘\")\n ContainerQueue(q, \"队列\", \"异步\")\n }\n Rel(ui,q,\"投递围栏\",\"消息\")\n Rel(q,ui,\"调度布局\",\"工作线程\")\n Rel(ui,fs,\"原子写盘\",\"File I/O\")";
    let (scene, _) = preview(src, false);
    let labels: Vec<_> = role(&scene, c4::REL_LABEL).collect();
    assert_eq!(labels.len(), 3);
    for (i, l) in labels.iter().enumerate() {
        let b = l.bounds;
        assert!(b.x >= 0. && b.x + b.w <= scene.width && b.y >= 0. && b.y + b.h <= scene.height);
        for other in &labels[..i] {
            let a = other.bounds;
            assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y);
        }
        for path in role(&scene, c4::REL).filter(|p| p.id != l.id) {
            let route = &path.edge().unwrap().route;
            for pair in route.windows(2) {
                let (a, z) = (pair[0], pair[1]);
                if a.y == z.y && a.y >= b.y && a.y <= b.y + b.h {
                    assert!(
                        a.x.max(z.x) <= b.x || a.x.min(z.x) >= b.x + b.w,
                        "{} crosses {}",
                        path.id.as_ref().unwrap(),
                        words(l)
                    );
                }
            }
        }
    }
}

#[test]
fn saturated_labels_gain_callout_space_rather_than_obscuring_the_title() {
    let src = "flowchart LR\n A -->|显示| B";
    let mut scene = crate::mermaid::layout(&crate::mermaid::parse(src).unwrap()).unwrap();
    let mut occupied = Item::new(Kind::Node, "test.occupied");
    let original_height = scene.height;
    occupied.bounds = Rect::new(0., 0., scene.width, scene.height);
    scene.items.push(occupied);
    connectors::position(&mut scene);
    let label = role(&scene, flowchart::EDGE_LABEL).next().unwrap();
    assert!(label.bounds.y > original_height);
    assert!(label.bounds.y + label.bounds.h <= scene.height);
    assert_eq!(words(label), "显示");
    assert_eq!(role(&scene, "label.leader").count(), 1);
}

#[test]
fn c4_callouts_wrap_in_bounds_and_count_towards_the_final_limit() {
    let body = "C4Context\nPerson(p, \"人\")\nSystem(q, \"服务\")\nRel(p,q,\"请求\",\"API\")\nRel(q,p,\"回应\")";
    // Reserve the original scene and force all relations onto the rail.
    let occupied = |width| {
        let mut scene = crate::mermaid::layout(&crate::mermaid::parse(body).unwrap()).unwrap();
        scene.width = width;
        scene.height = 3000.;
        let mut obstacle = Item::new(Kind::Node, "test.occupied");
        obstacle.bounds = Rect::new(0., 0., width, scene.height);
        scene.items.push(obstacle);
        scene
    };
    let mut scene = occupied(80.);
    connectors::position(&mut scene);
    let boxes: Vec<_> = role(&scene, c4::REL_LABEL).map(|i| i.bounds).collect();
    assert_eq!(boxes.len(), 2);
    assert_eq!(role(&scene, "label.leader").count(), 2);
    assert!(boxes[0].y + boxes[0].h <= boxes[1].y || boxes[1].y + boxes[1].h <= boxes[0].y);
    for b in boxes {
        assert!(b.x >= 0. && b.x + b.w <= scene.width);
        assert!(b.y > 3000. && b.y + b.h < scene.height);
    }
    let mut full = occupied(4000.);
    assert!(crate::mermaid::offline::area_budget(&full).is_ok());
    connectors::position(&mut full);
    assert_eq!(
        crate::mermaid::offline::area_budget(&full),
        Err(Diagnostic::TooLarge)
    );
}
