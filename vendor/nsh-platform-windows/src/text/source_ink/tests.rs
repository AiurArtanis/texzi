use super::*;

// The app owns these caches for the lifetime of its UI thread. A Rust test
// thread has no message loop and must release GPU resources before Windows
// begins thread-local destruction under its loader lock.
struct TestDevice;

impl Drop for TestDevice {
    fn drop(&mut self) {
        RESOURCES.with_borrow_mut(Option::take);
        crate::gfx::lost();
    }
}

#[test]
fn wavy_and_dashed_decoration_pixels_keep_their_phase_across_han_clusters() {
    use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_U;
    let _device_lifetime = TestDevice;
    let gfx = crate::gfx::get().expect("Direct2D device");
    let res = resources(&gfx).unwrap();
    let engine = DWriteTextEngine::new(ui_family());
    let transform = Matrix3x2 {
        M11: 1.0,
        M22: 1.0,
        ..Default::default()
    };
    // SAFETY: all targets and the private context belong to the same device.
    unsafe {
        let dc = gfx
            .device
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
            .unwrap();
        let brush = dc
            .CreateSolidColorBrush(&crate::render::color_f(Color::BLACK), None)
            .unwrap();
        let original = rendering_params(HWND::default()).unwrap();
        let Some(unfitted) = res.source_params.unfitted(&original) else {
            eprintln!("System smoothing has no applicable natural symmetric mode");
            return;
        };
        let text = "制，度。制";
        let ranges = han_ranges(text);
        let ink = Foreground {
            original: original.clone(),
            unfitted,
            scale: 1.,
            ranges: &ranges,
        };
        dc.SetDpi(96., 96.);
        dc.SetTransform(&transform);
        dc.SetTextRenderingParams(&original);
        let painter = Painter {
            dc: &dc,
            brush: &brush,
            res: &res,
            transform,
            scale: 1.,
            px: 1.,
        };
        for pattern in [DecorationStyle::Dashed, DecorationStyle::Wavy] {
            let mut s = ResolvedTextStyle {
                font_family: Some(nsh_core::FontFamily::new("Microsoft YaHei")),
                font_size: px(15.8),
                color: Color::rgba(0, 0, 0, 0),
                decoration_color: Some(Color::BLACK),
                decoration_style: pattern,
                ..Default::default()
            };
            s.decoration.underline = true;
            let mut styled = AttributedText::default();
            styled.push(text, s);
            let prepared = engine.prepare(&styled);
            let layout = engine.layout(&prepared, engine.measure(&prepared, None));
            let layout = layout.downcast::<WinLayout>().unwrap();
            if !layout.runs.iter().any(|r| eligible(r, 1.)) {
                eprintln!("No regular Microsoft YaHei glyphs in the installed collection");
                return;
            }
            assert!(
                layout.runs.iter().any(|r| eligible(r, 1.)
                    && r.indices
                        .windows(2)
                        .any(|w| contains(&ranges, w[0]) != contains(&ranges, w[1]))),
                "fixture must split an eligible YaHei shaped run"
            );
            let render = |spans: &AttributedText, active| {
                let bmp = crate::render::target_bitmap(&dc, (110, 40), 1.).unwrap();
                dc.SetTarget(&bmp);
                dc.BeginDraw();
                dc.Clear(Some(&crate::render::color_f(Color::rgba(
                    255, 255, 255, 255,
                ))));
                painter.paint(spans, layout, 7.3, 5., None, active);
                dc.EndDraw(None, None).unwrap();
                dc.SetTarget(None);
                crate::render::read_back(
                    &dc,
                    &bmp,
                    D2D_RECT_U {
                        left: 0,
                        top: 0,
                        right: 110,
                        bottom: 40,
                    },
                )
                .unwrap()
                .data
            };
            let old = render(&styled, None);
            let new = render(&styled, Some(&ink));
            // Use the same shaped glyphs and colors, with a distinct span
            // at each script boundary, to positively detect a phase restart.
            let mut fragmented = AttributedText::default();
            for ch in text.chars() {
                let mut fragment = s;
                if ch.script() != Script::Han {
                    fragment.font_size = px(16.01);
                }
                fragmented.push(ch.encode_utf8(&mut [0; 4]), fragment);
            }
            let restarted = render(&fragmented, None);
            let phase_diff = old
                .chunks_exact(4)
                .zip(restarted.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            eprintln!("{pattern:?}: {phase_diff} pixels distinguish a restarted decoration");
            assert!(
                phase_diff > 0,
                "negative control must restart visible decoration"
            );
            assert!(
                old.iter().any(|&channel| channel < 128),
                "decoration must contribute visible ink"
            );
            assert!(
                old == new,
                "{pattern:?} changed across a glyph rasterization boundary"
            );
        }
    }
}

#[cfg(feature = "editor")]
#[test]
fn only_the_document_native_id_and_han_cluster_starts_opt_in() {
    let prefix = nsh_base::editor::DOCUMENT_ROW_NATIVE_PREFIX;
    assert!(document_row(Some(&format!("{prefix}12"))));
    for id in [
        None,
        Some(prefix),
        Some("texzi.settings"),
        Some(&format!("{prefix}12x")),
    ] {
        assert!(!document_row(id));
    }
    let ranges = han_ranges("A制\u{fe00}度，𠀀B🙂");
    assert_eq!(ranges, [1..2, 3..4, 5..7]);
    // A cluster can emit several glyphs. The recorder assigns them all the
    // same original UTF-16 start, including base + variation selector.
    let starts = [0, 1, 1, 3, 4, 5, 7, 8];
    assert_eq!(
        starts.map(|i| contains(&ranges, i)),
        [false, true, true, true, false, true, false, false]
    );
}

#[test]
fn device_size_tracks_dpi_and_uniform_scale_at_the_measured_limits() {
    let m = Matrix3x2 {
        M11: 1.0,
        M22: 1.0,
        M31: 0.25,
        M32: 1.5,
        ..Default::default()
    };
    for (dpi, em, expected) in [
        (96., 15.4375, false),
        (96., 15.5, true),
        (96., 16.4375, true),
        (96., 16.5, false),
        (120., 13., true),
        (144., 10.5, true),
        (144., 11., false),
    ] {
        assert_eq!(
            affected_size(em, device_scale(dpi, dpi, &m).unwrap()),
            expected
        );
    }
    let scaled = Matrix3x2 {
        M11: 1.25,
        M22: 1.25,
        ..m
    };
    assert!(affected_size(13., device_scale(96., 96., &scaled).unwrap()));
    assert!(device_scale(96., 120., &m).is_none());
    for bypass in [
        Matrix3x2 { M12: 0.1, ..m },
        Matrix3x2 { M11: 0.5, ..m },
        Matrix3x2 { M22: -1., ..m },
    ] {
        assert!(device_scale(96., 96., &bypass).is_none());
    }
}

#[test]
fn regular_yahei_outline_keeps_the_strokes_above_the_horizontal_bar() {
    use windows::{
        Win32::{
            Foundation::RECT,
            Graphics::DirectWrite::{
                DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                DWRITE_TEXTURE_ALIASED_1x1,
            },
        },
        core::w,
    };
    let factory = crate::gfx::dwrite();
    // SAFETY: the face and local glyph data remain live throughout both
    // read-only analyses; the glyph run borrows the face like Painter::glyphs.
    unsafe {
        let mut collection = None;
        factory
            .GetSystemFontCollection(&mut collection, false)
            .unwrap();
        let collection = collection.unwrap();
        let (mut index, mut found) = (0, BOOL(0));
        collection
            .FindFamilyName(w!("Microsoft YaHei"), &mut index, &mut found)
            .unwrap();
        if !found.as_bool() {
            eprintln!("Microsoft YaHei is not installed");
            return;
        }
        let family = collection.GetFontFamily(index).unwrap();
        let face = |weight| {
            family
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .unwrap()
                .CreateFontFace()
                .unwrap()
        };
        let regular = face(DWRITE_FONT_WEIGHT_NORMAL);
        assert!(yahei_regular(&regular));
        assert!(!yahei_regular(&face(DWRITE_FONT_WEIGHT_BOLD)));
        let mut glyph = 0;
        regular
            .GetGlyphIndices(&('制' as u32), 1, &mut glyph)
            .unwrap();
        assert_ne!(glyph, 0);
        let advance = 16.0;
        let run = DWRITE_GLYPH_RUN {
            fontFace: std::mem::transmute_copy(&regular),
            fontEmSize: 16.,
            glyphCount: 1,
            glyphIndices: &glyph,
            glyphAdvances: &advance,
            ..Default::default()
        };
        let protrusion = |grid| {
            let analysis = factory
                .CreateGlyphRunAnalysis(
                    &run,
                    None,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                    DWRITE_MEASURING_MODE_NATURAL,
                    grid,
                    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                    16.,
                    32.,
                )
                .unwrap();
            let mut pixels = [0u8; 64 * 64];
            analysis
                .CreateAlphaTexture(
                    DWRITE_TEXTURE_ALIASED_1x1,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: 64,
                        bottom: 64,
                    },
                    &mut pixels,
                )
                .unwrap();
            let top = pixels
                .chunks_exact(64)
                .position(|row| row.iter().any(|&v| v > 60))
                .unwrap();
            let bar = pixels
                .chunks_exact(64)
                .position(|row| row.windows(5).any(|w| w.iter().all(|&v| v > 80)))
                .unwrap();
            bar - top
        };
        let old = protrusion(DWRITE_GRID_FIT_MODE_DEFAULT);
        let corrected = protrusion(DWRITE_GRID_FIT_MODE_DISABLED);
        eprintln!("g{} at 16 ppem: upper rows {old} -> {corrected}", glyph);
        assert!(
            corrected >= 2,
            "outline lost upper strokes: {old} -> {corrected}"
        );
    }
}

