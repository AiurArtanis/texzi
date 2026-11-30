use nsh_core::{
    BoxShadow, Color,
    desktop::{Backdrop, WindowAttributes},
    element::{Input, Tokens, set_tokens, tokens},
    prelude::*,
};
use serde_json::Value;
use std::{cell::Cell, rc::Rc, sync::LazyLock};

static DESIGN: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/origami-tokens.json"))
        .expect("Origami design tokens")
});

static GLASS_TINTS: LazyLock<[nsh_core::Gradient; 2]> = LazyLock::new(|| {
    [("light", [168, 156, 161]), ("dark", [194, 186, 189])].map(|(theme, opacity)| {
        let style = glass_design_style(theme, "glass-bg", "backgroundImage");
        let mut tint = style
            .view
            .effects
            .as_deref()
            .and_then(|effect| effect.background_images.first())
            .expect("Origami glass gradient resolved")
            .clone();
        // Keep the design hues and leave a visibly larger share of the real
        // sampled backdrop. The text colors below cover the full backdrop range.
        for (stop, alpha) in tint.stops.iter_mut().zip(opacity) {
            stop.color = Color((stop.color.0 & 0xffffff00) | alpha);
        }
        tint
    })
});

static GLASS_EDGES: LazyLock<[Color; 2]> =
    LazyLock::new(|| ["light", "dark"].map(|theme| parse(&DESIGN["themes"][theme]["seam-strong"])));

static GLASS_SHADOWS: LazyLock<[Vec<BoxShadow>; 2]> = LazyLock::new(|| {
    ["light", "dark"].map(|theme| {
        glass_design_style(theme, "glass-shadow", "boxShadow")
            .view
            .effects
            .as_deref()
            .expect("Origami glass shadows resolved")
            .box_shadows
            .clone()
    })
});

const GLASS_DESCRIPTION: AdaptiveColor = AdaptiveColor::rgb(0x292d3b, 0xdde4ef);

const MICA_WASH: [(&str, u32, u32); 3] = [
    ("mica-wash-warm", 0xfcf0ef, 0x211925),
    ("mica-wash-iris", 0xefefff, 0x171936),
    ("mica-wash-celadon", 0xeaf8f6, 0x14232a),
];

fn glass_design_style(theme: &str, token: &str, property: &str) -> nsh_core::Style {
    let css = DESIGN["themes"][theme][token]
        .as_str()
        .expect("Origami glass design token");
    let mut style = nsh_core::Style::default();
    style
        .set(property, nsh_core::StyleValue::Str(css))
        .expect("Origami glass CSS parses");
    style
}

const ALIASES: &[(&str, &str)] = &[
    ("foreground", "ink-1"),
    ("background", "paper"),
    ("muted", "paper-subtle"),
    ("muted-foreground", "muted-readable"),
    ("border", "seam-strong"),
    ("input", "seam-strong"),
    ("accent", "pill-hover"),
    ("accent-foreground", "ink-1"),
    ("sidebar-accent", "pill-active"),
    ("sidebar-accent-foreground", "ink-1"),
    ("primary", "iris"),
    ("primary-foreground", "on-primary"),
    ("secondary", "paper-subtle"),
    ("secondary-foreground", "ink-2"),
    ("ring", "iris"),
    ("editor-syntax-keyword", "syn-kw"),
    ("editor-syntax-title", "syn-fn"),
    ("editor-syntax-string", "syn-str"),
    ("editor-syntax-macro", "syn-mac"),
    ("editor-syntax-comment", "comment-readable"),
    ("editor-syntax-number", "number-readable"),
    ("editor-syntax-attribute", "warning-fg"),
    ("editor-syntax-built-in", "success-fg"),
    ("editor-syntax-emphasis", "warning-fg"),
    ("editor-syntax-quote", "syn-str"),
];

