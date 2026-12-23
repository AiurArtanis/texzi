use super::*;
use crate::origami::{PaletteId, palette_sample};
use nsh_core::{
    ApproxTextEngine, Color, Core, EventKind, EventPayload, MountItem, NodeId, TransformKind,
    ViewStyle,
    canvas::{CanvasOp, Paint},
    element::{Environment, Root},
    platform::InputModality,
    tailwind::{
        ClassEnvironment,
        state::{FOCUSED, HOVERED, PRESSED},
    },
};
use std::collections::HashMap;

const HOVER: Color = Color(0x1e24_3a0f);
const SELECTED: Color = Color(0xe5e1_ffff);
const SELECTED_EDGE: Color = Color(0x8a82_e8ff);
const FOCUS: Color = Color(0x5b50_e6ff);

#[derive(Clone, PartialEq, Props)]
struct FixtureProps {
    selected: bool,
    contrast: bool,
    index: usize,
}

#[component]
fn ToolbarActionFixture(props: FixtureProps) -> impl IntoElement {
    if props.contrast {
        crate::origami::VisualPreferences::install_spotlight_fixture()(
            Some(false),
            false,
            Some([0x000000, 0xffffff, 0xffff00, 0x000000]),
        );
        crate::origami::install(Default::default);
    }
    let selected = signal(props.selected);
    toolbar_icon_button(TOOLS[props.index], move || selected.get(), || false)
        .on_press(move |_: &()| selected.update(|value| *value = !*value))
}

#[component]
fn DisabledImageFixture() -> impl IntoElement {
    toolbar_icon_button(slot(7, "image"), || false, || true)
}

#[test]
fn disabled_image_is_pickable_but_not_a_keyboard_stop() {
    let size = Size::new(px(100.), px(100.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_tokens(nsh_base::tokens_of(None).unwrap());
    core.mount_root(&Root::new::<DisabledImageFixture>(|| ()));
    let mut seen = false;
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::ViewProps { props, .. } = item
                    && props.test_id.as_deref() == Some("texzi.rich.image-properties")
                {
                    assert_eq!(props.accessibility.role, AccessibilityRole::Button);
                    assert!(props.accessibility.state.disabled && !props.focus_stop(true));
                    assert!(!matches!(
                        props.pointer_events,
                        PointerEvents::None | PointerEvents::BoxNone
                    ));
                    seen = true;
                }
            }
        }
    }
    assert!(seen);
}

struct Mounted {
    core: Core<ApproxTextEngine>,
    button: NodeId,
    face: NodeId,
    style: ViewStyle,
    strokes: Vec<Color>,
}

impl Mounted {
    fn new(dark: bool, reduce_motion: bool, selected: bool) -> Self {
        Self::with_contrast(dark, reduce_motion, selected, false)
    }

    fn with_contrast(dark: bool, reduce_motion: bool, selected: bool, contrast: bool) -> Self {
        Self::mount(dark, reduce_motion, selected, contrast, 0, None)
    }

    fn mount(
        dark: bool,
        reduce_motion: bool,
        selected: bool,
        contrast: bool,
        index: usize,
        palette: Option<PaletteId>,
    ) -> Self {
        let size = Size::new(px(100.0), px(100.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            window: size,
            dark,
            reduce_motion,
            ..Default::default()
        });
        core.set_class_environment(ClassEnvironment {
            dark,
            reduce_motion,
            ..Default::default()
        });
        let mut tokens = nsh_base::tokens_of(None).unwrap();
        for (name, value) in [
            ("pill-hover", HOVER),
            ("selected-bg", SELECTED),
            ("iris-border", SELECTED_EDGE),
            ("iris", FOCUS),
        ] {
            tokens.set_color(name, value.into());
        }
        if let Some(palette) = palette {
            crate::origami_icons::configure(&mut tokens, palette, "fluid");
            for name in [
                "iris",
                "ink-1",
                "selected-bg",
                "iris-border",
                "foreground",
                "accent-foreground",
                "sidebar-accent-foreground",
            ] {
                tokens.set_color(name, palette_sample(palette, name));
            }
        }
        core.set_tokens(tokens);
        core.mount_root(&Root::new::<ToolbarActionFixture>(move || FixtureProps {
            selected,
            contrast,
            index,
        }));

        let mut button = None;
        let mut face = None;
        let mut strokes = Vec::new();
        let mut styles = HashMap::new();
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref()
                                == Some(["粗体", "斜体", "删除线", "行内代码"][index]) =>
                        {
                            button = Some(id);
                        }
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref()
                                == Some("texzi.rich.toolbar-action-face") =>
                        {
                            face = Some(id);
                        }
                        MountItem::Canvas { drawing, .. } => strokes = stroke_colors(&drawing.ops),
                        MountItem::ViewStyle { id, style } => {
                            styles.insert(id, *style);
                        }
                        _ => {}
                    }
                }
            }
        }
        let face = face.expect("mounted toolbar face");
        Self {
            core,
            button: button.expect("mounted toolbar button"),
            face,
            strokes,
            style: styles.remove(&face).expect("initial toolbar paint"),
        }
    }

    fn set_states(&mut self, states: u16) -> &ViewStyle {
        self.core.set_states(self.button, states);
        for _ in 0..4 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewStyle { id, style } if id == self.face => {
                            self.style = *style
                        }
                        MountItem::Canvas { drawing, .. } => {
                            self.strokes = stroke_colors(&drawing.ops)
                        }
                        _ => {}
                    }
                }
            }
        }
        &self.style
    }
}

