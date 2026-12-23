use super::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, Measurement, MountItem, NodeId, Size,
    element::{Environment, Root},
    platform::Os,
};
use std::collections::HashMap;

mod input_colors;
mod live_material;
mod toolbar_inset;

const COUNT: &str = "1 / 2";
const FIRST_ROW: [&str; 11] = [
    "显示或收起替换",
    "查找文字",
    COUNT,
    "区分大小写",
    "整词匹配",
    "正则表达式",
    "仅在选区内查找",
    "选中全部匹配",
    "上一个",
    "下一个",
    "关闭文内查找",
];
const SECOND_ROW: [&str; 3] = ["替换为", "替换当前", "全部替换"];

#[component]
fn SplitFindFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("one two"),
        Some(PathBuf::from("paired.md")),
        Some(false),
    );
    doc.gate.source_mounted();
    assert_eq!(status_scope(&shell), None);
    shell.run("texzi.find.open");
    assert_eq!(
        status_scope(&shell).as_deref(),
        Some("查找范围：源码 · 普通文字 · 不区分大小写")
    );
    shell.find_panel.status.set("源码 · 1/2".into());
    view()
        .size_full()
        .flex_row()
        .gap(px(5.0))
        .child(view().flex_1().min_w(px(0.0)))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .relative()
                .child(
                    view()
                        .h(px(39.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .pr(px(8.0))
                        .child(
                            mode_switch::toggle(
                                shell.clone(),
                                doc.clone(),
                                false,
                                mode_switch::Reveal::new(),
                            )
                            .label("编辑模式"),
                        ),
                )
                .child(view().relative().min_h(px(0.0)).flex_1().child(overlay(
                    shell,
                    doc,
                    computed(|| px(0.0)),
                ))),
        )
}

fn settle(core: &mut Core<ApproxTextEngine>, names: &mut HashMap<String, NodeId>) {
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props } => {
                        if let Some(label) = props.accessibility.label.as_deref() {
                            names.insert(label.into(), id);
                        }
                    }
                    MountItem::Input { id, config } => {
                        names.insert(config.placeholder, id);
                    }
                    MountItem::Text { id, text, .. } => {
                        names.entry(text.text.clone()).or_insert(id);
                    }
                    MountItem::Delete { id } => names.retain(|_, node| *node != id),
                    _ => {}
                }
            }
        }
    }
}

fn center_y(rect: Measurement) -> f32 {
    rect.page.y.0 + rect.frame.size.height.0 * 0.5
}

#[test]
fn find_option_shows_only_selected_edge_in_glass_and_keeps_solid_fallback() {
    let ink = nsh_core::Color(0x343434ff);
    let selected = nsh_core::Color(0x7670c8ff);
    for width in [1.0, 1.5] {
        let size = Size::new(px(1125.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut env = Environment::default();
        env.os = Os::Windows;
        core.set_environment(env);
        let mut tokens = nsh_base::tokens_of(None).unwrap();
        tokens.set_number("workbench-border", width);
        tokens.set_color("ink-2", ink.into());
        tokens.set_color("iris-border", selected.into());
        core.set_tokens(tokens);
        core.mount_root(&Root::new::<SplitFindFixture>(|| ()));

        let mut toggle = None;
        let mut styles = HashMap::new();
        let mut settle = |core: &mut Core<ApproxTextEngine>| {
            for _ in 0..4 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props }
                                if props.accessibility.label.as_deref() == Some("区分大小写") =>
                            {
                                toggle = Some(id);
                            }
                            MountItem::ViewStyle { id, style } => {
                                styles.insert(id, style.borders);
                            }
                            _ => {}
                        }
                    }
                }
            }
            let node = toggle.expect("the real find toggle mounts");
            (node, styles[&node])
        };
        let (node, idle) = settle(&mut core);
        if width == 1.5 {
            assert_eq!(idle.uniform(), Some((px(1.5), ink)));
        } else {
            assert!(!idle.is_visible());
        }
        assert!(core.component_event(node, EventKind::Press, &EventPayload::None));
        let (_, active) = settle(&mut core);
        let edge = if width == 1.5 { ink } else { selected };
        assert_eq!(active.uniform(), Some((px(width), edge)));
    }
}

