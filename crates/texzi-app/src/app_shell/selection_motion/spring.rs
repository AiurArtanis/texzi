//! The spring one selection indicator moves on: plain numbers, no UI.
//! Distances are DIP, times milliseconds, speeds DIP/ms.

/// The overshoot of one row, its hard limit, and its share of short trips.
const OVERSHOOT_ROW: f32 = 1.2;
pub(super) const OVERSHOOT_MAX: f32 = 4.0;
const OVERSHOOT_SHARE: f32 = 0.06;
/// The first arrival: one row, each doubling of the distance, the usual
/// limit, and the limit while the speed is being held down.
const ARRIVAL_ROW: f32 = 150.0;
const ARRIVAL_DOUBLING: f32 = 24.0;
const ARRIVAL_MAX: f32 = 230.0;
const ARRIVAL_HARD: f32 = 260.0;
/// Only the last stretch of a longer trip is shown.
pub(super) const DISTANCE_MAX: f32 = 360.0;
pub(super) const SPEED_MAX: f32 = 3.6;
/// What is left of the speed when the new target lies the other way.
const SPEED_BACK: f32 = 0.8;
/// The indicator is in place after this long, whatever happened before.
pub(super) const TRAVEL_MAX: f32 = 420.0;
pub(super) const FADE: f32 = 90.0;
const EDGE_FADE: f32 = 80.0;
const RESIZE: f32 = 45.0;

/// Where the indicator belongs, along the list's axis and in the
/// coordinates of its content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app_shell) struct Target {
    pub(in crate::app_shell) at: f32,
    pub(in crate::app_shell) size: f32,
    /// The distance between neighbouring rows.
    pub(in crate::app_shell) pitch: f32,
    /// The positions the indicator may take, overshoot included.
    pub(in crate::app_shell) range: (f32, f32),
}

impl Target {
    pub(in crate::app_shell) fn new(at: f32, size: f32, pitch: f32) -> Self {
        Self {
            at,
            size,
            pitch,
            range: (0.0, f32::INFINITY),
        }
    }

    fn valid(&self) -> bool {
        [self.at, self.size, self.pitch]
            .into_iter()
            .all(f32::is_finite)
            && self.size >= 0.0
            && self.range.0 <= self.range.1
    }
}

/// How the indicator gets to a target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app_shell) enum Approach {
    Spring,
    /// Critically damped: no overshoot.
    Damped,
    /// At once: the list moved under the selection, or nothing was selected
    /// by the user.
    Direct,
    /// In from an edge of the viewport, its last place being out of view.
    Edge(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spring {
    pub(super) arrival: f32,
    pub(super) overshoot: f32,
    pub(super) damping: f32,
    omega: f32,
}

impl Spring {
    pub(super) fn new(distance: f32, pitch: f32) -> Self {
        let distance = distance.abs().max(0.01);
        let rows = (distance / pitch.max(1.0)).max(1.0);
        let overshoot = OVERSHOOT_MAX
            .min(OVERSHOOT_ROW * rows.sqrt())
            .min(OVERSHOOT_SHARE * distance);
        let decay = (distance / overshoot).ln();
        let damping = decay / decay.hypot(std::f32::consts::PI);
        let mut spring = Self {
            arrival: ARRIVAL_MAX.min(ARRIVAL_ROW + ARRIVAL_DOUBLING * rows.log2()),
            overshoot,
            damping,
            omega: 0.0,
        };
        let peak = spring.peak(distance);
        if peak > SPEED_MAX {
            spring.arrival = ARRIVAL_HARD.min(spring.arrival * peak / SPEED_MAX);
        }
        spring.omega = std::f32::consts::PI / (spring.arrival * spring.ring());
        spring
    }

    fn ring(&self) -> f32 {
        (1.0 - self.damping * self.damping).sqrt()
    }

    /// The highest speed of a trip of `distance` from rest.
    pub(super) fn peak(&self, distance: f32) -> f32 {
        let (z, q) = (self.damping, self.ring());
        distance * std::f32::consts::PI / (self.arrival * q) * (-z / q * q.atan2(z)).exp()
    }

    fn critical(mut self) -> Self {
        self.damping = 1.0;
        self.overshoot = 0.0;
        self
    }

    /// The offset from the target after `t`, starting at `x` with speed `v`.
    fn offset(&self, x: f32, v: f32, t: f32) -> f32 {
        let (z, w) = (self.damping, self.omega);
        if z >= 1.0 {
            return (x + (v + w * x) * t) * (-w * t).exp();
        }
        let q = w * self.ring();
        (-z * w * t).exp() * (x * (q * t).cos() + (v + z * w * x) / q * (q * t).sin())
    }
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Still,
    Fading,
    Moving {
        spring: Spring,
        offset: f32,
        velocity: f32,
        size: f32,
        /// The way to the target; past it is overshoot.
        sign: f32,
    },
}

/// One indicator. It knows where it is and how fast it goes, so a new
/// target continues from there. The selection itself never waits for it.
#[derive(Debug)]
pub(super) struct Motion {
    /// `None` until the first target and after the selection went away.
    target: Option<Target>,
    pub(super) at: f32,
    pub(super) size: f32,
    pub(super) opacity: f32,
    pub(super) velocity: f32,
    phase: Phase,
    elapsed: f32,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            target: None,
            at: 0.0,
            size: 0.0,
            opacity: 0.0,
            velocity: 0.0,
            phase: Phase::Still,
            elapsed: 0.0,
        }
    }
}

