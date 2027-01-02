use nsh_core::{
    BoxShadow, Color,
    desktop::{Backdrop, WindowAttributes},
    element::{Input, Tokens, set_tokens, tokens},
    prelude::*,
};
use serde_json::Value;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{LazyLock, OnceLock},
};

static DESIGN: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/origami-tokens.json"))
        .expect("Origami design tokens")
});

// Color pairs from the v0.5.0 semantic token design, in light/dark order.
static PALETTE_DESIGN: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/v050-palettes.json"))
        .expect("Workbench palette design tokens")
});

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum PaletteId {
    #[default]
    SoftRibbon,
    IndigoSea,
    AutumnGlow,
    BurgundyAmber,
    MistWhite,
}

impl PaletteId {
    pub(super) const ALL: [Self; 5] = [
        Self::SoftRibbon,
        Self::IndigoSea,
        Self::AutumnGlow,
        Self::BurgundyAmber,
        Self::MistWhite,
    ];

    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::SoftRibbon => "soft-ribbon",
            Self::IndigoSea => "indigo-sea",
            Self::AutumnGlow => "autumn-glow",
            Self::BurgundyAmber => "burgundy-amber",
            Self::MistWhite => "mist-white",
        }
    }

    pub(super) fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|id| id.key() == key)
            .unwrap_or_default()
    }

    pub(super) fn label(self) -> &'static str {
        PALETTE_DESIGN["palettes"][self.key()]["label"]
            .as_str()
            .expect("Workbench palette label")
    }
}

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

const SHELL_WASH_START: &str = "shell-wash-start";
const SHELL_WASH_MIDDLE: &str = "shell-wash-middle";
const SHELL_WASH_END: &str = "shell-wash-end";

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
    ("syn-h", "syn-h1"),
    ("editor-syntax-keyword", "syn-kw"),
    ("editor-syntax-title", "syn-fn"),
    ("editor-syntax-string", "syn-str"),
    ("editor-syntax-macro", "syn-mac"),
    ("editor-syntax-type", "syn-type"),
    ("editor-syntax-deletion", "syn-del"),
    ("editor-syntax-comment", "comment-readable"),
    ("editor-syntax-number", "number-readable"),
    ("editor-syntax-attribute", "syn-mac"),
    ("editor-syntax-built-in", "syn-type"),
    ("editor-syntax-emphasis", "warning-fg"),
    ("editor-syntax-quote", "syn-str"),
];

// Prose hue and label ink of one heading level. The outline swatch always uses
// the prose hue. Markdown headings and both ladders end at H6.
pub(super) fn heading_tokens(level: u8) -> (&'static str, &'static str) {
    match level {
        1 => ("syn-h1", "outline-h1"),
        2 => ("syn-h2", "outline-h2"),
        3 => ("syn-h3", "outline-h3"),
        4 => ("syn-h4", "outline-h4"),
        5 => ("syn-h5", "outline-h5"),
        6 => ("syn-h6", "outline-h6"),
        _ => ("ink-1", "ink-1"),
    }
}

static PALETTES: [OnceLock<Tokens>; PaletteId::ALL.len()] =
    [const { OnceLock::new() }; PaletteId::ALL.len()];

pub(super) fn palette_tokens(id: PaletteId) -> &'static Tokens {
    PALETTES[id as usize].get_or_init(|| build_palette(id))
}

// Separate from prose-code tokens and from the workbench accent.
const SOURCE_INKS: [(&str, u32, u32); 8] = [
    ("editor-syntax-keyword", 0x2D3FC7, 0x9DB8FF),
    ("editor-syntax-built-in", 0x0B6678, 0x6CD6E3),
    ("editor-syntax-title", 0x6B2FA0, 0xD5A6FF),
    ("editor-syntax-string", 0x146B43, 0x7AE0AC),
    ("editor-syntax-number", 0x9E4B0C, 0xF5BD78),
    ("editor-syntax-attribute", 0x8F2968, 0xF79BC8),
    ("editor-syntax-comment", 0x596373, 0xADB7C7),
    ("editor-syntax-operator", 0x465063, 0xC4CDD9),
];

fn inline_code_colors(id: PaletteId) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    // v0.7.2 Rich inline marks only. Fenced syntax keeps its own palette.
    let (ink, fill, edge, opacity) = match id {
        PaletteId::SoftRibbon => (
            (0x272b3b, 0xd4d9e6),
            (0xeef0f6, 0x232836),
            (0x181b25, 0xdce4f4),
            0.11,
        ),
        PaletteId::IndigoSea => (
            (0x232a3a, 0xd1dae8),
            (0xecf0f6, 0x202838),
            (0x182234, 0xd4e0f5),
            0.11,
        ),
        PaletteId::AutumnGlow => (
            (0x322923, 0xe0d6ce),
            (0xf3eee9, 0x2b2521),
            (0x30241a, 0xebded4),
            0.11,
        ),
        PaletteId::BurgundyAmber => (
            (0x33252a, 0xe0d3d8),
            (0xf3ecee, 0x2b2227),
            (0x332228, 0xebd8e0),
            0.11,
        ),
        PaletteId::MistWhite => (
            (0x242d35, 0xd2dce4),
            (0xeaeff3, 0x202830),
            (0x1c2730, 0xd6e2ec),
            0.12,
        ),
    };
    let edge = AdaptiveColor::rgb(edge.0, edge.1);
    (
        AdaptiveColor::rgb(ink.0, ink.1),
        AdaptiveColor::rgb(fill.0, fill.1),
        AdaptiveColor::new(edge.light.alpha(opacity), edge.dark.alpha(0.14)),
    )
}

