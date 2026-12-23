//! Native-safe samples of the reversible Origami v2 tracks.
use super::*;
use std::sync::OnceLock;

#[derive(Clone, Copy)]
enum Kind {
    Hold,
    Workspace,
    Sequence,
    Command,
    Bell,
}

#[derive(Clone, Copy)]
pub(super) struct Fluid {
    slot: usize,
    pub(super) enter: u16,
    exit: u16,
    toggle: bool,
    kind: Kind,
    frames: &'static str,
}

include!("../../assets/origami-icons/motion/editions.rs");

type Frames = Vec<Vec<&'static str>>;
// The importer assigns dense slots in pilot order, not catalog order.
// Validate the manifest before any UI can index an unallocated track.
const TRACKS: usize = {
    let mut count = 0;
    let mut i = 0;
    while i < EDITIONS.len() {
        if EDITIONS[i].1.is_some() {
            count += 1;
        }
        i += 1;
    }
    let mut used = [false; EDITIONS.len()];
    i = 0;
    while i < EDITIONS.len() {
        if let Some(track) = EDITIONS[i].1 {
            assert!(track.slot < count && !used[track.slot]);
            used[track.slot] = true;
        }
        i += 1;
    }
    count
};
static CHANNELS: [OnceLock<Frames>; TRACKS] = [const { OnceLock::new() }; TRACKS];

