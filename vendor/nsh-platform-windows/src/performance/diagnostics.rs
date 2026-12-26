//! Optional one-shot fixture observations, independent of latency acceptance.
use super::{Trace, body_scope, file_sink};
use crate::{
    surface::Surface,
    view::{NshView, WeakView},
};
use std::{
    cell::{Cell, OnceCell},
    fs::File,
    io::{self, Read},
    path::Path,
};
use windows::Win32::{
    Foundation::HWND,
    UI::Input::{
        Ime::{
            IME_CMODE_NATIVE, IME_CONVERSION_MODE, IME_SENTENCE_MODE, ImmGetContext,
            ImmGetConversionStatus, ImmGetOpenStatus, ImmReleaseContext,
        },
        KeyboardAndMouse::GetKeyboardLayout,
    },
};

#[derive(Default)]
pub(super) struct Diagnostics {
    output: OnceCell<File>,
    pointer: OnceCell<File>,
    samples: Cell<u32>,
    sampling: Cell<bool>,
    owner: std::cell::RefCell<Option<WeakView>>,
    context: OnceCell<Context>,
    composition: Cell<bool>,
    commit: Cell<bool>,
    finished: Cell<bool>,
    pub(super) received: Cell<bool>,
    pub(super) handled: Cell<bool>,
    pub(super) moved: Cell<bool>,
}

struct Context {
    language: &'static str,
    open: Option<bool>,
    native: Option<bool>,
}

fn language(id: u16) -> &'static str {
    match id {
        0 => "unknown",
        0x0804 | 0x1004 => "zh-Hans",
        _ => "other",
    }
}

fn context(hwnd: HWND) -> Context {
    // SAFETY: only the calling thread's layout and its own focused field's
    // window. No setter, profile activation or composition string query.
    unsafe {
        let mut sample = Context {
            language: language(GetKeyboardLayout(0).0 as usize as u16),
            open: None,
            native: None,
        };
        let imc = ImmGetContext(hwnd);
        if !imc.is_invalid() {
            sample.open = Some(ImmGetOpenStatus(imc).as_bool());
            let mut conversion = IME_CONVERSION_MODE(0);
            let mut sentence = IME_SENTENCE_MODE(0);
            if ImmGetConversionStatus(imc, Some(&mut conversion), Some(&mut sentence)).as_bool() {
                sample.native = Some(conversion.0 & IME_CMODE_NATIVE.0 != 0);
            }
            let _ = ImmReleaseContext(hwnd, imc);
        }
        sample
    }
}

fn matches_fixture(mut file: File, wheel: bool) -> io::Result<bool> {
    let len = file.metadata()?.len();
    if !wheel {
        let mut bytes = [0; 15];
        return Ok(len == 15
            && file.read_exact(&mut bytes).is_ok()
            && &bytes == b"TEXZI-CJK-BODY\n");
    }
    if len != 20 * 1024 * 1024 {
        return Ok(false);
    }
    let mut row = [b'.'; 128];
    row[..16].copy_from_slice(b"TEXZI-LARGE-BODY");
    row[127] = b'\n';
    let mut expected = row.repeat(512);
    expected[20] = b'\n';
    let mut chunk = vec![0; expected.len()];
    for _ in 0..320 {
        file.read_exact(&mut chunk)?;
        if chunk != expected {
            return Ok(false);
        }
        expected[20] = b'.';
    }
    Ok(true)
}

impl Diagnostics {
    fn report_pointer(&self, file: &File, now: i64, frequency: i64, hit: bool) {
        if self.received.get() || now <= 0 || frequency <= 0 || self.samples.get() >= 512 {
            return;
        }
        let seq = self.samples.get() + 1;
        let line = format!("TEXZI_POINTER1 {seq} {now} {frequency} {}\n", u8::from(hit));
        self.samples.set(if file_sink::write(file, &line).is_ok() {
            seq
        } else {
            512
        });
    }

    pub(super) fn prepare(root: &Path, wheel: bool) -> Option<Self> {
        let dir = root.join("fixtures");
        let _pins = file_sink::pin(&dir).ok()?;
        let path = dir.join(if wheel { "large.txt" } else { "body.md" });
        matches_fixture(file_sink::fixture(&path).ok()?, wheel)
            .ok()?
            .then(Self::default)
    }

    pub(super) fn wheel_armed(&self) -> bool {
        self.output.get().is_some() && self.owner.borrow().is_none()
    }