impl Motion {
    pub(super) fn placed(&self) -> bool {
        self.target.is_some()
    }

    pub(super) fn moving(&self) -> bool {
        !matches!(self.phase, Phase::Still)
    }

    pub(super) fn hide(&mut self) {
        *self = Self::default();
    }

    /// The content moved by `by` under a resting coordinate system.
    pub(super) fn rebase(&mut self, by: f32) {
        self.at += by;
        if let Some(target) = &mut self.target {
            target.at += by;
        }
    }

    /// Heads for `target`. A target without usable geometry hides the
    /// indicator: it never starts from a made-up place.
    pub(super) fn aim(&mut self, target: Target, approach: Approach, reduced: bool) {
        if !target.valid() {
            return self.hide();
        }
        let known = self.placed();
        self.target = Some(target);
        self.elapsed = 0.0;
        if reduced || approach == Approach::Direct {
            return self.land(target);
        }
        match approach {
            Approach::Edge(edge) if edge.is_finite() => {
                self.at = edge.clamp(target.range.0, target.range.1);
                self.size = target.size;
                self.velocity = 0.0;
                self.opacity = 0.0;
            }
            _ if known => {}
            _ => {
                self.land(target);
                self.opacity = 0.0;
                self.phase = Phase::Fading;
                return;
            }
        }
        let distance = target.at - self.at;
        if distance.abs() > DISTANCE_MAX {
            self.at = target.at - DISTANCE_MAX.copysign(distance);
        }
        let distance = target.at - self.at;
        let sign = 1.0_f32.copysign(distance);
        let mut velocity = self.velocity.clamp(-SPEED_MAX, SPEED_MAX);
        if velocity * sign < 0.0 {
            velocity = -sign * velocity.abs().min(SPEED_BACK);
        }
        let mut spring = Spring::new(distance, target.pitch);
        if approach == Approach::Damped {
            spring = spring.critical();
        }
        self.phase = Phase::Moving {
            spring,
            offset: -distance,
            velocity,
            size: self.size,
            sign,
        };
    }

    /// Ends a trip in place.
    pub(super) fn finish(&mut self) {
        if let Some(target) = self.target {
            self.land(target);
        }
    }

    fn land(&mut self, target: Target) {
        self.at = target.at;
        self.size = target.size;
        self.opacity = 1.0;
        self.velocity = 0.0;
        self.phase = Phase::Still;
    }