// Resolve from the same tokens as the mark, without reading reactive
// settings on the native drawing thread.
pub(super) fn inline_code_edges() -> Vec<(Color, Color)> {
    PaletteId::ALL
        .into_iter()
        .flat_map(|id| {
            let (_, paper, edge) = inline_code_colors(id);
            [
                (paper.light.into(), edge.light.into()),
                (paper.dark.into(), edge.dark.into()),
            ]
        })
        .collect()
}

fn build_palette(id: PaletteId) -> Tokens {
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

    let family = PALETTE_DESIGN["palettes"][id.key()]["colors"]
        .as_object()
        .expect("Workbench palette color pairs");
    for (name, pair) in family {
        palette.set_color(name, AdaptiveColor::new(parse(&pair[0]), parse(&pair[1])));
    }

    if id == PaletteId::SoftRibbon {
        let shell = AdaptiveColor::new(
            parse(&DESIGN["fallback"]["light"]["shell"]),
            parse(&DESIGN["fallback"]["dark"]["shell"]),
        );
        palette.set_color("shell-solid", shell);
    } else {
        let shell = required(&palette, "mica-shell").map(|color| color.alpha(1.0));
        palette.set_color("shell-solid", shell);
        for (name, source) in [
            ("glass-label", "ink-1"),
            ("glass-description", "muted-readable"),
        ] {
            palette.set_color(name, required(&palette, source));
        }
    }
    palette.set_color("glass-solid", required(&palette, "paper"));
    palette.set_color("chrome-edge", required(&palette, "seam-strong"));
    palette.set_number("workbench-border", 1.0);
    palette.set_color("shell-edge", required(&palette, "seam-strong"));
    palette.set_color("shell-active-edge", required(&palette, "iris-border"));
    palette.set_number("shell-border", 1.0);
    palette.set_color("control-face", AdaptiveColor::TRANSPARENT);
    palette.set_color("control-text", required(&palette, "ink-1"));
    palette.set_color("control-disabled", required(&palette, "muted-readable"));
    palette.set_color("active-paper-edge", required(&palette, "iris-border"));
    for (alias, name) in ALIASES {
        palette.set_color(alias, required(&palette, name));
    }
    // Rich text draws Theme::selection() behind the glyphs. This is
    // distinct from the opaque selected-bg used by workbench controls.
    let paper = required(&palette, "paper");
    let selection = palette
        .color("selection")
        .unwrap_or_else(|| required(&palette, "primary").opacity(0.22));
    let selected = required(&palette, "selected-text");
    for level in 1..=6 {
        let (large, small) = heading_tokens(level);
        let normal = required(&palette, large);
        let calibrated = required(&palette, small);
        let choose = |bg: Hsla, ink: Hsla, alternate: Hsla, fallback: Hsla| {
            if ink.contrast_ratio(bg) >= 4.5 {
                ink
            } else if alternate.contrast_ratio(bg) >= 4.5 {
                alternate
            } else {
                fallback
            }
        };
        palette.set_color(
            &format!("rich-selected-h{level}"),
            AdaptiveColor::new(
                choose(
                    paper.light.blend(selection.light),
                    normal.light,
                    calibrated.light,
                    selected.light,
                ),
                choose(
                    paper.dark.blend(selection.dark),
                    normal.dark,
                    calibrated.dark,
                    selected.dark,
                ),
            ),
        );
    }
    let (ink, paper, edge) = inline_code_colors(id);
    palette.set_color("inline-code-ink", ink);
    palette.set_color("inline-code-paper", paper);
    palette.set_color("inline-code-edge", edge);
    for (name, light, dark) in SOURCE_INKS {
        palette.set_color(name, AdaptiveColor::rgb(light, dark));
    }
    palette.set_color(
        "editor-syntax-macro",
        required(&palette, "editor-syntax-attribute"),
    );
    palette.set_color(
        "editor-syntax-type",
        required(&palette, "editor-syntax-built-in"),
    );
    palette.set_font("font-body", "system-ui");
    palette.set_font(
        "font-sans",
        DESIGN["fonts"]["ui"].as_str().expect("UI font stack"),
    );
    palette
}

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
    tokens().color(name).unwrap_or_else(|| sample_color(name))
}

pub(super) fn sample_color(name: &str) -> AdaptiveColor {
    palette_sample(PaletteId::default(), name)
}

