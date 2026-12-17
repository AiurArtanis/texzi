use super::*;
use nsh_core::{
    ApproxTextEngine, Core, MountItem, TransformKind, ViewStyle,
    element::{Environment, Root},
    time::Clock,
};
use std::{collections::HashMap, time::SystemTime};

#[component]
fn FoldFixture() -> impl IntoElement {
    let blitz = Blitz::new();
    blitz.motion.prepare(Some((-120., -160.)), (0., 0.));
    let opening = signal(!reduce_motion());
    let content = view()
        .test_id("texzi.blitz")
        .child(ribbon(opening, blitz.sending));
    blitz.origami_sheet(content, opening)
}

#[test]
fn mounted_blitz_cuts_only_the_caret_corner_and_settles_on_opaque_paper() {
    for (glass, accessible, reduced) in [
        (true, false, false),
        (false, false, false),
        (false, true, false),
        (true, false, true),
    ] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let size = Size::new(px(440.), px(214.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            window: size,
            reduce_motion: reduced,
            ..Default::default()
        });
        let mut tokens = nsh_base::tokens_of(None).unwrap();
        tokens.set_number("workbench-mica", if glass { 1. } else { 0. });
        tokens.set_number("shell-wash", if accessible { 0. } else { 1. });
        tokens.set_number("workbench-high-contrast", 0.);
        core.set_tokens(tokens);
        core.mount_root(&Root::new::<FoldFixture>(|| ()));
        let mut named = HashMap::new();
        let mut styles = HashMap::new();
        let start = now();
        for ms in [0, 270, 440] {
            let at = start + Duration::from_millis(ms);
            clock.advance_to(at);
            core.run_frame(at);
            for _ in 0..4 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => {
                                if let Some(name) = props.test_id {
                                    named.insert(name.to_string(), id);
                                }
                            }
                            MountItem::ViewStyle { id, style } => {
                                styles.insert(id, *style);
                            }
                            _ => {}
                        }
                    }
                }
            }
            let style = |id: &str| -> &ViewStyle { &styles[&named[id]] };
            let paper = style("texzi.blitz");
            let folded = ms == 0 && !reduced;
            assert_eq!(
                paper.borders.widths.top.0,
                if accessible { 1.5 } else { 1. }
            );
            let alpha = paper.background_color.0 & 255;
            assert_eq!(alpha, if glass && folded { 214 } else { 255 });
            let filters = paper
                .effects
                .as_ref()
                .map_or(0, |e| e.backdrop_filters.len());
            assert_eq!(filters, if glass && folded { 2 } else { 0 });
            let cut = style("texzi.blitz.cut").clip_path();
            if folded && !accessible {
                assert!(
                    (cut.unwrap().offsets.top.0 - 28. * std::f32::consts::FRAC_1_SQRT_2).abs()
                        < 0.01
                );
                let fold = style("texzi.blitz.fold");
                let angle = |kind| {
                    fold.transform
                        .ops()
                        .iter()
                        .find(|op| op.kind == kind)
                        .unwrap()
                        .value
                };
                assert!(angle(TransformKind::RotateX) < 0.);
                assert!(angle(TransformKind::RotateY) > 0.);
                assert_eq!(paper.border_radius.0, 22.);
            } else {
                assert!(cut.is_none());
                assert_eq!(paper.border_radius.0, 12.);
            }
            if ms == 440 || reduced {
                assert_eq!(style("texzi.blitz.ribbon").opacity, 0.);
            }
        }
    }
}