impl Fluid {
    fn frame(self, size: f32, pose: Pose) -> &'static str {
        let channels = CHANNELS[self.slot].get_or_init(|| {
            self.frames
                .split("\n\n")
                .map(|track| track.lines().collect())
                .collect()
        });
        let tier = if size < 16.0 {
            0
        } else if size < 20.0 {
            1
        } else if size < 32.0 {
            2
        } else {
            3
        };
        let (channel, step) = if self.toggle && pose.value != 0 {
            if pose.value == 32 && pose.hover != 0 {
                (2, pose.hover)
            } else {
                (1, pose.value)
            }
        } else {
            (0, pose.hover)
        };
        channels[tier * if self.toggle { 3 } else { 1 } + channel][step as usize]
    }

    fn curve(self, t: f32, entering: bool, hover: bool) -> f32 {
        match self.kind {
            Kind::Bell | Kind::Command if hover => {
                let peak = if matches!(self.kind, Kind::Command) {
                    0.31
                } else {
                    0.25
                };
                if t <= peak {
                    1.0 - (1.0 - t / peak).powi(2)
                } else {
                    (1.0 - t) / (1.0 - peak)
                }
            }
            Kind::Sequence => t,
            _ if !entering => 1.0 - (1.0 - t).powf(2.35),
            Kind::Workspace => (1.0 - (-4.25 * t).exp()) / (1.0 - (-4.25_f32).exp()),
            _ => 1.0 - (1.0 - t).powi(3),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Pose {
    hover: u8,
    value: u8,
}

#[derive(Clone, Copy)]
pub(super) struct Player {
    art: Fluid,
    pose: Signal<Pose>,
    // Hover and the application's committed state have independent timelines.
    epoch: [Signal<u64>; 2],
}

impl Player {
    pub(super) fn new(art: Fluid) -> Self {
        Self {
            art,
            pose: signal(Pose::default()),
            epoch: [signal(0), signal(0)],
        }
    }

    pub(super) fn reset(self, selected: bool) {
        for epoch in self.epoch {
            epoch.update(|n| *n = n.wrapping_add(1));
        }
        self.pose.set(Pose {
            hover: 0,
            value: if selected && self.art.toggle { 32 } else { 0 },
        });
    }

    pub(super) fn frame(self, size: f32) -> &'static str {
        self.art.frame(size, self.pose.get())
    }

    pub(super) fn paint(self, size: f32) -> ImageSrc {
        let palette = tokens().number("origami-palette").unwrap_or(0.0) as usize;
        let index = palette * 2 + usize::from(dark());
        ImageSrc::svg_markup(&theme(self.frame(size), index))
    }

    pub(super) fn play(self, hover: bool, enter: bool) {
        let pulse = hover && matches!(self.art.kind, Kind::Bell | Kind::Command);
        if (!hover && !self.art.toggle) || (pulse && !enter) || reduce_motion() {
            return;
        }
        let epoch = self.epoch[usize::from(hover)];
        let ticket = epoch.get_untracked().wrapping_add(1);
        epoch.set(ticket);
        let pose = self.pose.get_untracked();
        let start = if hover { pose.hover } else { pose.value } as f32;
        let end = if enter { 32.0 } else { 0.0 };
        if start == end && !pulse {
            return;
        }
        let ms = if enter { self.art.enter } else { self.art.exit } as f32;
        let duration = if pulse {
            ms
        } else {
            ms * ((end - start).abs() / 32.0).sqrt()
        };
        spawn(async move {
            let began = next_frame().await;
            loop {
                let elapsed = next_frame().await.saturating_duration_since(began);
                if epoch.try_get() != Some(ticket) {
                    return;
                }
                let t = (elapsed.as_secs_f32() * 1000.0 / duration).min(1.0);
                let curve = self.art.curve(t, enter, hover);
                let current = if pulse {
                    32.0 * curve
                } else {
                    start + (end - start) * curve
                };
                let step = current.round() as u8;
                let Some(mut pose) = self.pose.try_get() else {
                    return;
                };
                let target = if hover {
                    &mut pose.hover
                } else {
                    &mut pose.value
                };
                if *target != step {
                    *target = step;
                    if !self.pose.try_set(pose) {
                        return;
                    }
                }
                if t >= 1.0 {
                    return;
                }
            }
        });
    }
}

pub(super) fn folder_frame(progress: f32) -> ImageSrc {
    static FRAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    let frames = FRAMES.get_or_init(|| {
        include_str!("../../assets/origami-icons/motion/folder-disclosure.frames")
            .lines()
            .collect()
    });
    let index = tokens().number("origami-palette").unwrap_or(0.) as usize * 2 + usize::from(dark());
    ImageSrc::svg_markup(&theme(frames[(progress * 32.).round() as usize], index))
}

fn theme(mut svg: &str, index: usize) -> String {
    let mut out = String::with_capacity(svg.len() + 40);
    while let Some((prefix, rest)) = svg.split_once('@') {
        out.push_str(prefix);
        let (slot, tail) = rest.split_once(';').expect("generated color slot");
        let tuple = INKS[slot.parse::<usize>().expect("generated color index")];
        out.push_str(&tuple[7 * index..7 * index + 7]);
        svg = tail;
    }
    out.push_str(svg);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fluid_pilots_resolve_all_palette_pairs_and_explicit_fallbacks() {
        assert_eq!(EDITIONS.len(), 149);
        assert_eq!(EDITIONS.len(), catalog::ASSETS.len());
        assert_eq!(TRACKS, 29);
        assert!(
            EDITIONS
                .iter()
                .any(|item| item.0 == "folder-open" && item.1.is_some())
        );
        for ((id, pilot), (line, _, _)) in EDITIONS.iter().zip(catalog::ASSETS) {
            assert_eq!(id, line);
            let Some(art) = pilot else { continue };
            for size in [14.0, 16.0, 24.0, 32.0] {
                let rest = art.frame(size, Pose::default());
                // Sequence tracks can finish on their starting pose. The tiny task
                // checkbox deliberately suppresses the corner flourish.
                if size >= 16.0 {
                    assert!(
                        (1..=32).any(|hover| art.frame(size, Pose { hover, value: 0 }) != rest),
                        "{id}"
                    );
                }
                for theme_id in 0..10 {
                    let svg = theme(rest, theme_id);
                    assert!(!svg.contains('@'));
                    nsh_core::svg::drawing(&svg)
                        .unwrap_or_else(|error| panic!("{id} {size}: {error}"));
                }
            }
        }
    }
}