static PALETTE: LazyLock<Tokens> = LazyLock::new(|| {
    let mut palette = nsh_base::tokens_of(None).expect("NSH defaults");
    let light = DESIGN["themes"]["light"].as_object().expect("light theme");
    let dark = DESIGN["themes"]["dark"].as_object().expect("dark theme");
    for (name, light_value) in light {
        let light_value = light_value.as_str().expect("light token value");
        let dark_value = dark[name].as_str().expect("dark token value");
        if let (Some(light), Some(dark)) = (Color::parse(light_value), Color::parse(dark_value)) {
            palette.set_color(name, AdaptiveColor::new(light, dark));
        }
    }

    let shell = AdaptiveColor::new(
        parse(&DESIGN["fallback"]["light"]["shell"]),
        parse(&DESIGN["fallback"]["dark"]["shell"]),
    );
    palette.set_color("shell-solid", shell);
    for (name, light, dark) in MICA_WASH {
        palette.set_color(
            name,
            AdaptiveColor::new(rgb(light).alpha(0.78), rgb(dark).alpha(0.80)),
        );
    }
    for (name, opacity) in [("mica-sidebar", 0.72), ("mica-statusbar", 0.62)] {
        palette.set_color(name, required(&palette, name).opacity(opacity));
    }
    palette.set_color("chrome-edge", required(&palette, "seam-strong"));
    palette.set_number("workbench-border", 1.0);
    palette.set_color("shell-edge", required(&palette, "seam-strong"));
    palette.set_color("shell-active-edge", required(&palette, "iris-border"));
    palette.set_number("shell-border", 1.0);
    palette.set_color("control-face", AdaptiveColor::TRANSPARENT);
    palette.set_color("control-text", required(&palette, "ink-1"));
    palette.set_color("control-disabled", required(&palette, "muted-readable"));
    palette.set_color("active-paper-edge", required(&palette, "iris-border"));
    for (index, name) in ["ribbon-start", "ribbon-middle", "ribbon-end"]
        .into_iter()
        .enumerate()
    {
        let stop = |data: &Value| {
            let gradient = data["z-ribbon"].as_str().expect("ribbon gradient");
            let value = gradient.split('#').nth(index + 1).expect("ribbon stop");
            rgb(u32::from_str_radix(&value[..6], 16).expect("ribbon RGB"))
        };
        palette.set_color(
            name,
            AdaptiveColor::new(
                stop(&DESIGN["themes"]["light"]),
                stop(&DESIGN["themes"]["dark"]),
            ),
        );
    }
    for (alias, name) in ALIASES {
        palette.set_color(alias, required(&palette, name));
    }
    palette.set_font(
        "font-sans",
        DESIGN["fonts"]["ui"].as_str().expect("UI font stack"),
    );
    palette
});

fn parse(value: &Value) -> Color {
    Color::parse(value.as_str().expect("Origami color string")).expect("Origami color")
}

fn required(palette: &Tokens, name: &str) -> AdaptiveColor {
    palette
        .color(name)
        .unwrap_or_else(|| panic!("missing Origami color {name}"))
}

pub(super) fn metric(name: &str) -> f32 {
    let value = match name {
        "modeWidth" => &DESIGN["metrics"]["modeHit"][0],
        "modeHeight" => &DESIGN["metrics"]["modeHit"][1],
        _ => &DESIGN["metrics"][name],
    };
    value.as_f64().expect("Origami metric") as f32
}

pub(super) fn font_size(name: &str) -> f32 {
    DESIGN["fonts"]["sizeDip"][name]
        .as_f64()
        .expect("Origami font size") as f32
}

pub(super) fn color(name: &str) -> AdaptiveColor {
    tokens()
        .color(name)
        .unwrap_or_else(|| required(&PALETTE, name))
}

pub(super) fn sample_color(name: &str) -> AdaptiveColor {
    required(&PALETTE, name)
}

pub(super) fn current_color(name: &str) -> Hsla {
    let color = color(name);
    if dark() { color.dark } else { color.light }
}

pub(super) fn border_width() -> Points {
    px(tokens().number("workbench-border").unwrap_or(1.0))
}

pub(super) fn shell_border() -> Points {
    px(tokens().number("shell-border").unwrap_or(1.0))
}

pub(super) fn shell_divider() -> Hsla {
    current_color("shell-edge")
}

/// Focus indication for a rounded field or its housing. The outline sits
/// 1 DIP inside the edge and leaves the field's layout and text inset alone.
pub(super) fn input_focus<S: Styled>(style: S) -> S {
    style
        .outline(px(2.0))
        .outline_offset(px(-3.0))
        .outline_color(|| color("ring"))
}

/// Command's search housing accepts classes for state styles.
pub(super) const INPUT_FOCUS_WITHIN: &str =
    "focus-within:outline-2 focus-within:-outline-offset-[3px] focus-within:outline-ring";

pub(super) fn form_input() -> Input {
    nsh_core::element::input()
        .h(px(metric("field")))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(|| color("paper"))
        .border(border_width)
        .border_color(|| color("chrome-edge"))
        .focus(input_focus)
}

