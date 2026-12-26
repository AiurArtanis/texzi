//! Motion belongs to the mounted window, never to a clipboard or insertion
//! request. Keep the live editor and keyboard sink mounted throughout.
mod geometry;
#[cfg(test)]
mod tests;

use super::*;
use geometry::{Axis, Pose, Surface, progress, ribbon_phase};
use nsh_core::{
    ClipInset, PointerEvents, TransformOrigin,
    element::{reduce_motion, tokens},
    time::now,
};

pub(super) struct Motion {
    axis: Cell<Axis>,
    closing_revision: Cell<u64>,
    pub(super) folding: Signal<bool>,
}

impl Motion {
    pub(super) fn new() -> Self {
        Self {
            axis: Cell::new(Axis::default()),
            closing_revision: Cell::new(0),
            folding: signal(false),
        }
    }

    pub(super) fn prepare(&self, anchor: Option<(f32, f32)>, center: (f32, f32)) {
        self.axis.set(Axis::new(anchor, center));
        self.folding.set(false);
    }

    pub(super) fn folding(&self) -> bool {
        self.folding.get()
    }
}

fn surface() -> Surface {
    let t = tokens();
    if t.number("workbench-high-contrast") == Some(1.) || t.number("shell-wash") == Some(0.) {
        Surface::Accessible
    } else if t.number("workbench-mica") == Some(1.) {
        Surface::Glass
    } else {
        Surface::Paper
    }
}

impl Blitz {
    // The writer calls this only once an insert was positively acknowledged.
    #[cfg(windows)]
    pub(super) fn verified_close(self: &Rc<Self>, revision: u64) {
        self.motion.closing_revision.set(revision);
        self.motion.folding.set(true);
    }

    pub(super) fn origami_sheet(self: &Rc<Self>, content: View, opening: Signal<bool>) -> View {
        let axis = self.motion.axis.get();
        let folding = self.motion.folding;
        let p = signal(if opening.get_untracked() { 0. } else { 1. });
        let weak = Rc::downgrade(self);
        effect(move || {
            let reverse = folding.get();
            let duration = untracked(surface).duration(reverse, reduce_motion());
            let start = now();
            let from = p.get_untracked();
            let weak = weak.clone();
            // Closing changes the effect owner and cancels any incoming
            // animation. A timer also closes a backgrounded draft if frames
            // stop after focus has already returned to the target.
            if reverse {
                opening.set(false);
                spawn(async move {
                    if !duration.is_zero() {
                        timer(duration).await;
                    }
                    if let Some(blitz) = weak.upgrade()
                        && blitz.motion.folding.get_untracked()
                    {
                        blitz.motion.folding.set(false);
                        // A queued IME/owner transaction can land after the positive
                        // reply even with the visible editor already read-only.
                        let current = blitz.source.snapshot().ok().map(|s| s.revision);
                        let sent = blitz.motion.closing_revision.get();
                        if !blitz.gate.busy() && current == Some(sent) {
                            #[cfg(windows)]
                            blitz.completed.set(Some((sent, false)));
                            blitz.close_draft();
                        } else {
                            p.set(1.);
                            blitz
                                .warning
                                .set(Some(if current.is_some_and(|rev| rev != sent) {
                                    DraftWarning::PreviousInserted
                                } else {
                                    DraftWarning::Changed
                                }));
                        }
                    }
                });
            } else if !opening.get_untracked() {
                return;
            }
            if duration.is_zero() {
                p.set(if reverse { 0. } else { 1. });
                opening.set(false);
                return;
            }
            spawn(async move {
                loop {
                    let elapsed = next_frame().await.saturating_duration_since(start);
                    let value = progress(elapsed, duration, reverse);
                    p.set(if reverse {
                        from * value
                    } else {
                        from + (1. - from) * value
                    });
                    if elapsed >= duration {
                        opening.set(false);
                        break;
                    }
                }
            });
        });
        let pose = computed(move || axis.pose(p.get(), surface()));
        let origin = pivot(axis.origin());
        let face = sheet_face(content, pose, p, axis);
        // NSH orders scale before 3D rotation on a single node. Split the
        // transforms so scale applies in paper coordinates, then Z, Y/X.
        let scaled = view()
            .size_full()
            .transform_origin(origin)
            .rotate(move || deg(pose.get().angles.2))
            .scale_x(move || pose.get().scale.0)
            .scale_y(move || pose.get().scale.1)
            .child(face);
        let tilted = view()
            .size_full()
            .test_id("texzi.blitz.fold")
            .transform_origin(origin)
            .translate_x(move || px(pose.get().shift.0))
            .translate_y(move || px(pose.get().shift.1))
            .rotate_x(move || deg(pose.get().angles.0))
            .rotate_y(move || deg(pose.get().angles.1))
            .opacity(move || pose.get().opacity)
            .child(scaled);
        view().size_full().perspective(px(960.)).child(tilted)
    }
}