pub(super) fn palette_sample(id: PaletteId, name: &str) -> AdaptiveColor {
    required(palette_tokens(id), name)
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

#[derive(Clone, Copy, PartialEq)]
pub(super) struct StickyToolbarPaint {
    pub paper: AdaptiveColor,
    pub edge: AdaptiveColor,
    pub edge_width: Points,
    pub shadow: bool,
}

pub(super) fn sticky_toolbar_paint() -> StickyToolbarPaint {
    sticky_toolbar_paint_for(&tokens())
}

fn sticky_toolbar_paint_for(palette: &Tokens) -> StickyToolbarPaint {
    let paper = palette
        .color("paper")
        .unwrap_or_else(|| sample_color("paper"));
    // The wash is disabled by system contrast or reduced transparency,
    // independently of whether the window supports Mica.
    let solid = palette.number("shell-wash") == Some(0.0);
    let (light, dark) = if solid { (1.0, 1.0) } else { (0.80, 0.84) };
    let edge = if solid { "chrome-edge" } else { "seam" };
    StickyToolbarPaint {
        paper: AdaptiveColor::new(paper.light.alpha(light), paper.dark.alpha(dark)),
        edge: palette.color(edge).unwrap_or_else(|| sample_color(edge)),
        edge_width: px(if solid { 1.5 } else { 1.0 }),
        shadow: !solid,
    }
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
                    .gradient_from(|| color(SHELL_WASH_START))
                    .gradient_via(|| color(SHELL_WASH_MIDDLE))
                    .gradient_via_position(nsh_core::geometry::percentage(0.55))
                    .gradient_to(|| color(SHELL_WASH_END))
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
    let mounted = signal(None);
    let registered = signal(false);
    let enabled = move || {
        registered.get()
            && may_sample()
            && preference.is_some_and(|value| value.0.get().local_glass())
    };
    // Layout need not change when the user switches palette. Keep the
    // sampled edge in sync with the solid fallback on the same live node.
    effect(move || {
        let Some(node) = mounted.get() else { return };
        let edge = color("seam-strong");
        let style = nsh_platform_windows::LocalGlassStyle {
            tint: &GLASS_TINTS,
            glass_border: px(1.0),
            glass_edge: [edge.light.into(), edge.dark.into()],
            glass_shadows,
        };
        spawn(async move {
            let result =
                run_on_main_thread(move || nsh_platform_windows::set_local_glass(node, style))
                    .await;
            if reference.node() == Some(node) {
                if matches!(result, Ok(true)) {
                    registered.set(true);
                } else {
                    mounted.set(None);
                }
            }
        });
    });
    view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::None)
        .accessible(false)
        .element_ref(&reference)
        .rounded(radius)
        .border(shell_border)
        .border_color(shell_divider)
        .bg(|| color("glass-solid"))
        .style_when(enabled, |style| {
            style
                .backdrop_blur(px(metric("hudBlur")))
                .backdrop_saturate(metric("hudSaturate"))
        })
        .on_layout(move |_: &Bounds<Points>| {
            let Some(node) = reference.node() else { return };
            if mounted.get_untracked() != Some(node) {
                registered.set(false);
                mounted.set(Some(node));
            }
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

const RIBBON_STOPS: [&str; 3] = ["ribbon-start", "ribbon-middle", "ribbon-end"];

pub(super) fn ribbon<S: Styled>(style: S) -> S {
    ribbon_with(style, color)
}

pub(super) fn palette_ribbon<S: Styled>(style: S, id: PaletteId) -> S {
    ribbon_with(style, move |name| {
        if tokens().number("workbench-high-contrast") == Some(1.0) {
            color("ring")
        } else {
            palette_sample(id, name)
        }
    })
}

fn ribbon_with<S: Styled>(
    style: S,
    color: impl Fn(&'static str) -> AdaptiveColor + Copy + 'static,
) -> S {
    let [start, middle, end] = RIBBON_STOPS;
    style
        .bg_linear(deg(120.0))
        .gradient_from(move || color(start))
        .gradient_via(move || color(middle))
        .gradient_via_position(nsh_core::geometry::percentage(0.48))
        .gradient_to(move || color(end))
}

pub(super) const CONTROL_STATES: &str = "hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent active:text-sidebar-accent-foreground disabled:bg-(--control-face) disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring";

pub(super) fn initial_tokens() -> Tokens {
    SystemVisuals::read(false).palette(PaletteId::default())
}

pub(super) fn install_workbench(
    preferences: Rc<crate::settings::Settings>,
    root: Signal<Option<std::path::PathBuf>>,
) {
    use crate::settings::{self, BODY_FONT, FONT_FAMILY, UI_FONT};
    let visuals = use_context::<VisualPreferences>();
    let fonts = computed(move || {
        let root = root.get();
        let read = |id| {
            preferences
                .effective(id, root.as_deref())
                .0
                .as_str()
                .unwrap()
                .to_owned()
        };
        (
            preferences.palette(),
            read(settings::ICON_EDITION),
            read(UI_FONT),
            read(BODY_FONT),
            read(FONT_FAMILY),
        )
    });
    effect(move || {
        let system = visuals.map(|value| value.0.get()).unwrap_or_default();
        let (id, icons, ui, body, code) = fonts.get();
        let mut palette = system.palette(id);
        crate::origami_icons::configure(&mut palette, id, &icons);
        let family = (!ui.eq_ignore_ascii_case("system")).then(|| ui.clone());
        drop(nsh_core::element::run_on_main_thread(move || {
            nsh_platform_windows::set_dialog_family(family);
        }));
        if !ui.eq_ignore_ascii_case("system") {
            palette.set_font(
                "font-sans",
                format!("{ui}, {}", DESIGN["fonts"]["ui"].as_str().unwrap()),
            );
        }
        palette.set_font("font-body", settings::body_font_stack(&body));
        palette.set_font("font-mono", settings::source_font_stack(&code));
        set_tokens(palette);
    });
}

pub(super) fn install(palette: impl Fn() -> PaletteId + 'static) {
    let visuals = use_context::<VisualPreferences>();
    let palette = computed(palette);
    effect(move || {
        let preferences = visuals.map(|value| value.0.get()).unwrap_or_default();
        set_tokens(preferences.palette(palette.get()));
    });
}

#[derive(Clone, Copy)]
pub(super) struct VisualPreferences(Signal<SystemVisuals>);

impl VisualPreferences {
    pub(super) fn contrast_colors(self) -> Option<(u32, u32, u32)> {
        self.0
            .get()
            .high_contrast
            .map(|c| (c.surface, c.text, c.highlight))
    }

    #[cfg(test)]
    pub(super) fn install_menu_contrast_fixture(text: u32, disabled_text: u32) {
        let system = SystemColors {
            surface: 0x152537,
            text,
            highlight: 0x154242,
            highlight_text: 0xf8fcce,
            button_face: 0x152537,
            button_text: text,
            disabled_text,
        };
        let visuals = SystemVisuals {
            high_contrast: Some(system),
            ..Default::default()
        };
        nsh_core::element::provide_context(Self(signal(visuals)));
    }

    #[cfg(test)]
    pub(super) fn install_spotlight_fixture() -> impl Fn(Option<bool>, bool, Option<[u32; 4]>) + Copy
    {
        let current = signal(SystemVisuals::default());
        nsh_core::element::provide_context(Self(current));
        move |transparency, mica_applied, contrast| {
            let high_contrast =
                contrast.map(|[surface, text, highlight, highlight_text]| SystemColors {
                    surface,
                    text,
                    highlight,
                    highlight_text,
                    button_face: surface,
                    button_text: text,
                    disabled_text: text,
                });
            current.set(SystemVisuals {
                transparency,
                mica_applied,
                high_contrast,
                show_scrollbars: false,
            });
        }
    }

    pub(super) fn watch(root: ElementRef) -> Self {
        let current = signal(SystemVisuals::read(false));
        let window = nsh_core::element::desktop::current_window();
        let visible = computed(move || window.state().is_some_and(|state| state.visible));
        let refresh = move || {
            let node = root.node();
            spawn(async move {
                if let Ok(mut observed) = run_on_main_thread(move || {
                    nsh_platform_windows::refresh_local_glass_pressure();
                    SystemVisuals::read(node.is_some_and(nsh_platform_windows::node_has_mica_alt))
                })
                .await
                {
                    let previous = current.get_untracked();
                    observed.show_scrollbars = previous.show_scrollbars;
                    if observed != previous {
                        current.set(observed);
                    }
                }
            });
        };
        let reading_scrollbars = Rc::new(Cell::new(false));
        let refresh_scrollbars = move || {
            if !visible.get_untracked() || reading_scrollbars.replace(true) {
                return;
            }
            let reading_scrollbars = reading_scrollbars.clone();
            spawn(async move {
                // Keep WinRT activation out of the first visible window's commit.
                let _ = next_frame().await;
                if visible.get_untracked()
                    && let Some(auto_hide) = read_auto_hide_scrollbars().await
                {
                    let show_scrollbars = !auto_hide;
                    let previous = current.get_untracked();
                    if previous.show_scrollbars != show_scrollbars {
                        current.set(SystemVisuals {
                            show_scrollbars,
                            ..previous
                        });
                    }
                }
                reading_scrollbars.set(false);
            });
        };
        let refresh_visible_scrollbars = refresh_scrollbars.clone();
        effect(move || {
            visible.get();
            refresh();
            refresh_visible_scrollbars();
        });
        set_interval(std::time::Duration::from_secs(1), move || {
            refresh();
            refresh_scrollbars();
        });
        Self(current)
    }

    pub(super) fn window_attributes() -> WindowAttributes {
        let mut attributes = WindowAttributes::default();
        attributes.backdrop = Some(Backdrop::Sidebar);
        attributes
    }
}

async fn read_auto_hide_scrollbars() -> Option<bool> {
    #[cfg(not(test))]
    return blocking(nsh_platform_windows::auto_hide_scrollbars)
        .await
        .ok()
        .flatten();

    #[cfg(test)]
    live_material_tests::read_auto_hide_scrollbars()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SystemVisuals {
    transparency: Option<bool>,
    mica_applied: bool,
    high_contrast: Option<SystemColors>,
    show_scrollbars: bool,
}

impl SystemVisuals {
    fn local_glass(self) -> bool {
        self.transparency == Some(true) && self.high_contrast.is_none()
    }

    fn mica(self) -> bool {
        self.local_glass() && self.mica_applied
    }

    fn palette(self, id: PaletteId) -> Tokens {
        let mut palette = palette_tokens(id).clone();
        // The absence of Mica before the first show (or on Windows 10) says
        // nothing about the user's contrast or transparency preference.
        let solid_accessible = self.high_contrast.is_some() || self.transparency == Some(false);
        palette.set_number("shell-wash", if solid_accessible { 0.0 } else { 1.0 });
        palette.set_number("workbench-mica", if self.mica() { 1.0 } else { 0.0 });
        palette.set_number(
            "workbench-high-contrast",
            if self.high_contrast.is_some() {
                1.0
            } else {
                0.0
            },
        );
        palette.set_number(
            "workbench-scrollbars-always",
            if self.show_scrollbars { 1.0 } else { 0.0 },
        );
        if !self.mica() {
            let solid = required(&palette, "shell-solid");
            palette.set_color("mica-shell", solid);
            if solid_accessible {
                palette.set_color("mica-sidebar", solid);
                palette.set_color("mica-statusbar", solid);
                palette.set_color("stroke-control", required(&palette, "ink-2"));
                palette.set_color("chrome-edge", required(&palette, "ink-2"));
                palette.set_number("workbench-border", metric("highContrastBorder"));
            }
            palette.set_color("active-paper-edge", required(&palette, "iris"));
        }
        if let Some(system) = self.high_contrast {
            for (names, color) in [
                (
                    &[
                        "paper",
                        "paper-subtle",
                        "paper-active-line",
                        "inline-code-paper",
                        "surface-recessed",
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
                        "inline-code-ink",
                        "inline-code-edge",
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
                        "syn-h1",
                        "syn-h2",
                        "syn-h3",
                        "syn-h4",
                        "syn-h5",
                        "syn-h6",
                        "outline-h1",
                        "outline-h2",
                        "outline-h3",
                        "outline-h4",
                        "outline-h5",
                        "outline-h6",
                        "syn-type",
                        "syn-del",
                        "seam",
                        "seam-strong",
                        "divider-hairline",
                        "stroke-control",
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
                        "iris-hover",
                        "iris-border",
                        "accent-secondary",
                        "ring",
                        "ribbon-start",
                        "ribbon-middle",
                        "ribbon-end",
                        "apricot",
                    ][..],
                    system.highlight,
                ),
                (
                    &[
                        "pill-hover",
                        "pill-active",
                        "tab-active-bg",
                        "selected-bg",
                        "active-hit-bg",
                        "iris-soft",
                    ][..],
                    system.highlight,
                ),
                (&["selected-text", "on-primary"][..], system.highlight_text),
            ] {
                for name in names {
                    palette.set_color(name, rgb(color).into());
                }
            }
            for level in 1..=6 {
                palette.set_color(&format!("rich-selected-h{level}"), rgb(system.text).into());
            }
            for (alias, name) in ALIASES {
                palette.set_color(alias, required(&palette, name));
            }
            palette.set_color("editor-syntax-operator", rgb(system.text).into());
            palette.set_color("editor-syntax-attribute", rgb(system.text).into());
            palette.set_color("editor-syntax-built-in", rgb(system.text).into());
            palette.set_color("editor-syntax-emphasis", rgb(system.text).into());
            palette.set_color("editor-syntax-quote", rgb(system.text).into());
            palette.set_color(
                "editor-syntax-selected-keyword",
                rgb(system.highlight_text).into(),
            );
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
        #[cfg(test)]
        if let Some(sample) = live_material_tests::read_sample() {
            return sample;
        }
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
            show_scrollbars: false,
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
pub(crate) mod live_material_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_wash_uses_the_five_designed_palette_stops_with_or_without_mica() {
        let expected = [
            (
                [0xfcf0ef, 0xefefff, 0xeaf8f6],
                [0x211925, 0x171936, 0x14232a],
            ),
            (
                [0xe8f0fc, 0xe7eefa, 0xe2f4f4],
                [0x131b32, 0x101a34, 0x0e2329],
            ),
            (
                [0xfaf1df, 0xf2f2e6, 0xe6f2ec],
                [0x221d15, 0x181e18, 0x13211c],
            ),
            (
                [0xfcefe3, 0xf9ecf0, 0xfbf0e6],
                [0x261b14, 0x23131c, 0x241813],
            ),
            (
                [0xfefdfb, 0xfcfdff, 0xfafcfd],
                [0x1a1b1f, 0x151921, 0x161a20],
            ),
        ];
        for (id, (light, dark)) in PaletteId::ALL.into_iter().zip(expected) {
            let system = SystemVisuals {
                transparency: Some(true),
                mica_applied: true,
                high_contrast: None,
                ..Default::default()
            };
            let live = system.palette(id);
            let fallback = SystemVisuals {
                mica_applied: false,
                ..system
            }
            .palette(id);
            let stops = [SHELL_WASH_START, SHELL_WASH_MIDDLE, SHELL_WASH_END];
            for ((stop, light), dark) in stops.into_iter().zip(light).zip(dark) {
                let blended = required(&live, stop);
                assert_eq!(required(&fallback, stop), blended);
                assert_eq!(
                    blended.map(|tone| tone.alpha(1.0)),
                    AdaptiveColor::rgb(light, dark)
                );
            }
            assert_eq!(live.color("paper"), fallback.color("paper"));
            assert_eq!(
                live.color("shell-active-edge"),
                fallback.color("shell-active-edge")
            );
        }
    }

    #[test]
    fn workbench_palettes_have_the_designed_light_and_dark_ribbons() {
        use std::collections::HashSet;

        let expected = [
            (
                [0xe6b09d, 0x8e84eb, 0x8eb2ec],
                [0xf2c2b0, 0xaaa0ff, 0xa6c5fa],
            ),
            (
                [0x384c96, 0x528ae6, 0x339c9b],
                [0x6e8af2, 0x7bb8ff, 0x4cd4ce],
            ),
            (
                [0xe3b368, 0x94b295, 0x6ea893],
                [0xf0c886, 0xadc8a6, 0x88c9b0],
            ),
            (
                [0xe59624, 0x8e1f4e, 0xd96e24],
                [0xf8c454, 0xd95f8e, 0xf29c50],
            ),
            (
                [0xd9d5d0, 0x9eb0c5, 0xc4cfd9],
                [0xc9cdd6, 0x8ea4bd, 0xb2c2d2],
            ),
        ];
        let mut light_ribbons = HashSet::new();
        let mut dark_ribbons = HashSet::new();
        for (id, (light, dark)) in PaletteId::ALL.into_iter().zip(expected) {
            let ribbon = RIBBON_STOPS.map(|name| palette_sample(id, name));
            for ((color, light), dark) in ribbon.into_iter().zip(light).zip(dark) {
                assert_eq!(color, AdaptiveColor::rgb(light, dark));
            }
            assert!(light_ribbons.insert(ribbon.map(|color| color.light)));
            assert!(dark_ribbons.insert(ribbon.map(|color| color.dark)));
        }
    }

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
    fn heading_hues_and_outline_inks_across_themes_and_states() {
        // H1 to H6: light prose, dark prose and outline, light outline.
        for (id, prose, night, outline) in [
            (
                PaletteId::SoftRibbon,
                [0xcf7450, 0xc45c5f, 0xb04972, 0xa44b91, 0x8f51ac, 0x755cc0],
                [0xf5cbb6, 0xfebfb9, 0xfeb5c9, 0xf5afdf, 0xdfb0f4, 0xc1b4ff],
                [0xa24b27, 0xa84348, 0xa64069, 0x9c4389, 0x884aa5, 0x6d53b6],
            ),
            (
                PaletteId::IndigoSea,
                [0x1f8782, 0x1a7698, 0x1a61a8, 0x324ab7, 0x343d91, 0x28336b],
                [0x78e6dc, 0x7bd5f3, 0x88c0fe, 0x9ea9ff, 0xb4b1f4, 0xbcc7eb],
                [0x00726e, 0x096e8f, 0x1a61a8, 0x324ab7, 0x343d91, 0x28336b],
            ),
            (
                PaletteId::AutumnGlow,
                [0xbf6a28, 0x996b1e, 0x71681d, 0x416b35, 0x256357, 0x3a4e48],
                [0xf7c78e, 0xddd38c, 0xb5d796, 0x91d4ae, 0x89ccc6, 0xb6c8be],
                [0xa05104, 0x8a5d05, 0x70671c, 0x416b35, 0x256357, 0x3a4e48],
            ),
            (
                PaletteId::BurgundyAmber,
                [0xbd6818, 0xb3482c, 0xa02c41, 0x861f58, 0x65286e, 0x4a2a52],
                [0xfaca7d, 0xf9b186, 0xfb9fa4, 0xed98c8, 0xcda4e7, 0xccb8da],
                [0x9a5001, 0xab4124, 0xa02c41, 0x861f58, 0x65286e, 0x4a2a52],
            ),
            (
                PaletteId::MistWhite,
                [0x3b7394, 0x3e678d, 0x435a83, 0x495273, 0x4c535f, 0x3a3f48],
                [0xa4d2ee, 0xa6c6ec, 0xb4bce6, 0xbec4de, 0xc6ced8, 0xd4dbe4],
                [0x346c8d, 0x3e678d, 0x435a83, 0x495273, 0x4c535f, 0x3a3f48],
            ),
        ] {
            for level in 1..=6 {
                let (swatch, label) = heading_tokens(level);
                let at = level as usize - 1;
                assert_eq!(
                    palette_sample(id, swatch),
                    AdaptiveColor::rgb(prose[at], night[at])
                );
                assert_eq!(
                    palette_sample(id, label),
                    AdaptiveColor::rgb(outline[at], night[at])
                );
            }
            assert_eq!(heading_tokens(7), ("ink-1", "ink-1"));
            assert!(palette_tokens(id).color("syn-h7").is_none());
            assert!(palette_tokens(id).color("rich-selected-h7").is_none());
            for dark in [false, true] {
                let get = |name| {
                    let pair = palette_sample(id, name);
                    if dark { pair.dark } else { pair.light }
                };
                let bg = get("paper");
                let active = get("selected-bg");
                let over = get("pill-hover");
                let current = get("paper-active-line");
                let mut seen = std::collections::HashSet::new();
                for level in 1..=6 {
                    let (swatch, label) = heading_tokens(level);
                    let ink = get(swatch);
                    let text = get(label);
                    assert!(seen.insert(ink));
                    let highlight = bg.blend(get("primary").opacity(0.22));
                    let pair = palette_sample(id, &format!("rich-selected-h{level}"));
                    let selected_ink = if dark { pair.dark } else { pair.light };
                    if level == 6 {
                        eprintln!(
                            "{id:?} dark={dark} H6 paper={:.3} line={:.3} selection={:.3} hover={:.3} active={:.3}",
                            ink.contrast_ratio(bg),
                            ink.contrast_ratio(bg.blend(current)),
                            selected_ink.contrast_ratio(highlight),
                            text.contrast_ratio(bg.blend(over)),
                            text.contrast_ratio(bg.blend(active)),
                        );
                    }
                    assert!(selected_ink.contrast_ratio(highlight) >= 4.5);
                    if ink.contrast_ratio(highlight) >= 4.5 {
                        assert_eq!(selected_ink, ink);
                    }
                    assert!(!dark || ink == text);
                    for surface in [bg, bg.blend(active), bg.blend(over), bg.blend(current)] {
                        assert!(
                            text.contrast_ratio(surface) >= 4.5,
                            "{id:?} H{level} outline dark={dark}"
                        );
                    }
                    if !dark && level <= 2 {
                        // The approved large-text threshold is on paper only.
                        assert!(ink.contrast_ratio(bg) >= 3.0, "{id:?} H{level}");
                    } else {
                        // No active-line fill is painted behind prose titles.
                        assert!(
                            ink.contrast_ratio(bg) >= 4.5,
                            "{id:?} H{level} prose dark={dark}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn small_rich_titles_use_the_readable_ink_without_changing_heading_levels() {
        let normal = crate::app::rich_classes().nodes.unwrap();
        let small = crate::app::rich_classes_for_editor(false, false, 10.0)
            .nodes
            .unwrap();
        for level in 1..=6 {
            let key = format!("heading[level={level}]");
            assert!(normal[&key].contains(&format!("text-(--syn-h{level})")));
            let name = if level <= 2 { "outline" } else { "syn" };
            assert!(small[&key].contains(&format!("text-(--{name}-h{level})")));
        }
        assert!(!small.contains_key("heading[level=7]"));
        for (level, shape) in [
            (4, "text-[16.00px] leading-[26.00px]"),
            (5, "text-[15.00px] leading-[26.00px]"),
            (6, "text-[14.00px] leading-[24.00px]"),
        ] {
            let class = &normal[&format!("heading[level={level}]")];
            assert!(class.starts_with(shape), "{class}");
            assert_eq!(class.contains("tracking-[0.02em]"), level == 6);
        }
    }

    #[test]
    fn inline_code_contrast_over_five_reading_contexts() {
        let marks = crate::app::rich_classes().marks.unwrap();
        let code = &marks["code"];
        assert!(
            code.contains("text-(--inline-code-ink)") && code.contains("bg-(--inline-code-paper)")
        );
        let mut checks = 0;
        for id in PaletteId::ALL {
            let palette = palette_tokens(id);
            for dark in [false, true] {
                let get = |name| {
                    let pair = required(palette, name);
                    if dark { pair.dark } else { pair.light }
                };
                let paper = get("paper");
                let ink = get("inline-code-ink");
                let chip = get("inline-code-paper");
                let edges = inline_code_edges();
                let hits: Vec<_> = edges
                    .into_iter()
                    .filter(|&(c, _)| c == Color::from(chip))
                    .collect();
                assert_eq!(hits, vec![(chip.into(), get("inline-code-edge").into())]);
                let selection = get("selected-bg");
                for (fg, bg) in [
                    (ink, chip),
                    (ink, paper.blend(selection)),
                    (ink, paper.blend(get("paper-active-line"))),
                    (ink, chip.blend(selection)),
                    (paper.blend(ink.alpha(0.78)), paper.blend(chip.alpha(0.78))),
                ] {
                    let ratio = fg.contrast_ratio(bg);
                    assert!(ratio >= 4.5, "{} dark={dark}: {ratio}", id.key());
                    checks += 1;
                }
            }
        }
        assert_eq!(checks, 50);
    }

    #[test]
    fn source_syntax_contrast_over_workbench_backgrounds() {
        let mut checks = 0;
        for id in PaletteId::ALL {
            let palette = palette_tokens(id);
            let paper = required(palette, "paper");
            for background in ["paper", "paper-active-line", "selected-bg", "active-hit-bg"] {
                let bg = required(palette, background);
                for (name, light, dark) in SOURCE_INKS {
                    let ink = required(palette, name);
                    assert_eq!(ink, AdaptiveColor::rgb(light, dark));
                    for ratio in [
                        ink.light.contrast_ratio(paper.light.blend(bg.light)),
                        ink.dark.contrast_ratio(paper.dark.blend(bg.dark)),
                    ] {
                        assert!(ratio >= 4.5, "{} {background} {name}: {ratio}", id.key());
                        checks += 1;
                    }
                }
            }
        }
        assert_eq!(checks, 320);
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
            ..Default::default()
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
    fn sticky_toolbar_uses_palette_paper_and_falls_back_only_for_system_accessibility() {
        let normal = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: None,
            ..Default::default()
        };
        let system = SystemColors {
            surface: 0x120043,
            text: 0xf7fff0,
            highlight: 0xffff10,
            highlight_text: 0x08051a,
            button_face: 0x241536,
            button_text: 0xfff8f0,
            disabled_text: 0x887791,
        };
        for id in PaletteId::ALL {
            let default_paper = palette_sample(id, "paper");
            let default_seam = palette_sample(id, "seam");
            for visuals in [
                normal,
                SystemVisuals {
                    mica_applied: false,
                    ..normal
                },
                SystemVisuals::default(),
            ] {
                let paint = sticky_toolbar_paint_for(&visuals.palette(id));
                assert_eq!(paint.paper.light, default_paper.light.alpha(0.80));
                assert_eq!(paint.paper.dark, default_paper.dark.alpha(0.84));
                assert_eq!(paint.edge, default_seam);
                assert_eq!(paint.edge_width, px(1.0));
                assert!(paint.shadow);
            }
            for visuals in [
                SystemVisuals {
                    transparency: Some(false),
                    ..normal
                },
                SystemVisuals {
                    high_contrast: Some(system),
                    ..normal
                },
            ] {
                let tokens = visuals.palette(id);
                let paint = sticky_toolbar_paint_for(&tokens);
                assert_eq!(Some(paint.paper), tokens.color("paper"));
                assert_eq!(paint.paper.light.a, 1.0);
                assert_eq!(paint.paper.dark.a, 1.0);
                assert_eq!(Some(paint.edge), tokens.color("chrome-edge"));
                assert_eq!(paint.edge_width, px(1.5));
                assert!(!paint.shadow);
                if visuals.high_contrast.is_some() {
                    assert_eq!(paint.edge, AdaptiveColor::rgb(system.text, system.text));
                    assert_eq!(
                        paint.paper,
                        AdaptiveColor::rgb(system.surface, system.surface)
                    );
                }
            }
        }
    }

    #[test]
    fn first_frame_and_unsupported_backdrop_keep_the_normal_workbench_edges() {
        let normal = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: None,
            ..Default::default()
        };
        let live = normal.palette(PaletteId::default());
        let opaque = SystemVisuals {
            mica_applied: false,
            ..normal
        }
        .palette(PaletteId::default());
        let unknown = SystemVisuals::default().palette(PaletteId::default());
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
        for id in PaletteId::ALL {
            for transparency in [None, Some(true)] {
                let plain = SystemVisuals {
                    transparency,
                    ..Default::default()
                }
                .palette(id);
                assert_eq!(plain.number("workbench-border"), Some(1.0));
                assert_eq!(plain.color("glass-solid"), plain.color("paper"));
                assert_eq!(
                    plain.color("chrome-edge"),
                    Some(palette_sample(id, "seam-strong"))
                );
                assert_eq!(plain.color("shell-edge"), plain.color("chrome-edge"));
            }
        }
    }

    #[test]
    fn windows_fallback_preserves_opaque_paper_and_system_focus_colors() {
        let mica = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: None,
            ..Default::default()
        }
        .palette(PaletteId::default());
        let solid = SystemVisuals {
            transparency: Some(false),
            mica_applied: true,
            high_contrast: None,
            ..Default::default()
        }
        .palette(PaletteId::default());
        let system = SystemColors {
            surface: 0x120043,
            text: 0xf7fff0,
            highlight: 0xffff10,
            highlight_text: 0x08051a,
            button_face: 0x241536,
            button_text: 0xfff8f0,
            disabled_text: 0x887791,
        };
        let high_contrast = SystemVisuals {
            transparency: Some(true),
            mica_applied: true,
            high_contrast: Some(system),
            ..Default::default()
        };
        let contrast = high_contrast.palette(PaletteId::default());
        for id in PaletteId::ALL {
            let accessible = high_contrast.palette(id);
            for name in [
                "ring",
                "iris",
                "ribbon-start",
                "ribbon-middle",
                "ribbon-end",
            ] {
                assert_eq!(accessible.color(name), Some(rgb(system.highlight).into()));
            }
            for name in [
                "syn-h1",
                "syn-h2",
                "syn-h3",
                "syn-h4",
                "syn-h5",
                "syn-h6",
                "rich-selected-h1",
                "rich-selected-h6",
                "outline-h1",
                "outline-h2",
                "outline-h3",
                "outline-h4",
                "outline-h5",
                "outline-h6",
                "syn-type",
                "syn-del",
                "stroke-control",
                "divider-hairline",
            ] {
                assert_eq!(accessible.color(name), Some(rgb(system.text).into()));
            }
            assert_eq!(
                accessible.color("surface-recessed"),
                Some(rgb(system.surface).into())
            );
            let solid = SystemVisuals {
                transparency: Some(false),
                high_contrast: None,
                ..high_contrast
            }
            .palette(id);
            assert_eq!(solid.color("paper"), Some(palette_sample(id, "paper")));
            assert_eq!(solid.color("stroke-control"), solid.color("ink-2"));
            assert_eq!(solid.number("shell-border"), Some(1.5));
        }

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
