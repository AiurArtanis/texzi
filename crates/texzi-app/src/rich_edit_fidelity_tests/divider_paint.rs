use super::*;
use crate::origami::{PaletteId, palette_sample};

fn rule(pad: &Workpad, id: PaletteId, dark: bool) -> f32 {
    let ink = palette_sample(id, "muted-readable");
    let paper = palette_sample(id, "paper");
    let (color, bg) = if dark {
        (ink.dark, paper.dark)
    } else {
        (ink.light, paper.light)
    };
    assert!(color.contrast_ratio(bg) >= 3.0);
    let expected: nsh_core::Color = color.into();
    let lines: Vec<_> = pad
        .fills
        .as_ref()
        .unwrap()
        .iter()
        .filter(|(_, fill)| **fill == expected)
        .filter_map(|(&node, _)| pad.core.measure(node))
        .filter(|m| m.frame.size.width.0 > 500. && m.frame.size.height.0 == 1.)
        .map(|m| m.page.y.0)
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "{id:?} dark={dark} visible rules: {lines:?}"
    );
    assert!((0.0..450.0).contains(&lines[0]));
    lines[0]
}

#[test]
fn divider_paints_between_neighbours_with_production_classes() {
    for id in PaletteId::ALL {
        for dark in [false, true] {
            let raw = "前文\n\n---\n\n后文";
            let mut pad = Workpad::with_palette(raw, Some((id, dark)));
            let sample = pad.sample("open divider");
            assert_eq!(sample.raw, raw);
            assert_eq!(sample.blocks[1].0, "horizontalRule");
            let top = rule(&pad, id, dark);
            pad.select(6, 6);
            pad.type_chars("新");
            assert_eq!(pad.sample("after rule").raw, "前文\n\n---\n\n新后文");
            assert_eq!(rule(&pad, id, dark), top);
        }
    }
}

#[test]
fn divider_paints_after_third_hyphen_and_survives_caret_movement() {
    let palette = PaletteId::MistWhite;
    let mut pad = Workpad::with_palette("", Some((palette, false)));
    pad.type_chars("---");
    let sample = pad.sample("typed divider");
    assert_eq!(sample.blocks[0].0, "horizontalRule");
    assert_eq!(sample.blocks[1].0, "paragraph");
    let top = rule(&pad, palette, false);
    pad.type_chars("后文");
    assert_eq!(
        pad.sample("write below").raw.replace("\r\n", "\n"),
        "---\n\n后文"
    );
    assert_eq!(rule(&pad, palette, false), top);
}