fn pivot((x, y): (f32, f32)) -> TransformOrigin {
    TransformOrigin {
        x: relative(x),
        y: relative(y),
        z: px(0.),
    }
}

fn sheet_face(content: View, pose: Memo<Pose>, p: Signal<f32>, axis: Axis) -> View {
    let (right, bottom) = axis.corner();
    let corner = pivot((if right { 1. } else { 0. }, if bottom { 1. } else { 0. }));
    let bevel = view()
        .test_id("texzi.blitz.bevel")
        .accessible(false)
        .pointer_events(PointerEvents::None)
        .absolute()
        .style_when(right, |s| s.right(px(0.)))
        .style_when(!right, |s| s.left(px(0.)))
        .style_when(bottom, |s| s.bottom(px(0.)))
        .style_when(!bottom, |s| s.top(px(0.)))
        .w(move || px(pose.get().cut))
        .h(move || px(pose.get().cut))
        .bg(|| color("surface-recessed"))
        .border(px(1.))
        .border_color(|| color("seam-strong"))
        .opacity(move || pose.get().bevel);

    let glass = move || surface() == Surface::Glass && p.get() < 1.;
    let paper = content
        .size_full()
        .overflow_hidden()
        .rounded(move || px(pose.get().radius))
        .bg(move || {
            let paper = color("paper");
            if glass() {
                AdaptiveColor::new(paper.light.alpha(0.84), paper.dark.alpha(0.84))
            } else {
                paper
            }
        })
        .style_when(glass, |s| s.backdrop_blur(px(18.)).backdrop_saturate(1.18))
        .border(|| {
            px(if surface() == Surface::Accessible {
                1.5
            } else {
                1.
            })
        })
        .border_color(|| {
            color(if surface() == Surface::Accessible {
                "ink-2"
            } else {
                "seam-strong"
            })
        })
        .child(bevel);

    // A rotated clip with the exact inverse on its content is a diagonal
    // half-plane in sheet coordinates. Only one edge is inset, by cut/√2.
    // NSH applies the same clip and transforms when hit testing descendants.
    let angle = if right == bottom { -45. } else { 45. };
    let cut = move || pose.get().cut > 0.;
    let inner = view()
        .size_full()
        .transform_origin(corner)
        .style_when(cut, move |s| s.rotate(deg(-angle)))
        .child(paper);
    view()
        .test_id("texzi.blitz.cut")
        .size_full()
        .transform_origin(corner)
        .style_when(cut, move |s| {
            s.rotate(deg(angle)).clip_path(move || {
                let edge = px(pose.get().cut * std::f32::consts::FRAC_1_SQRT_2);
                let clip = ClipInset::new().inset(px(-65536.));
                if bottom {
                    clip.bottom(edge)
                } else {
                    clip.top(edge)
                }
            })
        })
        .child(inner)
}

pub(super) fn ribbon(opening: Signal<bool>, sending: Signal<bool>) -> View {
    let phase = signal(-0.6_f32);
    let alpha = signal(0_f32);
    effect(move || {
        let active = opening.get() || sending.get();
        if reduce_motion() {
            phase.set(0.);
            alpha.set(if active { 1. } else { 0. });
            return;
        }
        if !active && alpha.get_untracked() == 0. {
            return;
        }
        let start = now();
        if active {
            alpha.set(1.);
        }
        spawn(async move {
            loop {
                let elapsed = next_frame().await.saturating_duration_since(start);
                if active {
                    phase.set(ribbon_phase(elapsed));
                } else {
                    let opacity = (1. - elapsed.as_secs_f32() / 0.16).max(0.);
                    alpha.set(opacity);
                    if opacity == 0. {
                        break;
                    }
                }
            }
        });
    });
    view()
        .test_id("texzi.blitz.ribbon")
        .h(px(3.))
        .flex_shrink_0()
        .overflow_hidden()
        .pointer_events(PointerEvents::None)
        .accessible(false)
        .opacity(move || alpha.get())
        .child(
            crate::origami::ribbon(view())
                .w(|| relative(if reduce_motion() { 1. } else { 0.48 }))
                .h(|| px(if reduce_motion() { 1. } else { 3. }))
                .rounded(px(3.))
                .translate_x(move || relative(phase.get())),
        )
}