fn assert_inset_ring(style: &ViewStyle, width: f32, color: Color) {
    let shades = &style.effects.as_ref().expect("inset ring").box_shadows;
    assert!(
        shades
            .iter()
            .any(|ring| ring.inset && ring.spread == px(width) && ring.color == color),
        "{shades:?}"
    );
}

#[test]
fn rich_toolbar_pressed_face_uses_theme_fill_and_reduces_motion_without_losing_feedback() {
    for (dark, pressed_fill) in [(false, Color(0x5b50_e629)), (true, Color(0x9b92_ff38))] {
        for reduced in [false, true] {
            let mut ui = Mounted::new(dark, reduced, false);
            let button_frame = ui.core.measure(ui.button).unwrap().frame;
            assert_eq!(button_frame.size, Size::new(px(29.0), px(29.0)));
            assert_eq!(ui.set_states(HOVERED).background_color, HOVER);
            let pressed = ui.set_states(HOVERED | PRESSED);
            assert_eq!(pressed.background_color, pressed_fill);
            assert_eq!(pressed.border_radius, px(6.0));
            if reduced {
                assert!(pressed.transform.ops().is_empty());
                assert!(pressed.transition.is_none());
            } else {
                let scale = pressed.transform.ops();
                assert_eq!(scale.len(), 1, "{scale:?}");
                assert_eq!(scale[0].kind, TransformKind::Scale);
                assert!((scale[0].value - 0.95).abs() < 1e-6);
                assert_eq!(pressed.transition.unwrap().duration, 60.0);
            }
            assert_eq!(ui.core.measure(ui.button).unwrap().frame, button_frame);
            assert_eq!(ui.set_states(HOVERED).background_color, HOVER);
        }
    }
}

#[test]
fn rich_toolbar_pressed_face_keeps_selected_and_keyboard_focus_visually_distinct() {
    let mut ui = Mounted::new(false, true, true);
    assert_eq!(ui.style.background_color, SELECTED);
    assert_inset_ring(&ui.style, 1.0, SELECTED_EDGE);
    ui.core.set_input_modality(InputModality::Keyboard);
    assert_inset_ring(ui.set_states(FOCUSED), 2.0, FOCUS);
    let pressed = ui.set_states(FOCUSED | PRESSED);
    assert_eq!(pressed.background_color, Color(0x5b50_e629));
    assert_inset_ring(pressed, 2.0, FOCUS);
    let focused = ui.set_states(FOCUSED);
    assert_eq!(focused.background_color, SELECTED);
    assert_inset_ring(focused, 2.0, FOCUS);
}

#[test]
fn rich_toolbar_high_contrast_press_stays_visible_without_motion() {
    for selected in [false, true] {
        let mut ui = Mounted::with_contrast(false, true, selected, true);
        let frame = ui.core.measure(ui.button).unwrap().frame;
        let hover = ui.set_states(HOVERED).clone();
        assert_eq!(hover.background_color, Color(0xffff00ff));
        let pressed = ui.set_states(HOVERED | PRESSED);
        assert_eq!(pressed.background_color, hover.background_color);
        assert!(pressed.transform.ops().is_empty());
        assert!(pressed.transition.is_none());
        assert_ne!(
            pressed.effects, hover.effects,
            "press needs a visible edge on Highlight"
        );
        assert_inset_ring(pressed, 3.0, Color(0x000000ff));
        assert_eq!(ui.set_states(HOVERED).effects, hover.effects);
        ui.core.set_input_modality(InputModality::Keyboard);
        let focused_press = ui.set_states(FOCUSED | PRESSED);
        assert_inset_ring(focused_press, 2.0, Color(0xffff00ff));
        assert_inset_ring(focused_press, 3.0, Color(0x000000ff));
        assert_inset_ring(ui.set_states(FOCUSED), 2.0, Color(0xffff00ff));
        assert_eq!(ui.core.measure(ui.button).unwrap().frame, frame);
    }
}

fn stroke_colors(ops: &[CanvasOp]) -> Vec<Color> {
    ops.iter()
        .filter_map(|op| match op {
            CanvasOp::StrokeStyle(Paint::Color(value)) => Some(*value),
            _ => None,
        })
        .collect()
}

