//! Two isolated negative controls. No normal PERF events are produced.
//! Delay a background first page read or one verified moving frame.
use super::{Frame, Trace, diagnostics::Diagnostics, file_sink, tick};
use std::{
    cell::Cell,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI64, Ordering::SeqCst},
    },
    time::Duration,
};

#[derive(Default)]
pub(super) struct Trial {
    used: Cell<bool>,
    done: Cell<bool>,
    previous: Cell<i64>,
    held: Cell<i64>,
    stage: Cell<u8>,
}

const HOLD_MS: u64 = 60;

impl Trace {
    pub(super) fn can_calibrate(&self, mode: &OsStr) -> bool {
        let Some(root) = self.file_root.as_deref() else {
            return false;
        };
        self.frequency > 0
            && eligible(root, mode, self.manual)
            && (!self.manual || Diagnostics::prepare(root, true).is_some())
    }
    // Only the declared main swap chain reaches this point. The receipt is
    // carried by this frame alone. A failed Present cannot transfer it.
    pub(crate) fn calibrate_before_present(&self, frame: &mut Frame) {
        let Some(trial) = &self.calibration else {
            return;
        };
        if self.failed.get() || trial.used.get() || self.file.get().is_none() {
            return;
        }
        if self.manual {
            let Some(y) = frame.painted_y else { return };
            let motion = self.motion.borrow();
            if trial.previous.get() == 0
                || !motion.same_scale(frame.scale)
                || frame.requested != motion.requested()
                || self
                    .binding
                    .borrow()
                    .as_ref()
                    .and_then(super::Binding::position)
                    != Some(y)
                || !matches!(
                    (*motion).clone().submit(y, tick(), self.frequency),
                    Some("scroll" | "scroll_more")
                )
            {
                return;
            }
        } else {
            return;
        }
        trial.used.set(true);
        let start = tick();
        std::thread::sleep(Duration::from_millis(HOLD_MS));
        frame.hold = Some((start, tick()));
    }
}

impl Trial {
    pub(super) fn record(&self, trace: &Trace, kind: &str, start: i64, end: i64) {
        let n = trace.emitted.get();
        if n >= 16384 || end <= 0 {
            trace.failed.set(true);
            return;
        }
        self.advance(trace, kind, start, end);
        self.write_event(trace, n, kind, start, end);
    }

    fn advance(&self, trace: &Trace, kind: &str, start: i64, end: i64) {
        let stage = self.stage.get();
        match (trace.manual, stage, kind) {
            (false, 0, "load_case") | (true, 0, "wheel_case") => self.stage.set(1),
            (false, 1, "main") => self.stage.set(2),
            (false, 2, "placeholder") => self.stage.set(3),
            (false, 3, "read") => self.stage.set(4),
            (false, 4, "page") => self.stage.set(5),
            (false, 5, "body") => self.stage.set(6),
            (false, 6, "imported") => {
                self.done.set(true);
                self.stage.set(7);
            }
            (true, 1, "change") => self.stage.set(2),
            (true, 2, "change_large") => self.stage.set(3),
            (true, 3, "bound") => self.stage.set(4),
            (true, 4, "wheel") => self.stage.set(5),
            (true, 5, "notch" | "motion") => {}
            (true, 5, "scroll" | "scroll_more") if self.previous.get() == 0 => {
                self.previous.set(end)
            }
            (true, 5, "hold")
                if self.used.get()
                    && self.previous.get() > 0
                    && start >= self.previous.get()
                    && i128::from(end - start) * 1000
                        >= i128::from(trace.frequency) * i128::from(HOLD_MS) =>
            {
                self.held.set(end);
                self.stage.set(6);
            }
            (true, 6, "scroll" | "scroll_more") if end >= self.held.get() => {
                self.done.set(true);
                self.stage.set(7);
            }
            (true, 7, "motion" | "notch" | "scroll_more" | "scroll") => {}
            _ => trace.failed.set(true),
        }
    }

    fn write_event(&self, trace: &Trace, n: usize, kind: &str, start: i64, end: i64) {
        let line = format!("TEXZI_CAL1 {} {kind} {start} {end}\n", n + 1);
        trace.emitted.set(n + 1);
        trace
            .checksum
            .set(line.bytes().fold(trace.checksum.get(), |h, b| {
                (h ^ u32::from(b)).wrapping_mul(16777619)
            }));
        if trace
            .file
            .get()
            .is_none_or(|f| file_sink::write(f, &line).is_err())
        {
            trace.failed.set(true);
        }
    }

