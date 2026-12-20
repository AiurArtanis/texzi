use super::*;
use windows::Win32::Graphics::DirectWrite::{DWRITE_GLYPH_METRICS, IDWriteFontFace3};

fn style(family: &str, size: f32) -> ResolvedTextStyle {
    ResolvedTextStyle {
        font_family: Some(FontFamily::new(family)),
        font_size: px(size),
        ..Default::default()
    }
}

#[derive(Debug, PartialEq)]
struct GlyphInk {
    family: String,
    id: u16,
    width: f32,
    top: f32,
    bottom: f32,
}

fn ink_at(engine: &DWriteTextEngine, spans: &[(&str, ResolvedTextStyle)], index: u32) -> GlyphInk {
    let mut text = AttributedText::default();
    for &(s, style) in spans {
        text.push(s, style);
    }
    let prepared = engine.prepare(&text);
    let layout = engine.layout(&prepared, Size::new(px(500.0), px(100.0)));
    let l = layout.downcast::<WinLayout>().unwrap();
    assert_eq!(l.lines.len(), 1);
    let baseline = l.lines[0].info.y.0 + l.lines[0].info.ascender.0;
    for run in &l.runs {
        assert_eq!(run.baseline, baseline);
    }
    let (run, k) = l
        .runs
        .iter()
        .find_map(|run| {
            run.indices
                .iter()
                .position(|&i| i == index)
                .map(|k| (run, k))
        })
        .expect("the target UTF-16 index must have a glyph");
    let id = run.glyphs[k];
    let mut glyph = DWRITE_GLYPH_METRICS::default();
    let mut font = DWRITE_FONT_METRICS::default();
    let face = &run.font.face.0;
    // SAFETY: the face is live and all three output buffers have their declared sizes.
    let family = unsafe {
        face.GetDesignGlyphMetrics(&id, 1, &mut glyph, false)
            .unwrap();
        face.GetMetrics(&mut font);
        let names = face
            .cast::<IDWriteFontFace3>()
            .unwrap()
            .GetFamilyNames()
            .unwrap();
        let mut buf = vec![0; names.GetStringLength(0).unwrap() as usize + 1];
        names.GetString(0, &mut buf).unwrap();
        String::from_utf16_lossy(&buf[..buf.len() - 1])
    };
    let scale = run.font.size / f32::from(font.designUnitsPerEm);
    let offset = run.offsets[k].ascenderOffset;
    GlyphInk {
        family,
        id,
        width: run.advances[k],
        top: (glyph.topSideBearing - glyph.verticalOriginY) as f32 * scale - offset,
        bottom: (i64::from(glyph.advanceHeight)
            - i64::from(glyph.verticalOriginY)
            - i64::from(glyph.bottomSideBearing)) as f32
            * scale
            - offset,
    }
}