pub(super) fn center_action<S: Styled>(style: S) -> S {
    style.items_center().justify_center().text_center()
}

/// Colors the workbench above the live DWM material. An opaque system fallback
/// covers the entire frame when the native material is unavailable or disabled.
pub(super) fn mica_shell<S: Styled>(style: S) -> S {
    let has_mica = || tokens().number("workbench-mica") == Some(1.0);
    style
        .bg(move || {
            if has_mica() {
                AdaptiveColor::TRANSPARENT
            } else {
                color("mica-shell")
            }
        })
        .style_when(
            || tokens().number("shell-wash") == Some(1.0),
            |style| {
                style
                    .bg_linear(deg(132.0))
                    .gradient_from(|| color("mica-wash-warm"))
                    .gradient_via(|| color("mica-wash-iris"))
                    .gradient_via_position(nsh_core::geometry::percentage(0.55))
                    .gradient_to(|| color("mica-wash-celadon"))
            },
        )
}

/// First, non-interactive child of a relatively positioned HUD card.
pub(super) fn local_glass_surface(radius: Points) -> View {
    local_glass_surface_when(radius, || true)
}

/// A lower-priority card keeps the same size and controls when it must use solid paint.
pub(super) fn local_glass_surface_when(
    radius: Points,
    may_sample: impl Fn() -> bool + 'static,
) -> View {
    glass_surface_with_shadows(radius, may_sample, &GLASS_SHADOWS)
}

/// The embedded frontmatter card keeps the glass fill and edge without shadows.
pub(super) fn frontmatter_glass_surface(
    radius: Points,
    may_sample: impl Fn() -> bool + 'static,
) -> View {
    static NO_SHADOWS: [Vec<BoxShadow>; 2] = [Vec::new(), Vec::new()];
    glass_surface_with_shadows(radius, may_sample, &NO_SHADOWS)
}

fn glass_surface_with_shadows(
    radius: Points,
    may_sample: impl Fn() -> bool + 'static,
    glass_shadows: &'static [Vec<BoxShadow>; 2],
) -> View {
    let preference = use_context::<VisualPreferences>();
    let reference = element_ref();
    let requested = Rc::new(Cell::new(None));
    let registered = signal(false);
    let enabled = move || {
        registered.get()
            && may_sample()
            && preference.is_some_and(|value| value.0.get().local_glass())
    };
    let style = nsh_platform_windows::LocalGlassStyle {
        tint: &GLASS_TINTS,
        glass_border: px(1.0),
        glass_edge: *GLASS_EDGES,
        glass_shadows,
    };
    view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::None)
        .accessible(false)
        .element_ref(&reference)
        .rounded(radius)
        .border(px(metric("highContrastBorder")))
        .border_color(|| color("ink-2"))
        .bg(|| color("glass-solid"))
        .style_when(enabled, |style| {
            style
                .backdrop_blur(px(metric("hudBlur")))
                .backdrop_saturate(metric("hudSaturate"))
        })
        .on_layout(move |_: &Bounds<Points>| {
            let Some(node) = reference.node() else { return };
            if requested.replace(Some(node)) == Some(node) {
                return;
            }
            registered.set(false);
            let requested = requested.clone();
            spawn(async move {
                let result =
                    run_on_main_thread(move || nsh_platform_windows::set_local_glass(node, style))
                        .await;
                if reference.node() == Some(node) {
                    if matches!(result, Ok(true)) {
                        registered.set(true);
                    } else {
                        requested.set(None);
                    }
                }
            });
        })
}

/// Keeps descriptive text legible over either extreme of the glass backdrop.
pub(super) fn local_glass_description(
    solid_token: &'static str,
) -> impl Fn() -> AdaptiveColor + Copy {
    let preference = use_context::<VisualPreferences>();
    move || {
        if preference.is_some_and(|value| value.0.get().local_glass()) {
            GLASS_DESCRIPTION
        } else {
            color(solid_token)
        }
    }
}

pub(super) fn ribbon<S: Styled>(style: S) -> S {
    style
        .bg_linear(deg(120.0))
        .gradient_from(|| color("ribbon-start"))
        .gradient_via(|| color("ribbon-middle"))
        .gradient_via_position(nsh_core::geometry::percentage(0.48))
        .gradient_to(|| color("ribbon-end"))
}

pub(super) const CONTROL_STATES: &str = "hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent active:text-sidebar-accent-foreground disabled:bg-(--control-face) disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring";

pub(super) fn initial_tokens() -> Tokens {
    SystemVisuals::read(false).palette()
}