    pub(super) fn finish(&self, trace: &Trace) {
        if !trace.manual
            && let Some(load) = LOAD.get()
        {
            let imported = load.imported.load(SeqCst);
            if imported > 0 && !self.done.get() {
                self.record(trace, "imported", 0, imported);
            }
            if !load.valid(trace.frequency) {
                trace.failed.set(true);
            }
        }
        let complete = self.done.get()
            && !trace.failed.get()
            && (!trace.manual || trace.motion.borrow().settled());
        if let Some(file) = trace.file.get() {
            let status = if complete { "end" } else { "failed" };
            let _ = file_sink::write(
                file,
                &format!(
                    "TEXZI_CAL1 {status} {} {}\n",
                    trace.emitted.get(),
                    trace.checksum.get()
                ),
            );
        }
    }
}

const PAGE_MS: u64 = 1600;
static LOAD: OnceLock<FirstPage> = OnceLock::new();

fn eligible(root: &Path, mode: &OsStr, wheel: bool) -> bool {
    let absent = |key: &str| std::env::var_os(key).is_none();
    matches_launch(root, mode, wheel, arguments())
        && absent("TEXZI_SYNTHETIC_CJK")
        && absent("TEXZI_SYNTHETIC_DIAGNOSTICS")
        && absent("TEXZI_SYNTHETIC_EDITS")
        && (wheel || absent("TEXZI_SYNTHETIC_WHEEL"))
}

#[cfg(not(test))]
fn arguments() -> impl Iterator<Item = std::ffi::OsString> {
    std::env::args_os().skip(1)
}

/// The arguments of a test process are those of its harness. It names the
/// document of the launch it stands for here.
#[cfg(test)]
pub(super) const TEST_DOCUMENT: &str = "TEXZI_TEST_PROBE_DOCUMENT";
#[cfg(test)]
fn arguments() -> impl Iterator<Item = std::ffi::OsString> {
    let document = std::env::var_os(TEST_DOCUMENT);
    document
        .into_iter()
        .flat_map(|file| ["--texzi-new-window".into(), file])
}

fn matches_launch(
    root: &Path,
    mode: &OsStr,
    wheel: bool,
    args: impl Iterator<Item = std::ffi::OsString>,
) -> bool {
    let expected = if wheel { "wheel-v1" } else { "load-v1" };
    mode == expected
        && args.eq([
            std::ffi::OsString::from("--texzi-new-window"),
            root.join("fixtures").join("large.txt").into_os_string(),
        ])
}

/// Single process, single startup file. Only the page worker may wait.
pub struct FirstPage {
    root: PathBuf,
    started: AtomicBool,
    placeholder: AtomicI64,
    read: AtomicI64,
    page: AtomicI64,
    body: AtomicI64,
    imported: AtomicI64,
    invalid: AtomicBool,
}

