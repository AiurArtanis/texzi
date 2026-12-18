//! Opt-in synthetic benchmark only. Never emit text, paths, HWNDs or coordinates.
//! QPC is shared with the launcher. A successful Present is not a scan-out.
use std::{
    cell::{Cell, RefCell},
    io::Write,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
mod recorder;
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

pub(crate) struct Frame {
    inner: recorder::Frame,
    manual: bool,
    binding: Option<Binding>,
    painted_y: Option<f32>,
    requested: f32,
    scale: f32,
}

impl Frame {
    pub(crate) fn painted(&mut self, text: &str, row: &NshView, document: bool) {
        self.inner.painted(text);
        if !self.manual || !document {
            return;
        }
        if self.binding.is_none() {
            if text.trim_matches('\u{200b}') == "~TEXZI-LARGE-BODY...." {
                self.binding = Binding::capture(row);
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
    state: RefCell<Recorder>,
    emitted: Cell<usize>,
    checksum: Cell<u32>,
    failed: Cell<bool>,
    manual: bool,
    binding: RefCell<Option<Binding>>,
    motion: RefCell<Motion>,
    frequency: i64,
    forwarding: Cell<Option<(f32, f32)>>,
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
    // Keep only the original instance. A reopened window can reuse both IDs.
    pub(crate) fn opened(&self, id: &str, root: &crate::view::NshView) {
        if id == "main" {
            let _ = self.workbench.set(root.downgrade());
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
        enabled().then(|| {
            let mut frequency = 0;
            // SAFETY: the output points to a live i64; zero fails closed.
            let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
            Box::new(Self {
                frequency,
                checksum: Cell::new(0x811c9dc5),
                manual: std::env::var_os("TEXZI_SYNTHETIC_WHEEL").as_deref()
                    == Some(std::ffi::OsStr::new("1")),
                ..Self::default()
            })
        })
    }

    fn event(&self, kind: &str, start: i64, end: i64) {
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
        if self.manual {
            let line = format!("TEXZI_PERF2 {} {kind} {start} {end}\n", count + 1);
            self.checksum
                .set(line.bytes().fold(self.checksum.get(), |h, b| {
                    (h ^ u32::from(b)).wrapping_mul(16777619)
                }));
            if std::io::stderr().lock().write_all(line.as_bytes()).is_err() {
                self.failed.set(true);
            }
        } else {
            let _ = writeln!(std::io::stderr().lock(), "TEXZI_PERF1 {kind} {start} {end}");
        }
    }

    pub(crate) fn input(&self, text: &str, ime: bool) {
        if self.manual && self.binding.borrow().is_some() {
            self.event("foreign", 0, tick());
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
        let kind = if !self.manual {
            "wheel"
        } else if !vertical_notch || !self.bound(view) || self.frequency <= 0 {
            "foreign"
        } else {
            self.motion.borrow_mut().notch(now, self.frequency)
        };
        self.event(kind, 0, now);
    }

    pub(crate) fn interrupt(&self, view: &NshView) {
        if self.manual && self.bound(view) {
            self.event("foreign", 0, tick());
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
            self.event("foreign", 0, tick());
        }
    }

    pub(crate) fn moved(&self, view: &NshView, y: f32, wheel_or_frame: bool) {
        if self.manual && self.bound(view) {
            let now = tick();
            let event = if wheel_or_frame {
                self.motion.borrow_mut().moved(y, now, self.frequency)
            } else {
                Some("foreign")
            };
            if let Some(kind) = event {
                self.event(kind, 0, now);
            }
        }
    }

    pub(crate) fn frame(&self, scale: f32) -> Frame {
        Frame {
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
                self.binding.replace(frame.binding);
                self.event("bound", 0, end);
            } else {
                self.event("unbound", 0, end);
            }
        } else if self.binding.borrow().is_some() && !self.motion.borrow().same_scale(frame.scale) {
            self.event("unmatched", 0, end);
        } else if let Some(y) = frame.painted_y {
            if self.binding.borrow().as_ref().and_then(Binding::position) != Some(y)
                || frame.requested != self.motion.borrow().requested()
            {
                self.event("unmatched", 0, end);
            } else if let Some(kind) = self.motion.borrow_mut().submit(y, end, self.frequency) {
                self.event(kind, 0, end);
            }
        }
    }
}

// Only a complete trace from one surface is eligible. A lost trailer,
// failed write, or a second emitting surface invalidates the whole run.
impl Drop for Trace {
    fn drop(&mut self) {
        if self.manual && self.emitted.get() != 0 {
            let status = if self.failed.get() { "failed" } else { "end" };
            let _ = writeln!(
                std::io::stderr().lock(),
                "TEXZI_PERF2 {status} {} {}",
                self.emitted.get(),
                self.checksum.get()
            );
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