#[test]
fn find_overlay_wraps_in_160_dip_group_and_preserves_mounted_inputs_and_controls() {
    let size = |width| Size {
        width: px(width),
        height: px(600.0),
    };
    let mut core = Core::new(ApproxTextEngine, size(1125.0));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.mount_root(&Root::new::<SplitFindFixture>(|| ()));
    let mut names = HashMap::new();
    settle(&mut core, &mut names);
    let measured = |core: &Core<ApproxTextEngine>, nodes: &HashMap<String, NodeId>, label: &str| {
        core.measure(nodes[label])
            .unwrap_or_else(|| panic!("{label} must be mounted"))
    };
    let row_y = center_y(measured(&core, &names, "查找文字"));
    for name in FIRST_ROW {
        assert!(
            (center_y(measured(&core, &names, name)) - row_y).abs() <= 1.0,
            "{name}"
        );
    }
    let card = measured(&core, &names, "文内查找");
    let mode = measured(&core, &names, "编辑模式");
    assert!(card.page.y.0 - mode.page.y.0 - mode.frame.size.height.0 >= 5.0);
    assert_eq!(card.frame.size.width.0, 404.0);
    assert!((card.page.x.0 + card.frame.size.width.0 - (1125.0 - 14.0)).abs() <= 1.0);
    let start = measured(&core, &names, "显示或收起替换");
    let end = measured(&core, &names, "关闭文内查找");
    assert!((end.page.x.0 + end.frame.size.width.0 - start.page.x.0 - 384.0).abs() <= 1.0);
    let scope = measured(&core, &names, "范围：源码 · 普通文字 · 不区分大小写");
    assert!(center_y(scope) > row_y);
    assert!(!names.contains_key("替换为"));
    assert!(core.component_event(
        names["显示或收起替换"],
        EventKind::Press,
        &EventPayload::None
    ));
    settle(&mut core, &mut names);
    let replace_y = center_y(measured(&core, &names, "替换为"));
    assert!(replace_y > row_y);
    let height = measured(&core, &names, "文内查找").frame.size.height.0;
    assert!((99.0..=111.0).contains(&height), "expanded card: {height}");
    for name in SECOND_ROW {
        assert!(
            (center_y(measured(&core, &names, name)) - replace_y).abs() <= 1.0,
            "{name}"
        );
    }

    let line_chip = names["仅匹配行"];
    let query = names["查找文字"];
    let replacement = names["替换为"];
    core.set_viewport(size(325.0)); // 160 + 5 + 160 DIP
    settle(&mut core, &mut names);
    assert_eq!((names["查找文字"], names["替换为"]), (query, replacement));
    let card = measured(&core, &names, "文内查找");
    let mode = measured(&core, &names, "编辑模式");
    assert!(card.page.y.0 - mode.page.y.0 - mode.frame.size.height.0 >= 5.0);
    assert!((card.frame.size.width.0 - 132.0).abs() <= 1.0);
    assert!(measured(&core, &names, "查找文字").frame.size.width.0 >= 64.0);
    assert!(measured(&core, &names, "替换为").frame.size.width.0 >= 80.0);
    let mut placed = Vec::new();
    assert_eq!(names["仅匹配行"], line_chip);
    for name in FIRST_ROW.into_iter().chain(SECOND_ROW).chain(["仅匹配行"]) {
        let rect = measured(&core, &names, name);
        let (x, y) = (rect.page.x.0, rect.page.y.0);
        let (w, h) = (rect.frame.size.width.0, rect.frame.size.height.0);
        assert!(
            w > 0.0 && h > 0.0 && x >= 165.0 && x + w <= 325.0 && y + h <= 600.0,
            "{name}"
        );
        for &(other, x0, y0, x1, y1) in &placed {
            assert!(
                x + w <= x0 || x1 <= x || y + h <= y0 || y1 <= y,
                "{name} overlaps {other}"
            );
        }
        placed.push((name, x, y, x + w, y + h));
    }
    assert!(
        center_y(measured(&core, &names, "关闭文内查找"))
            > center_y(measured(&core, &names, "查找文字"))
    );
}
