//! Opt-in synthetic benchmark only. Never emit text, paths, HWNDs or coordinates.
//! QPC is shared with the launcher. A successful Present is not a scan-out.
use nsh_core::NodeId;
use std::{
    cell::RefCell,
    io::Write,
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows::Win32::System::Performance::QueryPerformanceCounter;

#[derive(Default)]
struct Trace {
    wheel: Option<(NodeId, Instant)>,
    moved: bool,
    frame: bool,
    body: bool,
    readable: bool,
    pending: Option<(i64, &'static str)>,
    match_row: Option<&'static str>,
    emitted: usize,
}

thread_local! {
    static TRACE: RefCell<Trace> = RefCell::new(Trace::default());
}

#[inline]
fn observe(f: impl FnOnce(&mut Trace)) {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if *ENABLED.get_or_init(|| {
        let Some(root) = std::env::var_os("TEXZI_SYNTHETIC_TRACE").map(std::path::PathBuf::from)
        else {
            return false;
        };
        root.is_absolute()
            && root
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.starts_with("texzi-startup-"))
            && root.parent() == Some(std::env::temp_dir().as_path())
            && std::env::current_dir().ok().as_ref() == Some(&root.join("fixtures"))
            && std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
                == Some(root.join("local"))
            && std::env::var_os("APPDATA").map(std::path::PathBuf::from)
                == Some(root.join("roaming"))
    }) {
        TRACE.with_borrow_mut(f);
    }
}

fn tick() -> i64 {
    let mut t = 0;
    // SAFETY: the output points to a live i64.
    unsafe { QueryPerformanceCounter(&mut t) }.map_or(0, |_| t)
}

impl Trace {
    fn event(&mut self, kind: &str, start: i64, end: i64) {
        if self.emitted < 16384 {
            self.emitted += 1;
            let _ = writeln!(std::io::stderr().lock(), "TEXZI_PERF1 {kind} {start} {end}");
        }
    }
}

pub(crate) fn input(text: &str, ime: bool) {
    observe(|t| {
        if let Some((start, _)) = t.pending.take() {
            t.event("superseded", start, tick());
        }
        if text == "~" {
            let start = tick();
            let kind = if ime { "ime" } else { "change" };
            t.pending = Some((start, kind));
            t.event(kind, start, start);
        }
    });
}

pub(crate) fn wheel(id: NodeId) {
    observe(|t| {
        let now = Instant::now();
        if !t.wheel.is_some_and(|(old, last)| {
            old == id && now.duration_since(last) < Duration::from_millis(250)
        }) {
            t.event("wheel", 0, tick());
            t.moved = false;
        }
        t.wheel = Some((id, now));
    });
}

pub(crate) fn moved(id: NodeId) {
    observe(|t| {
        if t.wheel
            .is_some_and(|(old, last)| old == id && last.elapsed() < Duration::from_millis(250))
        {
            t.moved = true;
        }
    });
}

pub(crate) fn begin() {
    observe(|t| {
        t.frame = true;
        t.body = false;
        t.match_row = None;
    });
}

pub(crate) fn row(text: &str) {
    observe(|t| {
        if !t.frame || text.len() > 256 {
            return;
        }
        t.body |= text == "TEXZI-STARTUP-BODY";
        if t.pending.is_none() || !text.contains('~') {
            return;
        }
        // The fixture has no '~'. Accept exactly one insertion on the actual
        // synthetic row, never the input sink, a title or an unrelated repaint.
        let original = text.replacen('~', "", 1);
        if original == "# TEXZI-STARTUP-HEADING" || original == "TEXZI-STARTUP-BODY" {
            t.match_row = Some("source");
        } else if original.len() == 127
            && original
                .strip_prefix("TEXZI-LARGE-BODY")
                .is_some_and(|s| s.bytes().all(|b| b == b'.'))
        {
            t.match_row = Some("large");
        }
    });
}

pub(crate) fn end_draw() {
    observe(|t| t.frame = false);
}

pub(crate) fn presented() {
    observe(|t| {
        let end = tick();
        t.frame = false;
        if t.body && !t.readable {
            t.readable = true;
            t.event("body", 0, end);
        }
        if let Some(row) = t.match_row.take()
            && let Some((start, kind)) = t.pending.take()
        {
            t.event(&format!("{kind}_{row}"), start, end);
        }
        if std::mem::take(&mut t.moved) {
            t.event("scroll", 0, end);
        }
    });
}