impl Mounted {
    fn assert_ink(&mut self, states: u16, expected: Color) {
        self.set_states(states);
        assert!(
            !self.strokes.is_empty() && self.strokes.iter().all(|ink| *ink == expected),
            "states={states} expected={expected:?} strokes={:?}",
            self.strokes
        );
    }
}

#[test]
fn persistent_format_ink_follows_palette_and_releases_after_press_or_toggle() {
    for palette in PaletteId::ALL {
        for dark in [false, true] {
            let ink = |name| {
                let pair = palette_sample(palette, name);
                Color::from(if dark { pair.dark } else { pair.light })
            };
            for index in 0..TOOLS.len() {
                let mut ui = Mounted::mount(dark, true, true, false, index, Some(palette));
                ui.assert_ink(0, ink("iris"));
                ui.assert_ink(HOVERED, ink("iris"));
                ui.assert_ink(HOVERED | PRESSED, ink("ink-1"));
                ui.assert_ink(HOVERED, ink("iris"));
                assert!(
                    ui.core
                        .component_event(ui.button, EventKind::Press, &EventPayload::None)
                );
                ui.assert_ink(HOVERED, ink("ink-1"));
                assert_ne!(ui.style.background_color, ink("selected-bg"));
                ui.assert_ink(0, ink("ink-1"));
                ui.assert_ink(PRESSED, ink("ink-1"));
                assert!(
                    ui.core
                        .component_event(ui.button, EventKind::Press, &EventPayload::None)
                );
                ui.assert_ink(0, ink("iris"));
            }
        }
    }
}

#[test]
fn contrast_format_ink_tracks_highlight_and_window_backgrounds() {
    for selected in [false, true] {
        let mut ui = Mounted::with_contrast(false, true, selected, true);
        let rest = if selected {
            Color(0x000000ff)
        } else {
            Color(0xffffffff)
        };
        ui.assert_ink(0, rest);
        for state in [HOVERED, PRESSED, HOVERED | PRESSED] {
            ui.assert_ink(state, Color(0x000000ff));
            assert_eq!(ui.style.background_color, Color(0xffff00ff));
        }
        ui.assert_ink(0, rest);
    }
}

#[component]
fn ToolbarWidthsFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("Text"),
        Some("sample.md".into()),
        Some(true),
    );
    view()
        .size_full()
        .child(toolbar(shell, doc, false, mode_switch::Reveal::new()))
}

#[test]
fn toolbar_uses_pane_width_for_pinned_actions_and_reserves_both_mode_slots() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    for (width, expected) in [
        (160., 0),
        (235., 0),
        (236., 4),
        (335., 4),
        (359., 4),
        (360., 7),
        (419., 7),
        (420., 9),
        (479., 9),
        (480., 11),
        (960., 11),
    ] {
        let size = Size::new(px(width), px(100.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            reduce_motion: true,
            ..Default::default()
        });
        core.set_task_runtime(rt.handle().clone());
        core.mount_root(
            &Root::new::<ToolbarWidthsFixture>(|| ()).tokens(crate::origami::initial_tokens()),
        );
        let mut buttons = HashMap::new();
        crate::app_shell::reading_column_tests::settle_layout(&mut core, |item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Button =>
            {
                if let Some(name) = props.accessibility.label {
                    buttons.insert(id, name.to_string());
                }
            }
            MountItem::AccessibilityLabel {
                id,
                label: Some(name),
            } => {
                if let Some(s) = buttons.get_mut(&id) {
                    *s = name.to_string();
                }
            }
            MountItem::Delete { id } => {
                buttons.remove(&id);
            }
            MountItem::Text { text, .. } => assert!(text.visible_text().is_empty()),
            _ => {}
        });
        let mut buttons: Vec<_> = buttons
            .iter()
            .filter_map(|(&id, name)| {
                let bounds = core.measure(id)?;
                Some((bounds.page.x.0, bounds.frame.size.width.0, name.as_str()))
            })
            .collect();
        buttons.sort_by(|a, b| a.0.total_cmp(&b.0));
        let actions = [
            "粗体",
            "斜体",
            "删除线",
            "行内代码",
            "段落样式",
            "当前块操作",
            "插入或编辑链接",
            "图片属性",
            "表格操作",
            "缩进",
            "反缩进",
        ];
        let mut wanted = actions[..expected].to_vec();
        wanted.push("格式命令");
        assert_eq!(
            buttons.iter().map(|b| b.2).collect::<Vec<_>>(),
            wanted,
            "width={width}"
        );
        let mut right = 0.0;
        for (left, w, name) in buttons {
            assert!(
                left >= right && w >= 29.0,
                "{width}: {name} at {left}+{w} after {right}"
            );
            right = left + w;
        }
        assert!(right <= width - 8.0 - mode_switch::WIDTH);
    }
}
