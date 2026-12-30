//! Native icon art from the pinned Origami Icon catalog.

use crate::origami::current_color;
use nsh_core::{
    element::{ImageSrc, Svg, dark, next_frame, reduce_motion, spawn, svg, tokens},
    prelude::*,
};
use std::{cell::Cell, rc::Rc, time::Duration};

pub(crate) mod caption;
#[path = "../assets/origami-icons/commands.rs"]
mod commands;
mod fluid;

pub(crate) fn command_icon(id: &str) -> Option<&'static str> {
    let items = commands::COMMANDS;
    items
        .binary_search_by_key(&id, |entry| entry.0)
        .ok()
        .map(|i| items[i].1)
}

#[cfg(test)]
pub(crate) fn exists(icon: &str) -> bool {
    catalog::ASSETS.iter().any(|(name, _, _)| *name == icon)
}

pub(super) fn configure(
    tokens: &mut nsh_core::element::Tokens,
    palette: crate::origami::PaletteId,
    edition: &str,
) {
    tokens.set_number("origami-palette", palette as usize as f32);
    tokens.set_number(
        "origami-edition",
        match edition {
            "outline" => 0.0,
            "line" => 1.0,
            _ => 2.0,
        },
    );
}

#[derive(Clone, Copy, PartialEq)]
enum Edition {
    Outline,
    Line,
    Fluid,
}

fn edition(colored: bool) -> Edition {
    let tokens = tokens();
    if tokens.number("workbench-high-contrast") == Some(1.0) {
        return Edition::Outline;
    }
    match tokens.number("origami-edition") {
        Some(2.0) => Edition::Fluid,
        Some(1.0) => Edition::Line,
        None if colored => Edition::Line,
        _ => Edition::Outline,
    }
}

#[path = "../assets/origami-icons/catalog.rs"]
mod catalog;

#[path = "../assets/origami-icons/motion/index.rs"]
mod motion;

fn assets(id: &str) -> (&'static str, &'static str) {
    let index = catalog::ASSETS
        .binary_search_by_key(&id, |(name, _, _)| *name)
        .unwrap_or_else(|_| panic!("unknown Origami icon: {id}"));
    let (_, outline, duotone) = catalog::ASSETS[index];
    (outline, duotone)
}

#[cfg(not(test))]
pub(crate) fn workspace_recycle_icon() -> nsh_platform_windows::WorkspaceRecycleIcon {
    let index = motion::MOTION
        .binary_search_by_key(&"trash", |(name, _, _)| *name)
        .expect("Origami trash hover asset");
    let (_, outline, _) = motion::MOTION[index];
    let track = Strip::read(outline, Motion::HoverOff).expect("Origami trash hover frames");
    nsh_platform_windows::WorkspaceRecycleIcon {
        resting_svg: track.settled(),
        hover_frames: track.frames,
        hover_duration: track.duration,
    }
}

fn presentation(source: impl IntoReactive<ImageSrc>, size: f32) -> Svg {
    svg(source)
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .accessible(false)
}

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Standard,
    Duotone,
    Control,
}

/// Use the selected edition's tracks, keeping strokes on the button's own ink.
pub(crate) fn control_glyph(id: &str, size: f32) -> Svg {
    icon(id, size, Ink::Control, || false)
}

/// The icon all heading levels share, in the ink of `level`. That is the label
/// ink, which stays readable at this size on plain, tinted and selected rows.
/// High contrast keeps the ink of the row.
pub(crate) fn heading_glyph(level: u8, size: f32) -> Svg {
    let (_, ink) = crate::origami::heading_tokens(level);
    control_glyph("heading", size).style_when(
        || tokens().number("workbench-high-contrast") != Some(1.0),
        move |style| style.text_color(move || current_color(ink)),
    )
}

pub(crate) fn glyph(id: &str, size: f32) -> Svg {
    icon(id, size, Ink::Standard, || false)
}

