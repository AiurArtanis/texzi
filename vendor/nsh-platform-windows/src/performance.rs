//! Opt-in synthetic benchmark only. Never emit text, paths, HWNDs or coordinates.
//! QPC is shared with the launcher. A successful Present is not a scan-out.
use std::{
    cell::{Cell, RefCell},
    io::Write,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
mod calibration;
#[doc(hidden)]
pub use calibration::FirstPage;
mod diagnostics;
mod display;
pub mod edits;
mod file_sink;
mod recorder;
mod verdicts;
use crate::view::{NshView, WeakView};
use recorder::{Motion, Recorder};

// The Source editor's vertical hit scroll and clipped paint layer are
// siblings. Scope the observation to the actual objects, not reusable IDs.
#[derive(Clone)]
struct Binding {
    scroll: WeakView,
    layer: WeakView,
    editor: WeakView,
}

impl Binding {
    fn capture(row: &NshView) -> Option<Self> {
        let mut layer = row.clone();
        while let Some(clip) = layer.parent_view() {
            let editor = clip.parent_view()?;
            if clip.try_state()?.clips() {
                let mut vertical = None;
                for child in editor.child_views() {
                    if child
                        .try_state()?
                        .scroll
                        .as_ref()
                        .is_some_and(|s| !s.horizontal)
                    {
                        if vertical.is_some() || child == clip {
                            return None;
                        }
                        vertical = Some(child);
                    }
                }
                if let Some(scroll) = vertical {
                    return Some(Self {
                        scroll: scroll.downgrade(),
                        layer: layer.downgrade(),
                        editor: editor.downgrade(),
                    });
                }
            }
            layer = clip;
        }
        None
    }

    fn position(&self) -> Option<f32> {
        let editor = self.editor.upgrade()?;
        let scroll = self.scroll.upgrade()?;
        let layer = self.layer.upgrade()?;
        if !editor.attached()
            || scroll.parent_view()? != editor
            || layer.parent_view()?.parent_view()? != editor
        {
            return None;
        }
        let painted = -layer.try_state()?.frame.origin.y.0;
        let state = scroll.try_state()?;
        let hit = state.scroll.as_ref()?;
        // The hit offset may already be ahead. Compare against the queue
        // of observed offsets at Present, never just the latest one.
        (!hit.horizontal).then_some(painted)
    }

    fn at_start(&self) -> Option<bool> {
        let scroll = self.scroll.upgrade()?;
        let state = scroll.try_state()?;
        Some(state.scroll.as_ref()?.origin().y.0 == 0. && self.position()? == 0.)
    }

    fn contains(&self, row: &NshView) -> bool {
        let Some(layer) = self.layer.upgrade() else {
            return false;
        };
        let mut parent = row.parent_view();
        while let Some(view) = parent {
            if view == layer {
                return true;
            }
            parent = view.parent_view();
        }
        false
    }
}

// Match the actual reading column (Source) or the nested rich body.
// Never persist view ids, typed values or coordinates in the event stream.
fn body_scope(view: &NshView) -> Option<(NshView, bool)> {
    let mut parent = view.parent_view();
    while let Some(node) = parent {
        let rich = match node.try_state()?.props.test_id.as_deref() {
            Some("texzi.editor.reading-column") => Some(false),
            Some("texzi.rich.focus-scope") => Some(true),
            _ => None,
        };
        if let Some(rich) = rich {
            return Some((node, rich));
        }
        parent = node.parent_view();
    }
    None
}

#[derive(Clone)]
struct Target {
    owner: WeakView,
    input: WeakView,
}
impl Target {
    fn matches(&self, row: &NshView) -> bool {
        let Some((owner, _)) = body_scope(row) else {
            return false;
        };
        self.owner.upgrade().as_ref() == Some(&owner)
            && self
                .input
                .upgrade()
                .and_then(|v| body_scope(&v))
                .is_some_and(|(live, _)| live == owner)
    }
}

// Rich keyboard input is a sibling of the document scroll. Tool labels
// and notifications can share the focus scope but are outside this node.
fn rich_document(row: &NshView) -> bool {
    let mut parent = row.parent_view();
    while let Some(node) = parent {
        let Some(state) = node.try_state() else {
            return false;
        };
        match state.props.test_id.as_deref() {
            Some("rich-editor-document-scroll" | "rich-editor-document-scroll.secondary") => {
                return true;
            }
            Some("texzi.rich.focus-scope") => return false,
            _ => parent = node.parent_view(),
        }
    }
    false
}

pub(crate) struct Frame {
    cjk: bool,
    cjk_owner: Option<WeakView>,
    target: Option<Target>,
    edit: Option<edits::Paint>,
    preview: Option<calibration::Preview>,
    hold: Option<(i64, i64)>,
    inner: recorder::Frame,
    manual: bool,
    binding: Option<Binding>,
    painted_y: Option<f32>,
    requested: f32,
    scale: f32,
}

impl Frame {
    pub(crate) fn observed_column(
        &self,
        view: &NshView,
        text: &str,
        document: bool,
    ) -> Option<u32> {
        if self.preview.is_some() {
            // Require visible, damaged glyphs for both placeholder and page.
            return (!text.is_empty()).then_some(0);
        }
        self.edit.as_ref()?.index(view, text, document)
    }
    pub(crate) fn glyph_painted(&mut self, row: &NshView, text: &str) {
        if let Some(preview) = &mut self.preview {
            preview.paint(text, row);
        }
        if let Some(p) = &mut self.edit {
            p.painted();
        }
    }
    pub(crate) fn painted(&mut self, text: &str, row: &NshView, document: bool) {
        if self.preview.is_some() {
            return;
        }
        if self.cjk {
            if text.len() > 64 {
                return;
            }
            let marker = text.trim_matches('\u{200b}');
            if !matches!(marker, "TEXZI-CJK-BODY" | "中TEXZI-CJK-BODY") {
                return;
            }
            let Some((owner, rich)) = body_scope(row) else {
                return;
            };
            let is_body = if rich { rich_document(row) } else { document };
            if !is_body
                || (marker == "中TEXZI-CJK-BODY"
                    && !self.target.as_ref().is_some_and(|t| t.matches(row)))
            {
                return;
            }
            if marker == "TEXZI-CJK-BODY" {
                self.cjk_owner = Some(owner.downgrade());
            }
        }
        self.inner.painted(text);
        if !self.manual || !document {
            return;
        }
        if self.binding.is_none() {
            if text.trim_matches('\u{200b}') == "~TEXZI-LARGE-BODY...." {
                if self
                    .target
                    .as_ref()
                    .is_none_or(|target| target.matches(row))
                {
                    self.binding = Binding::capture(row);
                }
            }
        } else if self.painted_y.is_none()
            && let Some(bound) = &self.binding
            && bound.contains(row)
        {
            self.painted_y = Some(bound.position().unwrap_or(f32::NAN));
        }
    }
}

#[derive(Default)]
pub(crate) struct Trace {
    workbench: std::cell::OnceCell<crate::view::WeakView>,
    calibration: Option<calibration::Trial>,
    diagnostics: Option<diagnostics::Diagnostics>,
    display: Option<display::Watch>,
    verdicts: std::cell::OnceCell<verdicts::Log>,
    edits: Option<(&'static edits::Case, edits::Observer)>,
    state: RefCell<Recorder>,
    cjk: bool,
    target: RefCell<Option<Target>>,
    file_root: Option<std::path::PathBuf>,
    file: std::cell::OnceCell<std::fs::File>,
    emitted: Cell<usize>,
    checksum: Cell<u32>,
    failed: Cell<bool>,
    manual: bool,
    binding: RefCell<Option<Binding>>,
    wheel_node: std::cell::OnceCell<std::sync::Arc<std::sync::atomic::AtomicU32>>,
    motion: RefCell<Motion>,
    // Keep the original Present tick, never synthesize a second frame.
    rounded_tail: Cell<Option<i64>>,
    frequency: i64,
    forwarding: Cell<Option<(f32, f32)>>,
}

fn same_dir(left: &std::path::Path, right: &std::path::Path) -> bool {
    left == right || matches!((left.canonicalize(), right.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The isolated root this process was launched for, or that there is none. Only
/// a path: a handle would keep the folder in use. Unset means disabled.
static LAUNCH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();

/// Check once whether this is an isolated synthetic run. The working directory
/// is part of that, so call this before the process leaves the folder it was
/// started in. Every probe goes by this answer, and a later call changes nothing.
pub fn remember_launch() {
    LAUNCH.get_or_init(isolated_launch);
}

fn enabled() -> Option<std::path::PathBuf> {
    LAUNCH.get().cloned().flatten()
}

fn isolated_launch() -> Option<std::path::PathBuf> {
    let root = std::path::PathBuf::from(std::env::var_os("TEXZI_SYNTHETIC_TRACE")?);
    allowed(
        &root,
        &std::env::temp_dir(),
        &std::env::current_dir().ok()?,
        &std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?),
        &std::path::PathBuf::from(std::env::var_os("APPDATA")?),
    )
    .then_some(root)
}

fn allowed(
    root: &std::path::Path,
    temp: &std::path::Path,
    cwd: &std::path::Path,
    local: &std::path::Path,
    roaming: &std::path::Path,
) -> bool {
    root.is_absolute()
        && root
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with("texzi-startup-"))
        && root.parent().is_some_and(|dir| same_dir(dir, temp))
        && same_dir(cwd, &root.join("fixtures"))
        && local == root.join("local")
        && roaming == root.join("roaming")
}
fn tick() -> i64 {
    let mut t = 0;
    // SAFETY: the output points to a live i64.
    unsafe { QueryPerformanceCounter(&mut t) }.map_or(0, |_| t)
}

impl Trace {
    // Keep only the original instance. A reopened window can reuse both IDs.
    pub(crate) fn opened(&self, id: &str, root: &crate::view::NshView) {
        if id == "main"
            && self.workbench.set(root.downgrade()).is_ok()
            && let Some(path) = &self.file_root
        {
            let sink = if self.calibration.is_some() {
                file_sink::calibration(path)
            } else {
                file_sink::create(path)
            };
            if let Ok(file) = sink {
                let _ = self.file.set(file);
                if self.calibration.is_some() {
                    self.event(
                        if self.manual {
                            "wheel_case"
                        } else {
                            "load_case"
                        },
                        self.frequency,
                        tick(),
                    );
                }
                if let Some((case, _)) = &self.edits {
                    self.batch_line(&format!(
                        "TEXZI_PERF3 0 run {} {} {} {} {}\n",
                        self.frequency,
                        case.code,
                        case.count,
                        case.anchor,
                        u8::from(case.rich)
                    ));
                }
            } else {
                self.failed.set(true);
            }
        }
    }

    pub(crate) fn main_pass(&self, root: Option<&crate::view::NshView>, offscreen: bool) -> bool {
        !offscreen
            && root.is_some()
            && self.workbench.get().and_then(|v| v.upgrade()).as_ref() == root
    }

    pub(crate) fn owns_input(&self, view: &crate::view::NshView) -> bool {
        let mut root = view.clone();
        while let Some(parent) = root.parent_view() {
            root = parent;
        }
        self.main_pass(Some(&root), false)
    }

    pub(crate) fn new() -> Option<Box<Self>> {
        enabled().and_then(|root| {
            let mut trace = Self::default();
            // SAFETY: the output points to a live i64; zero fails closed.
            let _ = unsafe { QueryPerformanceFrequency(&mut trace.frequency) };
            trace.checksum.set(0x811c9dc5);
            trace.manual = std::env::var_os("TEXZI_SYNTHETIC_WHEEL").as_deref()
                == Some(std::ffi::OsStr::new("1"));
            let flag = |k: &str| std::env::var_os(k).as_deref() == Some(std::ffi::OsStr::new("1"));
            if flag("TEXZI_SYNTHETIC_TRACE_FILE") {
                trace.file_root = Some(root);
                trace.display = display::Watch::configured(
                    std::env::var_os("TEXZI_SYNTHETIC_DISPLAY").as_deref(),
                );
                trace.edits = edits::configuration().map(|case| (case, edits::Observer::default()));
                if !trace.manual && flag("TEXZI_SYNTHETIC_CJK") {
                    trace.cjk = true;
                    trace.state = RefCell::new(Recorder::cjk());
                }
                if flag("TEXZI_SYNTHETIC_DIAGNOSTICS")
                    && trace.edits.is_none()
                    && std::env::var_os("TEXZI_SYNTHETIC_EDITS").is_none()
                    && trace.manual != flag("TEXZI_SYNTHETIC_CJK")
                {
                    trace.diagnostics = trace
                        .file_root
                        .as_deref()
                        .and_then(|root| diagnostics::Diagnostics::prepare(root, trace.manual));
                }
            }
            if let Some(mode) = std::env::var_os("TEXZI_SYNTHETIC_CALIBRATION") {
                if !trace.can_calibrate(&mode) {
                    return None;
                }
                trace.calibration = Some(calibration::Trial::default());
            }
            Some(Box::new(trace))
        })
    }

    fn arm_diagnostics(&self, owner: Option<WeakView>) {
        if let Some(d) = &self.diagnostics
            && let Some(root) = &self.file_root
            && self.file.get().is_some()
            && !self.failed.get()
        {
            d.arm(root, owner);
        }
    }

    fn flush_tail(&self) {
        if let Some(end) = self.rounded_tail.take() {
            self.decision("scroll_more", "pixel", end);
        }
    }

    fn event(&self, kind: &str, start: i64, end: i64) {
        self.flush_tail();
        if let Some(trial) = &self.calibration {
            trial.record(self, kind, start, end);
            return;
        }
        let count = self.emitted.get();
        if count >= 16384 {
            return;
        }
        let (kind, start) = if count == 16383 {
            ("overflow", 0)
        } else {
            (kind, start)
        };
        self.emitted.set(count + 1);
        if !self.manual && self.file.get().is_none() {
            let _ = writeln!(std::io::stderr().lock(), "TEXZI_PERF1 {kind} {start} {end}");
            return;
        }
        let line = if self.manual {
            format!("TEXZI_PERF2 {} {kind} {start} {end}\n", count + 1)
        } else {
            format!("TEXZI_PERF1 {kind} {start} {end}\n")
        };
        if self.manual || self.file.get().is_some() {
            self.checksum
                .set(line.bytes().fold(self.checksum.get(), |h, b| {
                    (h ^ u32::from(b)).wrapping_mul(16777619)
                }));
        }
        if std::io::stderr().lock().write_all(line.as_bytes()).is_err() && self.manual {
            self.failed.set(true);
        }
        if let Some(file) = self.file.get()
            && file_sink::write(file, &line).is_err()
        {
            self.failed.set(true);
        }
    }

    pub(crate) fn input(&self, view: &NshView, previous: &str, text: &str, ime: bool) {
        if let Some((case, observer)) = &self.edits {
            if ime {
                case.invalidate()
            } else {
                observer.begin(case, view, Some((previous, text)))
            }
            return;
        }
        if !self.manual && self.calibration.is_some() {
            self.failed.set(true);
            return;
        }
        if self.manual && self.calibration.is_some() {
            if ime || text != "~" || !matches!(body_scope(view), Some((_, false))) {
                self.failed.set(true);
            }
            self.target
                .replace(body_scope(view).map(|(owner, _)| Target {
                    owner: owner.downgrade(),
                    input: view.downgrade(),
                }));
        }
        if self.cjk {
            self.target
                .replace(body_scope(view).map(|(owner, _)| Target {
                    owner: owner.downgrade(),
                    input: view.downgrade(),
                }));
        }
        if self.manual && self.binding.borrow().is_some() {
            self.decision("foreign", "input", tick());
        }
        self.state
            .borrow_mut()
            .input(text, ime, tick(), |k, a, b| self.event(k, a, b));
    }

    fn bound(&self, view: &NshView) -> bool {
        self.binding
            .borrow()
            .as_ref()
            .and_then(|b| b.scroll.upgrade())
            .as_ref()
            == Some(view)
    }

    pub(crate) fn wheel(&self, view: &NshView, vertical_notch: bool) {
        let now = tick();
        if let Some(d) = &self.diagnostics
            && self.manual
            && d.received.get()
            && self.bound(view)
        {
            d.handled.set(true);
        }
        let kind = if !self.manual {
            "wheel"
        } else if !vertical_notch || !self.bound(view) || self.frequency <= 0 {
            "foreign"
        } else {
            self.motion.borrow_mut().notch(now, self.frequency)
        };
        let reason = match kind {
            "interrupted" => "pending",
            "foreign" if !vertical_notch => "direction",
            "foreign" if self.frequency <= 0 => "clock",
            "foreign" => "target",
            _ => "accepted",
        };
        self.decision(kind, reason, now);
    }

    pub(crate) fn interrupt(&self, view: &NshView) {
        if self.manual && self.bound(view) {
            self.decision("foreign", "interrupt", tick());
        }
    }

    // A non-smooth notch is forwarded synchronously by Input. The same
    // wheel entry also serves selection auto-scroll and touchpad deltas.
    pub(crate) fn expect_forward(&self, view: &NshView, dx: f32, dy: f32) {
        if self.manual && self.bound(view) {
            self.forwarding.set(Some((dx, dy)));
        }
    }

    pub(crate) fn forwarded(&self, view: &NshView, dx: f32, dy: f32) {
        // The active trial counts the notch once, before any glide routing.
        if !self.manual {
            self.event("wheel", 0, tick());
        } else if !self.bound(view) || self.forwarding.take() != Some((dx, dy)) {
            self.decision("foreign", "forward", tick());
        }
    }

    fn resolve_tail(&self, now: i64, y: f32, position: Option<f32>, scale: f32) -> bool {
        let Some(end) = self.rounded_tail.take() else {
            return false;
        };
        let closed =
            self.motion
                .borrow_mut()
                .close_endpoint(end, now, self.frequency, y, position, scale);
        self.decision(if closed { "scroll" } else { "scroll_more" }, "pixel", end);
        closed
    }

    pub(crate) fn moved(&self, view: &NshView, y: f32, wheel_or_frame: bool, scale: f32) {
        if self.manual && self.bound(view) {
            let now = tick();
            if let Some(d) = &self.diagnostics
                && d.handled.get()
                && wheel_or_frame
                && y.is_finite()
                && y > 0.
            {
                d.moved.set(true);
            }
            if wheel_or_frame && self.rounded_tail.get().is_some() {
                let position = self.binding.borrow().as_ref().and_then(Binding::position);
                if self.resolve_tail(now, y, position, scale) {
                    return;
                }
            }
            let event = if wheel_or_frame {
                self.motion.borrow_mut().request(y, now, self.frequency)
            } else {
                Some(("foreign", "non_wheel"))
            };
            if let Some((kind, reason)) = event {
                self.decision(kind, reason, now);
            }
        } else if self.manual {
            self.flush_tail();
        }
    }

    #[cfg(feature = "editor")]
    pub(crate) fn wheel_node(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicU32>> {
        self.manual
            .then(|| self.wheel_node.get_or_init(Default::default).clone())
    }

    // Only a frame for this exact bound paint layer in this same engine
    // commit can carry the logical origin. Never consult the latest hit offset.
    pub(crate) fn applied_scroll(
        &self,
        batch: &nsh_core::MountBatch,
        offset: Option<(nsh_core::NodeId, f32)>,
    ) {
        if !self.manual {
            return;
        }
        let binding = self.binding.borrow();
        let Some(bound) = binding.as_ref() else {
            return;
        };
        let (Some(layer), Some(scroll)) = (bound.layer.upgrade(), bound.scroll.upgrade()) else {
            return;
        };
        for item in batch.items.iter().rev() {
            if let nsh_core::MountItem::Frame { id, frame } = item
                && *id == layer.id()
            {
                let y = -frame.origin.y.0;
                self.flush_tail();
                self.motion.borrow_mut().commit(
                    offset
                        .filter(|(id, _)| *id == scroll.id())
                        .map(|(_, raw)| raw),
                    y,
                );
                break;
            }
        }
    }

    pub(crate) fn frame(&self, scale: f32) -> Frame {
        Frame {
            cjk: self.cjk,
            cjk_owner: None,
            target: (self.cjk || self.calibration.is_some())
                .then(|| self.target.borrow().clone())
                .flatten(),
            edit: self.edits.as_ref().and_then(|(_, o)| o.frame()),
            preview: (self.calibration.is_some() && !self.manual)
                .then(calibration::Preview::default),
            hold: None,
            inner: self.state.borrow().frame(),
            manual: self.manual,
            binding: self.binding.borrow().clone(),
            painted_y: None,
            scale,
            requested: self.motion.borrow().requested(),
        }
    }

    pub(crate) fn presented(&self, frame: Frame) {
        let end = tick();
        self.flush_tail();
        if self.edits.is_some() {
            self.finish_edit(frame.edit, end);
            return;
        }
        if let Some(preview) = frame.preview {
            preview.presented(self, end);
            return;
        }
        if let Some((start, stop)) = frame.hold {
            self.event("hold", start, stop);
        }
        if let Some(owner) = frame.cjk_owner {
            self.arm_diagnostics(Some(owner));
        }
        let mut large = false;
        self.state
            .borrow_mut()
            .presented(frame.inner, end, |k, a, b| {
                large |= k == "change_large";
                self.event(k, a, b);
            });
        if !self.manual {
            return;
        }
        if large {
            if frame.binding.as_ref().and_then(Binding::at_start) == Some(true)
                && self.motion.borrow_mut().bind_scale(frame.scale)
            {
                if let Some(node) = self.wheel_node.get()
                    && let Some(scroll) = frame.binding.as_ref().and_then(|b| b.scroll.upgrade())
                {
                    node.store(scroll.id(), std::sync::atomic::Ordering::Release);
                }
                self.binding.replace(frame.binding);
                self.arm_diagnostics(None);
                self.arm_verdicts();
                self.event("bound", 0, end);
            } else {
                self.event("unbound", 0, end);
            }
        } else if self.binding.borrow().is_some() && !self.motion.borrow().same_scale(frame.scale) {
            self.decision("unmatched", "scale", end);
        } else if let Some(y) = frame.painted_y {
            let position = self.binding.borrow().as_ref().and_then(Binding::position);
            if position.is_none() || y.is_nan() {
                self.decision("unmatched", "binding", end);
            } else if position != Some(y) {
                self.decision("unmatched", "frame", end);
            } else if frame.requested != self.motion.borrow().requested() {
                self.decision("unmatched", "request", end);
            } else {
                self.record_scroll(y, end);
            }
        }
    }

    fn record_scroll(&self, y: f32, end: i64) {
        let mut motion = self.motion.borrow_mut();
        let straddles = motion.straddles_endpoint(y);
        let result = motion.decide(y, end, self.frequency);
        drop(motion);
        if let Some((kind, reason)) = result {
            if straddles && (kind, reason) == ("scroll_more", "pixel") {
                // Only the immediately following endpoint can confirm that
                // this fractional request was already covered by the frame.
                self.rounded_tail.set(Some(end));
            } else {
                self.decision(kind, reason, end);
            }
        }
    }
}

// Only a complete trace from one surface is eligible. A lost trailer,
// failed write, or a second emitting surface invalidates the whole run.
impl Drop for Trace {
    fn drop(&mut self) {
        self.flush_tail();
        if self.emitted.get() == 0 || (!self.manual && self.file.get().is_none()) {
            return;
        }
        if let Some((case, _)) = &self.edits
            && !case.complete()
        {
            case.incomplete_costs(self);
            if let Some(line) = case.partial() {
                self.batch_line(&line);
            }
            self.failed.set(true);
        }
        self.write_display();
        if let Some(trial) = &self.calibration {
            trial.finish(self);
            return;
        }
        let status = if self.failed.get() { "failed" } else { "end" };
        let version = if self.edits.is_some() {
            3
        } else if self.manual {
            2
        } else {
            1
        };
        let line = format!(
            "TEXZI_PERF{version} {status} {} {}\n",
            self.emitted.get(),
            self.checksum.get()
        );
        if self.manual {
            let _ = std::io::stderr().lock().write_all(line.as_bytes());
        }
        if let Some(file) = self.file.get() {
            let _ = file_sink::write(file, &line);
        }
        if let Some(log) = self.verdicts.get() {
            log.finish(status, self.emitted.get(), self.checksum.get());
        }
    }
}

#[cfg(test)]
mod workbench_tests {
    use super::Trace;
    use crate::view::NshView;
    use nsh_core::ViewKind;

    #[test]
    fn only_the_declared_workbench_can_pair_input_and_present() {
        let trace = Trace::default();
        let other = NshView::new(8, ViewKind::Modal);
        let root = NshView::new(7, ViewKind::Modal);
        let field = NshView::new(10, ViewKind::Input);
        field.insert_before(&root, None);
        trace.opened("texzi-blitz", &other);
        assert!(!trace.owns_input(&field));
        trace.opened("main", &root);
        assert!(trace.owns_input(&field));
        assert!(trace.main_pass(Some(&root), false));
        assert!(!trace.main_pass(None, false));
        assert!(!trace.main_pass(Some(&root), true));
        assert!(!trace.main_pass(Some(&other), false));
        let foreign = NshView::new(11, ViewKind::Input);
        foreign.insert_before(&other, None);
        assert!(!trace.owns_input(&foreign));
        let reopened = NshView::new(7, ViewKind::Modal);
        trace.opened("main", &reopened);
        assert!(!trace.main_pass(Some(&reopened), false));
    }
}

#[cfg(test)]
mod trace_file_tests {
    use super::*;
    use nsh_core::ViewKind;

    #[test]
    fn capture_guards_reject_wrong_root_cwd_and_profile() {
        let tmp = std::env::temp_dir();
        let root = tmp.join("texzi-startup-guard");
        let cwd = root.join("fixtures");
        let local = root.join("local");
        let roaming = root.join("roaming");
        assert!(allowed(&root, &tmp, &cwd, &local, &roaming));
        assert!(!allowed(&root, &tmp, &root, &local, &roaming));
        assert!(!allowed(&root, &root, &cwd, &local, &roaming));
        assert!(!allowed(&root, &tmp, &cwd, &tmp, &roaming));
        assert!(!allowed(&root, &tmp, &cwd, &local, &tmp));
        let wrong = tmp.join("different");
        assert!(!allowed(
            &wrong,
            &tmp,
            &wrong.join("fixtures"),
            &wrong.join("local"),
            &wrong.join("roaming")
        ));
    }

    #[test]
    fn only_the_bound_scroll_and_layer_in_one_batch_resolve_rounded_neighbours() {
        let mut trace = Trace::default();
        trace.manual = true;
        let editor = NshView::new(1, ViewKind::View);
        let scroll = NshView::new(2, ViewKind::View);
        let layer = NshView::new(3, ViewKind::View);
        trace.binding.replace(Some(Binding {
            editor: editor.downgrade(),
            scroll: scroll.downgrade(),
            layer: layer.downgrade(),
        }));
        let batch = |id| {
            let mut frame = nsh_core::Bounds::default();
            frame.origin.y = nsh_core::Points(-5.);
            nsh_core::MountBatch {
                items: vec![nsh_core::MountItem::Frame { id, frame }],
            }
        };
        let mut motion = trace.motion.borrow_mut();
        motion.bind_scale(1.);
        motion.notch(0, 1000);
        motion.request(4.1, 1, 1000);
        motion.request(4.8, 2, 1000);
        drop(motion);
        for (layer, offset) in [
            (4, Some((2, 4.8))),
            (3, None),
            (3, Some((1, 4.8))),
            (3, Some((2, 4.7))),
        ] {
            trace.applied_scroll(&batch(layer), offset);
            assert_eq!(
                trace.motion.borrow_mut().submit(5., 3, 1000),
                Some("unmatched")
            );
        }
        trace.applied_scroll(&batch(3), Some((2, 4.8)));
        assert_eq!(
            trace.motion.borrow_mut().submit(5., 4, 1000),
            Some("scroll")
        );
        assert!(trace.motion.borrow().settled());
    }

    #[test]
    fn file_only_opens_for_main_and_finishes_with_matching_checksum() {
        let dir = std::env::temp_dir().join(format!("texzi-startup-frames-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("events.txt");
        for manual in [false, true] {
            let mut trace = Trace::default();
            trace.manual = manual;
            trace.file_root = Some(dir.clone());
            trace.checksum.set(0x811c9dc5);
            let root = NshView::new(1, ViewKind::Modal);
            trace.opened("texzi-blitz", &root);
            assert!(!path.exists());
            trace.opened("main", &root);
            trace.event("body", 0, 15);
            drop(trace);
            let version = if manual { 2 } else { 1 };
            let line = if manual {
                "TEXZI_PERF2 1 body 0 15\n"
            } else {
                "TEXZI_PERF1 body 0 15\n"
            };
            let hash = line.bytes().fold(0x811c9dc5u32, |h, b| {
                (h ^ u32::from(b)).wrapping_mul(16777619)
            });
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!("{line}TEXZI_PERF{version} end 1 {hash}\n")
            );
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn cjk_does_not_pair_a_label_or_a_different_editor_with_the_input() {
        for rich in [true, false] {
            let mut trace = Trace::default();
            trace.cjk = true;
            trace.state = RefCell::new(Recorder::cjk());
            let a = NshView::new(2, ViewKind::View);
            let b = NshView::new(3, ViewKind::View);
            for view in [&a, &b] {
                view.state_mut().props.test_id = Some(
                    if rich {
                        "texzi.rich.focus-scope"
                    } else {
                        "texzi.editor.reading-column"
                    }
                    .into(),
                );
            }
            let input = NshView::new(4, ViewKind::Input);
            let row = NshView::new(5, ViewKind::Text);
            let other = NshView::new(6, ViewKind::Text);
            input.insert_before(&a, None);
            let scroll = NshView::new(9, ViewKind::View);
            scroll.state_mut().props.test_id = Some("rich-editor-document-scroll".into());
            scroll.insert_before(&a, None);
            row.insert_before(&scroll, None);
            other.insert_before(&b, None);
            let target = Target {
                owner: a.downgrade(),
                input: input.downgrade(),
            };
            assert!(target.matches(&row));
            assert!(!target.matches(&other));
            assert!(!trace.owns_input(&input));
            let root = NshView::new(7, ViewKind::Modal);
            a.insert_before(&root, None);
            b.insert_before(&root, None);
            trace.opened("main", &root);
            assert!(trace.owns_input(&input));
            let mut initial = trace.frame(1.);
            initial.painted("TEXZI-CJK-BODY", &row, !rich);
            trace.presented(initial);
            trace.input(&input, "", "中", false);
            assert_eq!(trace.emitted.get(), 2);
            let label = NshView::new(8, ViewKind::Text);
            label.insert_before(&a, None);
            let mut wrong = trace.frame(1.);
            wrong.painted("中TEXZI-CJK-BODY", &label, false);
            wrong.painted("中TEXZI-CJK-BODY", &other, !rich);
            trace.presented(wrong);
            assert_eq!(trace.emitted.get(), 2);
            let mut right = trace.frame(1.);
            right.painted("中TEXZI-CJK-BODY", &row, !rich);
            trace.presented(right);
            assert_eq!(trace.emitted.get(), 3);
        }
    }
}

// The working directory, the environment and the answer belong to the whole
// process. So each case runs this test program again as its own child.
#[cfg(test)]
mod launch_tests {
    use super::*;
    use crate::surface::Surface;
    use std::{
        path::{Path, PathBuf},
        process::Command,
    };

    const CASE: &str = "TEXZI_TEST_PROBE_LAUNCH";

    /// Leave the launch folder the way the application does.
    fn leave() {
        let program = std::env::current_exe().unwrap();
        std::env::set_current_dir(program.parent().unwrap()).unwrap();
    }

    fn page() -> Option<&'static FirstPage> {
        let root = PathBuf::from(std::env::var_os("TEXZI_SYNTHETIC_TRACE")?);
        let path = root.join("fixtures/large.txt").canonicalize().ok()?;
        FirstPage::claim(&path)
    }

    /// Run the named test again in `cwd`, as a launch for `root`.
    fn child(test: &str, case: &str, probe: &str, root: &Path, cwd: &Path) -> Command {
        let mut child = Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("TEXZI_SYNTHETIC_") {
                child.env_remove(name);
            }
        }
        child
            .args(["--exact", &format!("performance::launch_tests::{test}")])
            .current_dir(cwd)
            .env(CASE, case)
            .env("TEXZI_SYNTHETIC_TRACE", root)
            .env("LOCALAPPDATA", root.join("local"))
            .env("APPDATA", root.join("roaming"));
        match probe {
            "calibration" => child
                .env("TEXZI_SYNTHETIC_TRACE_FILE", "1")
                .env("TEXZI_SYNTHETIC_CALIBRATION", "load-v1")
                .env(
                    calibration::TEST_DOCUMENT,
                    root.join("fixtures").join("large.txt"),
                ),
            "edits" => child
                .env("TEXZI_SYNTHETIC_TRACE_FILE", "1")
                .env("TEXZI_SYNTHETIC_EDITS", "short-first-rich-10"),
            _ => &mut child,
        };
        child
    }

    fn passes(mut child: Command, what: &str) {
        let done = child.output().unwrap();
        let said = String::from_utf8_lossy(&done.stdout);
        assert!(
            done.status.success() && said.contains("1 passed"),
            "{what}: {said}{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    /// The folders of an isolated run, in `parent`.
    fn isolated(parent: &Path, label: &str) -> PathBuf {
        let root = parent.join(format!("texzi-startup-{label}-{}", std::process::id()));
        for folder in ["fixtures", "local", "roaming"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["short.md", "large.txt"] {
            std::fs::write(root.join("fixtures").join(file), b"synthetic").unwrap();
        }
        root
    }

    #[test]
    fn probes_work_after_the_process_left_its_launch_folder() {
        if let Some(probe) = std::env::var_os(CASE) {
            let fixtures = std::env::current_dir().unwrap();
            // Nothing runs on the environment alone.
            assert!(Trace::new().is_none() && page().is_none());
            remember_launch();
            leave();
            assert!(!same_dir(&std::env::current_dir().unwrap(), &fixtures));
            remember_launch();
            let surface = Surface::new(Default::default());
            let trace = surface.performance.as_ref().expect("a trace");
            assert_eq!(trace.calibration.is_some(), probe == "calibration");
            assert_eq!(page().is_some(), probe == "calibration");
            assert_eq!(trace.edits.is_some(), probe == "edits");
            assert_eq!(edits::configuration().is_some(), probe == "edits");
            // The answer is no handle: the folder can be renamed meanwhile.
            let root = fixtures.parent().unwrap();
            let moved = root.with_extension("moved");
            std::fs::rename(root, &moved).unwrap();
            std::fs::rename(&moved, root).unwrap();
            return;
        }
        let root = isolated(&std::env::temp_dir(), "leave");
        let test = "probes_work_after_the_process_left_its_launch_folder";
        for probe in ["trace", "calibration", "edits"] {
            let child = child(test, probe, probe, &root, &root.join("fixtures"));
            passes(child, probe);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_probe_starts_without_an_isolated_launch() {
        if let Some(case) = std::env::var_os(CASE) {
            let started_in = std::env::current_dir().unwrap();
            if case == "late" {
                leave();
            }
            if case != "unasked" {
                remember_launch();
            }
            if case == "late" {
                // Coming back does not make up for it.
                std::env::set_current_dir(started_in).unwrap();
                remember_launch();
            }
            assert!(Trace::new().is_none());
            assert!(Surface::new(Default::default()).performance.is_none());
            assert!(page().is_none());
            assert!(edits::configuration().is_none() && edits::active().is_none());
            return;
        }
        let temp = std::env::temp_dir();
        let root = isolated(&temp, "refuse");
        // Everything is right about this one, except where it is.
        let nested = isolated(&root, "nested");
        let fixtures = root.join("fixtures");
        let test = "no_probe_starts_without_an_isolated_launch";
        for probe in ["trace", "calibration", "edits"] {
            let run = |case: &str, root: &Path, cwd: &Path| child(test, case, probe, root, cwd);
            passes(run("unasked", &root, &fixtures), "never asked");
            passes(run("late", &root, &fixtures), "asked too late");
            passes(run("cwd", &root, &root), "another launch folder");
            let inside = nested.join("fixtures");
            passes(run("parent", &nested, &inside), "another parent");
            for name in ["LOCALAPPDATA", "APPDATA"] {
                let mut child = run("profile", &root, &fixtures);
                child.env(name, &temp);
                passes(child, name);
            }
            let mut plain = run("plain", &root, &fixtures);
            plain.env_remove("TEXZI_SYNTHETIC_TRACE");
            passes(plain, "no configuration");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
