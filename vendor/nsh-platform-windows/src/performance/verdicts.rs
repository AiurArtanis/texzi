//! Bounded companion to PERF2. No per-frame file writes, input or geometry.
use super::{Trace, file_sink};
use std::{cell::RefCell, ffi::OsStr, fs::File};

pub(super) struct Log {
    output: File,
    entries: RefCell<Vec<(usize, &'static str, &'static str)>>,
}

fn enabled(flag: Option<&OsStr>, manual: bool, calibration: bool, armed: bool) -> bool {
    flag == Some(OsStr::new("1")) && manual && !calibration && armed
}

impl Trace {
    pub(super) fn arm_verdicts(&self) {
        if enabled(
            std::env::var_os("TEXZI_SYNTHETIC_WHEEL_VERDICTS").as_deref(),
            self.manual,
            self.calibration.is_some(),
            self.diagnostics.as_ref().is_some_and(|d| d.wheel_armed()),
        ) && self.file.get().is_some()
            && !self.failed.get()
            && let Some(root) = &self.file_root
            && let Ok(output) = file_sink::verdicts(root)
        {
            let _ = self.verdicts.set(Log {
                output,
                entries: RefCell::new(Vec::with_capacity(2048)),
            });
        }
    }

    pub(super) fn decision(&self, kind: &'static str, reason: &'static str, end: i64) {
        self.flush_tail();
        let before = self.emitted.get();
        self.event(kind, 0, end);
        // The last available slot belongs to the protocol's overflow event.
        if let Some(log) = self.verdicts.get()
            && before < 16383
            && self.emitted.get() == before + 1
        {
            log.entries.borrow_mut().push((before + 1, kind, reason));
        }
    }
}

