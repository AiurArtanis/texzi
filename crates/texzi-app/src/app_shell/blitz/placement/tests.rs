use super::*;
use nsh_core::geometry::size;

fn screens() -> [Display; 2] {
    let primary = Bounds::new(point(px(0.), px(0.)), size(px(1200.), px(800.)));
    let left = Bounds::new(point(px(-1200.), px(-100.)), primary.size);
    let mut secondary = Display::new(DisplayId(2), left, left, false);
    secondary.scale_factor = 1.5;
    [
        Display::new(DisplayId(1), primary, primary, true),
        secondary,
    ]
}

fn caret(d: &Display, x: f32, y: f32) -> Anchor {
    Anchor {
        display: d.id,
        local: (x, y),
        extent: (1200. * d.scale_factor, 800. * d.scale_factor),
        half_height: 9.,
    }
}

#[test]
fn anchor_and_target_flip_on_each_axis_inside_actual_work_area() {
    let mut ds = screens();
    ds[0].visible_bounds.size.height = px(720.);
    let draft = size(px(440.), px(214.));
    for (x, left) in [(100., 112.), (1100., 648.)] {
        for (y, top) in [(100., 121.), (500., 265.)] {
            let p = resolve(Some(caret(&ds[0], x, y)), &ds, None, None, draft, None);
            assert_eq!(p.position, WindowPosition::At(point(px(left), px(top))));
            assert_eq!(p.center, (left + 220., top + 107.));
            assert_eq!(p.anchor, Some((x, y)));
            assert_eq!(p.center.0 > x, x == 100.);
            assert_eq!(p.center.1 > y, y == 100.);
        }
    }
}

#[test]
fn mixed_scale_uses_monitor_local_pixels_and_preserves_negative_logical_origin() {
    let ds = screens();
    let sample = caret(&ds[1], 150., 150.);
    let draft = size(px(440.), px(214.));
    let p = resolve(Some(sample), &ds, Some(ds[0].id), None, draft, None);
    assert_eq!(p.display, Some(ds[1].id));
    assert_eq!(p.anchor, Some((-1100., 0.)));
    assert_eq!(p.position, WindowPosition::At(point(px(-1088.), px(18.))));
    assert_eq!(p.center, (-868., 125.));
}

#[test]
fn saved_size_and_position_take_priority_and_lost_monitor_recovers_on_primary() {
    let ds = screens();
    let sample = caret(&ds[1], 150., 150.);
    let draft = size(px(440.), px(214.));
    let previous = Bounds::new(point(px(950.), px(50.)), size(px(500.), px(300.)));
    let restored =
        |saved, bounds| resolve(Some(sample), &ds, None, Some(saved), draft, Some(bounds));
    let kept = restored(ds[0].id, previous);
    assert_eq!(kept.display, Some(ds[0].id));
    assert_eq!(kept.anchor, Some((-1100., 0.)));
    assert_eq!(kept.center, (1200., 200.));
    assert_eq!(restored(DisplayId(3), previous).center, (600., 400.));
    let lost = Bounds::new(point(px(1150.), px(50.)), previous.size);
    assert_eq!(restored(ds[0].id, lost).center, (600., 400.));
}

#[test]
fn mismatched_resolution_missing_screen_and_tiny_work_area_degrade_to_center() {
    let mut ds = screens();
    let mut sample = caret(&ds[1], 150., 150.);
    let draft = size(px(440.), px(214.));
    sample.extent.0 = 1920.;
    let stale = resolve(Some(sample), &ds, None, None, draft, None);
    assert_eq!(stale.anchor, Some((600., 400.)));
    assert_eq!(stale.position, WindowPosition::Center);
    assert_eq!(resolve(None, &[], None, None, draft, None).anchor, None);
    ds[0].visible_bounds.size.width = px(360.);
    let tiny = resolve(Some(caret(&ds[0], 90., 100.)), &ds, None, None, draft, None);
    assert_eq!(tiny.position, WindowPosition::Center);
    assert_eq!(tiny.center, (180., 400.));
}
