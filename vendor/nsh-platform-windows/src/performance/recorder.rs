//! The recorder belongs to one Surface. Only a successful main-window draw
//! returns its Frame to the swap-chain submission path.
use std::collections::VecDeque;

#[derive(Default)]
pub(crate) struct Recorder {
    cjk: bool,
    readable: bool,
    pending: Option<(i64, &'static str)>,
    sequence: u64,
}

#[derive(Default)]
pub(crate) struct Frame {
    cjk: bool,
    body: bool,
    row: Option<&'static str>,
    sequence: u64,
}

impl Frame {
    pub(crate) fn painted(&mut self, text: &str) {
        if text.len() > 256 {
            return;
        }
        let text = text.trim_matches('\u{200b}');
        if self.cjk {
            self.body |= text == "TEXZI-CJK-BODY";
            if text == "中TEXZI-CJK-BODY" {
                self.row = Some("present");
            }
            return;
        }
        self.body |= text == "TEXZI-STARTUP-BODY";
        match text {
            "~# TEXZI-STARTUP-HEADING" => self.row = Some("source"),
            "# ~TEXZI-STARTUP-HEADING" => self.row = Some("heading"),
            "~TEXZI-LARGE-BODY...." => self.row = Some("large"),
            _ => {}
        }
    }
}

impl Recorder {
    pub(crate) fn cjk() -> Self {
        Self {
            cjk: true,
            ..Self::default()
        }
    }

    pub(crate) fn input(
        &mut self,
        text: &str,
        ime: bool,
        start: i64,
        mut emit: impl FnMut(&str, i64, i64),
    ) {
        self.sequence = self.sequence.wrapping_add(1);
        if let Some((before, _)) = self.pending.take() {
            emit("superseded", before, start);
        }
        if self.cjk {
            if text == "中" && self.sequence == 1 && self.readable {
                let kind = if ime { "cjk_ime" } else { "cjk_change" };
                self.pending = Some((start, kind));
                emit(kind, start, start);
            } else {
                emit("foreign", 0, start);
            }
        } else if text == "~" {
            let kind = if ime { "ime" } else { "change" };
            self.pending = Some((start, kind));
            emit(kind, start, start);
        }
    }

    pub(crate) fn frame(&self) -> Frame {
        Frame {
            cjk: self.cjk,
            sequence: self.sequence,
            ..Frame::default()
        }
    }

    pub(crate) fn presented(
        &mut self,
        frame: Frame,
        end: i64,
        mut emit: impl FnMut(&str, i64, i64),
    ) {
        if frame.body && !self.readable {
            self.readable = true;
            emit(if self.cjk { "cjk_body" } else { "body" }, 0, end);
        }
        if frame.sequence == self.sequence
            && let Some(row) = frame.row
            && let Some((start, kind)) = self.pending.take()
        {
            if kind == "cjk_change" {
                emit("cjk_present", start, end);
            } else {
                emit(&format!("{kind}_{row}"), start, end);
            }
        }
    }
}

/// Pending host offsets in one direction. The editor can paint an older
/// offset after the hit layer has moved again, or coalesce several requests.
#[derive(Clone, Default)]
pub(crate) struct Motion {
    last: Option<i64>,
    pending: VecDeque<f32>,
    committed: Option<(f32, f32)>,
    shown: f32,
    scale: f32,
    requested: f32,
}

impl Motion {
    pub(crate) fn commit(&mut self, raw: Option<f32>, painted: f32) {
        self.committed = raw.map(|y| {
            // A later request must not retroactively authenticate this batch.
            (
                if self.pending.contains(&y) {
                    y
                } else {
                    f32::NAN
                },
                painted,
            )
        });
    }

    pub(crate) fn settled(&self) -> bool {
        self.pending.is_empty()
    }

    pub(crate) fn bind_scale(&mut self, scale: f32) -> bool {
        self.scale = scale;
        scale.is_finite() && scale > 0.
    }

    pub(crate) fn same_scale(&self, scale: f32) -> bool {
        self.scale == scale
    }