    /// Moves on by `dt`; whether there is more to come.
    pub(super) fn step(&mut self, dt: f32) -> bool {
        let Some(target) = self.target else {
            return false;
        };
        self.elapsed += dt;
        let t = self.elapsed;
        match self.phase {
            Phase::Still => {}
            Phase::Fading => {
                self.opacity = (t / FADE).min(1.0);
                if self.opacity == 1.0 {
                    self.phase = Phase::Still;
                }
            }
            Phase::Moving { .. } if t >= TRAVEL_MAX => self.land(target),
            Phase::Moving {
                spring,
                offset,
                velocity,
                size,
                sign,
            } => {
                self.opacity = (self.opacity + dt / EDGE_FADE).min(1.0);
                let mut left = spring.offset(offset, velocity, t);
                if left * sign > 0.0 {
                    left = if spring.damping >= 1.0 {
                        0.0
                    } else {
                        OVERSHOOT_MAX * (left / OVERSHOOT_MAX).tanh()
                    };
                }
                let reach = SPEED_MAX * dt;
                let next = (target.at + left)
                    .clamp(self.at - reach, self.at + reach)
                    .clamp(target.range.0, target.range.1);
                if dt > 0.0 {
                    self.velocity = (next - self.at) / dt;
                }
                self.at = next;
                self.size =
                    target.size + (size - target.size) * (-t / RESIZE).exp() * (1.0 + t / RESIZE);
                if (self.at - target.at).abs() < 0.02
                    && self.velocity.abs() < 0.002
                    && (self.size - target.size).abs() < 0.05
                    && self.opacity == 1.0
                {
                    self.land(target);
                }
            }
        }
        self.moving()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(motion: &mut Motion, frame: f32, until: f32, mut seen: impl FnMut(&Motion)) {
        let mut t = 0.0;
        while t < until {
            let more = motion.step(frame);
            seen(motion);
            t += frame;
            if !more {
                break;
            }
        }
    }

    fn resting(at: f32) -> Motion {
        let mut motion = Motion::default();
        motion.aim(Target::new(at, 24.0, 25.0), Approach::Direct, false);
        motion
    }

    #[test]
    fn springs_match_the_design_samples() {
        for (distance, pitch, arrival, overshoot, damping, peak) in [
            (25.0, 25.0, 150.0, 1.2, 0.695, 0.335),
            (75.0, 25.0, 188.039, 2.078, 0.752, 0.836),
            (200.0, 25.0, 222.0, 3.394, 0.792, 1.978),
            (360.0, 25.0, 230.0, 4.0, 0.82, 3.588),
            (142.0, 142.0, 150.0, 1.2, 0.835, 2.234),
        ] {
            let spring = Spring::new(distance, pitch);
            for (got, want) in [
                (spring.arrival, arrival),
                (spring.overshoot, overshoot),
                (spring.damping, damping),
                (spring.peak(distance), peak),
            ] {
                assert!((got - want).abs() < 0.002, "{distance}/{pitch}: {spring:?}");
            }
        }
    }

    #[test]
    fn every_trip_stays_within_the_overshoot_speed_and_time_limits() {
        let mut seed = 0x2632_6326_u32;
        let mut next = |low: f32, high: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            low + (high - low) * (seed as f32 / u32::MAX as f32)
        };
        let (mut most, mut fastest) = (0.0_f32, 0.0_f32);
        for run in 0..1600 {
            let frame = 1000.0 / [30.0, 60.0, 120.0, 144.0][run % 4];
            let mut motion = resting(next(0.0, 2000.0));
            // Up to six selections, each before the last one has settled.
            let turns = 1 + run % 6;
            for turn in 0..turns {
                let target = Target::new(next(0.0, 2000.0), next(18.0, 160.0), next(24.0, 160.0));
                let before = motion.at;
                motion.aim(target, Approach::Spring, false);
                assert!((target.at - motion.at).abs() <= DISTANCE_MAX + 0.01);
                if (target.at - before).abs() <= DISTANCE_MAX {
                    assert_eq!(motion.at, before, "a new target starts where it is");
                }
                let sign = 1.0_f32.copysign(target.at - motion.at);
                let mut last = motion.at;
                let limit = if turn + 1 == turns {
                    TRAVEL_MAX + frame
                } else {
                    next(0.0, 200.0)
                };
                let mut t = 0.0;
                while t < limit && motion.step(frame) {
                    t += frame;
                    assert!(motion.at.is_finite() && motion.size.is_finite());
                    fastest = fastest.max((motion.at - last).abs() / frame);
                    most = most.max((motion.at - target.at) * sign);
                    last = motion.at;
                }
                if turn + 1 == turns {
                    assert!(!motion.moving(), "settled by the deadline");
                    assert_eq!((motion.at, motion.size), (target.at, target.size));
                    assert_eq!((motion.velocity, motion.opacity), (0.0, 1.0));
                }
            }
        }
        assert!(most > 1.0 && most <= OVERSHOOT_MAX, "overshoot {most}");
        assert!(
            fastest > 3.0 && fastest <= SPEED_MAX + 0.001,
            "speed {fastest}"
        );
    }

