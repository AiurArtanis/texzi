//! Opt-in synthetic benchmark only. Never emit text, paths, HWNDs or coordinates.
//! QPC is shared with the launcher. A successful Present is not a scan-out.
use std::{
    cell::{Cell, RefCell},
    io::Write,
    time::Instant,
};
use windows::Win32::System::Performance::QueryPerformanceCounter;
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
        if scroll.parent_view()? != editor || layer.parent_view()?.parent_view()? != editor {
            return None;
        }
        let painted = -layer.try_state()?.frame.origin.y.0;
        let state = scroll.try_state()?;
        let hit = state.scroll.as_ref()?;
        // Core rounds layout to device pixels; the scroll host uses DIPs.
        (!hit.horizontal && (hit.origin().y.0 - painted).abs() <= 1.).then_some(painted)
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
    movement: Option<u64>,
    painted_y: Option<f32>,
}

impl Frame {
    pub(crate) fn painted(&mut self, text: &str, row: &NshView, document: bool) {
        self.inner.painted(text);
        if !self.manual || !document {
            return;
        }
        if self.movement.is_none() {
            if text.trim_matches('\u{200b}') == "~TEXZI-LARGE-BODY...." {
                self.binding = Binding::capture(row);
            }
        } else if self.painted_y.is_none()
            && let Some(bound) = &self.binding
            && bound.contains(row)
        {
            self.painted_y = bound.position();
        }
    }
}

#[derive(Default)]
pub(crate) struct Trace {
    state: RefCell<Recorder>,
    emitted: Cell<usize>,
    manual: bool,
    binding: RefCell<Option<Binding>>,
    motion: RefCell<Motion>,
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
        enabled().then(|| {
            Box::new(Self {
                manual: std::env::var_os("TEXZI_SYNTHETIC_WHEEL").as_deref()
                    == Some(std::ffi::OsStr::new("1")),
                ..Self::default()
            })
        })
    }

    fn event(&self, kind: &str, start: i64, end: i64) {
        let count = self.emitted.get();
        if count == 16383 {
            self.emitted.set(16384);
            let _ = writeln!(std::io::stderr().lock(), "TEXZI_PERF1 overflow 0 {end}");
        } else if count < 16383 {
            self.emitted.set(count + 1);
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
        let kind = if !self.manual {
            "wheel"
        } else if !vertical_notch || !self.bound(view) {
            "foreign"
        } else {
            self.motion.borrow_mut().notch(Instant::now())
        };
        self.event(kind, 0, tick());
    }

    pub(crate) fn forwarded(&self) {
        // The active trial counts the notch once, before any glide routing.
        if !self.manual {
            self.event("wheel", 0, tick());
        }
    }

    pub(crate) fn moved(&self, view: &NshView, y: f32) {
        if self.manual && self.bound(view) && self.motion.borrow_mut().moved(y, Instant::now()) {
            self.event("motion", 0, tick());
        }
    }

    pub(crate) fn frame(&self) -> Frame {
        let movement = self.motion.borrow().sample();
        Frame {
            inner: self.state.borrow().frame(),
            manual: self.manual,
            binding: movement.and_then(|_| self.binding.borrow().clone()),
            movement,
            painted_y: None,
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
            if frame.binding.as_ref().and_then(Binding::position) == Some(0.) {
                self.binding.replace(frame.binding);
                self.event("bound", 0, end);
            } else {
                self.event("unbound", 0, end);
            }
        } else if let (Some(generation), Some(y)) = (frame.movement, frame.painted_y)
            && self.binding.borrow().as_ref().and_then(Binding::position) == Some(y)
            && self
                .motion
                .borrow_mut()
                .submit(generation, y, Instant::now())
        {
            self.event("scroll", 0, end);
        }
    }
}