impl FirstPage {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            started: AtomicBool::new(false),
            invalid: AtomicBool::new(false),
            placeholder: 0.into(),
            read: 0.into(),
            page: 0.into(),
            body: 0.into(),
            imported: 0.into(),
        }
    }
    pub fn claim(path: &Path) -> Option<&'static Self> {
        let mode = std::env::var_os("TEXZI_SYNTHETIC_CALIBRATION")?;
        let root = super::enabled()?;
        if std::env::var("TEXZI_SYNTHETIC_TRACE_FILE").as_deref() != Ok("1")
            || !eligible(&root, &mode, false)
            || root.join("fixtures/large.txt").canonicalize().ok()? != path
        {
            return None;
        }
        LOAD.set(Self::new(root)).ok()?;
        LOAD.get()
    }

    /// Called from blocking(), before constructing the preview reader.
    pub fn before_read(&self, cancel: &AtomicBool, same_source: impl FnOnce(&Path) -> bool) {
        if self.started.swap(true, SeqCst) || cancel.load(SeqCst) {
            self.invalid.store(true, SeqCst);
            return;
        }
        // Hold this exact fixture against substitution for the entire wait.
        // This preflight reads the test bytes; it is not cold storage timing.
        let dir = self.root.join("fixtures");
        let path = dir.join("large.txt");
        let Ok(_pins) = file_sink::pin(&dir) else {
            self.invalid.store(true, SeqCst);
            return;
        };
        let Ok(_file) = file_sink::fixture(&path) else {
            self.invalid.store(true, SeqCst);
            return;
        };
        if !same_source(&path) || Diagnostics::prepare(&self.root, true).is_none() {
            self.invalid.store(true, SeqCst);
            return;
        }
        let start = std::time::Instant::now();
        let mut visible = None;
        while !cancel.load(SeqCst) && start.elapsed() < Duration::from_secs(6) {
            if self.placeholder.load(SeqCst) > 0
                && visible
                    .get_or_insert_with(std::time::Instant::now)
                    .elapsed()
                    >= Duration::from_millis(PAGE_MS)
            {
                self.read.store(tick(), SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.invalid.store(true, SeqCst);
    }

    pub fn installed(&self) {
        self.page.store(tick(), SeqCst);
    }
    pub fn imported(&self) {
        self.imported.store(tick(), SeqCst);
    }

    fn valid(&self, frequency: i64) -> bool {
        let [placeholder, read, page, body, imported] = [
            &self.placeholder,
            &self.read,
            &self.page,
            &self.body,
            &self.imported,
        ]
        .map(|v| v.load(SeqCst));
        !self.invalid.load(SeqCst)
            && frequency > 0
            && placeholder > 0
            && read > placeholder
            && i128::from(read - placeholder) * 1000 >= i128::from(frequency) * i128::from(PAGE_MS)
            && read < page
            && page < body
            && body < imported
    }
}

#[derive(Default)]
pub(super) struct Preview {
    inspector: bool,
    row: bool,
}
impl Preview {
    pub(super) fn paint(&mut self, text: &str, row: &crate::view::NshView) {
        if text.is_empty() {
            return;
        }
        let mut parent = row.parent_view();
        while let Some(node) = parent {
            let Some(state) = node.try_state() else {
                return;
            };
            if state.props.test_id.as_deref() == Some("texzi.calibration.preview") {
                if text.trim_matches('\u{200b}') == "TEXZI-LARGE-BODY...." {
                    self.row = true;
                } else {
                    self.inspector = true;
                }
                return;
            }
            parent = node.parent_view();
        }
    }
    pub(super) fn presented(self, trace: &Trace, end: i64) {
        if trace.emitted.get() == 1 {
            trace.event("main", 0, end);
        }
        if trace.failed.get() || trace.file.get().is_none() {
            return;
        }
        let Some(load) = LOAD.get() else { return };
        if self.inspector
            && !self.row
            && load.read.load(SeqCst) == 0
            && load
                .placeholder
                .compare_exchange(0, end, SeqCst, SeqCst)
                .is_ok()
        {
            trace.event("placeholder", 0, end);
        }
        if self.row && load.body.compare_exchange(0, end, SeqCst, SeqCst).is_ok() {
            trace.event("read", 0, load.read.load(SeqCst));
            trace.event("page", 0, load.page.load(SeqCst));
            trace.event("body", 0, end);
        }
        let imported = load.imported.load(SeqCst);
        if imported > 0 && trace.calibration.as_ref().is_some_and(|t| !t.done.get()) {
            trace.event("imported", 0, imported);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_modes_do_not_accept_durations_another_document_or_extra_arguments() {
        let root = Path::new("fixture");
        let file = root.join("fixtures").join("large.txt").into_os_string();
        let new = std::ffi::OsString::from("--texzi-new-window");
        let args = || [new.clone(), file.clone()].into_iter();
        for (mode, manual, expected) in [
            ("load-v1", false, true),
            ("wheel-v1", true, true),
            ("load-v1", true, false),
            ("wheel-v1", false, false),
            ("1600", false, false),
            ("wheel-v1:200", true, false),
            ("", false, false),
        ] {
            assert_eq!(
                matches_launch(root, OsStr::new(mode), manual, args()),
                expected
            );
        }
        let mode = OsStr::new("load-v1");
        assert!(!matches_launch(
            root,
            mode,
            false,
            args().chain([file.clone()])
        ));
        assert!(!matches_launch(
            root,
            mode,
            false,
            [new.clone(), "large.txt".into()].into_iter()
        ));
    }

    #[test]
    fn first_page_worker_waits_once_and_rejects_an_altered_fixture() {
        use std::fs;
        let root =
            std::env::temp_dir().join(format!("texzi-startup-calibration-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("fixtures");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("large.txt");
        let mut data = format!("{:.<127}\n", "TEXZI-LARGE-BODY")
            .repeat(163840)
            .into_bytes();
        data[20] = b'\n';
        fs::write(&path, &data).unwrap();
        let cancel = AtomicBool::new(false);
        let load = FirstPage::new(root.clone());
        let start = std::time::Instant::now();
        load.placeholder.store(tick(), SeqCst);
        std::thread::scope(|scope| {
            scope.spawn(|| load.before_read(&cancel, |p| p == path));
        });
        assert!(start.elapsed() >= Duration::from_millis(PAGE_MS));
        let read = load.read.load(SeqCst);
        assert!(read > load.placeholder.load(SeqCst));
        load.before_read(&cancel, |_| panic!("rearmed"));
        assert_eq!(read, load.read.load(SeqCst));
        assert!(load.invalid.load(SeqCst));

        data[20] = b'.';
        fs::write(&path, data).unwrap();
        let bad = FirstPage::new(root.clone());
        bad.before_read(&cancel, |_| true);
        assert!(bad.invalid.load(SeqCst));
        assert_eq!(bad.read.load(SeqCst), 0);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn first_page_requires_real_order_and_full_wait() {
        let load = FirstPage::new(PathBuf::new());
        for (times, expected) in [
            ([1, 1601, 1602, 1603, 1604], true),
            ([0, 1601, 1602, 1603, 1604], false),
            ([2, 1601, 1602, 1603, 1604], false),
            ([1, 1601, 1602, 1602, 1604], false),
            ([1, 1601, 1602, 1604, 1603], false),
            ([1, 1601, 1602, 1603, 0], false),
        ] {
            for (slot, time) in [
                &load.placeholder,
                &load.read,
                &load.page,
                &load.body,
                &load.imported,
            ]
            .into_iter()
            .zip(times)
            {
                slot.store(time, SeqCst);
            }
            assert_eq!(load.valid(1000), expected);
        }
    }

    #[test]
    fn preview_requires_the_same_tagged_pane_and_exact_row() {
        use crate::view::NshView;
        use nsh_core::ViewKind;
        let pane = NshView::new(2, ViewKind::View);
        pane.state_mut().props.test_id = Some("texzi.calibration.preview".into());
        let row = NshView::new(3, ViewKind::Text);
        let other = NshView::new(4, ViewKind::Text);
        row.insert_before(&pane, None);
        let mut frame = Preview::default();
        frame.paint("TEXZI-LARGE-BODY....", &other);
        assert!(!frame.inspector && !frame.row);
        frame.paint("Preparing page", &row);
        frame.paint("TEXZI-LARGE-BODY.....", &row);
        assert!(frame.inspector && !frame.row);
        frame.paint("TEXZI-LARGE-BODY....", &row);
        assert!(frame.row);
    }

    #[test]
    fn motion_protocol_requires_second_submission_and_rejects_a_new_gesture() {
        for (next, elapsed, accepted) in [
            ("scroll", 60, true),
            ("scroll_more", 61, true),
            ("unmatched", 60, false),
            ("wheel", 60, false),
            ("scroll", 59, false),
            ("foreign", 60, false),
        ] {
            let mut trace = Trace::default();
            trace.frequency = 1000;
            trace.manual = true;
            let trial = Trial::default();
            for kind in [
                "wheel_case",
                "change",
                "change_large",
                "bound",
                "wheel",
                "motion",
                "scroll",
                "motion",
            ] {
                trial.advance(&trace, kind, 0, 10);
            }
            assert!(!trial.done.get());
            trial.used.set(true);
            trial.advance(&trace, "hold", 11, 11 + elapsed);
            assert!(!trial.done.get());
            trial.advance(&trace, next, 0, 12 + elapsed);
            assert_eq!(trial.done.get() && !trace.failed.get(), accepted);
        }
    }

    #[test]
    fn missing_or_duplicate_load_events_cannot_finish() {
        let events = [
            "load_case",
            "main",
            "placeholder",
            "read",
            "page",
            "body",
            "imported",
        ];
        for skip in 0..=events.len() {
            let trace = Trace::default();
            let trial = Trial::default();
            for (i, kind) in events.iter().enumerate() {
                if i != skip {
                    trial.advance(&trace, kind, 0, i as i64 + 1);
                }
            }
            assert_eq!(
                trial.done.get() && !trace.failed.get(),
                skip == events.len()
            );
            trial.advance(&trace, "imported", 0, 11);
            trial.advance(&trace, "imported", 0, 12);
            assert!(trace.failed.get());
        }
    }
}