#[test]
fn mixed_markdown_fallback_uses_the_spans_own_font_stack() {
    let engine = DWriteTextEngine::new(ui_family());
    let mut failures = Vec::new();
    let body_stack = r#""Segoe UI Variable Text", "Segoe UI", "PingFang SC", "Microsoft YaHei UI", system-ui, -apple-system, sans-serif"#;
    for size in [15.0, 18.75, 22.5] {
        let body = style(body_stack, size);
        let code = style("monospace", size);
        for ch in ["中", "⅐", "⼆", "𠮷"] {
            for (name, lead, target) in [
                ("code", body, code),
                ("body", code, body),
                (
                    "bold",
                    body,
                    ResolvedTextStyle {
                        font_weight: 700,
                        ..body
                    },
                ),
                (
                    "italic",
                    body,
                    ResolvedTextStyle {
                        italic: true,
                        ..body
                    },
                ),
            ] {
                let alone = ink_at(&engine, &[("A ", target), (ch, target)], 2);
                let mixed = ink_at(&engine, &[("A ", lead), (ch, target)], 2);
                eprintln!("MIXED_INK {size} {name} {ch} alone={alone:?} mixed={mixed:?}");
                if alone != mixed {
                    failures.push(format!("{size} {name} {ch}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "prefix changed {failures:?}");
}

#[test]
fn mixed_families_keep_rtl_and_emoji_cluster_hit_geometry() {
    let engine = DWriteTextEngine::new(ui_family());
    let body = style("Segoe UI, Microsoft YaHei UI", 15.0);
    let code = style("monospace", 15.0);
    // Identical strings; A is in the primary Latin face in either case.
    // Compare the visual glyph order and cluster hit offsets of the unchanged tail.
    let sample = " לאב 𠮷 👩‍💻 end";
    let inspect = |prefix| {
        let mut t = AttributedText::default();
        t.push("A", prefix);
        t.push(sample, body);
        let prepared = engine.prepare(&t);
        let size = engine.measure(&prepared, None);
        let layout = engine.layout(&prepared, size);
        let l = layout.downcast::<WinLayout>().unwrap();
        let line = &l.lines[0];
        assert_eq!(line.info.end, t.text.encode_utf16().count() as u32);
        let mut cells = Vec::new();
        for stop in l
            .line_stops(line)
            .filter(|stop| stop.index >= 1 && stop.width > 0.0)
        {
            let left = l.hit_test(stop.x + stop.width * 0.1, line.info.height.0 / 2.0);
            let right = l.hit_test(stop.x + stop.width * 0.9, line.info.height.0 / 2.0);
            cells.push((
                stop.index,
                stop.rtl,
                (stop.width * 64.0).round() as i32,
                left.offset,
                right.offset,
            ));
        }
        assert!(cells.iter().any(|cell| cell.1), "actual RTL run");
        let hit_indices: Vec<_> = cells.iter().flat_map(|c| [c.3, c.4]).collect();
        let joined = "A לאב 𠮷 ".encode_utf16().count() as u32;
        assert!(hit_indices.contains(&joined) && hit_indices.contains(&(joined + 5)));
        for index in joined + 1..joined + 5 {
            assert!(
                !hit_indices.contains(&index),
                "hit stopped inside joined emoji at {index}"
            );
        }
        cells
    };
    assert_eq!(inspect(body), inspect(code));
}

// In text/mixed_font_tests.rs. Explicit system UI family keeps this
// deterministic on English Windows. No installed CJK family: skip fixture.
#[test]
fn ui_font_diacritic_uses_one_face_and_preserves_utf16_edges() {
    let engine = DWriteTextEngine::new("Microsoft YaHei UI".into());
    let Some(system) = engine.system.as_ref() else {
        return;
    };
    let Some(primary) = find_matching_font(system, "Microsoft YaHei UI", 400, false) else {
        return;
    };
    // SAFETY: this face is owned for the call. Only exercise split coverage.
    if unsafe { primary.HasCharacter(0x301).unwrap().as_bool() } {
        return;
    }
    for size in [15., 16., 18.75, 22.5] {
        for split in [false, true] {
            let body = style("system-ui", size);
            let mut text = AttributedText::default();
            if split {
                // push() coalesces identical attributes. Exercise a real boundary.
                text.push("甲e\u{301}乙", body);
                text.spans[0].end = 2;
                text.spans.push(TextSpan {
                    start: 2,
                    end: 4,
                    style: body,
                });
            } else {
                text.push("甲e\u{301}乙", body);
            }
            let p = engine.prepare(&text);
            assert_eq!(p.text, [0x7532, 0x65, 0x301, 0x4e59]);
            for width in [500., 240., 500.] {
                let layout = engine.layout(&p, Size::new(px(width), px(100.)));
                let l = layout.downcast::<WinLayout>().unwrap();
                assert_eq!(l.lines.len(), 1);
                let (mut first, mut after) = (None, None);
                let mut face = None;
                for r in &l.runs {
                    let mut x = r.x;
                    for (i, &index) in r.indices.iter().enumerate() {
                        if index == 1 {
                            first.get_or_insert(x);
                        }
                        if index == 3 {
                            after.get_or_insert(x);
                        }
                        if (1..3).contains(&index) {
                            let id = r.font.face.0.as_raw();
                            assert_eq!(
                                *face.get_or_insert(id),
                                id,
                                "base/mark use different faces"
                            );
                            if index == 2 {
                                let mut m = DWRITE_GLYPH_METRICS::default();
                                let mut fm = DWRITE_FONT_METRICS::default();
                                // SAFETY: glyph from the live face and two valid out buffers.
                                unsafe {
                                    r.font
                                        .face
                                        .0
                                        .GetDesignGlyphMetrics(&r.glyphs[i], 1, &mut m, false)
                                        .unwrap();
                                    r.font.face.0.GetMetrics(&mut fm);
                                }
                                let center = x
                                    + r.offsets[i].advanceOffset
                                    + (m.leftSideBearing as f32 + m.advanceWidth as f32
                                        - m.rightSideBearing as f32)
                                        * r.font.size
                                        / (2. * f32::from(fm.designUnitsPerEm));
                                assert!(
                                    center >= first.unwrap() && center < x + r.advances[i],
                                    "accent outside base"
                                );
                            }
                        }
                        x += r.advances[i];
                    }
                }
                let (left, right) = (first.unwrap(), after.unwrap());
                assert!(right > left);
                assert_eq!(l.hit_test(left + 0.1, 2.).offset, 1);
                assert_eq!(l.hit_test(right - 0.1, 2.).offset, 3);
                let mut boxes = Vec::new();
                l.range_rects((1, 3), |x, _, w, _| boxes.push((x, x + w)));
                assert_eq!(boxes.len(), 1);
                assert!((boxes[0].0 - left).abs() < 0.01 && (boxes[0].1 - right).abs() < 0.01);
            }
        }
    }
}

#[test]
fn cluster_fallback_preserves_neighbors_styles_and_covered_fonts() {
    let engine = DWriteTextEngine::new("Microsoft YaHei UI".into());
    let ui = style("system-ui", 16.);
    let latin = style("Segoe UI", 16.);
    let base = ink_at(&engine, &[("甲e乙", ui)], 1);
    // A different style inside the grapheme must retain its own range.
    let changed = ResolvedTextStyle {
        font_size: px(21.),
        ..ui
    };
    assert_eq!(
        ink_at(&engine, &[("甲e", ui), ("\u{301}乙", changed)], 1),
        base
    );
    for (index, orig) in [(0, 0), (3, 2)] {
        assert_eq!(
            ink_at(&engine, &[("甲e\u{301}乙", ui)], index),
            ink_at(&engine, &[("甲é乙", ui)], orig)
        );
    }
    let latin_engine = DWriteTextEngine::new("Segoe UI".into());
    assert_eq!(
        ink_at(&latin_engine, &[("e\u{301}", ui)], 0),
        ink_at(&engine, &[("e\u{301}", latin)], 0)
    );
    for (s, rtl) in [("אב e\u{301} גד", true), ("👩‍💻e\u{301}🧭", false)] {
        let mut text = AttributedText::default();
        text.push(s, ui);
        text.writing_direction = Some(rtl);
        let p = engine.prepare(&text);
        assert_eq!(p.text, s.encode_utf16().collect::<Vec<_>>());
        let l = engine.layout(&p, Size::new(px(500.), px(100.)));
        let l = l.downcast::<WinLayout>().unwrap();
        assert_eq!(l.lines.len(), 1);
        assert!(
            l.runs
                .iter()
                .flat_map(|r| &r.indices)
                .all(|&i| i < p.text.len() as u32)
        );
    }
}