    // NSH rounds each absolute edge to a device pixel. Without the
    // unrounded parent origin only the two adjacent pixels are possible.
    fn matches_pixel(&self, requested: f32, painted: f32) -> bool {
        let scale = f64::from(self.scale);
        let pixels = f64::from(requested) * scale;
        [pixels.floor(), pixels.ceil()]
            .into_iter()
            .any(|px| (px / scale) as f32 == painted)
    }

    pub(crate) fn requested(&self) -> f32 {
        self.requested
    }

    fn active(&self, tick: i64, frequency: i64) -> bool {
        self.last
            .is_some_and(|last| tick >= last && (tick - last).saturating_mul(4) < frequency)
    }

    pub(crate) fn notch(&mut self, tick: i64, frequency: i64) -> &'static str {
        let continuing = self.active(tick, frequency);
        if !self.pending.is_empty() {
            return "interrupted";
        }
        self.last = Some(tick);
        if continuing { "notch" } else { "wheel" }
    }

    #[cfg(test)]
    fn moved(&mut self, y: f32, tick: i64, frequency: i64) -> Option<&'static str> {
        self.request(y, tick, frequency).map(|(kind, _)| kind)
    }

    pub(crate) fn request(
        &mut self,
        y: f32,
        tick: i64,
        frequency: i64,
    ) -> Option<(&'static str, &'static str)> {
        if !self.active(tick, frequency) {
            return Some(("foreign", "expired"));
        }
        if !y.is_finite() {
            return Some(("foreign", "invalid"));
        }
        if y <= self.requested {
            return Some(("foreign", "non_forward"));
        }
        if self.pending.len() >= 256 {
            return Some(("foreign", "queue_full"));
        }
        self.requested = y;
        // Forward requests between a submitted fractional offset and its
        // already painted pixel cannot advance that pixel. Keep the raw
        // high-water mark for direction checks, but never open a motion
        // for this tail. A different paint still has to match a request.
        if self.pending.is_empty() && y <= self.shown && self.matches_pixel(y, self.shown) {
            return None;
        }
        self.pending.push_back(y);
        (self.pending.len() == 1).then_some(("motion", "pending"))
    }

    // Called immediately before decide. Only a successful advancing
    // scroll_more for this raw witness can leave one unpaintable fraction.
    pub(super) fn straddles_endpoint(&self, painted: f32) -> bool {
        let Some((raw, frame)) = self.committed else {
            return false;
        };
        let Some(&tail) = self.pending.back() else {
            return false;
        };
        frame == painted
            && raw < tail
            && tail < painted
            && self.matches_pixel(tail, painted)
            && self.pending.len() >= 2
            && self.pending[self.pending.len() - 2] == raw
    }

    pub(super) fn close_endpoint(
        &mut self,
        presented: i64,
        tick: i64,
        frequency: i64,
        y: f32,
        position: Option<f32>,
        scale: f32,
    ) -> bool {
        if tick <= presented
            || !self.active(tick, frequency)
            || !self.same_scale(scale)
            || self.committed.is_some()
            || self.pending.len() != 1
            || self.pending.front() != Some(&self.requested)
            || y != self.shown
            || position != Some(y)
            || self.requested >= y
            || !self.matches_pixel(self.requested, y)
        {
            return false;
        }
        self.pending.pop_front();
        self.requested = y;
        true
    }

    pub(crate) fn submit(
        &mut self,
        painted: f32,
        tick: i64,
        frequency: i64,
    ) -> Option<&'static str> {
        self.decide(painted, tick, frequency).map(|(kind, _)| kind)
    }

    pub(crate) fn decide(
        &mut self,
        painted: f32,
        tick: i64,
        frequency: i64,
    ) -> Option<(&'static str, &'static str)> {
        if painted == self.shown {
            return None; // A repaint cannot consume a pending move.
        }
        if !self.active(tick, frequency) {
            return Some(("unmatched", "expired"));
        }
        if !painted.is_finite() {
            return Some(("unmatched", "invalid"));
        }
        if painted < self.shown {
            return Some(("unmatched", "reverse"));
        }
        // The same commit must identify an actual queued request and its
        // rounded frame. Without this witness retain the original rejection.
        let (index, reason) = if let Some((raw, frame)) = self.committed {
            if frame != painted || !self.matches_pixel(raw, painted) {
                return Some(("unmatched", "frame"));
            }
            let Some(i) = self.pending.iter().position(|&v| v == raw) else {
                return Some(("unmatched", "no_candidate"));
            };
            // The last animation tick can arrive before Present confirms a
            // rounded-up frame. Treat its exact endpoint as already shown,
            // just as request() does when that tick arrives after Present.
            // Require this batch's raw witness and exactly one such tail.
            let through = if raw < painted
                && i + 2 == self.pending.len()
                && self.pending.back() == Some(&painted)
            {
                i + 1
            } else {
                i
            };
            (through, if raw == painted { "exact" } else { "pixel" })
        } else if let Some(i) = self.pending.iter().position(|&v| v == painted) {
            (i, "exact")
        } else {
            let mut near = self
                .pending
                .iter()
                .enumerate()
                .filter(|(_, v)| self.matches_pixel(**v, painted));
            let Some((i, _)) = near.next() else {
                return Some(("unmatched", "no_candidate"));
            };
            if near.next().is_some() {
                return Some(("unmatched", "ambiguous"));
            }
            (i, "pixel")
        };
        self.committed = None;
        self.pending.drain(..=index);
        self.shown = painted;
        Some((
            if self.pending.is_empty() {
                "scroll"
            } else {
                "scroll_more"
            },
            reason,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn only_complete_marker_rows_match() {
        let mut frame = Frame::default();
        for wrong in [
            "# TEXZI~STARTUP-HEADING",
            "# TEXZI-STARTUP-HEADING~",
            "~TEXZI-STARTUP-BODY",
            "~TEXZI-LARGE-BODY",
            "~TEXZI-LARGE-BODY...",
            "~TEXZI-LARGE-BODY.....",
        ] {
            frame.painted(wrong);
            assert_eq!(frame.row, None);
        }
        frame.painted("# ~TEXZI-STARTUP-HEADING");
        assert_eq!(frame.row, Some("heading"));
        frame.painted("~TEXZI-LARGE-BODY....");
        assert_eq!(frame.row, Some("large"));
    }

    #[test]
    fn stale_failed_and_other_surface_frames_cannot_finish_the_edit() {
        let mut first = Recorder::default();
        let mut second = Recorder::default();
        let mut events = vec![];
        let mut collect = |kind: &str, a, b| events.push((kind.to_owned(), a, b));
        first.input("~", false, 11, &mut collect);
        let mut old = first.frame();
        old.painted("~# TEXZI-STARTUP-HEADING");
        first.input("~", false, 12, &mut collect);
        first.presented(old, 15, &mut collect);
        for r in [&mut first, &mut second] {
            let mut frame = r.frame();
            frame.painted("~# TEXZI-STARTUP-HEADING");
            if r.pending.is_none() {
                r.presented(frame, 18, &mut collect);
            }
            // The first draw failed. Discard it instead of presenting.
        }
        let mut wrong = first.frame();
        wrong.painted("~");
        first.presented(wrong, 20, &mut collect);
        let mut right = first.frame();
        right.painted("~# TEXZI-STARTUP-HEADING");
        first.presented(right, 25, &mut collect);
        first.presented(first.frame(), 30, &mut collect);
        assert_eq!(events.len(), 4);
        assert_eq!(events[3], ("change_source".into(), 12, 25));
    }

    #[test]
    fn delay_before_loading_and_during_motion_reaches_the_recorder() {
        let mut r = Recorder::default();
        let start = Instant::now();
        let now = || start.elapsed().as_millis() as i64;
        let mut events = vec![];
        let mut collect = |kind: &str, _, b| events.push((kind.to_owned(), b));
        let mut frame = r.frame();
        frame.painted("loading");
        r.presented(frame, now(), &mut collect);
        std::thread::sleep(Duration::from_millis(45));
        let mut frame = r.frame();
        frame.painted("TEXZI-STARTUP-BODY");
        r.presented(frame, now(), &mut collect);
        let mut motion = Motion::default();
        assert_eq!(motion.notch(now(), 1000), "wheel");
        assert_eq!(motion.moved(8., now(), 1000), Some("motion"));
        assert_eq!(motion.submit(8., now(), 1000), Some("scroll"));
        let first = now();
        assert_eq!(motion.moved(18., now(), 1000), Some("motion"));
        std::thread::sleep(Duration::from_millis(45));
        assert_eq!(motion.submit(18., now(), 1000), Some("scroll"));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "body");
        assert!(events[0].1 >= 40 && now() - first >= 40);
    }

    #[test]
    fn delayed_paint_is_counted_but_coalesced_requests_and_repaints_are_not() {
        for delayed in [true, false] {
            let mut m = Motion::default();
            assert!(m.bind_scale(1.));
            assert_eq!(m.notch(100, 1000), "wheel");
            assert_eq!(m.moved(8., 101, 1000), Some("motion"));
            assert_eq!(m.submit(8., 102, 1000), Some("scroll"));
            assert_eq!(m.moved(16., 103, 1000), Some("motion"));
            assert_eq!(m.moved(32., 104, 1000), None);
            assert_eq!(m.requested(), 32.);
            assert_eq!(m.submit(8., 105, 1000), None);
            if delayed {
                assert_eq!(m.submit(16., 106, 1000), Some("scroll_more"));
                assert_eq!(m.submit(16., 107, 1000), None);
            }
            assert_eq!(m.submit(32., 108, 1000), Some("scroll"));
            assert_eq!(m.submit(32., 109, 1000), None);
            assert_eq!(m.submit(16., 110, 1000), Some("unmatched"));
        }
    }

    #[test]
    fn verdicts_preserve_all_rejected_offsets_until_a_proven_present() {
        let mut m = Motion::default();
        assert!(m.bind_scale(1.));
        assert_eq!(m.notch(0, 1000), "wheel");
        assert_eq!(m.moved(4.1, 1, 1000), Some("motion"));
        assert_eq!(m.moved(4.8, 2, 1000), None);
        for (y, why) in [
            (f32::NAN, "invalid"),
            (-1., "reverse"),
            (7., "no_candidate"),
            (5., "ambiguous"),
        ] {
            assert_eq!(m.decide(y, 3, 1000), Some(("unmatched", why)));
            assert!(!m.settled());
        }
        assert_eq!(
            m.clone().decide(5., 250, 1000),
            Some(("unmatched", "expired"))
        );
        assert_eq!(m.moved(5., 4, 1000), None);
        assert_eq!(m.decide(5., 5, 1000), Some(("scroll", "exact")));
        assert_eq!(m.decide(5., 6, 1000), None);
        assert!(m.settled());
        assert_eq!(m.moved(8.1, 7, 1000), Some("motion"));
        assert_eq!(m.moved(12., 8, 1000), None);
        assert_eq!(m.decide(8., 9, 1000), Some(("scroll_more", "pixel")));
        assert_eq!(m.decide(12., 10, 1000), Some(("scroll", "exact")));
    }

    #[test]
    fn rounded_neighbours_require_the_same_batch_and_exact_queued_offset() {
        for scale in [1., 1.25, 1.5, 2.] {
            let mut m = Motion::default();
            m.bind_scale(scale);
            m.notch(0, 1000);
            let first = 4.1 / scale;
            let second = 4.8 / scale;
            let pixel = 5. / scale;
            assert_eq!(m.moved(first, 1, 1000), Some("motion"));
            assert_eq!(m.moved(second, 2, 1000), None);
            assert_eq!(m.decide(pixel, 3, 1000), Some(("unmatched", "ambiguous")));
            let mut delayed = m.clone();
            delayed.commit(Some(first), pixel);
            assert_eq!(delayed.submit(pixel, 4, 1000), Some("scroll_more"));
            assert!(!delayed.settled());
            assert_eq!(delayed.submit(pixel, 5, 1000), None);
            delayed.commit(Some(first), 6. / scale);
            assert_eq!(delayed.submit(6. / scale, 6, 1000), Some("unmatched"));
            assert!(!delayed.settled());

            let mut late = m.clone();
            late.commit(Some(pixel), pixel);
            late.moved(pixel, 4, 1000);
            assert_eq!(late.submit(pixel, 5, 1000), Some("unmatched"));
            assert!(!late.settled());
            m.commit(Some(second), pixel);
            assert_eq!(m.clone().submit(6. / scale, 6, 1000), Some("unmatched"));
            assert_eq!(m.clone().submit(pixel, 250, 1000), Some("unmatched"));
            assert_eq!(m.submit(pixel, 7, 1000), Some("scroll"));
            assert!(m.settled());
            assert_eq!(m.submit(pixel, 8, 1000), None);
        }
    }

    #[test]
    fn request_failures_do_not_enqueue_foreign_offsets() {
        let mut m = Motion::default();
        assert_eq!(m.request(1., 0, 1000), Some(("foreign", "expired")));
        m.notch(1, 1000);
        assert_eq!(
            m.request(f32::INFINITY, 2, 1000),
            Some(("foreign", "invalid"))
        );
        assert_eq!(m.request(0., 2, 1000), Some(("foreign", "non_forward")));
        for i in 1..=256 {
            assert_eq!(
                m.request(i as f32, 3, 1000),
                (i == 1).then_some(("motion", "pending"))
            );
        }
        assert_eq!(m.request(257., 3, 1000), Some(("foreign", "queue_full")));
        assert_eq!(m.requested(), 256.);
    }

    #[test]
    fn reject_unarmed_reverse_stale_or_ambiguous_offsets() {
        let mut m = Motion::default();
        assert!(m.bind_scale(1.));
        assert_eq!(m.moved(1., 1, 1000), Some("foreign"));
        assert_eq!(m.notch(100, 1000), "wheel");
        assert_eq!(m.notch(349, 1000), "notch");
        assert_eq!(m.notch(600, 1000), "wheel");
        assert_eq!(m.moved(4.1, 601, 1000), Some("motion"));
        assert_eq!(m.moved(3., 602, 1000), Some("foreign"));
        assert_eq!(m.moved(4.8, 603, 1000), None);
        assert_eq!(m.submit(5., 604, 1000), Some("unmatched"));
        assert_eq!(m.notch(605, 1000), "interrupted");
        assert_eq!(m.submit(5., 850, 1000), Some("unmatched"));
    }

    #[test]
    fn exact_wheel_endpoint_can_arrive_before_its_rounded_present() {
        for scale in [1., 1.25, 1.5, 2.] {
            for before in [false, true] {
                let mut m = Motion::default();
                assert!(m.bind_scale(scale));
                assert_eq!(m.notch(0, 1000), "wheel");
                assert_eq!(m.moved(47.8, 140, 1000), Some("motion"));
                m.commit(Some(47.8), 48.);
                if before {
                    assert_eq!(m.moved(48., 150, 1000), None);
                }
                assert_eq!(
                    m.decide(48., 173, 1000),
                    Some(("scroll", "pixel")),
                    "scale={scale}, endpoint before Present={before}"
                );
                if !before {
                    assert_eq!(m.moved(48., 174, 1000), None);
                }
                assert!(m.settled());
                assert_eq!(m.requested(), 48.);
                assert_eq!(m.submit(48., 190, 1000), None);
                assert_eq!(m.notch(200, 1000), "notch");
            }
        }
    }

    #[test]
    fn exact_wheel_endpoint_must_be_the_only_remaining_request() {
        let mut m = Motion::default();
        assert!(m.bind_scale(1.25));
        m.notch(0, 1000);
        m.moved(47.8, 140, 1000);
        m.commit(Some(47.8), 48.);
        for tail in [&[47.9][..], &[48.1], &[47.9, 48.], &[48., 48.1]] {
            let mut queued = m.clone();
            for &y in tail {
                assert_eq!(queued.moved(y, 150, 1000), None);
            }
            assert_eq!(queued.submit(48., 173, 1000), Some("scroll_more"));
            assert_eq!(queued.submit(48., 190, 1000), None);
            assert!(!queued.settled());
        }
        m.moved(48., 150, 1000);
        let mut expired = m.clone();
        assert_eq!(expired.submit(48., 250, 1000), Some("unmatched"));
        assert!(!expired.settled());
        // A witness for another frame must not be replaced by the tail.
        m.commit(Some(47.8), 47.2);
        assert_eq!(m.submit(48., 173, 1000), Some("unmatched"));
        assert!(!m.settled());
    }

    #[test]
    fn fractional_tail_repaint_is_not_a_frame_or_unfinished_motion() {
        for (scale, painted) in [(1., 48.), (4., 47.75)] {
            let mut m = Motion::default();
            assert!(m.bind_scale(scale));
            assert_eq!(m.notch(10, 1000), "wheel");
            assert_eq!(m.moved(47.8, 11, 1000), Some("motion"));
            assert_eq!(m.submit(painted, 12, 1000), Some("scroll"));
            let changed = painted != 48.;
            assert_eq!(m.moved(48., 13, 1000), changed.then_some("motion"));
            assert_eq!(m.submit(48., 14, 1000), changed.then_some("scroll"));
            assert_eq!(m.notch(15, 1000), "notch");
            assert!(!m.same_scale(scale + 1.));
        }
    }

    #[test]
    fn multiple_fractional_tail_requests_do_not_leave_an_open_motion() {
        for repaint in [false, true] {
            let mut m = Motion::default();
            assert!(m.bind_scale(1.));
            assert_eq!(m.notch(10, 1000), "wheel");
            assert_eq!(m.moved(47.8, 11, 1000), Some("motion"));
            assert_eq!(m.submit(48., 12, 1000), Some("scroll"));
            assert_eq!(m.moved(47.9, 13, 1000), None);
            if repaint {
                assert_eq!(m.submit(48., 14, 1000), None);
            }
            assert_eq!(m.moved(48., 15, 1000), None);
            assert_eq!(m.submit(48., 16, 1000), None);
            assert_eq!(m.notch(17, 1000), "notch");
            assert_eq!(m.moved(48.1, 18, 1000), Some("motion"));
            assert_eq!(m.submit(48., 19, 1000), None);
            assert_eq!(m.notch(20, 1000), "interrupted");
        }
    }
}

#[test]
fn cjk_requires_initial_body_single_commit_and_current_whole_row() {
    for ime in [false, true] {
        let mut r = Recorder::cjk();
        let mut v = Vec::new();
        let mut record = |kind: &str, a, b| v.push((kind.to_owned(), a, b));
        let mut first = r.frame();
        first.painted("TEXZI-CJK-BODY");
        r.presented(first, 1, &mut record);
        let mut stale = r.frame();
        stale.painted("中TEXZI-CJK-BODY");
        r.input("中", ime, 2, &mut record);
        r.presented(stale, 3, &mut record);
        for text in [
            "~# TEXZI-STARTUP-HEADING",
            "中",
            "TEXZI-中CJK-BODY",
            "中TEXZI-CJK-BODY!",
        ] {
            let mut f = r.frame();
            f.painted(text);
            r.presented(f, 4, &mut record);
        }
        let mut correct = r.frame();
        correct.painted("中TEXZI-CJK-BODY");
        r.presented(correct, 5, &mut record);
        r.input("中", ime, 6, &mut record);
        assert_eq!(v.len(), 4);
        assert_eq!(v[0], ("cjk_body".into(), 0, 1));
        assert_eq!(
            v[1],
            (if ime { "cjk_ime" } else { "cjk_change" }.into(), 2, 2)
        );
        assert_eq!(
            v[2],
            (
                if ime {
                    "cjk_ime_present"
                } else {
                    "cjk_present"
                }
                .into(),
                2,
                5
            )
        );
        assert_eq!(v[3], ("foreign".into(), 0, 6));
    }
    let mut normal = Recorder::default();
    normal.input("中", false, 10, |_, _, _| panic!());
    let mut f = normal.frame();
    f.painted("中TEXZI-CJK-BODY");
    normal.presented(f, 11, |_, _, _| panic!());
}
