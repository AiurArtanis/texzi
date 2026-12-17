//! A fixed spatial axis for the lifetime of one draft window. The return
//! traversal reverses the time parameter, never the source or the tilt.
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Axis {
    dx: f32,
    dy: f32,
    nx: f32,
    ny: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    Glass,
    Paper,
    Accessible,
}

impl Surface {
    pub(super) fn duration(self, reverse: bool, reduced: bool) -> Duration {
        Duration::from_millis(if reduced {
            0
        } else if self == Self::Accessible {
            180
        } else if reverse {
            250
        } else {
            270
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pose {
    pub shift: (f32, f32),
    pub scale: (f32, f32),
    pub angles: (f32, f32, f32),
    pub cut: f32,
    pub bevel: f32,
    pub radius: f32,
    pub opacity: f32,
}

impl Axis {
    pub(super) fn new(anchor: Option<(f32, f32)>, (wx, wy): (f32, f32)) -> Self {
        let Some((x, y)) = anchor else {
            return Self::default();
        };
        let (dx, dy) = (x - wx, y - wy);
        let len = dx.hypot(dy);
        if !len.is_finite() || len == 0.0 {
            return Self::default();
        }
        Self {
            dx,
            dy,
            nx: dx / len,
            ny: dy / len,
        }
    }

    pub(super) fn origin(self) -> (f32, f32) {
        let at = |n: f32| (0.5 + 0.5 * n).clamp(0., 1.);
        (at(self.nx), at(self.ny))
    }

    pub(super) fn corner(self) -> (bool, bool) {
        (self.nx >= 0., self.ny >= 0.)
    }

    pub(super) fn pose(self, p: f32, surface: Surface) -> Pose {
        let inv = 1. - p;
        let (rx, ry) = match surface {
            Surface::Glass => (11., 10.),
            Surface::Paper => (8., 6.),
            Surface::Accessible => (0., 0.),
        };
        let accessible = surface == Surface::Accessible;
        let cut = if accessible || (self.nx == 0. && self.ny == 0.) {
            0.
        } else {
            (28. * inv.powf(0.82)).round()
        };
        Pose {
            shift: if accessible {
                (0., 0.)
            } else {
                (self.dx * 0.42 * inv, self.dy * 0.42 * inv)
            },
            scale: if accessible {
                (1., 1.)
            } else {
                (1. - 0.92 * inv, 1. - 0.86 * inv)
            },
            angles: (
                rx * self.ny * inv,
                -ry * self.nx * inv,
                if accessible {
                    0.
                } else {
                    2. * self.nx * self.ny * inv
                },
            ),
            cut,
            bevel: if cut > 1. {
                ((std::f32::consts::PI * p).sin() * 1.15).min(1.)
            } else {
                0.
            },
            radius: if accessible { 12. } else { 12. + 10. * inv },
            opacity: (0.18 + 0.92 * p.powf(0.62)).min(1.),
        }
    }
}

// Invert the monotone x component of a CSS timing function, including near
// its flat endpoints. Two frame clocks use the same evaluator.
fn cubic(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    if x <= 0. || x >= 1. {
        return x.clamp(0., 1.);
    }
    let at = |t: f32, a: f32, b: f32| {
        let s = 1. - t;
        t * (3. * s * (s * a + t * b) + t * t)
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let t = (lo + hi) * 0.5;
        if at(t, x1, x2) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    at((lo + hi) * 0.5, y1, y2).clamp(0., 1.)
}

pub(super) fn progress(elapsed: Duration, duration: Duration, reverse: bool) -> f32 {
    let phase = if elapsed >= duration {
        1.
    } else {
        elapsed.as_secs_f32() / duration.as_secs_f32()
    };
    // 1 - cubic-bezier(.64,0,.78,0)(phase)
    cubic(if reverse { 1. - phase } else { phase }, 0.22, 1., 0.36, 1.)
}

pub(super) fn ribbon_phase(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / 1.05).fract() * 2.;
    let v = cubic(t.fract(), 0.4, 0., 0.2, 1.);
    if t < 1. {
        -0.6 + 1.45 * v
    } else {
        0.85 + 1.35 * v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Surface::*;

    #[test]
    fn caret_mirrors_origin_tilt_and_cut_and_returns_on_identical_axis() {
        for x in [-3_f32, 3.] {
            for y in [-4_f32, 4.] {
                let axis = Axis::new(Some((x - 100., y + 40.)), (-100., 40.));
                assert_eq!(axis.corner(), (x > 0., y > 0.));
                let (ox, oy) = axis.origin();
                assert!((ox - (0.5 + x / 10.)).abs() < 0.0001);
                assert!((oy - (0.5 + y / 10.)).abs() < 0.0001);
                let folded = axis.pose(0., Glass);
                assert_eq!(folded.cut, 28.);
                assert_eq!(folded.angles.0.signum(), y.signum());
                assert_eq!(folded.angles.1.signum(), -x.signum());
                assert_eq!(folded.angles.2.signum(), (x * y).signum());
                assert_eq!(axis.pose(1., Paper), axis.pose(1., Glass));
                for i in 0..=10 {
                    let forward = progress(
                        Duration::from_millis(i * 27),
                        Glass.duration(false, false),
                        false,
                    );
                    let reverse = progress(
                        Duration::from_millis((10 - i) * 25),
                        Glass.duration(true, false),
                        true,
                    );
                    assert!((forward - reverse).abs() < 0.00001);
                }
            }
        }
    }

    #[test]
    fn accessible_surface_and_reduced_motion_never_wait_for_a_cut() {
        let axis = Axis::new(Some((10., 0.)), (0., 0.));
        assert_eq!(axis.pose(0., Paper).angles.1, -6.);
        assert_eq!(axis.pose(0., Glass).angles.1, -10.);
        let face = axis.pose(0.42, Accessible);
        assert_eq!(
            (face.cut, face.angles, face.scale),
            (0., (0., 0., 0.), (1., 1.))
        );
        for reverse in [false, true] {
            assert_eq!(
                Accessible.duration(reverse, false),
                Duration::from_millis(180)
            );
            for surface in [Accessible, Paper, Glass] {
                let d = surface.duration(reverse, true);
                assert_eq!(d, Duration::ZERO);
                assert_eq!(
                    progress(Duration::ZERO, d, reverse),
                    if reverse { 0. } else { 1. }
                );
            }
        }
        assert_eq!(Axis::new(None, (0., 0.)).origin(), (0.5, 0.5));
        assert_eq!(Axis::new(Some((1., 2.)), (1., 2.)).pose(0., Glass).cut, 0.);
    }
}
