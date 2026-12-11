use super::super::{CaptionSlot, draw_caption_button};
use super::*;
use crate::render::Pixels;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::Graphics::Direct2D::{Common::D2D_RECT_U, D2D1_DEVICE_CONTEXT_OPTIONS_NONE};

fn request(button: CaptionButton, scale: f32) -> CaptionRequest {
    CaptionRequest {
        button,
        maximized: false,
        motion: CaptionMotion::Rest,
        elapsed_ms: 0,
        hovered: false,
        pressed: false,
        enabled: true,
        inactive: false,
        pixels: (18. * scale).round() as u32,
    }
}

#[test]
fn clock_starts_only_on_edges_and_tracks_external_restore() {
    let state = CaptionState::new(Some(Arc::new(|_| None)), None);
    let sample = |zoom, hover, down, t| {
        state.sample(
            CaptionRequest {
                maximized: zoom,
                hovered: hover,
                pressed: down,
                ..request(CaptionButton::Maximize, 1.)
            },
            t,
        )
    };
    assert_eq!(sample(true, false, false, 0.).motion, CaptionMotion::Rest);
    let first_hover = sample(true, true, false, 1.);
    assert_eq!(first_hover.motion, CaptionMotion::Hover);
    assert!(first_hover.maximized);
    assert_eq!(first_hover.elapsed_ms, 0);
    let hold = sample(true, true, true, 1.25);
    assert!(hold.pressed);
    assert_eq!(hold.elapsed_ms, 250);
    assert_eq!(sample(true, false, false, 1.5).motion, CaptionMotion::Rest);
    let restore = sample(false, false, false, 2.);
    assert_eq!(restore.motion, CaptionMotion::Deactivate);
    assert_eq!(restore.elapsed_ms, 0);
    let interrupt = sample(true, false, false, 2.125);
    assert_eq!(interrupt.motion, CaptionMotion::Activate);
    assert_eq!(interrupt.elapsed_ms, 0);
    assert_eq!(sample(true, false, false, 2.25).elapsed_ms, 125);
    assert_eq!(
        state.sample(request(CaptionButton::Close, 1.), 2.25).motion,
        CaptionMotion::Rest
    );
}

// The context only draws into test-owned bitmaps. Drop the thread's graphics
// resources before its TLS is torn down, as in the text raster tests.
struct DeviceGuard;
impl Drop for DeviceGuard {
    fn drop(&mut self) {
        crate::gfx::lost();
    }
}

fn context() -> ID2D1DeviceContext {
    // SAFETY: fresh context on this thread's D2D device.
    unsafe {
        crate::gfx::get()
            .expect("D2D device")
            .device
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
            .unwrap()
    }
}

fn draw(
    dc: &ID2D1DeviceContext,
    state: Option<&CaptionState>,
    request: CaptionRequest,
    scale: f32,
) -> (bool, Pixels) {
    // Include two white guard DIPs after the 46-DIP button.
    let size = ((48. * scale) as u32, (32. * scale) as u32);
    let bmp = crate::render::target_bitmap(dc, size, scale).unwrap();
    let slot = CaptionSlot {
        x: 0.,
        height: 32.,
        scale,
        dark: false,
    };
    // SAFETY: balanced draw into the owned target, detached before readback.
    let animate = unsafe {
        dc.SetDpi(96. * scale, 96. * scale);
        dc.SetTarget(&bmp);
        dc.BeginDraw();
        dc.Clear(Some(&color_f(Color(0xffff_ffff))));
        let animate = draw_caption_button(dc, state, request, slot);
        dc.EndDraw(None, None).unwrap();
        dc.SetTarget(None);
        animate
    };
    let pixels = crate::render::read_back(
        dc,
        &bmp,
        D2D_RECT_U {
            left: 0,
            top: 0,
            right: size.0,
            bottom: size.1,
        },
    )
    .unwrap();
    (animate, pixels)
}

fn pixel(image: &Pixels, x: u32, y: u32) -> &[u8] {
    let i = ((y * image.width + x) * 4) as usize;
    &image.data[i..i + 4]
}

