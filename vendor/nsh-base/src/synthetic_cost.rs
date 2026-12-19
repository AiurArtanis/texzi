//! Inclusive timings for a single diagnostic revision. Off by default.
//! Workers carry the generation they entered, so late drops cannot
//! contribute to a subsequent revision.
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub enum Phase {
    SyncTree,
    Prepare,
    Measure,
    Baseline,
    Layout,
    Record,
    Paint,
}
pub type Record = fn(usize, Phase, usize, Duration);
pub static RECORD: OnceLock<Record> = OnceLock::new();
pub static GENERATION: AtomicUsize = AtomicUsize::new(0);
pub struct Sample(usize, Phase, usize, Instant);
#[inline]
pub fn enter(phase: Phase, units: usize) -> Option<Sample> {
    let seq = GENERATION.load(Ordering::Acquire);
    (seq != 0).then(|| Sample(seq, phase, units, Instant::now()))
}
impl Drop for Sample {
    fn drop(&mut self) {
        if let Some(record) = RECORD.get() {
            record(self.0, self.1, self.2, self.3.elapsed());
        }
    }
}
