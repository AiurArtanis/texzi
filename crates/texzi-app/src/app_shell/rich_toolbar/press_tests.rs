use super::*;
use nsh_core::{
    ApproxTextEngine, Color, Core, MountItem, NodeId, TransformKind, ViewStyle,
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
    toolbar_icon_button(TOOLS[0], move || props.selected)
}

struct Mounted {
    core: Core<ApproxTextEngine>,
    button: NodeId,
    face: NodeId,
    style: ViewStyle,
}

impl Mounted {
    fn new(dark: bool, reduce_motion: bool, selected: bool) -> Self {
        Self::with_contrast(dark, reduce_motion, selected, false)
    }

    fn with_contrast(dark: bool, reduce_motion: bool, selected: bool, contrast: bool) -> Self {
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
        core.set_tokens(tokens);
        core.mount_root(&Root::new::<ToolbarActionFixture>(move || FixtureProps {
            selected,
            contrast,
        }));

        let mut button = None;
        let mut face = None;
        let mut styles = HashMap::new();
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref() == Some("粗体") =>
                        {
                            button = Some(id);
                        }
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref()
                                == Some("texzi.rich.toolbar-action-face") =>
                        {
                            face = Some(id);
                        }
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
            style: styles.remove(&face).expect("initial toolbar paint"),
        }
    }

    fn set_states(&mut self, states: u16) -> &ViewStyle {
        self.core.set_states(self.button, states);
        if let Some(batch) = self.core.commit() {
            for item in batch.items {
                if let MountItem::ViewStyle { id, style } = item
                    && id == self.face
                {
                    self.style = *style;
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