pub(crate) fn duotone_glyph(id: &str, size: f32) -> Svg {
    icon(id, size, Ink::Duotone, || false)
}

pub(crate) fn folder_disclosure(progress: impl Fn() -> f32 + Clone + 'static) -> impl IntoElement {
    dynamic(move || {
        if reduce_motion() {
            return glyph(
                if progress() >= 0.5 {
                    "folder-open"
                } else {
                    "folder"
                },
                16.,
            )
            .into_element();
        }
        let value = progress.clone();
        if edition(false) == Edition::Fluid {
            return presentation(move || fluid::folder_frame(value()), 16.).into_element();
        }
        let flip = progress.clone();
        let fade = progress.clone();
        let opening = progress.clone();
        view()
            .size(px(16.))
            .flex_shrink_0()
            .accessible(false)
            .child(
                glyph("folder", 16.)
                    .absolute()
                    .opacity(move || 1. - value())
                    .rotate_x(move || nsh_core::geometry::radians(flip() * 14f32.to_radians())),
            )
            .child(
                glyph("folder-open", 16.)
                    .absolute()
                    .opacity(move || fade())
                    .rotate_x(move || {
                        nsh_core::geometry::radians((opening() - 1.) * 16f32.to_radians())
                    }),
            )
            .into_element()
    })
}

pub(crate) fn theme_switch_glyph(size: f32) -> Svg {
    state_glyph("theme-mode-toggle", size, dark)
}

pub(crate) fn state_glyph(id: &str, size: f32, active: impl Fn() -> bool + Clone + 'static) -> Svg {
    icon(id, size, Ink::Standard, active)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    HoverOff,
    HoverOn,
    Activate,
    Deactivate,
}

impl Motion {
    fn hover(active: bool) -> Self {
        if active {
            Self::HoverOn
        } else {
            Self::HoverOff
        }
    }

    fn toggle(active: bool) -> Self {
        if active {
            Self::Activate
        } else {
            Self::Deactivate
        }
    }

    fn is_hover(self) -> bool {
        matches!(self, Self::HoverOff | Self::HoverOn)
    }

    fn index(self) -> usize {
        match self {
            Self::HoverOff => 0,
            Self::HoverOn => 1,
            Self::Activate => 2,
            Self::Deactivate => 3,
        }
    }
}

#[derive(Clone, Copy)]
struct Strip {
    duration: Duration,
    frames: &'static str,
}

impl Strip {
    fn read(asset: &'static str, motion: Motion) -> Option<Self> {
        let (duration, frames) = asset.split("\n\n").nth(motion.index())?.split_once('\n')?;
        Some(Self {
            duration: Duration::from_millis(duration.parse().expect("Origami track duration")),
            frames,
        })
    }

    fn settled(self) -> &'static str {
        self.frames.lines().last().expect("Origami track frame")
    }

    fn frame(self, elapsed: Duration) -> &'static str {
        if elapsed >= self.duration {
            return self.settled();
        }
        let last = self.frames.lines().count() - 1;
        let position = (elapsed.as_millis() * last as u128 / self.duration.as_millis()) as usize;
        self.frames
            .lines()
            .nth(position)
            .expect("Origami track frame")
    }
}

fn paint(svg: &str) -> ImageSrc {
    if !svg.contains("#0102") {
        return ImageSrc::svg_markup(svg);
    }
    let mut markup = svg.to_owned();
    for (placeholder, color) in [
        ("#010203", "iris"),
        ("#010204", "iris-soft"),
        ("#010205", "paper"),
        ("#010206", "error-fg"),
    ] {
        if markup.contains(placeholder) {
            markup = markup.replace(placeholder, &current_color(color).to_hex());
        }
    }
    if markup.contains("#010207") {
        markup = markup.replace("#010207", &current_color("error-fg").opacity(0.18).to_hex());
    }
    ImageSrc::svg_markup(&markup)
}