#[test]
fn offscreen_provider_paints_the_centered_bitmap_only_after_validating_it() {
    let _device = DeviceGuard;
    let dc = context();
    for scale in [1., 1.25, 1.5] {
        let request = CaptionRequest {
            hovered: true,
            ..request(CaptionButton::Close, scale)
        };
        let (animated, native) = draw(&dc, None, request, scale);
        assert!(!animated);
        // The real old path paints the native red close background and its glyph.
        assert_eq!(pixel(&native, 2, 2), &[0x1c, 0x2b, 0xc4, 0xff]);
        assert!(
            native
                .data
                .chunks_exact(4)
                .any(|p| p != [0x1c, 0x2b, 0xc4, 0xff] && p != [255; 4])
        );
        let invalid = Arc::new(AtomicBool::new(false));
        let flag = invalid.clone();
        let bgra: Arc<[u8]> = [0xc7, 0x24, 0x93, 0xff]
            .repeat(request.pixels.pow(2) as usize)
            .into();
        let state = CaptionState::new(
            Some(Arc::new(move |_| {
                Some(CaptionArtwork {
                    bgra: if flag.load(Ordering::Relaxed) {
                        Arc::from([0u8; 4])
                    } else {
                        bgra.clone()
                    },
                    background: Some(Color::rgba(0x32, 0x72, 0x4a, 0xff)),
                    opacity: 1.,
                    animate: false,
                })
            })),
            None,
        );
        let (animated, image) = draw(&dc, Some(&state), request, scale);
        assert!(!animated);
        let point = |x: f32, y: f32| pixel(&image, (x * scale) as u32, (y * scale) as u32);
        for (x, y) in [(15., 16.), (31., 16.), (23., 8.), (23., 24.)] {
            assert_eq!(point(x, y), &[0xc7, 0x24, 0x93, 0xff]);
        }
        for (x, y) in [(13., 16.), (33., 16.), (23., 6.), (23., 26.)] {
            assert_eq!(point(x, y), &[0x4a, 0x72, 0x32, 0xff]);
        }
        assert_eq!(point(47., 16.), &[255; 4]);
        let slot = request.button as usize;
        let first = state.bitmaps.borrow()[slot]
            .as_ref()
            .unwrap()
            .bitmap
            .clone();
        draw(&dc, Some(&state), request, scale);
        assert_eq!(
            &first,
            &state.bitmaps.borrow()[slot].as_ref().unwrap().bitmap
        );
        invalid.store(true, Ordering::Relaxed);
        let (animated, fallback) = draw(&dc, Some(&state), request, scale);
        assert!(!animated);
        assert!(
            native.data == fallback.data,
            "invalid BGRA must use the entire original system button"
        );
        let declined = CaptionState::new(Some(Arc::new(|_| None)), None);
        assert!(native.data == draw(&dc, Some(&declined), request, scale).1.data);
    }
}

#[test]
fn hover_waits_for_active_maximize_art_but_a_new_zoom_edge_interrupts_it() {
    let _device = DeviceGuard;
    let dc = context();
    let pixels: Arc<[u8]> = [0x20, 0x50, 0x90, 0xff].repeat(18 * 18).into();
    let state = CaptionState::new(
        Some(Arc::new(move |req| {
            Some(CaptionArtwork {
                bgra: pixels.clone(),
                background: None,
                opacity: 1.,
                animate: matches!(
                    req.motion,
                    CaptionMotion::Activate | CaptionMotion::Deactivate
                ) && req.elapsed_ms < 400,
            })
        })),
        None,
    );
    let frame = |maximized, hovered, time| {
        let req = state.sample(
            CaptionRequest {
                maximized,
                hovered,
                ..request(CaptionButton::Maximize, 1.)
            },
            time,
        );
        let animated = draw(&dc, Some(&state), req, 1.).0;
        (req.motion, req.elapsed_ms, animated)
    };
    assert_eq!(frame(false, false, 0.), (CaptionMotion::Rest, 0, false));
    assert_eq!(frame(true, false, 1.), (CaptionMotion::Activate, 0, true));
    assert_eq!(
        frame(true, true, 1.125),
        (CaptionMotion::Activate, 125, true)
    );
    assert_eq!(
        frame(false, true, 1.25),
        (CaptionMotion::Deactivate, 0, true)
    );
    assert_eq!(
        frame(false, false, 1.5),
        (CaptionMotion::Deactivate, 250, true)
    );
    assert_eq!(
        frame(false, false, 1.75),
        (CaptionMotion::Deactivate, 500, false)
    );
    assert_eq!(frame(false, true, 1.875), (CaptionMotion::Hover, 0, false));
}

