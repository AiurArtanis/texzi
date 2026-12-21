//! QPC boundaries for the existing rich, ten-edit COST1 run only.
//! No node, document, process or engine identity is serialized.
use super::{Case, Run, active, cost, tick};
use crate::performance::Trace;
use crate::view::NshView;
use std::{cell::Cell, rc::Rc, sync::atomic::Ordering};

#[derive(Default)]
pub(super) struct Flow {
    session: i64,
    published: i64,
    marks: [i64; 2],
    mark_calls: usize,
    submitted: usize,
    attempts: usize,
    first: i64,
}

fn enabled() -> Option<&'static Case> {
    if cost::GENERATION.load(Ordering::Acquire) == 0 {
        return None;
    }
    active().filter(|c| c.rich)
}

impl Run {
    fn current(&self) -> bool {
        self.commit > 0 && !self.failed && self.done + 1 == cost::GENERATION.load(Ordering::Acquire)
    }
}

// Called from the same NativeView that returned the Store receipt. The
// session has already committed when publish_rich_change is entered.
pub fn published(owner: usize, revision: u64, returned: bool) {
    if let Some(c) = enabled()
        && let Ok(mut r) = c.run.lock()
        && r.current()
        && r.owner == Some(owner)
        && r.revision == revision
    {
        if returned {
            r.flow.published = tick();
        } else {
            r.flow.session = tick();
        }
    }
}

// Scope just the existing line-number derivation. It can run multiple
// times, so retain a count and first-start / last-return envelope.
pub fn marks(owner: impl FnOnce() -> usize) -> Option<impl Drop> {
    struct Guard(usize);
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(c) = enabled()
                && let Ok(mut r) = c.run.lock()
                && r.current()
                && r.done == self.0
            {
                r.flow.marks[1] = tick();
            }
        }
    }
    let case = enabled()?;
    let owner = owner();
    let mut r = case.run.lock().ok()?;
    if !r.current() || r.owner != Some(owner) {
        return None;
    }
    if r.flow.mark_calls == 0 {
        r.flow.marks[0] = tick();
    }
    r.flow.mark_calls += 1;
    Some(Guard(r.done))
}

pub(crate) struct Packet {
    done: usize,
    revision: u64,
    number: usize,
    sent: i64,
    applied: Cell<[i64; 2]>,
}

pub(crate) fn submit() -> Option<Box<Packet>> {
    let mut r = enabled()?.run.lock().ok()?;
    if !r.current() {
        return None;
    }
    r.flow.submitted += 1;
    Some(Box::new(Packet {
        done: r.done,
        revision: r.revision,
        number: r.flow.submitted,
        sent: tick(),
        applied: Cell::default(),
    }))
}

impl Trace {
    pub(crate) fn applying(&self, packet: Option<Box<Packet>>) -> Option<impl Drop + '_> {
        struct Applying<'a>(&'a Cell<Option<Rc<Packet>>>, Option<Rc<Packet>>);
        impl Drop for Applying<'_> {
            fn drop(&mut self) {
                if let Some(p) = self.0.replace(self.1.take()) {
                    p.applied.set([p.applied.get()[0], tick()]);
                }
            }
        }
        let (_, o) = self.edits.as_ref()?;
        let packet = packet.map(|p| {
            p.applied.set([tick(), 0]);
            Rc::from(p)
        });
        let previous = o.packet.replace(packet);
        Some(Applying(&o.packet, previous))
    }

    pub(crate) fn request(&self, root: &NshView) -> Option<Draw> {
        let c = enabled()?;
        if self.edits.is_none() || !self.main_pass(Some(root), false) {
            return None;
        }
        let mut r = c.run.lock().ok()?;
        if !r.current() {
            return None;
        }
        let request = tick();
        if r.flow.attempts == 0 {
            r.flow.first = request;
        }
        r.flow.attempts += 1;
        Some(Draw {
            done: r.done,
            request,
            ..Default::default()
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct Draw {
    done: usize,
    request: i64,
    ready: i64,
    start: i64,
    drawn: i64,
    present: i64,
}

impl Draw {
    pub(crate) fn ready(&mut self) {
        self.ready = tick();
    }
    pub(crate) fn start(&mut self) {
        self.start = tick();
    }
    pub(crate) fn drawn(&mut self) {
        self.drawn = tick();
    }
    pub(crate) fn presenting(mut self, frame: &mut crate::performance::Frame) {
        if let Some(p) = &mut frame.edit
            && p.seq == self.done
        {
            self.present = tick();
            p.draw = Some(Box::new(self));
        }
    }
}

impl Flow {
    pub(super) fn line(
        &self,
        done: usize,
        revision: u64,
        packet: Option<&Packet>,
        draw: Option<&Draw>,
    ) -> String {
        // A missing or stale batch is never substituted by a nearby batch.
        let (batch, sent, [start, applied]) = packet
            .filter(|p| p.done == done && p.revision == revision)
            .map_or((0, 0, [0, 0]), |p| (p.number, p.sent, p.applied.get()));
        let empty = Draw::default();
        let d = draw.filter(|d| d.done == done).unwrap_or(&empty);
        let points = [
            self.session,
            self.published,
            self.mark_calls as i64,
            self.marks[0],
            self.marks[1],
            batch as i64,
            sent,
            start,
            applied,
            self.attempts as i64,
            self.first,
            d.request,
            d.ready,
            d.start,
            d.drawn,
            d.present,
        ];
        use std::fmt::Write;
        let mut line = format!("TEXZI_FLOW1 {} {}", done + 1, revision);
        for t in points {
            let _ = write!(line, " {t}");
        }
        line.push('\n');
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_batch_and_frame_can_claim_a_revision() {
        let f = Flow::default();
        let p = Packet {
            done: 2,
            revision: 7,
            number: 4,
            sent: 31,
            applied: Cell::new([32, 33]),
        };
        let d = Draw {
            done: 2,
            request: 35,
            ..Default::default()
        };
        let line = |n, r| f.line(n, r, Some(&p), Some(&d));
        assert!(line(2, 7).contains(" 4 31 32 33 0 0 35 "));
        assert!(!line(2, 8).contains(" 4 31 "));
        assert!(!line(3, 7).contains(" 35 "));
        p.applied.set([32, 0]);
        assert!(line(2, 7).contains(" 4 31 32 0 "));
    }
}