impl Log {
    pub(super) fn finish(&self, status: &str, count: usize, checksum: u32) {
        use std::fmt::Write;
        let mut data = String::new();
        let entries = self.entries.borrow();
        for (seq, kind, reason) in entries.iter() {
            let _ = writeln!(data, "TEXZI_WHEEL1 {seq} {kind} {reason}");
        }
        let _ = writeln!(
            data,
            "TEXZI_WHEEL1 {status} {count} {checksum} {}",
            entries.len()
        );
        let _ = file_sink::write(&self.output, &data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_validated_manual_trials_have_verdicts() {
        for flag in [None, Some(OsStr::new("0")), Some(OsStr::new("1"))] {
            for bits in 0..8 {
                assert_eq!(
                    enabled(flag, bits & 1 != 0, bits & 2 != 0, bits & 4 != 0),
                    bits == 5 && flag == Some(OsStr::new("1"))
                );
            }
        }
    }

    // Last displacement of a real 10 MHz trace. The terminal request
    // arrived 675 ticks after Present and did not create another commit.
    const PRESENT: i64 = 2_115_973_241;
    fn fractional_frame() -> Trace {
        let mut t = Trace::default();
        t.frequency = 10_000_000;
        let motion = t.motion.get_mut();
        motion.bind_scale(1.);
        motion.notch(2_114_358_690, t.frequency);
        motion.request(f32::from_bits(1150261648), 2_115_262_542, t.frequency);
        assert_eq!(
            motion.submit(1149., 2_115_655_284, t.frequency),
            Some("scroll")
        );
        let raw = f32::from_bits(1150284948);
        motion.request(raw, 2_115_655_925, t.frequency);
        motion.commit(Some(raw), 1152.);
        motion.request(f32::from_bits(1150287344), 2_115_744_212, t.frequency);
        t
    }

    #[test]
    fn a_late_exact_endpoint_keeps_the_original_present_and_one_verdict() {
        for endpoint in [true, false] {
            let root =
                std::env::temp_dir().join(format!("texzi-pixel-{}-{endpoint}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let mut t = fractional_frame();
            t.manual = true;
            t.checksum.set(0x811c9dc5);
            t.file.set(file_sink::create(&root).unwrap()).unwrap();
            t.verdicts
                .set(Log {
                    output: file_sink::verdicts(&root).unwrap(),
                    entries: RefCell::default(),
                })
                .ok()
                .unwrap();
            t.decision("motion", "pending", 2_115_655_925);
            t.record_scroll(1152., PRESENT);
            assert!(!t.motion.borrow().settled());
            if endpoint {
                assert!(t.resolve_tail(PRESENT + 675, 1152., Some(1152.), 1.));
                assert!(t.motion.borrow().settled());
                assert_eq!(t.motion.borrow().requested(), 1152.);
                for i in 1..=20 {
                    t.record_scroll(1152., PRESENT + i * 320000);
                }
            }
            drop(t);
            let kind = if endpoint { "scroll" } else { "scroll_more" };
            let prefix =
                format!("TEXZI_PERF2 1 motion 0 2115655925\nTEXZI_PERF2 2 {kind} 0 {PRESENT}\n");
            let hash = prefix.bytes().fold(0x811c9dc5u32, |n, b| {
                (n ^ u32::from(b)).wrapping_mul(16777619)
            });
            for (name, expected) in [
                ("events.txt", format!("{prefix}TEXZI_PERF2 end 2 {hash}\n")),
                (
                    "wheel-verdicts.txt",
                    format!(
                        "TEXZI_WHEEL1 1 motion pending\nTEXZI_WHEEL1 2 {kind} pixel\nTEXZI_WHEEL1 end 2 {hash} 2\n"
                    ),
                ),
            ] {
                let path = root.join(name);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
                std::fs::remove_file(path).unwrap();
            }
            std::fs::remove_dir(root).unwrap();
        }
    }

    #[test]
    fn stale_early_conflicting_or_unwitnessed_tails_never_settle() {
        for (time, y, position, scale) in [
            (PRESENT, 1152., Some(1152.), 1.),
            (PRESENT - 1, 1152., Some(1152.), 1.),
            (2_116_858_690, 1152., Some(1152.), 1.),
            (PRESENT + 675, 1152.1, Some(1152.), 1.),
            (PRESENT + 675, 1151.99, Some(1152.), 1.),
            (PRESENT + 675, 1152., None, 1.),
            (PRESENT + 675, 1152., Some(1151.), 1.),
            (PRESENT + 675, 1152., Some(1152.), 1.25),
        ] {
            let t = fractional_frame();
            t.record_scroll(1152., PRESENT);
            assert!(!t.resolve_tail(time, y, position, scale));
            assert!(!t.motion.borrow().settled());
            assert!(!t.resolve_tail(PRESENT + 700, 1152., Some(1152.), 1.));
        }
        for case in 0..5 {
            let t = fractional_frame();
            match case {
                0 => t.motion.borrow_mut().commit(None, 1152.),
                1 => t.motion.borrow_mut().commit(Some(1151.8), 1152.),
                2 => {
                    t.motion
                        .borrow_mut()
                        .request(1152., PRESENT - 1, t.frequency);
                }
                _ => {}
            }
            t.record_scroll(1152., PRESENT);
            if case == 3 {
                t.decision("foreign", "interrupt", PRESENT + 1);
            }
            if case == 4 {
                t.presented(t.frame(1.));
            }
            assert!(!t.resolve_tail(PRESENT + 675, 1152., Some(1152.), 1.));
            assert!(!t.motion.borrow().settled());
        }
    }

    #[test]
    fn verdicts_follow_original_sequence_without_per_frame_writes() {
        let root =
            std::env::temp_dir().join(format!("texzi-startup-verdicts-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("wheel-verdicts.txt");
        let mut t = Trace::default();
        t.manual = true;
        t.checksum.set(0x811c9dc5);
        t.file.set(file_sink::create(&root).unwrap()).unwrap();
        t.verdicts
            .set(Log {
                output: file_sink::verdicts(&root).unwrap(),
                entries: RefCell::default(),
            })
            .ok()
            .unwrap();
        assert!(file_sink::verdicts(&root).is_err());
        t.event("bound", 0, 1);
        t.decision("motion", "pending", 2);
        t.decision("unmatched", "ambiguous", 3);
        t.decision("scroll", "exact", 4);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        let checksum = t.checksum.get();
        let status = if t.failed.get() { "failed" } else { "end" };
        drop(t);
        let main = root.join("events.txt");
        assert_eq!(
            std::fs::read_to_string(&main).unwrap(),
            format!(
                "TEXZI_PERF2 1 bound 0 1\nTEXZI_PERF2 2 motion 0 2\nTEXZI_PERF2 3 unmatched 0 3\nTEXZI_PERF2 4 scroll 0 4\nTEXZI_PERF2 {status} 4 {checksum}\n"
            )
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!(
                "TEXZI_WHEEL1 2 motion pending\nTEXZI_WHEEL1 3 unmatched ambiguous\nTEXZI_WHEEL1 4 scroll exact\nTEXZI_WHEEL1 {status} 4 {checksum} 3\n"
            )
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(main).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
