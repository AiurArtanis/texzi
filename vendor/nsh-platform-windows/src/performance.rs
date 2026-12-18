//! Opt-in synthetic benchmark only. Never emit text, paths, HWNDs or coordinates.
//! QPC is shared with the launcher. A successful Present is not a scan-out.
use std::{
    cell::{Cell, RefCell},
    io::Write,
    time::Instant,
};
use windows::Win32::System::Performance::QueryPerformanceCounter;
mod recorder;
pub(crate) use recorder::Frame;
use recorder::Recorder;

#[derive(Default)]
pub(crate) struct Trace {
    state: RefCell<Recorder>,
    emitted: Cell<usize>,
}

fn same_dir(left: &std::path::Path, right: &std::path::Path) -> bool {
    left == right || matches!((left.canonicalize(), right.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn enabled() -> bool {
    let Some(root) = std::env::var_os("TEXZI_SYNTHETIC_TRACE").map(std::path::PathBuf::from) else {
        return false;
    };
    root.is_absolute()
        && root
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with("texzi-startup-"))
        && root
            .parent()
            .is_some_and(|dir| same_dir(dir, &std::env::temp_dir()))
        && std::env::current_dir().is_ok_and(|dir| same_dir(&dir, &root.join("fixtures")))
        && std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
            == Some(root.join("local"))
        && std::env::var_os("APPDATA").map(std::path::PathBuf::from) == Some(root.join("roaming"))
}
fn tick() -> i64 {
    let mut t = 0;
    // SAFETY: the output points to a live i64.
    unsafe { QueryPerformanceCounter(&mut t) }.map_or(0, |_| t)
}

impl Trace {
    pub(crate) fn new() -> Option<Box<Self>> {
        enabled().then(Box::default)
    }

    fn event(&self, kind: &str, start: i64, end: i64) {
        let count = self.emitted.get();
        if count < 16384 {
            self.emitted.set(count + 1);
            let _ = writeln!(std::io::stderr().lock(), "TEXZI_PERF1 {kind} {start} {end}");
        }
    }

    pub(crate) fn input(&self, text: &str, ime: bool) {
        self.state
            .borrow_mut()
            .input(text, ime, tick(), |k, a, b| self.event(k, a, b));
    }

    pub(crate) fn wheel(&self, id: nsh_core::NodeId) {
        if self.state.borrow_mut().wheel(id, Instant::now()) {
            self.event("wheel", 0, tick());
        }
    }

    pub(crate) fn moved(&self, id: nsh_core::NodeId) {
        self.state.borrow_mut().moved(id);
    }

    pub(crate) fn frame(&self) -> Frame {
        self.state.borrow().frame()
    }

    pub(crate) fn presented(&self, frame: Frame) {
        self.state
            .borrow_mut()
            .presented(frame, tick(), |k, a, b| self.event(k, a, b));
    }
}