    pub(super) fn arm(&self, root: &Path, owner: Option<WeakView>) {
        if self.context.get().is_some() {
            return;
        }
        // Switching to source before typing can remount the entire editor.
        self.owner.replace(owner);
        if self.output.get().is_some() {
            return;
        }
        if let Ok(file) = file_sink::diagnostics(root) {
            let _ = self.output.set(file);
            if self.owner.borrow().is_none()
                && std::env::var_os("TEXZI_SYNTHETIC_CALIBRATION").is_none()
                && std::env::var("TEXZI_SYNTHETIC_POINTER").as_deref() == Ok("1")
                && let Ok(f) = file_sink::pointer(root)
            {
                let _ = self.pointer.set(f);
            }
        }
    }
}

impl Trace {
    // Event driven only. The real pointer may stay still across activation,
    // so also sample after a window paint. Never request a frame or a timer.
    pub(crate) fn observe_pointer(
        &self,
        surface: &Surface,
        id: nsh_core::NodeId,
        hwnd: HWND,
        leave: bool,
    ) {
        let Some(d) = &self.diagnostics else { return };
        let Some(file) = d.pointer.get() else { return };
        if !self.manual
            || self.failed.get()
            || self.calibration.is_some()
            || self.frequency <= 0
            || d.received.get()
            || d.samples.get() >= 512
            || d.sampling.get()
            || !self
                .workbench
                .get()
                .and_then(|v| v.upgrade())
                .is_some_and(|r| r.attached() && r.id() == id)
        {
            return;
        }
        let Some(_root) = crate::app_window::enter(surface, id) else {
            return;
        };
        if self.workbench.get().and_then(|v| v.upgrade()).as_ref() != Some(&surface.input_root()) {
            return;
        }
        d.sampling.set(true);
        let now = super::tick();
        // SAFETY: read-only foreground equality for our own live window.
        let foreground =
            || unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd };
        let hit = !leave
            && foreground()
            && self
                .binding
                .borrow()
                .as_ref()
                .and_then(super::Binding::at_start)
                == Some(true)
            && crate::chrome::content_under_pointer(surface, hwnd)
                .and_then(|((x, y), _)| crate::input::scroll_target(surface, x, y, 0., 1.))
                .is_some_and(|v| self.bound(&v))
            && foreground();
        d.sampling.set(false);
        d.report_pointer(file, now, self.frequency, hit);
    }

    pub(crate) fn wheel_received(&self, id: nsh_core::NodeId) {
        if let Some(d) = &self.diagnostics
            && self.manual
            && d.output.get().is_some()
            && self
                .workbench
                .get()
                .and_then(|r| r.upgrade())
                .is_some_and(|r| r.id() == id && r.attached())
        {
            d.received.set(true);
        }
    }

    pub(crate) fn observe_composition(
        &self,
        surface: &Surface,
        view: &NshView,
        composing: bool,
        change: Option<bool>,
    ) {
        let Some(d) = &self.diagnostics else { return };
        if !self.cjk
            || d.output.get().is_none()
            || d.finished.get()
            || self.failed.get()
            || !self.owns_input(view)
            || !crate::text_input::diagnostic_target(surface, view)
            || !body_scope(view).is_some_and(|(v, _)| {
                d.owner.borrow().as_ref().and_then(|w| w.upgrade()).as_ref() == Some(&v)
            })
        {
            return;
        }
        if d.context.get().is_none() {
            let id = crate::app_window::window_of(surface, view);
            let Some(hwnd) = crate::app_window::hwnd_of(surface, id) else {
                return;
            };
            let _ = d.context.set(context(hwnd));
        }
        if composing {
            d.composition.set(true);
        }
        if let Some(ime) = change {
            d.commit.set(ime);
            d.finished.set(true);
        }
    }
}