    #[test]
    fn a_retarget_keeps_position_and_speed_and_brakes_a_reversal() {
        let mut motion = resting(0.0);
        motion.aim(Target::new(300.0, 24.0, 25.0), Approach::Spring, false);
        run(&mut motion, 8.0, 64.0, |_| {});
        let (at, velocity) = (motion.at, motion.velocity);
        assert!(at > 0.0 && at < 300.0 && velocity > SPEED_BACK);
        motion.aim(Target::new(325.0, 24.0, 25.0), Approach::Spring, false);
        assert_eq!(motion.at, at);
        motion.step(1.0);
        assert!(
            (motion.velocity - velocity).abs() < 0.1 * velocity,
            "{velocity} became {}",
            motion.velocity
        );

        motion.aim(Target::new(0.0, 24.0, 25.0), Approach::Spring, false);
        let at = motion.at;
        let mut furthest = at;
        run(&mut motion, 4.0, TRAVEL_MAX + 4.0, |m| {
            furthest = furthest.max(m.at)
        });
        assert!(furthest > at && furthest - at < 40.0, "{at} to {furthest}");
        assert_eq!(motion.at, 0.0);
    }

    #[test]
    fn unknown_far_and_offscreen_origins_never_cross_the_list() {
        let target = Target::new(900.0, 24.0, 25.0);
        let mut motion = Motion::default();
        motion.aim(target, Approach::Spring, false);
        assert_eq!((motion.at, motion.opacity), (900.0, 0.0));
        run(&mut motion, 10.0, 500.0, |m| assert_eq!(m.at, 900.0));
        assert_eq!(motion.opacity, 1.0);

        let mut motion = resting(0.0);
        motion.aim(target, Approach::Spring, false);
        assert_eq!(motion.at, 540.0);

        let mut motion = resting(0.0);
        motion.aim(target, Approach::Edge(776.0), false);
        assert_eq!((motion.at, motion.opacity), (776.0, 0.0));
        run(&mut motion, 10.0, 500.0, |m| assert!(m.at >= 776.0));
        assert_eq!((motion.at, motion.opacity), (900.0, 1.0));

        for bad in [f32::NAN, f32::INFINITY] {
            let mut motion = resting(10.0);
            motion.aim(Target::new(bad, 24.0, 25.0), Approach::Spring, false);
            assert_eq!((motion.placed(), motion.opacity), (false, 0.0));
            assert!(!motion.step(16.0));
            // An unusable edge is an unknown origin.
            motion.aim(target, Approach::Edge(bad), false);
            assert_eq!((motion.at, motion.opacity), (900.0, 0.0));
        }
    }

    #[test]
    fn reduced_motion_lands_at_once_even_in_the_middle_of_a_trip() {
        for approach in [
            Approach::Spring,
            Approach::Damped,
            Approach::Direct,
            Approach::Edge(0.0),
        ] {
            let mut motion = resting(0.0);
            motion.aim(Target::new(200.0, 24.0, 25.0), Approach::Spring, false);
            motion.step(32.0);
            motion.aim(Target::new(75.0, 30.0, 25.0), approach, true);
            assert_eq!((motion.at, motion.size, motion.opacity), (75.0, 30.0, 1.0));
            assert!(!motion.moving() && motion.velocity == 0.0);
        }
    }

    #[test]
    fn the_damped_approach_never_passes_its_target_or_the_range() {
        for start in [0.0, 80.0, 300.0] {
            let mut motion = resting(start);
            let target = Target {
                range: (0.0, 140.0),
                ..Target::new(140.0, 60.0, 60.0)
            };
            motion.aim(target, Approach::Damped, false);
            let sign = 1.0_f32.copysign(140.0 - start);
            run(&mut motion, 7.0, 430.0, |m| {
                assert!((m.at - 140.0) * sign <= 0.0, "{start}: {}", m.at)
            });
            assert_eq!(motion.at, 140.0);
        }
        // The first row's overshoot stays inside the list.
        let mut motion = resting(100.0);
        motion.aim(Target::new(0.0, 24.0, 25.0), Approach::Spring, false);
        run(&mut motion, 8.0, 430.0, |m| assert!(m.at >= 0.0));
    }
}
