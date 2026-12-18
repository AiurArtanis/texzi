//! The recorder belongs to one Surface. Only a successful main-window draw
//! returns its Frame to the swap-chain submission path.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Recorder {
    readable: bool,
    pending: Option<(i64, &'static str)>,
    sequence: u64,
}

#[derive(Default)]
pub(crate) struct Frame {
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
        if text == "~" {
            let kind = if ime { "ime" } else { "change" };
            self.pending = Some((start, kind));
            emit(kind, start, start);
        }
    }

    pub(crate) fn frame(&self) -> Frame {
        Frame {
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
            emit("body", 0, end);
        }
        if frame.sequence == self.sequence
            && let Some(row) = frame.row
            && let Some((start, kind)) = self.pending.take()
        {
            emit(&format!("{kind}_{row}"), start, end);
        }
    }
}

/// One real mouse-wheel burst on the bound editor. A movement can be
/// coalesced, but only a frame sampled after the latest move can consume it.
#[derive(Default)]
pub(crate) struct Motion {
    last: Option<Instant>,
    generation: u64,
    pending: Option<f32>,
    shown: f32,
}

impl Motion {
    fn active(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(250))
    }

    pub(crate) fn notch(&mut self, now: Instant) -> &'static str {
        let continuing = self.active(now);
        // A later notch cannot authorize a movement observed before it.
        self.pending = None;
        self.last = Some(now);
        self.generation += 1;
        if continuing { "notch" } else { "wheel" }
    }

    pub(crate) fn moved(&mut self, y: f32, now: Instant) -> bool {
        if !self.active(now) || !y.is_finite() {
            return false;
        }
        self.generation += 1;
        self.pending.replace(y).is_none()
    }

    pub(crate) fn sample(&self) -> Option<u64> {
        self.pending.map(|_| self.generation)
    }

    pub(crate) fn submit(&mut self, generation: u64, painted: f32, now: Instant) -> bool {
        let Some(y) = self.pending else { return false };
        if !self.active(now)
            || self.generation != generation
            || !painted.is_finite()
            || (painted - y).abs() > 1.0
            || painted == self.shown
        {
            return false;
        }
        self.pending = None;
        self.shown = painted;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(motion.notch(Instant::now()), "wheel");
        assert!(motion.moved(8., Instant::now()));
        let frame = motion.sample().unwrap();
        assert!(motion.submit(frame, 8., Instant::now()));
        let first = now();
        assert!(motion.moved(18., Instant::now()));
        let frame = motion.sample().unwrap();
        std::thread::sleep(Duration::from_millis(45));
        assert!(motion.submit(frame, 18., Instant::now()));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "body");
        assert!(events[0].1 >= 40 && now() - first >= 40);
    }

    #[test]
    fn motion_requires_current_changed_paint_and_cannot_reuse_a_commit() {
        let mut m = Motion::default();
        let t = Instant::now();
        assert!(!m.moved(1., t));
        assert_eq!(m.notch(t), "wheel");
        assert!(m.moved(5., t));
        let stale = m.sample().unwrap();
        assert!(!m.moved(12., t));
        assert!(!m.submit(stale, 12., t));
        let current = m.sample().unwrap();
        assert!(!m.submit(current, 5., t));
        assert!(m.submit(current, 12., t));
        assert!(!m.submit(current, 12., t));
        assert!(m.moved(14., t));
        let interrupted = m.sample().unwrap();
        assert_eq!(m.notch(t), "notch");
        assert_eq!(m.sample(), None);
        assert!(!m.submit(interrupted, 14., t));
        assert!(m.moved(12., t));
        assert!(!m.submit(m.sample().unwrap(), 12., t));
        let later = t + Duration::from_millis(250);
        assert!(!m.submit(m.sample().unwrap(), 13., later));
        assert_eq!(m.notch(later), "wheel");
        assert_eq!(m.sample(), None);
    }
}