pub(super) fn install() {
    let visuals = use_context::<VisualPreferences>();
    effect(move || {
        let preferences = visuals.map(|value| value.0.get()).unwrap_or_default();
        set_tokens(preferences.palette());
    });
}

#[derive(Clone, Copy)]
pub(super) struct VisualPreferences(Signal<SystemVisuals>);

impl VisualPreferences {
    pub(super) fn watch(root: ElementRef) -> Self {
        let current = signal(SystemVisuals::read(false));
        let window = nsh_core::element::desktop::current_window();
        let visible = computed(move || window.state().is_some_and(|state| state.visible));
        let refresh = move || {
            let node = root.node();
            spawn(async move {
                if let Ok(observed) = run_on_main_thread(move || {
                    nsh_platform_windows::refresh_local_glass_pressure();
                    SystemVisuals::read(node.is_some_and(nsh_platform_windows::node_has_mica_alt))
                })
                .await
                    && current.get_untracked() != observed
                {
                    current.set(observed);
                }
            });
        };
        effect(move || {
            visible.get();
            refresh();
        });
        set_interval(std::time::Duration::from_secs(1), refresh);
        Self(current)
    }

    pub(super) fn window_attributes() -> WindowAttributes {
        let mut attributes = WindowAttributes::default();
        attributes.backdrop = Some(Backdrop::Sidebar);
        attributes
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SystemVisuals {
    transparency: Option<bool>,
    mica_applied: bool,
    high_contrast: Option<SystemColors>,
}

impl SystemVisuals {
    fn local_glass(self) -> bool {
        self.transparency == Some(true) && self.high_contrast.is_none()
    }

    fn mica(self) -> bool {
        self.local_glass() && self.mica_applied
    }

    fn palette(self) -> Tokens {
        let mut palette = PALETTE.clone();
        // The absence of Mica before the first show (or on Windows 10) says
        // nothing about the user's contrast or transparency preference.
        let solid_accessible = self.high_contrast.is_some() || self.transparency == Some(false);
        palette.set_number("shell-wash", if solid_accessible { 0.0 } else { 1.0 });
        palette.set_number("workbench-mica", if self.mica() { 1.0 } else { 0.0 });
        if !self.mica() {
            let solid = required(&palette, "shell-solid");
            palette.set_color("mica-shell", solid);
            if solid_accessible {
                palette.set_color("mica-sidebar", solid);
                palette.set_color("mica-statusbar", solid);
            }
            palette.set_color("chrome-edge", required(&palette, "ink-2"));
            palette.set_color("active-paper-edge", required(&palette, "iris"));
            palette.set_number("workbench-border", metric("highContrastBorder"));
        }
        if let Some(system) = self.high_contrast {
            for (names, color) in [
                (
                    &[
                        "paper",
                        "paper-subtle",
                        "apricot-soft",
                        "mica-shell",
                        "mica-sidebar",
                        "mica-statusbar",
                        "shell-solid",
                        "glass-solid",
                    ][..],
                    system.surface,
                ),
                (
                    &[
                        "ink-1",
                        "ink-2",
                        "muted-readable",
                        "glass-label",
                        "glass-description",
                        "comment-readable",
                        "number-readable",
                        "syn-kw",
                        "syn-fn",
                        "syn-str",
                        "syn-mac",
                        "syn-h",
                        "seam",
                        "seam-strong",
                        "chrome-edge",
                        "active-paper-edge",
                        "success-fg",
                        "warning-fg",
                        "error-fg",
                    ][..],
                    system.text,
                ),
                (
                    &[
                        "iris",
                        "ribbon-start",
                        "ribbon-middle",
                        "ribbon-end",
                        "apricot",
                    ][..],
                    system.highlight,
                ),
                (
                    &["pill-hover", "pill-active", "tab-active-bg", "selected-bg"][..],
                    system.highlight,
                ),
                (&["selected-text", "on-primary"][..], system.highlight_text),
            ] {
                for name in names {
                    palette.set_color(name, rgb(color).into());
                }
            }
            for (alias, name) in ALIASES {
                palette.set_color(alias, required(&palette, name));
            }
            palette.set_color("editor-syntax-attribute", rgb(system.text).into());
            palette.set_color("editor-syntax-built-in", rgb(system.text).into());
            palette.set_color("editor-syntax-emphasis", rgb(system.text).into());
            palette.set_color("editor-syntax-quote", rgb(system.text).into());
            palette.set_color("accent-foreground", rgb(system.highlight_text).into());
            palette.set_color(
                "sidebar-accent-foreground",
                rgb(system.highlight_text).into(),
            );
            palette.set_color("control-face", rgb(system.button_face).into());
            palette.set_color("control-text", rgb(system.button_text).into());
            palette.set_color("control-disabled", rgb(system.disabled_text).into());
        }
        if solid_accessible {
            palette.set_color("shell-edge", required(&palette, "chrome-edge"));
            palette.set_color("shell-active-edge", required(&palette, "active-paper-edge"));
            palette.set_number("shell-border", metric("highContrastBorder"));
        }
        palette
    }

    fn read(mica_applied: bool) -> Self {
        use nsh_platform_windows::windows::{
            Win32::{
                System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
                UI::{
                    Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
                    WindowsAndMessaging::{
                        SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                        SystemParametersInfoW,
                    },
                },
            },
            core::w,
        };

        let mut transparency = 0u32;
        let mut length = size_of::<u32>() as u32;
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        // SAFETY: each query receives a live output value of the requested size.
        let (transparency, high_contrast) = unsafe {
            let preference = RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("EnableTransparency"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut transparency as *mut u32).cast()),
                Some(&mut length),
            );
            let contrast_result = SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                Some((&mut contrast as *mut HIGHCONTRASTW).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            (
                (preference.is_ok() && contrast_result.is_ok()).then_some(transparency != 0),
                contrast_result.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON),
            )
        };
        Self {
            transparency,
            mica_applied,
            high_contrast: high_contrast.then(SystemColors::read),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SystemColors {
    surface: u32,
    text: u32,
    highlight: u32,
    highlight_text: u32,
    button_face: u32,
    button_text: u32,
    disabled_text: u32,
}

impl SystemColors {
    fn read() -> Self {
        use nsh_platform_windows::windows::Win32::Graphics::Gdi::{
            COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT,
            COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
        };
        let rgb_value = |role| {
            // SAFETY: GetSysColor reads a system color and takes no pointers.
            let color = unsafe { GetSysColor(role) };
            ((color & 0xff) << 16) | (color & 0xff00) | ((color >> 16) & 0xff)
        };
        Self {
            surface: rgb_value(COLOR_WINDOW),
            text: rgb_value(COLOR_WINDOWTEXT),
            highlight: rgb_value(COLOR_HIGHLIGHT),
            highlight_text: rgb_value(COLOR_HIGHLIGHTTEXT),
            button_face: rgb_value(COLOR_BTNFACE),
            button_text: rgb_value(COLOR_BTNTEXT),
            disabled_text: rgb_value(COLOR_GRAYTEXT),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_glass_parses_both_design_gradients_as_three_stop_brushes() {
        for tint in GLASS_TINTS.iter() {
            assert_eq!(
                tint.kind,
                nsh_core::GradientKind::Linear { angle: deg(145.0) }
            );
            assert_eq!(tint.stops.len(), 3);
            assert!(tint.stops.iter().all(|stop| stop.color.0 & 0xff < 0xff));
        }
    }

    #[test]
    fn local_glass_tint_keeps_backdrop_transfer_and_description_contrast() {
        let themes = [
            (GLASS_DESCRIPTION.light, 0.0),
            (GLASS_DESCRIPTION.dark, 1.0),
        ];
        for (tint, (description, backdrop)) in GLASS_TINTS.iter().zip(themes) {
            for stop in &tint.stops {
                let (r, g, b, alpha) = stop.color.to_f64();
                assert!(1.0 - alpha > 0.23);
                let composite = |channel: f64| {
                    ((channel * alpha + backdrop * (1.0 - alpha)) * 255.0).round() as u8
                };
                let face = Color::rgba(composite(r), composite(g), composite(b), 255);
                assert!(description.contrast_ratio(face.into()) >= 4.5);
            }
        }
        for shadows in GLASS_SHADOWS.iter() {
            assert_eq!(shadows.iter().filter(|layer| layer.inset).count(), 3);
            assert_eq!(shadows.iter().filter(|layer| !layer.inset).count(), 3);
        }
    }

    #[test]
    fn local_glass_uses_transparency_preferences_independently_of_window_mica() {
        let local_only = SystemVisuals {
            transparency: Some(true),
            mica_applied: false,
            high_contrast: None,
        };
        assert!(local_only.local_glass());
        assert!(!local_only.mica());
        assert!(
            !SystemVisuals {
                transparency: Some(false),
                ..local_only
            }
            .local_glass()
        );
    }

    #[test]
    fn first_frame_and_unsupported_backdrop_keep_the_normal_workbench_edges() {
        let normal = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: None,
        };
        let live = normal.palette();
        let opaque = SystemVisuals {
            mica_applied: false,
            ..normal
        }
        .palette();
        let unknown = SystemVisuals::default().palette();
        for palette in [&live, &opaque, &unknown] {
            assert_eq!(palette.number("shell-border"), Some(1.0));
            assert_eq!(palette.color("shell-edge"), live.color("seam-strong"));
            assert_eq!(
                palette.color("shell-active-edge"),
                live.color("iris-border")
            );
            assert_eq!(palette.number("shell-wash"), Some(1.0));
            assert_eq!(palette.color("mica-sidebar"), live.color("mica-sidebar"));
            assert_eq!(palette.color("paper"), live.color("paper"));
        }
        assert_eq!(opaque.color("mica-shell"), live.color("shell-solid"));
        assert_eq!(opaque.number("workbench-mica"), Some(0.0));
        assert_eq!(live.number("workbench-mica"), Some(1.0));
        // Transient or absent Mica must not change other controls' fallback.
        assert_eq!(opaque.number("workbench-border"), Some(1.5));
    }

    #[test]
    fn windows_fallback_preserves_opaque_paper_and_system_focus_colors() {
        let mica = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: None,
        }
        .palette();
        let solid = SystemVisuals {
            transparency: Some(false),
            mica_applied: true,
            high_contrast: None,
        }
        .palette();
        let system = SystemColors {
            surface: 0x120043,
            text: 0xf7fff0,
            highlight: 0xffff10,
            highlight_text: 0x08051a,
            button_face: 0x241536,
            button_text: 0xfff8f0,
            disabled_text: 0x887791,
        };
        let contrast = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: Some(system),
        }
        .palette();

        assert_eq!(
            mica.color("paper"),
            Some(AdaptiveColor::rgb(0xfcfcfe, 0x151923))
        );
        assert_eq!(solid.color("paper"), mica.color("paper"));
        assert_ne!(mica.color("mica-shell"), solid.color("mica-shell"));
        assert_eq!(mica.number("workbench-mica"), Some(1.0));
        assert_eq!(solid.number("workbench-mica"), Some(0.0));
        assert_eq!(contrast.number("workbench-mica"), Some(0.0));
        assert_eq!(
            solid.color("mica-sidebar"),
            Some(AdaptiveColor::rgb(0xeef0f6, 0x11141c))
        );
        assert_eq!(solid.number("workbench-border"), Some(1.5));
        for accessible in [&solid, &contrast] {
            assert_eq!(accessible.number("shell-border"), Some(1.5));
            assert_eq!(accessible.number("shell-wash"), Some(0.0));
            assert_eq!(
                accessible.color("shell-edge"),
                accessible.color("chrome-edge")
            );
            assert_eq!(
                accessible.color("shell-active-edge"),
                accessible.color("active-paper-edge")
            );
        }
        assert_eq!(contrast.color("ring"), Some(rgb(system.highlight).into()));
        assert_eq!(contrast.color("foreground"), Some(rgb(system.text).into()));
        assert_eq!(
            contrast.color("background"),
            Some(rgb(system.surface).into())
        );
        assert_eq!(
            contrast.color("glass-solid"),
            Some(rgb(system.surface).into())
        );
        assert_eq!(contrast.color("glass-label"), Some(rgb(system.text).into()));
        assert_eq!(
            contrast.color("selected-text"),
            Some(rgb(system.highlight_text).into())
        );
        assert_eq!(contrast.color("accent"), Some(rgb(system.highlight).into()));
        assert_eq!(
            contrast.color("accent-foreground"),
            Some(rgb(system.highlight_text).into())
        );
        assert_eq!(contrast.color("sidebar-accent"), contrast.color("accent"));
        assert_eq!(
            contrast.color("sidebar-accent-foreground"),
            contrast.color("accent-foreground")
        );
        assert_eq!(
            contrast.color("control-face"),
            Some(rgb(system.button_face).into())
        );
        assert_eq!(
            contrast.color("control-text"),
            Some(rgb(system.button_text).into())
        );
        assert_eq!(
            contrast.color("control-disabled"),
            Some(rgb(system.disabled_text).into())
        );
        assert_eq!(contrast.number("workbench-border"), Some(1.5));
    }
}
