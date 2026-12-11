//! The pinned Origami caption art, prepared off the native drawing thread.

use super::{Motion, Strip, motion};
use nsh_core::Color;
use nsh_platform_windows::{
    CaptionArtwork, CaptionButton, CaptionMotion, CaptionProvider, CaptionRequest,
};
use std::{collections::HashMap, fmt::Write, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CaptionPalette {
    pub(crate) ink: Color,
    pub(crate) muted: Color,
    pub(crate) hover_bg: Color,
    pub(crate) pressed_bg: Color,
    pub(crate) danger: Color,
    pub(crate) iris: Color,
    pub(crate) iris_soft: Color,
    pub(crate) selected_ink: Color,
    pub(crate) selected_bg: Color,
    pub(crate) disabled_ink: Color,
    pub(crate) high_contrast: bool,
}

type Pixels = Arc<[u8]>;

struct Frame {
    normal: Pixels,
    hovered: Pixels,
}

impl Frame {
    fn pick(&self, hovered: bool) -> &Pixels {
        if hovered { &self.hovered } else { &self.normal }
    }
}

struct Track {
    duration_ms: u32,
    frames: Vec<Frame>,
}

impl Track {
    fn at(&self, elapsed_ms: u32) -> Option<&Frame> {
        if elapsed_ms >= self.duration_ms {
            return None;
        }
        let index = elapsed_ms as usize * (self.frames.len() - 1) / self.duration_ms as usize;
        self.frames.get(index)
    }
}

struct Pose {
    rest: Frame,
    muted: Pixels,
    disabled: Pixels,
    hover: Option<Track>,
    change: Option<Track>,
}

struct Rasterizer {
    side: u32,
    palette: CaptionPalette,
    cache: HashMap<String, Pixels>,
}

impl Rasterizer {
    fn frame(&mut self, svg: &str, close: bool) -> Option<Frame> {
        let p = self.palette;
        let normal = self.paint(svg, p.ink)?;
        let hover_ink = if p.high_contrast {
            p.selected_ink
        } else if close {
            p.danger
        } else {
            p.ink
        };
        let hovered = if hover_ink == p.ink {
            normal.clone()
        } else {
            self.paint(svg, hover_ink)?
        };
        Some(Frame { normal, hovered })
    }

    fn paint(&mut self, svg: &str, ink: Color) -> Option<Pixels> {
        let mut markup = String::with_capacity(svg.len());
        let p = self.palette;
        // Replace only complete quoted color values. The black and white
        // luminance mask in the maximize/restore artwork must stay intact.
        for (i, token) in svg.split('"').enumerate() {
            if i != 0 {
                markup.push('"');
            }
            let color = match token {
                "currentColor" => Some(ink),
                "#010203" => Some(if p.high_contrast { ink } else { p.iris }),
                "#010204" => Some(if p.high_contrast { ink } else { p.iris_soft }),
                "#010206" => Some(if p.high_contrast { ink } else { p.danger }),
                // A new catalog placeholder needs a design token before it
                // can be handed to the native window as a display color.
                _ if token.contains("#0102") => return None,
                _ => None,
            };
            if let Some(color) = color {
                write!(markup, "#{:08x}", color.0).ok()?;
            } else {
                markup.push_str(token);
            }
        }
        if let Some(pixels) = self.cache.get(&markup) {
            return Some(pixels.clone());
        }
        let raster = nsh_core::svg::rasterize(markup.as_bytes(), self.side).ok()?;
        if (raster.width, raster.height) != (self.side, self.side) {
            return None;
        }
        // NSH's raster data is already premultiplied; D2D orders R and B oppositely.
        let mut pixels = raster.pixels;
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let pixels: Pixels = pixels.into();
        self.cache.insert(markup, pixels.clone());
        Some(pixels)
    }

    fn track(&mut self, strip: Strip, close: bool) -> Option<Track> {
        let frames = strip
            .frames
            .lines()
            .map(|svg| self.frame(svg, close))
            .collect::<Option<_>>()?;
        Some(Track {
            duration_ms: strip.duration.as_millis() as u32,
            frames,
        })
    }

    fn pose(&mut self, id: &str, maximized: bool, reduced: bool) -> Option<Pose> {
        let index = motion::MOTION
            .binary_search_by_key(&id, |(name, _, _)| *name)
            .ok()?;
        let (_, outline, _) = motion::MOTION[index];
        let hover = Strip::read(outline, Motion::hover(maximized))?;
        let change = Strip::read(outline, Motion::toggle(maximized));
        let rest = change.unwrap_or(hover).settled();
        let close = id == "window-close";
        Some(Pose {
            rest: self.frame(rest, close)?,
            muted: self.paint(rest, self.palette.muted)?,
            disabled: self.paint(rest, self.palette.disabled_ink)?,
            hover: if reduced {
                None
            } else {
                Some(self.track(hover, close)?)
            },
            change: match change {
                Some(strip) if !reduced => Some(self.track(strip, close)?),
                _ => None,
            },
        })
    }
}

fn tint(color: Color, alpha: u8) -> Color {
    let [r, g, b, a] = color.0.to_be_bytes();
    Color::rgba(
        r,
        g,
        b,
        ((u16::from(a) * u16::from(alpha) + 127) / 255) as u8,
    )
}

/// Builds all resources for one DPI and theme. The provider handed to the
/// window only indexes prepared frames and retains their shared pixel buffer.
pub(crate) fn prepare(
    pixels: u32,
    palette: CaptionPalette,
    reduced: bool,
) -> Option<CaptionProvider> {
    if !(1..=144).contains(&pixels) {
        return None;
    }
    let mut rasterizer = Rasterizer {
        side: pixels,
        palette,
        cache: HashMap::new(),
    };
    let minimize = rasterizer.pose("window-minimize", false, reduced)?;
    let maximize = rasterizer.pose("window-maximize", false, reduced)?;
    let restore = rasterizer.pose("window-maximize", true, reduced)?;
    let close = rasterizer.pose("window-close", false, reduced)?;
    Some(Arc::new(move |request: CaptionRequest| {
        if request.pixels != pixels {
            return None;
        }
        let pose = match request.button {
            CaptionButton::Minimize => &minimize,
            CaptionButton::Maximize if request.maximized => &restore,
            CaptionButton::Maximize => &maximize,
            CaptionButton::Close => &close,
        };
        let hot = request.hovered && request.enabled;
        let danger = matches!(request.button, CaptionButton::Close);
        let background = if !hot {
            None
        } else if palette.high_contrast {
            Some(palette.selected_bg)
        } else if danger {
            Some(tint(palette.danger, if request.pressed { 54 } else { 30 }))
        } else {
            Some(if request.pressed {
                palette.pressed_bg
            } else {
                palette.hover_bg
            })
        };
        let track = match request.motion {
            CaptionMotion::Hover if hot => pose.hover.as_ref(),
            CaptionMotion::Activate if request.maximized => pose.change.as_ref(),
            CaptionMotion::Deactivate if !request.maximized => pose.change.as_ref(),
            _ => None,
        };
        let moving = track.and_then(|t| t.at(request.elapsed_ms));
        let (bgra, animate) = if !request.enabled {
            (&pose.disabled, false)
        } else if request.inactive && !hot {
            (&pose.muted, false)
        } else if let Some(frame) = moving {
            (frame.pick(hot), true)
        } else {
            (pose.rest.pick(hot), false)
        };
        Some(CaptionArtwork {
            bgra: bgra.clone(),
            background,
            opacity: 1.0,
            animate,
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> CaptionPalette {
        CaptionPalette {
            ink: Color(0x2864dcff),
            muted: Color(0x526077ff),
            hover_bg: Color(0x26344433),
            pressed_bg: Color(0x26344455),
            danger: Color(0xb8223aff),
            iris: Color(0x8c62bcff),
            iris_soft: Color(0xeadbffff),
            selected_ink: Color(0xffe92aff),
            selected_bg: Color(0x270f90ff),
            disabled_ink: Color(0xb8a5a3ff),
            high_contrast: false,
        }
    }

    fn request(button: CaptionButton, pixels: u32) -> CaptionRequest {
        CaptionRequest {
            button,
            pixels,
            maximized: false,
            motion: CaptionMotion::Rest,
            elapsed_ms: 0,
            hovered: false,
            pressed: false,
            enabled: true,
            inactive: false,
        }
    }

    // All nontransparent premultiplied pixels must have the requested sRGB
    // hue. Antialiased edge channels can differ by a rounding unit.
    fn assert_monochrome(art: &CaptionArtwork, color: Color) {
        let [r, g, b, _] = color.0.to_be_bytes();
        let mut count = 0;
        for px in art.bgra.chunks_exact(4).filter(|p| p[3] > 0) {
            count += 1;
            for (out, channel) in px[..3].iter().zip([b, g, r]) {
                let premul = (u16::from(channel) * u16::from(px[3]) + 127) / 255;
                assert!(u16::from(*out).abs_diff(premul) <= 1, "{px:?} {color:?}");
            }
        }
        assert!(count > 0);
    }

    /// Recognize the pictured window from its visible SVG shapes. The cutout
    /// in <defs> is a rectangle in both pictures, not a visible back window.
    fn pictures_two_windows(svg: &str) -> bool {
        let document = roxmltree::Document::parse(svg).unwrap();
        let visible = document
            .descendants()
            .filter(|n| n.is_element() && !n.ancestors().any(|p| p.has_tag_name("defs")));
        let mut rectangles = 0;
        let mut corner = false;
        let mut title_line = false;
        let mut masked_back = false;
        for shape in visible.filter(|n| n.attribute("stroke") == Some("currentColor")) {
            if shape.has_tag_name("rect") {
                rectangles += 1;
                masked_back |= shape.attribute("x") == Some("8.0")
                    && shape.attribute("y") == Some("4.2")
                    && shape.ancestors().any(|p| p.attribute("mask").is_some());
            }
            corner |= shape.has_tag_name("path")
                && shape.attribute("d") == Some("M 13.6 7.8 H 16.2 V 10.4");
            title_line |= shape.has_tag_name("line")
                && shape.attribute("x1") == Some("7.0")
                && shape.attribute("x2") == Some("13.2")
                && shape.attribute("y1") == Some("10.8")
                && shape.attribute("y2") == Some("10.8");
        }
        match (rectangles, corner, title_line, masked_back) {
            (1, true, false, false) => false,
            (2, false, true, true) => true,
            other => panic!("unrecognized resting window picture: {other:?}"),
        }
    }

    #[test]
    fn maximize_caption_matches_each_pinned_frame_and_its_pictured_window_direction() {
        use sha2::{Digest, Sha256};
        const RAW: &str =
            include_str!("../../assets/origami-icons/motion/window-maximize-outline.frames");
        assert_eq!(
            format!("{:X}", Sha256::digest(RAW.as_bytes())),
            "CE209BD147CEB2AF4D902DEB8F7535476DA27E268E2DE32FAAC3A16F4D56FF3D"
        );
        for pixels in [18, 23] {
            let draw = prepare(pixels, palette(), false).unwrap();
            let mut counts = Vec::new();
            let mut samples = 0;
            for raw_track in RAW.trim_end().split("\n\n") {
                let mut raw = raw_track.lines();
                let duration: u32 = raw.next().unwrap().parse().unwrap();
                let frames: Vec<_> = raw.collect();
                let start = pictures_two_windows(frames[0]);
                let end = pictures_two_windows(frames.last().unwrap());
                let motion = match (start, end) {
                    (false, true) => CaptionMotion::Activate,
                    (true, false) => CaptionMotion::Deactivate,
                    _ => CaptionMotion::Hover,
                };
                counts.push((start, end, duration, frames.len()));
                for (i, svg) in frames.iter().enumerate() {
                    // Compare the actual BGRA bytes to a separate rendering
                    // of the catalog line. No production strip or palette
                    // helper participates in the expected frame.
                    let inked = svg.replace("currentColor", "#2864dc");
                    let raster = nsh_core::svg::rasterize(inked.as_bytes(), pixels).unwrap();
                    let expected: Vec<_> = raster
                        .pixels
                        .chunks_exact(4)
                        .flat_map(|p| [p[2], p[1], p[0], p[3]])
                        .collect();
                    let first_ms = (duration * i as u32).div_ceil(frames.len() as u32 - 1);
                    let end_ms = if i + 1 == frames.len() {
                        duration + 1
                    } else {
                        (duration * (i + 1) as u32).div_ceil(frames.len() as u32 - 1)
                    };
                    for elapsed_ms in first_ms..end_ms {
                        let actual = draw(CaptionRequest {
                            maximized: end,
                            motion,
                            elapsed_ms,
                            hovered: start == end,
                            ..request(CaptionButton::Maximize, pixels)
                        })
                        .unwrap();
                        assert!(
                            actual.bgra.as_ref() == expected.as_slice(),
                            "{pixels}px {start}->{end} frame {i} at {elapsed_ms}ms"
                        );
                        assert_eq!(actual.animate, elapsed_ms < duration);
                        samples += 1;
                    }
                    if start == end && i == 0 {
                        let steady = draw(CaptionRequest {
                            maximized: end,
                            ..request(CaptionButton::Maximize, pixels)
                        })
                        .unwrap();
                        assert!(
                            steady.bgra.as_ref() == expected.as_slice(),
                            "steady maximized={end}"
                        );
                    }
                }
            }
            assert_eq!(
                counts,
                [
                    (false, false, 480, 16),
                    (true, true, 480, 16),
                    (false, true, 440, 15),
                    (true, false, 380, 13)
                ]
            );
            assert_eq!(samples, 1784);
            eprintln!(
                "caption-direction pixels={pixels} slots=16+16+15+13 samples={samples} static=2"
            );
        }
    }

    #[test]
    fn caption_tracks_use_native_size_and_finish_on_the_right_window_art() {
        for pixels in [18, 23, 27] {
            let draw = prepare(pixels, palette(), false).unwrap();
            for (button, duration) in [
                (CaptionButton::Minimize, 620),
                (CaptionButton::Maximize, 480),
                (CaptionButton::Close, 580),
            ] {
                let hover = |ms| {
                    draw(CaptionRequest {
                        motion: CaptionMotion::Hover,
                        hovered: true,
                        elapsed_ms: ms,
                        ..request(button, pixels)
                    })
                    .unwrap()
                };
                let rest = draw(CaptionRequest {
                    hovered: true,
                    ..request(button, pixels)
                })
                .unwrap();
                assert_eq!(rest.bgra.len(), (4 * pixels * pixels) as usize);
                assert_eq!(hover(0).bgra, rest.bgra);
                // The four closing rays are shortest near the beginning.
                let moving_ms = if matches!(button, CaptionButton::Close) {
                    60
                } else {
                    duration / 2
                };
                assert_ne!(hover(moving_ms).bgra, rest.bgra);
                assert!(hover(duration - 1).animate);
                let end = hover(duration);
                assert_eq!(end.bgra, rest.bgra);
                assert!(!end.animate);
                assert!(Arc::ptr_eq(&end.bgra, &hover(duration + 200).bgra));
            }
            let posed = |maximized, motion, ms| {
                draw(CaptionRequest {
                    maximized,
                    motion,
                    elapsed_ms: ms,
                    ..request(CaptionButton::Maximize, pixels)
                })
                .unwrap()
            };
            let normal = posed(false, CaptionMotion::Rest, 0);
            let restored = posed(true, CaptionMotion::Rest, 0);
            assert_ne!(normal.bgra, restored.bgra);
            for (maximized, motion, duration) in [
                (true, CaptionMotion::Activate, 440),
                (false, CaptionMotion::Deactivate, 380),
            ] {
                let settled = posed(maximized, CaptionMotion::Rest, 0);
                assert_ne!(posed(maximized, motion, duration / 2).bgra, settled.bgra);
                assert_eq!(posed(maximized, motion, duration).bgra, settled.bgra);
                assert!(!posed(maximized, motion, duration).animate);
            }
            assert!(draw(request(CaptionButton::Minimize, pixels + 1)).is_none());
        }
    }

    #[test]
    fn caption_resolves_actual_colors_and_reduced_motion_retains_interaction_feedback() {
        for high_contrast in [false, true] {
            let p = CaptionPalette {
                high_contrast,
                ..palette()
            };
            let draw = prepare(23, p, true).unwrap();
            let close = || request(CaptionButton::Close, 23);
            assert_monochrome(&draw(close()).unwrap(), p.ink);
            assert_monochrome(
                &draw(CaptionRequest {
                    inactive: true,
                    ..close()
                })
                .unwrap(),
                p.muted,
            );
            let disabled = draw(CaptionRequest {
                enabled: false,
                hovered: true,
                ..close()
            })
            .unwrap();
            assert_monochrome(&disabled, p.disabled_ink);
            assert_eq!(disabled.background, None);
            let hovered = draw(CaptionRequest {
                hovered: true,
                motion: CaptionMotion::Hover,
                elapsed_ms: 290,
                ..close()
            })
            .unwrap();
            let pressed = draw(CaptionRequest {
                hovered: true,
                pressed: true,
                ..close()
            })
            .unwrap();
            assert!(!hovered.animate);
            assert_eq!(hovered.bgra, pressed.bgra);
            assert_monochrome(
                &hovered,
                if high_contrast {
                    p.selected_ink
                } else {
                    p.danger
                },
            );
            if high_contrast {
                assert_eq!(hovered.background, Some(p.selected_bg));
                let animated = prepare(23, p, false).unwrap();
                let moving = animated(CaptionRequest {
                    hovered: true,
                    motion: CaptionMotion::Hover,
                    elapsed_ms: 290,
                    ..close()
                })
                .unwrap();
                assert_monochrome(&moving, p.selected_ink);
                // The final pulse has a catalog Iris token in the ordinary
                // theme; in contrast mode each of the rays uses HighlightText.
                assert_monochrome(
                    &animated(CaptionRequest {
                        hovered: true,
                        motion: CaptionMotion::Hover,
                        elapsed_ms: 562,
                        ..close()
                    })
                    .unwrap(),
                    p.selected_ink,
                );
            } else {
                assert_ne!(hovered.background, None);
                assert_ne!(hovered.background, pressed.background);
            }
            let max = || request(CaptionButton::Maximize, 23);
            let changed = draw(CaptionRequest {
                maximized: true,
                motion: CaptionMotion::Activate,
                ..max()
            })
            .unwrap();
            assert!(!changed.animate);
            assert_eq!(
                changed.bgra,
                draw(CaptionRequest {
                    maximized: true,
                    ..max()
                })
                .unwrap()
                .bgra
            );
            assert_ne!(changed.bgra, draw(max()).unwrap().bgra);
        }
    }

    #[test]
    fn caption_refuses_unknown_color_placeholders() {
        let mut rasterizer = Rasterizer {
            side: 18,
            palette: palette(),
            cache: HashMap::new(),
        };
        assert!(
            rasterizer
                .paint(
                    r##"<svg width="24" height="24"><path stroke="#0102fe"/></svg>"##,
                    palette().ink
                )
                .is_none()
        );
        assert!(rasterizer.cache.is_empty());
    }

    #[test]
    fn caption_exports_selected_bgra_only_to_an_explicit_new_directory() {
        use CaptionButton::{Close, Maximize, Minimize};
        use CaptionMotion::{Activate, Deactivate, Hover, Rest};
        use serde_json::json;
        use sha2::{Digest, Sha256};
        use std::{fs, io::Write, path::PathBuf};

        let Some(directory) = std::env::var_os("TEXZI_CAPTION_TEST_FRAMES") else {
            return;
        };
        let directory = PathBuf::from(directory);
        assert!(directory.is_absolute() && directory.is_dir());
        assert!(
            fs::read_dir(&directory).unwrap().next().is_none(),
            "use an empty private directory"
        );
        let save = |name: &str, data: &[u8]| {
            fs::File::create_new(directory.join(name))
                .unwrap()
                .write_all(data)
                .unwrap();
        };
        let mut rows = Vec::new();
        for (appearance, reduced) in [
            ("soft-ribbon-light", false),
            ("soft-ribbon-dark", false),
            ("soft-ribbon-light-reduced", true),
            ("synthetic-high-contrast", false),
        ] {
            let token = |name| -> Color {
                let c = crate::origami::sample_color(name);
                if appearance == "soft-ribbon-dark" {
                    c.dark.into()
                } else {
                    c.light.into()
                }
            };
            let p = if appearance == "synthetic-high-contrast" {
                CaptionPalette {
                    high_contrast: true,
                    ..palette()
                }
            } else {
                CaptionPalette {
                    ink: token("ink-1"),
                    muted: token("muted-readable"),
                    hover_bg: token("pill-hover"),
                    pressed_bg: token("pill-active"),
                    danger: token("error-fg"),
                    iris: token("iris"),
                    iris_soft: token("iris-soft"),
                    selected_ink: token("selected-text"),
                    selected_bg: token("selected-bg"),
                    disabled_ink: token("control-disabled"),
                    high_contrast: false,
                }
            };
            for pixels in [18, 23] {
                let draw = prepare(pixels, p, reduced).unwrap();
                for (name, button, maximized, motion, ms, hovered) in [
                    ("min-rest", Minimize, false, Rest, 0, false),
                    ("min-mid", Minimize, false, Hover, 310, true),
                    ("max-rest", Maximize, false, Rest, 0, false),
                    ("max-hover-mid", Maximize, false, Hover, 240, true),
                    ("max-enter-mid", Maximize, true, Activate, 220, false),
                    ("restore-rest", Maximize, true, Rest, 0, false),
                    ("restore-hover-mid", Maximize, true, Hover, 240, true),
                    ("max-exit-mid", Maximize, false, Deactivate, 190, false),
                    ("close-rest", Close, false, Rest, 0, false),
                    ("close-rays", Close, false, Hover, 60, true),
                    ("close-mid", Close, false, Hover, 290, true),
                ] {
                    let art = draw(CaptionRequest {
                        maximized,
                        motion,
                        elapsed_ms: ms,
                        hovered,
                        ..request(button, pixels)
                    })
                    .unwrap();
                    let path = format!("{appearance}-{pixels}px-{name}.bgra");
                    save(&path, &art.bgra);
                    rows.push(json!({"file":path,"pixels":pixels,"appearance":appearance,"button":format!("{button:?}"),
                        "motion":format!("{motion:?}"),"maximized":maximized,"elapsedMs":ms,"hovered":hovered,
                        "reduced":reduced,"animate":art.animate,"backgroundRgba":art.background.map(|c| c.0),
                        "opacity":art.opacity,"sha256":format!("{:X}", Sha256::digest(&art.bgra))}));
                }
            }
        }
        save(
            "frames.json",
            &serde_json::to_vec_pretty(&json!({
            "format":"premultiplied BGRA8, top down, square, stride = 4 * pixels",
            "enabled":true,"pressed":false,"inactive":false,"frames":rows}))
            .unwrap(),
        );
    }
}