#[test]
fn high_contrast_owner_uses_selected_and_disabled_ink_even_without_a_bitmap() {
    let _device = DeviceGuard;
    let dc = context();
    let colors = CaptionContrast {
        foreground: Color::rgba(0, 0, 255, 255),
        selected_foreground: Color::rgba(0, 255, 0, 255),
        selected_background: Color::rgba(255, 0, 255, 255),
        disabled_foreground: Color::rgba(255, 0, 0, 255),
    };
    let unprepared = CaptionState::new(None, Some(colors));
    let invalid = CaptionState::new(
        Some(Arc::new(|_| {
            Some(CaptionArtwork {
                bgra: Arc::from([0u8; 4]),
                opacity: 1.,
                animate: true,
                background: Some(Color(0xffff_ffff)),
            })
        })),
        Some(colors),
    );
    for (enabled, hovered) in [(true, false), (true, true), (false, false)] {
        let req = CaptionRequest {
            enabled,
            hovered,
            ..request(CaptionButton::Close, 1.)
        };
        let (animated, plain) = draw(&dc, Some(&unprepared), req, 1.);
        assert!(!animated);
        let (animated, rejected) = draw(&dc, Some(&invalid), req, 1.);
        assert!(!animated);
        assert!(plain.data == rejected.data);
        assert!(plain.data != draw(&dc, None, req, 1.).1.data);
        let bg = if hovered {
            [255, 0, 255, 255]
        } else {
            [255; 4]
        };
        assert_eq!(pixel(&plain, 1, 1), &bg);
        // Sample the actual native glyph's ink even when font antialiasing
        // only partly covers a pixel.
        let colored = (6..26).any(|y| {
            (13..33).any(|x| {
                let p = pixel(&plain, x, y);
                if hovered {
                    p[1] > 0
                } else if enabled {
                    p[0] > p[2]
                } else {
                    p[2] > p[0]
                }
            })
        });
        assert!(
            colored,
            "missing glyph ink for enabled={enabled}, hovered={hovered}"
        );
    }
}

/// Exchange raw BGRA with the application artwork test. This is supplemental
/// to the self-contained native/fallback/clock checks above.
#[test]
fn app_frames_composite_in_the_native_caption_slot() {
    let Some(input) = std::env::var_os("TEXZI_CAPTION_D2D_INPUT") else {
        return;
    };
    let input = PathBuf::from(input);
    let out =
        PathBuf::from(std::env::var_os("TEXZI_CAPTION_D2D_OUTPUT").expect("new output directory"));
    assert!(input.is_absolute() && out.is_absolute());
    std::fs::create_dir(&out).unwrap();
    let _device = DeviceGuard;
    let dc = context();
    for (scale, label, button, motion) in [
        (1., "min-rest", CaptionButton::Minimize, CaptionMotion::Rest),
        (
            1.25,
            "max-enter-mid",
            CaptionButton::Maximize,
            CaptionMotion::Activate,
        ),
    ] {
        let req = CaptionRequest {
            maximized: motion == CaptionMotion::Activate,
            motion,
            ..request(button, scale)
        };
        let name = format!("soft-ribbon-light-{}px-{label}", req.pixels);
        let data: Arc<[u8]> = std::fs::read(input.join(format!("{name}.bgra")))
            .unwrap()
            .into();
        assert_eq!(data.len(), (req.pixels.pow(2) * 4) as usize);
        let image = data.clone();
        let state = CaptionState::new(
            Some(Arc::new(move |_| {
                Some(CaptionArtwork {
                    bgra: image.clone(),
                    background: None,
                    opacity: 1.,
                    animate: false,
                })
            })),
            None,
        );
        let (_, native) = draw(&dc, None, req, scale);
        let (_, drawn) = draw(&dc, Some(&state), req, scale);
        assert!(drawn.data != native.data);
        let mut ink = 0;
        for y in 0..drawn.height {
            for x in 0..drawn.width {
                let p = pixel(&drawn, x, y);
                let (dx, dy) = (
                    (x as f32 + 0.5) / scale - 14.,
                    (y as f32 + 0.5) / scale - 7.,
                );
                if !(0. ..18.).contains(&dx) || !(0. ..18.).contains(&dy) {
                    assert_eq!(p, &[255; 4], "ink outside button artwork at ({x},{y})");
                    continue;
                }
                if p != [255; 4] {
                    ink += 1;
                }
                // At 96 DPI the native and asset pixel centers coincide, and
                // premultiplied source-over-white is an exact channel sum.
                if req.pixels == 18 {
                    let i = (((y - 7) * 18 + (x - 14)) * 4) as usize;
                    let expected = |c: usize| data[i + c].saturating_add(255 - data[i + 3]);
                    for j in 0..3 {
                        assert!(p[j].abs_diff(expected(j)) <= 1, "color at ({x},{y})");
                    }
                }
            }
        }
        assert!(ink >= 4, "actual composited mark");
        std::fs::write(
            out.join(format!(
                "{name}-native-{}x{}.bgra",
                native.width, native.height
            )),
            native.data,
        )
        .unwrap();
        std::fs::write(
            out.join(format!(
                "{name}-custom-{}x{}.bgra",
                drawn.width, drawn.height
            )),
            drawn.data,
        )
        .unwrap();
    }
}
