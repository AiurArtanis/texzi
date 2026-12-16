use super::*;
use crate::app_shell::reading_column_tests::settle_layout;
use nsh_core::{
    Core, MountItem, Size, TextEngine,
    element::{Environment, Root},
    platform::Os,
};
use nsh_platform_windows::DWriteTextEngine;

#[derive(Clone, PartialEq, Props)]
struct PageProps {
    section: String,
    narrow: bool,
}

#[component]
fn SettingsPage(props: PageProps) -> impl IntoElement {
    let state = Rc::new(SettingsView::new());
    state.section.set(
        CATEGORIES
            .iter()
            .copied()
            .find(|c| *c == props.section)
            .unwrap(),
    );
    content(
        Rc::new(settings::Settings::new()),
        state,
        signal(None),
        signal(props.narrow),
        None,
    )
}

#[test]
fn settings_first_lines_share_a_directwrite_baseline() {
    let engine = DWriteTextEngine::default();
    let mut failures = Vec::new();
    for (section, field, width) in [
        ("常用", settings::UI_LANGUAGE, 960.0),
        ("编辑器", settings::UI_FONT, 444.0),
        ("文件与恢复", settings::DEFAULT_ENCODING, 960.0),
        ("文件与恢复", settings::DEFAULT_ENCODING, 228.0),
    ] {
        let window = Size::new(px(width), px(850.0));
        let mut core = Core::new(DWriteTextEngine::default(), window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<SettingsPage>(move || PageProps {
            section: section.into(),
            narrow: width < 600.0,
        }));
        let mut text_nodes = BTreeMap::new();
        settle_layout(&mut core, |item| match item {
            MountItem::Text {
                id,
                text,
                layout,
                content,
            } => {
                text_nodes.insert(
                    id,
                    (text.visible_text().to_string(), layout, content.origin.y.0),
                );
            }
            MountItem::Delete { id } => {
                text_nodes.remove(&id);
            }
            _ => {}
        });
        let line = |value: &str, from: f32| {
            text_nodes
                .iter()
                .filter_map(|(id, (name, layout, offset))| {
                    if name != value {
                        return None;
                    }
                    let m = core.measure(*id)?;
                    if m.page.y.0 < from {
                        return None;
                    }
                    let lines = engine.lines(layout);
                    let first = lines.first()?;
                    Some((
                        m.page.y.0,
                        m.page.y.0 + offset + first.y.0 + first.ascender.0,
                        m.page.y.0 + m.frame.size.height.0,
                        lines.len(),
                    ))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap_or_else(|| panic!("{section} {width} missing {value}"))
        };
        let title = line(setting_name(field), 0.0);
        let badge = line("来源 · 默认", title.0 - 10.0);
        let reset = line(i18n::text("settings.resetThis"), title.0 - 10.0);
        let help = line(setting_description(field), title.0);
        eprintln!(
            "{section} {width}: title={title:?} badge={badge:?} reset={reset:?} help={help:?}"
        );
        assert!(help.0 >= title.2.max(badge.2).max(reset.2));
        if width == 228.0 {
            assert!(reset.0 >= title.2 && help.3 > 1);
        } else if (title.1 - reset.1).abs() > 1.0 {
            failures.push((section, width, "reset"));
        }
        if (title.1 - badge.1).abs() > 1.0 {
            failures.push((section, width, "badge"));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn narrow_font_picker_reserves_the_focus_outline_inside_the_scroll_clip() {
    let window = Size::new(px(444.0), px(850.0));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.mount_root(&Root::new::<SettingsPage>(|| PageProps {
        section: "编辑器".into(),
        narrow: true,
    }));
    let mut clip = None;
    let mut buttons = BTreeMap::new();
    settle_layout(&mut core, |item| {
        if let MountItem::ViewProps { id, props } = item {
            if props.test_id.as_deref() == Some("texzi.settings.scroll") {
                clip = Some(id);
            }
            if props.accessibility.role == AccessibilityRole::Combobox {
                if let Some(label) = props.accessibility.label {
                    buttons.insert(label.to_string(), id);
                }
            }
        }
    });
    let viewport = core.measure(clip.unwrap()).unwrap();
    for field in font_picker::IDS {
        let b = core.measure(buttons[setting_name(field)]).unwrap();
        eprintln!(
            "{field}: scroll={} trigger={}",
            viewport.page.x.0, b.page.x.0
        );
        assert_eq!(b.page.x.0, 12.0);
        assert!(b.page.x.0 - viewport.page.x.0 >= 4.0);
    }
}
