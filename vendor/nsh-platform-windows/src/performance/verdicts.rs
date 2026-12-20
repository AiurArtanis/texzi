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
