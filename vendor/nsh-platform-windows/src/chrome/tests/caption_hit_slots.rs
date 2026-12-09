use super::{HTCLOSE, HTMAXBUTTON, HTMINBUTTON, caption_button_at};
use crate::shell::Attrs;

fn check_pixels(width_px: i32, dpi: u32, points: &[(i32, Option<u32>)]) {
    let scale = dpi as f32 / 96.0;
    let width = width_px as f32 / scale;
    for &(x, expected) in points {
        assert_eq!(
            caption_button_at(&Attrs::default(), width, 32.0, x as f32 / scale, 16.0),
            expected,
            "client {width_px}px at {dpi} DPI, x={x}px"
        );
    }
}

#[test]
fn physical_edges_at_96_dpi() {
    let (min, max, close) = (Some(HTMINBUTTON), Some(HTMAXBUTTON), Some(HTCLOSE));
    check_pixels(
        800,
        96,
        &[
            (661, None),
            (662, min),
            (707, min),
            (708, max),
            (753, max),
            (754, close),
            (799, close),
            (800, None),
        ],
    );
}

#[test]
fn fractional_and_exact_edges_at_120_dpi() {
    let (min, max, close) = (Some(HTMINBUTTON), Some(HTMAXBUTTON), Some(HTCLOSE));
    check_pixels(
        1000,
        120,
        &[
            (827, None),
            (828, min),
            (884, min),
            (885, max),
            (942, max),
            (943, close),
            (999, close),
            (1000, None),
        ],
    );
    check_pixels(
        1001,
        120,
        &[
            (828, None),
            (829, min),
            (885, min),
            (886, max),
            (943, max),
            (944, close),
            (1000, close),
            (1001, None),
        ],
    );
}

#[test]
fn physical_edges_at_144_dpi() {
    let (min, max, close) = (Some(HTMINBUTTON), Some(HTMAXBUTTON), Some(HTCLOSE));
    check_pixels(
        1200,
        144,
        &[
            (992, None),
            (993, min),
            (1061, min),
            (1062, max),
            (1130, max),
            (1131, close),
            (1199, close),
            (1200, None),
        ],
    );
}

#[test]
fn absent_buttons_and_disabled_close_keep_their_drawn_slots() {
    for (minimizable, maximizable, second) in [
        (true, false, Some(HTMINBUTTON)),
        (false, true, Some(HTMAXBUTTON)),
        (false, false, None),
    ] {
        let attrs = Attrs {
            minimizable,
            maximizable,
            closable: false,
            ..Attrs::default()
        };
        let hit = |x| caption_button_at(&attrs, 800.0, 32.0, x, 12.0);
        assert_eq!(hit(707.0), None);
        assert_eq!(hit(708.0), second);
        assert_eq!(hit(753.0), second);
        assert_eq!(hit(754.0), Some(HTCLOSE));
        assert_eq!(hit(799.0), Some(HTCLOSE));
    }
}

#[test]
fn only_points_inside_the_client_and_caption_row_qualify() {
    let hit = |x, y| caption_button_at(&Attrs::default(), 30.0, 32.0, x, y);
    assert_eq!(hit(5.0, -1.0), None);
    assert_eq!(hit(5.0, 0.0), Some(HTCLOSE));
    assert_eq!(hit(5.0, 31.5), Some(HTCLOSE));
    assert_eq!(hit(5.0, 32.0), None);
    assert_eq!(hit(-1.0, 12.0), None);
    assert_eq!(hit(0.0, 12.0), Some(HTCLOSE));
    assert_eq!(hit(29.0, 12.0), Some(HTCLOSE));
    assert_eq!(hit(30.0, 12.0), None);
}