#[test]
fn a_foreground_draw_restores_the_exact_original_monitor_parameters() {
    use windows::Win32::Graphics::DirectWrite::DWRITE_PIXEL_GEOMETRY_RGB;
    let _device_lifetime = TestDevice;
    let gfx = crate::gfx::get().expect("Direct2D device");
    let factory = crate::gfx::dwrite();
    // SAFETY: the live factory and device own their respective COM objects.
    unsafe {
        let original: IDWriteRenderingParams = factory
            .CreateCustomRenderingParams(
                2.1,
                0.65,
                0.4,
                0.87,
                DWRITE_PIXEL_GEOMETRY_RGB,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_GRID_FIT_MODE_DEFAULT,
            )
            .unwrap()
            .into();
        let cache = ParamsCache::default();
        let clone = cache.unfitted(&original).unwrap();
        assert_eq!(cache.unfitted(&original).unwrap(), clone);
        let p = clone.cast::<IDWriteRenderingParams2>().unwrap();
        assert_eq!(p.GetGridFitMode(), DWRITE_GRID_FIT_MODE_DISABLED);
        assert_eq!(p.GetRenderingMode(), original.GetRenderingMode());
        assert_eq!(p.GetGamma(), original.GetGamma());
        assert_eq!(p.GetEnhancedContrast(), original.GetEnhancedContrast());
        assert_eq!(
            p.GetGrayscaleEnhancedContrast(),
            original
                .cast::<IDWriteRenderingParams2>()
                .unwrap()
                .GetGrayscaleEnhancedContrast()
        );
        assert_eq!(p.GetClearTypeLevel(), original.GetClearTypeLevel());
        assert_eq!(p.GetPixelGeometry(), original.GetPixelGeometry());
        assert!(cache.unfitted(&clone).is_none());
        let prior = gfx.dc.GetTextRenderingParams().ok();
        gfx.dc.SetTextRenderingParams(&original);
        let ink = Foreground {
            original: original.clone(),
            unfitted: clone.clone(),
            scale: 1.0,
            ranges: &[],
        };
        ink.draw(&gfx.dc, || {
            assert_eq!(gfx.dc.GetTextRenderingParams().unwrap(), clone)
        });
        assert_eq!(gfx.dc.GetTextRenderingParams().unwrap(), original);
        gfx.dc.SetTextRenderingParams(prior.as_ref());
    }
}
