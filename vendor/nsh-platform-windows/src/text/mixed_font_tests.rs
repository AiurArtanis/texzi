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
