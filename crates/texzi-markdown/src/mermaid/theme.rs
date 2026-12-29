//! Values from the v0.7.5 diagram role sheet. The theme is part of both the
//! asynchronous request identity and the per-editor preview cache key.
use limu::scene::style::{Color, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiagramTheme(Mode);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Palette(usize),
    System {
        canvas: u32,
        text: u32,
        highlight: u32,
    },
}

impl From<bool> for DiagramTheme {
    fn from(dark: bool) -> Self {
        Self::palette("soft-ribbon", dark)
    }
}

impl DiagramTheme {
    pub fn palette(id: &str, dark: bool) -> Self {
        let index = match id {
            "indigo-sea" => 2,
            "autumn-glow" => 4,
            "burgundy-amber" => 6,
            "mist-white" => 8,
            _ => 0,
        };
        Self(Mode::Palette(index + usize::from(dark)))
    }

    /// Opaque Windows forced colors in 0xRRGGBB order.
    pub fn high_contrast(canvas: u32, window_text: u32, highlight: u32) -> Self {
        Self(Mode::System {
            canvas,
            text: window_text,
            highlight,
        })
    }

    pub(super) fn forced(self) -> bool {
        matches!(self.0, Mode::System { .. })
    }

    pub(super) fn colors(self) -> Theme {
        let (index, system) = match self.0 {
            Mode::Palette(i) => (i, None),
            Mode::System {
                canvas,
                text,
                highlight,
            } => {
                let bg = rgb(canvas);
                (
                    10 + usize::from(luminance(bg) < 0.5),
                    Some((bg, rgb(text), rgb(highlight))),
                )
            }
        };
        let [
            bg,
            surface,
            surface_alt,
            border,
            line,
            fg,
            muted,
            accent,
            critical,
        ] = TONES[index].map(rgb);
        let mut th = Theme {
            bg,
            surface,
            surface_alt,
            border,
            line,
            fg,
            muted,
            accent,
            critical,
            series: SERIES[if index < 10 { index % 2 } else { index - 8 }].map(rgb),
            radius: 8.,
            stroke_width: 1.5,
        };
        if let Some((paper, ink, selection)) = system {
            let text = readable(ink, paper);
            let accent = if contrast(selection, paper) >= 4.5 {
                selection
            } else {
                text
            };
            if paper != bg || text != fg {
                th.surface_alt = paper;
                th.muted = text;
                th.critical = text;
                th.series = [text, accent, text, accent, text, accent, text, accent];
            }
            th.bg = paper;
            th.surface = paper;
            th.fg = text;
            th.line = text;
            th.border = text;
            th.accent = accent;
        }
        th
    }
}

fn rgb(n: u32) -> Color {
    Color::rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

fn luminance(c: Color) -> f64 {
    fn channel(x: u8) -> f64 {
        let s = f64::from(x) / 255.;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

pub(super) fn contrast(a: Color, b: Color) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

pub(super) fn readable(ink: Color, paper: Color) -> Color {
    if contrast(ink, paper) >= 4.5 {
        return ink;
    }
    let black = rgb(0x181B25);
    if contrast(black, paper) >= 4.5 {
        black
    } else if contrast(rgb(0xffffff), paper) >= 4.5 {
        rgb(0xffffff)
    } else {
        rgb(0)
    }
}

// bg, surface, surface-alt, border, line, fg, muted, accent, critical.
// Each palette has light and dark entries, followed by HC White and HC Black.
#[rustfmt::skip]
const TONES: [[u32;9];12] = [
    [0xFCFCFE, 0xF6F7FB, 0xEEF0F7, 0x757E94, 0x454D61, 0x181B25, 0x545D71, 0x5B50E6, 0xA32C3A], // soft-ribbon light
    [0x151923, 0x1B202D, 0x212737, 0x7E889F, 0xB2BCD0, 0xE9EDF6, 0xA4AEBF, 0x9B92FF, 0xFF9CA6], // soft-ribbon dark
    [0xF9FBFE, 0xEFF4FB, 0xE5EDF8, 0x657794, 0x364663, 0x101B30, 0x465775, 0x2552B8, 0xA82A3E], // indigo-sea light
    [0x0E1524, 0x141E33, 0x1B2842, 0x758DB2, 0xABC0DE, 0xE6EFFB, 0x9AB0CE, 0x74A9FF, 0xFF99A8], // indigo-sea dark
    [0xFCFBF7, 0xF4F2EA, 0xECEAE0, 0x727D70, 0x455043, 0x20261F, 0x505B4E, 0x356B52, 0xA6333A], // autumn-glow light
    [0x151815, 0x1C201B, 0x242A23, 0x848F80, 0xB6C0B0, 0xECECE4, 0xACB4A6, 0x8CC9AC, 0xF59CA0], // autumn-glow dark
    [0xFDFBFA, 0xF8F2F0, 0xF1E7E4, 0x866D75, 0x563D45, 0x26171C, 0x604850, 0x8F1D48, 0xA82234], // burgundy-amber light
    [0x181216, 0x21181E, 0x2B1F27, 0x9A828C, 0xCBB6C0, 0xF4EAEF, 0xBCA6B0, 0xEC7D9E, 0xFF929E], // burgundy-amber dark
    [0xFFFFFF, 0xF5F6F8, 0xECEFF3, 0x727A88, 0x424A58, 0x1D222B, 0x525B6A, 0x394B61, 0xA1343F], // mist-white light
    [0x14161A, 0x1B1E24, 0x23272F, 0x828B99, 0xB4BCC8, 0xECEFF4, 0xA6AEB9, 0xB8CBE0, 0xF29EA6], // mist-white dark
    [0xFFFFFF, 0xFFFFFF, 0xF2F2F2, 0x000000, 0x000000, 0x000000, 0x262626, 0x00009F, 0x8B0000], // high-contrast-light hc
    [0x000000, 0x000000, 0x121212, 0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xD9D9D9, 0x1AEBFF, 0xFFEB3B], // high-contrast-dark hc
];

#[rustfmt::skip]
const SERIES: [[u32;8];4] = [
    [0x4F46D8, 0x0F766E, 0xB45309, 0xB42341, 0x1D5BB8, 0x7C3AED, 0x3F6E24, 0x475569], // light
    [0x9B92FF, 0x5AD8B4, 0xF6B26B, 0xFF8FA3, 0x74B2FF, 0xD19EFF, 0xA7D877, 0xB4C0D3], // dark
    [0x00009F, 0x005A32, 0x7A3000, 0x8B0000, 0x003C8F, 0x4A0072, 0x2E4C00, 0x333333], // hcLight
    [0x1AEBFF, 0x3FF23F, 0xFFEB3B, 0xFF80C0, 0x80D8FF, 0xE09EFF, 0xB9F6CA, 0xE0E0E0], // hcDark
];