pub(crate) fn hover_duration(id: &str) -> impl Fn() -> u64 + use<> {
    let index = motion::MOTION
        .binary_search_by_key(&id, |(name, _, _)| *name)
        .ok();
    move || {
        let Some(index) = index else {
            return 0;
        };
        if let Some(art) = fluid::EDITIONS[index].1
            && edition(false) == Edition::Fluid
        {
            return u64::from(art.enter);
        }
        Strip::read(motion::MOTION[index].1, Motion::HoverOff)
            .map_or(0, |track| track.duration.as_millis() as u64)
    }
}

// Resolve generated color slots only. Leave black/white mask geometry intact.
fn control_markup(svg: &str) -> String {
    let mut markup = svg
        .replace(r##"stroke="#010203""##, r#"stroke="currentColor""#)
        .replace(r##"fill="#010204""##, r#"fill="none""#);
    while let Some(at) = markup.find('@') {
        let end = at + markup[at..].find(';').expect("generated fluid slot") + 1;
        let stroke = markup[..at].ends_with("stroke=\"");
        markup.replace_range(at..end, if stroke { "currentColor" } else { "none" });
    }
    markup
}

fn icon(id: &str, size: f32, ink: Ink, active: impl Fn() -> bool + Clone + 'static) -> Svg {
    let duotone = ink == Ink::Duotone;
    let (outline, colored) = assets(id);
    let motion_index = motion::MOTION
        .binary_search_by_key(&id, |(name, _, _)| *name)
        .expect("indexed Origami track");
    let fluid = fluid::EDITIONS[motion_index].1.map(fluid::Player::new);
    // These controls own every stroke's ink, including disabled and pressed states.
    let fixed_outline = matches!(
        id,
        "trash"
            | "goto-line"
            | "rich-mode"
            | "source-mode"
            | "bold"
            | "italic"
            | "strikethrough"
            | "inline-code"
            | "link"
    );
    let inherited = fixed_outline && ink != Ink::Control;
    let use_fluid = move || fluid.filter(|_| !inherited && edition(duotone) == Edition::Fluid);
    let use_duotone = move || !inherited && edition(duotone) != Edition::Outline;
    let (_, outline_motion, color_motion) = motion::MOTION[motion_index];
    let track = move |action| {
        Strip::read(
            if use_duotone() {
                color_motion
            } else {
                outline_motion
            },
            action,
        )
    };
    let showing = signal(None::<(Motion, Duration)>);
    let sequence = Rc::new(Cell::new(0_u64));
    let play = {
        let sequence = sequence.clone();
        move |action: Motion| {
            let nonce = sequence.get().wrapping_add(1);
            sequence.set(nonce);
            if reduce_motion() {
                showing.set(None);
                return;
            }
            let Some(strip) = track(action) else {
                showing.set(None);
                return;
            };
            showing.set(Some((action, Duration::ZERO)));
            let sequence = sequence.clone();
            spawn(async move {
                let start = next_frame().await;
                let mut last = strip.frame(Duration::ZERO);
                loop {
                    let elapsed = next_frame().await.saturating_duration_since(start);
                    if sequence.get() != nonce {
                        return;
                    }
                    if elapsed >= strip.duration {
                        let _ = showing.try_set(None);
                        return;
                    }
                    let frame = strip.frame(elapsed);
                    if frame != last {
                        last = frame;
                        if !showing.try_set(Some((action, elapsed))) {
                            return;
                        }
                    }
                }
            });
        }
    };
    let previous = Cell::new(None);
    let previous_edition = Cell::new(None);
    let follow = active.clone();
    let state_play = play.clone();
    let invalidate = sequence.clone();
    effect(move || {
        let selected = follow();
        let changed = previous
            .replace(Some(selected))
            .is_some_and(|before| before != selected);
        let current = edition(duotone);
        let switched = previous_edition.replace(Some(current)) != Some(current);
        if reduce_motion() || switched {
            invalidate.set(invalidate.get().wrapping_add(1));
            showing.set(None);
            if let Some(player) = fluid {
                player.reset(selected);
            }
        } else if changed {
            if let Some(player) = use_fluid() {
                player.play(false, selected);
            } else {
                state_play(Motion::toggle(selected));
            }
        }
    });
    let hover = active.clone();
    presentation(
        move || {
            let selected = active();
            if let Some(player) = use_fluid() {
                return if ink == Ink::Control {
                    ImageSrc::svg_markup(&control_markup(player.frame(size)))
                } else {
                    player.paint(size)
                };
            }
            let frame = showing
                .get()
                .and_then(|(action, elapsed)| track(action).map(|strip| strip.frame(elapsed)));
            let rest = || {
                track(Motion::toggle(selected))
                    .map(Strip::settled)
                    .unwrap_or_else(|| if use_duotone() { colored } else { outline })
            };
            let art = frame.unwrap_or_else(rest);
            if ink == Ink::Control && use_duotone() {
                ImageSrc::svg_markup(&control_markup(art))
            } else {
                paint(art)
            }
        },
        size,
    )
    .on_mouse_enter(move |_: &MouseEvent| {
        if let Some(player) = use_fluid() {
            player.play(true, true);
            return;
        }
        if showing
            .get_untracked()
            .is_none_or(|(motion, _)| motion.is_hover())
        {
            play(Motion::hover(hover()));
        }
    })
    .on_mouse_leave(move |_: &MouseEvent| {
        if let Some(player) = use_fluid() {
            player.play(true, false);
            return;
        }
        if showing
            .get_untracked()
            .is_some_and(|(motion, _)| motion.is_hover())
        {
            sequence.set(sequence.get().wrapping_add(1));
            showing.set(None);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, MountItem,
        element::{Environment, Root},
    };
    use std::time::Instant;

    #[component]
    fn ThemeSwitchFixture() -> impl IntoElement {
        theme_switch_glyph(16.0)
    }

    #[test]
    fn closed_folder_is_distinct_from_the_workspace_in_both_icon_modes() {
        let folder = assets("folder");
        let workspace = assets("workspace-folder");
        for (plain, workspace) in [(folder.0, workspace.0), (folder.1, workspace.1)] {
            nsh_core::svg::drawing(plain).unwrap();
            let draw = |svg: &str| nsh_core::svg::rasterize(svg.as_bytes(), 24).unwrap().pixels;
            let plain = draw(plain);
            assert!(plain.chunks_exact(4).any(|pixel| pixel[3] != 0));
            assert_ne!(plain, draw(workspace));
        }
    }

    #[test]
    fn palette_commands_resolve_native_art() {
        assert_eq!(commands::COMMANDS.len(), 112);
        assert_eq!(command_icon("texzi.blitz.collect"), None);
        for &(command, icon) in commands::COMMANDS {
            assert_eq!(command_icon(command), Some(icon));
            assert!(catalog::ASSETS.iter().any(|item| item.0 == icon));
        }
        assert_eq!(
            command_icon("texzi.tools.formatDocument"),
            Some("file-code")
        );
        assert_eq!(command_icon("texzi.updates.open"), Some("update-download"));
        assert_eq!(command_icon("texzi.unknown"), None);
    }

    #[test]
    fn all_origami_assets_draw_with_the_native_svg_renderer() {
        assert_eq!(catalog::ASSETS.len(), 160);
        assert!(catalog::ASSETS.windows(2).all(|ids| ids[0].0 < ids[1].0));
        for (name, outline, duotone) in catalog::ASSETS {
            for asset in [outline, duotone] {
                nsh_core::svg::drawing(asset)
                    .unwrap_or_else(|error| panic!("vector {name}: {error}"));
                let bitmap = nsh_core::svg::rasterize(asset.as_bytes(), 24)
                    .unwrap_or_else(|error| panic!("raster {name}: {error}"));
                assert_eq!((bitmap.width, bitmap.height), (24, 24), "{name}");
                assert!(bitmap.pixels.chunks_exact(4).any(|p| p[3] != 0), "{name}");
            }
        }
    }

    #[test]
    fn origami_motion_tracks_change_native_ink_and_settle_to_each_state() {
        assert_eq!(
            motion::MOTION
                .iter()
                .map(|(id, _, _)| *id)
                .collect::<Vec<_>>(),
            catalog::ASSETS
                .iter()
                .map(|(id, _, _)| *id)
                .collect::<Vec<_>>()
        );
        let mut toggles = 0;
        for (name, outline, duotone) in motion::MOTION {
            for asset in [outline, duotone] {
                if Strip::read(asset, Motion::Activate).is_some() {
                    toggles += 1;
                }
                for motion in [
                    Motion::HoverOff,
                    Motion::HoverOn,
                    Motion::Activate,
                    Motion::Deactivate,
                ] {
                    let Some(strip) = Strip::read(asset, motion) else {
                        assert!(
                            !matches!(motion, Motion::HoverOff),
                            "missing hover for {name}"
                        );
                        assert!(Strip::read(asset, Motion::Activate).is_none(), "{name}");
                        continue;
                    };
                    if motion.is_hover() {
                        assert_eq!(
                            strip.frame(Duration::ZERO),
                            strip.settled(),
                            "{name}/{motion:?} returns to its idle art"
                        );
                    }
                    let mut visible = std::collections::HashSet::new();
                    for frame in strip.frames.lines() {
                        nsh_core::svg::drawing(frame)
                            .unwrap_or_else(|error| panic!("{name}/{motion:?}: {error}"));
                        visible.insert(
                            nsh_core::svg::rasterize(frame.as_bytes(), 32)
                                .unwrap()
                                .pixels,
                        );
                    }
                    assert!(visible.len() >= 3, "{name}/{motion:?}: {}", visible.len());
                }
            }
        }
        assert_eq!(toggles, 40);
    }

    #[test]
    fn blitz_draws_both_bolt_branches_without_pen_and_info_moves_dot_above_short_stem() {
        let track = |id| {
            let (_, outline, _) = *motion::MOTION.iter().find(|item| item.0 == id).unwrap();
            Strip::read(outline, Motion::HoverOff).unwrap()
        };
        let ink = |svg: &str, left: usize, top: usize, right: usize, bottom: usize| {
            let image = nsh_core::svg::rasterize(svg.as_bytes(), 96).unwrap();
            (top * 4..bottom * 4)
                .flat_map(|y| (left * 4..right * 4).map(move |x| (y * 96 + x) * 4 + 3))
                .map(|i| u32::from(image.pixels[i]))
                .sum::<u32>()
        };

        let blitz = track("blitz-bolt");
        let early = blitz.frame(Duration::from_millis(100));
        assert!(ink(early, 9, 5, 12, 8) > 0, "left bolt branch");
        assert!(ink(early, 12, 5, 14, 8) > 0, "right bolt branch");
        assert_eq!(ink(early, 8, 17, 12, 22), 0, "bolt draws from its top");
        assert!(
            ink(blitz.settled(), 8, 17, 12, 22) > 0,
            "branches join at bottom"
        );
        for frame in blitz.frames.lines() {
            assert_eq!(ink(frame, 16, 18, 20, 21), 0, "no residual pen");
        }

        let info = track("info-help");
        let lifted = info.frame(Duration::from_millis(180));
        assert!(ink(lifted, 10, 5, 14, 7) > ink(info.settled(), 10, 5, 14, 7));
        assert!(ink(lifted, 10, 11, 14, 13) < ink(info.settled(), 10, 11, 14, 13));
    }

    #[component]
    fn BlitzCopyFixture() -> impl IntoElement {
        control_glyph("copy", 14.0)
    }

    #[test]
    fn blitz_copy_uses_distinct_fluid_art_and_reduced_hover_stays_still() {
        use nsh_core::{EventKind, EventPayload, MouseEvent};

        let size = Size::new(px(48.), px(32.));
        let art = |edition| {
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(Environment {
                window: size,
                reduce_motion: true,
                ..Default::default()
            });
            let mut tokens = nsh_base::tokens_of(None).unwrap();
            tokens.set_number("origami-edition", edition);
            core.set_tokens(tokens);
            core.mount_root(&Root::new::<BlitzCopyFixture>(|| ()));
            core.run_component_tasks();
            let (node, drawing) = core
                .commit()
                .unwrap()
                .items
                .into_iter()
                .find_map(|item| match item {
                    MountItem::Canvas { id, drawing } => Some((id, drawing)),
                    _ => None,
                })
                .expect("mounted copy");
            assert!(core.component_event(
                node,
                EventKind::MouseEnter,
                &EventPayload::Mouse(MouseEvent::default())
            ));
            core.run_component_tasks();
            assert!(!core.wants_frame());
            drawing
        };
        assert!(art(1.0) != art(2.0));
    }

    #[component]
    fn HoverIconFixture() -> impl IntoElement {
        glyph("row-insert-above", 24.0)
    }

    #[test]
    fn mounted_hover_preserves_node_and_returns_to_its_resting_art() {
        use nsh_core::{EventKind, EventPayload, MouseEvent};

        let size = Size::new(px(120.0), px(60.0));
        for reduced in [false, true] {
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(Environment {
                window: size,
                reduce_motion: reduced,
                ..Default::default()
            });
            core.mount_root(&Root::new::<HoverIconFixture>(|| ()));
            let drawing = |core: &mut Core<ApproxTextEngine>| {
                core.run_component_tasks();
                core.commit()?
                    .items
                    .into_iter()
                    .find_map(|item| match item {
                        MountItem::Canvas { id, drawing } => Some((id, drawing)),
                        _ => None,
                    })
            };

            let (node, resting) = drawing(&mut core).expect("mounted icon");
            assert!(core.component_event(
                node,
                EventKind::MouseEnter,
                &EventPayload::Mouse(MouseEvent::default()),
            ));
            let _ = drawing(&mut core);
            assert_eq!(core.wants_frame(), !reduced);
            if reduced {
                continue;
            }

            let start = Instant::now();
            let mut advanced = false;
            let mut latest = resting.clone();
            for elapsed in [0, 36, 76, 143, 212, 342, 700, 734, 768] {
                core.run_frame(start + Duration::from_millis(elapsed));
                if let Some((same, frame)) = drawing(&mut core) {
                    assert_eq!(same, node);
                    advanced |= frame != resting;
                    latest = frame;
                }
            }
            assert!(advanced, "native mount never received an animated frame");
            assert!(
                latest == resting,
                "native mount did not return to resting art"
            );
            assert!(!core.wants_frame());
        }
    }

    #[test]
    fn theme_switch_uses_distinct_renderable_day_and_night_shapes() {
        let render = |id| nsh_core::svg::rasterize(assets(id).0.as_bytes(), 24).unwrap();
        assert_ne!(
            render("theme-mode-toggle").pixels,
            render("moon-dark").pixels
        );

        let size = Size::new(px(120.0), px(60.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment {
            window: size,
            reduce_motion: true,
            ..Default::default()
        };
        core.set_environment(environment);
        core.mount_root(&Root::new::<ThemeSwitchFixture>(|| ()));
        let drawing = |core: &mut Core<ApproxTextEngine>| {
            core.run_frame(Instant::now());
            core.commit()
                .unwrap()
                .items
                .into_iter()
                .find_map(|item| match item {
                    MountItem::Canvas { id, drawing } => Some((id, drawing)),
                    _ => None,
                })
                .expect("theme icon drawing")
        };
        let day = drawing(&mut core);
        environment.dark = true;
        core.set_environment(environment);
        let night = drawing(&mut core);
        assert_eq!(day.0, night.0);
        assert_ne!(day.1, night.1);
        environment.dark = false;
        core.set_environment(environment);
        assert_eq!(day, drawing(&mut core));
    }
}