fn flag(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "1",
        Some(false) => "0",
        None => "unknown",
    }
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        let Some(file) = self.output.get() else {
            return;
        };
        let line = if self.owner.get_mut().is_some() {
            let c = self.context.get();
            format!(
                "TEXZI_DIAG1 cjk {} {} {} {} {}\n",
                c.map_or("unknown", |v| v.language),
                flag(c.and_then(|v| v.open)),
                flag(c.and_then(|v| v.native)),
                u8::from(self.composition.get()),
                u8::from(self.commit.get())
            )
        } else {
            format!(
                "TEXZI_DIAG1 wheel {} {} {}\n",
                u8::from(self.received.get()),
                u8::from(self.handled.get()),
                u8::from(self.moved.get())
            )
        };
        let _ = file_sink::write(file, &line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::ViewKind;
    use std::fs;

    #[test]
    fn pointer_receipts_stop_at_wheel_and_never_replace_a_leaf() {
        let root =
            std::env::temp_dir().join(format!("texzi-startup-pointer-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = file_sink::pointer(&root).unwrap();
        let d = Diagnostics::default();
        d.report_pointer(&file, 0, 1000, true);
        d.report_pointer(&file, 1, 0, true);
        d.report_pointer(&file, 10, 1000, false);
        d.report_pointer(&file, 20, 1000, true);
        d.received.set(true);
        d.report_pointer(&file, 30, 1000, true);
        drop(file);
        assert!(file_sink::pointer(&root).is_err());
        let path = root.join("pointer.txt");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "TEXZI_POINTER1 1 10 1000 0\nTEXZI_POINTER1 2 20 1000 1\n"
        );
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn exact_cjk_fixture_and_new_sidecar_only() {
        let root = std::env::temp_dir().join(format!("texzi-startup-diag-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("fixtures");
        fs::create_dir(&dir).unwrap();
        let body = dir.join("body.md");
        let output = root.join("diagnostics.txt");
        fs::write(&body, b"TEXZI-CJK-BODX\n").unwrap();
        assert!(Diagnostics::prepare(&root, false).is_none());
        fs::write(&body, b"TEXZI-CJK-BODY\n").unwrap();
        fs::hard_link(&body, &output).unwrap();
        assert!(Diagnostics::prepare(&root, false).is_none());
        fs::remove_file(&output).unwrap();
        let d = Diagnostics::prepare(&root, false).unwrap();
        assert!(!output.exists());
        let owner = NshView::new(2, ViewKind::View);
        d.arm(&root, Some(owner.downgrade()));
        assert!(file_sink::diagnostics(&root).is_err());
        drop(d);
        assert_eq!(
            fs::read_to_string(&output).unwrap(),
            "TEXZI_DIAG1 cjk unknown unknown unknown 0 0\n"
        );
        assert_eq!(language(0x0804), "zh-Hans");
        assert_eq!(language(0x0409), "other");
        assert_eq!(language(0), "unknown");
        fs::remove_file(output).unwrap();
        fs::remove_file(body).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn wheel_entry_precedes_bound_handling_and_movement() {
        let root =
            std::env::temp_dir().join(format!("texzi-startup-wheel-diag-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("fixtures");
        fs::create_dir(&dir).unwrap();
        let large = dir.join("large.txt");
        let mut data = format!("{:.<127}\n", "TEXZI-LARGE-BODY")
            .repeat(163840)
            .into_bytes();
        data[20] = b'\n';
        fs::write(&large, &data).unwrap();
        let mut t = Trace::default();
        t.manual = true;
        t.diagnostics = Diagnostics::prepare(&root, true);
        *data.last_mut().unwrap() = b'.';
        fs::write(&large, data).unwrap();
        assert!(Diagnostics::prepare(&root, true).is_none());
        let main = NshView::new(1, ViewKind::Modal);
        main.set_invalidate(std::rc::Rc::new(|_, _| {}));
        t.opened("main", &main);
        let scroll = NshView::new(2, ViewKind::Scroll);
        let other = NshView::new(3, ViewKind::Scroll);
        let d = t.diagnostics.as_ref().unwrap();
        t.wheel_received(1);
        assert!(!d.received.get());
        d.arm(&root, None);
        t.wheel_received(4);
        assert!(!d.received.get());
        t.wheel_received(1);
        assert!(d.received.get() && !d.handled.get());
        t.binding.replace(Some(super::super::Binding {
            scroll: scroll.downgrade(),
            layer: main.downgrade(),
            editor: main.downgrade(),
        }));
        t.wheel(&other, true);
        assert!(!d.handled.get());
        t.wheel(&scroll, true);
        t.moved(&other, 1., true, 1.);
        assert!(d.handled.get() && !d.moved.get());
        t.moved(&scroll, 1., true, 1.);
        drop(t);
        let out = root.join("diagnostics.txt");
        assert_eq!(
            fs::read_to_string(&out).unwrap(),
            "TEXZI_DIAG1 wheel 1 1 1\n"
        );
        fs::remove_file(out).unwrap();
        fs::remove_file(large).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
