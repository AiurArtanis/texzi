//! Optional companion for synthetic file traces. No display names, IDs,
//! window handles, coordinates or fixture content are serialized.
use std::cell::Cell;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow},
    UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
};

#[derive(Clone, Copy, PartialEq)]
struct Sample {
    // Process-local comparison only. Never emitted.
    monitor: usize,
    display: u64,
    width: u32,
    height: u32,
    dpi: u32,
    hz: Option<u32>,
}

fn rate(value: Option<f32>) -> Option<u32> {
    value
        .filter(|hz| hz.is_finite() && *hz > 1.0 && hz.fract() == 0.0 && *hz < u32::MAX as f32)
        .map(|hz| hz as u32)
}

fn current(hwnd: HWND) -> Option<Sample> {
    // SAFETY: own live main HWND, no monitor fallback for offscreen windows.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    if monitor.0.is_null() {
        return None;
    }
    let screens = crate::window_state::Screens::read();
    let s = screens.of(monitor)?;
    let mut x = 0;
    let mut y = 0;
    // Screens::read may substitute scale 1 on failure. Verify independently.
    // SAFETY: monitor from the same enumeration, valid outputs, own window.
    unsafe {
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).ok()?;
        if x == 0
            || x != y
            || x != GetDpiForWindow(hwnd)
            || s.scale != x as f32 / 96.0
            || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) != monitor
        {
            return None;
        }
    }
    Some(Sample {
        monitor: monitor.0 as usize,
        display: s.display.id.0,
        width: s.native.right.checked_sub(s.native.left)?.try_into().ok()?,
        height: s.native.bottom.checked_sub(s.native.top)?.try_into().ok()?,
        dpi: x,
        hz: rate(s.display.refresh_rate),
    })
}

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Waiting,
    Live(Sample),
    Closed(Sample),
    Unknown,
    Changed,
}

impl State {
    fn observe(self, next: Option<Sample>, close: bool) -> Self {
        match (self, next) {
            (Self::Changed | Self::Unknown | Self::Closed(_), _) => self,
            (Self::Waiting, _) if close => Self::Unknown,
            (_, None) => Self::Unknown,
            (Self::Live(old), Some(now)) if old != now => Self::Changed,
            (_, Some(now)) if close => Self::Closed(now),
            (_, Some(now)) => Self::Live(now),
        }
    }

    fn line(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Closed(s) if s.hz.is_some() => "stable",
            _ => "unknown",
        }
    }

    fn record(self) -> String {
        if let Self::Closed(s) = self {
            let hz =
                s.hz.map_or_else(|| "unknown".to_string(), |v| v.to_string());
            return format!(
                "TEXZI_DISPLAY1 {} {} {} {} {} {hz}\n",
                self.line(),
                s.width,
                s.height,
                s.dpi,
                s.dpi as f32 / 96.0
            );
        }
        format!(
            "TEXZI_DISPLAY1 {} unknown unknown unknown unknown unknown\n",
            self.line()
        )
    }
}

#[derive(Default)]
pub(super) struct Watch(Cell<State>);

impl Watch {
    pub(super) fn configured(value: Option<&std::ffi::OsStr>) -> Option<Self> {
        (value == Some(std::ffi::OsStr::new("1"))).then(Self::default)
    }
}

impl super::Trace {
    pub(crate) fn display_begin(&self, root: &super::NshView, hwnd: HWND) {
        if let Some(w) = &self.display
            && self.file.get().is_some()
            && self.main_pass(Some(root), false)
            && w.0.get() == State::Waiting
        {
            w.0.set(State::Waiting.observe(current(hwnd), false));
        }
    }

    pub(crate) fn display_change(&self, root: &super::NshView, hwnd: HWND, topology: bool) {
        if let Some(w) = &self.display
            && let State::Live(first) = w.0.get()
            && self.main_pass(Some(root), false)
        {
            // SAFETY: message for this top-level window, no nearest-screen guess.
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
            if topology || monitor.0 as usize != first.monitor {
                w.0.set(State::Changed);
            }
        }
    }

    pub(crate) fn display_end(&self, root: &super::NshView, hwnd: HWND) {
        if let Some(w) = &self.display
            && matches!(w.0.get(), State::Live(_))
            && self.main_pass(Some(root), false)
        {
            w.0.set(w.0.get().observe(current(hwnd), true));
        }
    }

    pub(super) fn write_display(&self) {
        if let Some(w) = &self.display
            && let Some(root) = self.file_root.as_deref()
            && self.file.get().is_some()
            && let Ok(out) = super::file_sink::display(root)
        {
            let _ = super::file_sink::write(&out, &w.0.get().record());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_opt_in_and_requires_the_first_real_main() {
        let t = super::super::Trace::default();
        assert!(t.display.is_none());
        assert!(Watch::configured(None).is_none());
        assert!(Watch::configured(Some(std::ffi::OsStr::new("0"))).is_none());
        assert!(Watch::configured(Some(std::ffi::OsStr::new("1"))).is_some());
        let mut t = super::super::Trace::default();
        t.display = Some(Watch::default());
        let root = crate::view::NshView::new(17, nsh_core::ViewKind::Modal);
        let other = crate::view::NshView::new(18, nsh_core::ViewKind::Modal);
        t.opened("main", &root);
        t.display.as_ref().unwrap().0.set(State::Live(sample()));
        t.display_change(&other, HWND::default(), true);
        assert!(matches!(
            t.display.as_ref().unwrap().0.get(),
            State::Live(_)
        ));
    }

    fn sample() -> Sample {
        Sample {
            monitor: 999991,
            display: 888882,
            width: 2560,
            height: 1440,
            dpi: 120,
            hz: Some(144),
        }
    }

    #[test]
    fn display_does_not_invent_rates_or_revalidate_after_moving_back() {
        let s = sample();
        let start = State::Waiting.observe(Some(s), false);
        assert_eq!(
            start.observe(Some(s), true).record(),
            "TEXZI_DISPLAY1 stable 2560 1440 120 1.25 144\n"
        );
        for next in [
            Sample { monitor: 7, ..s },
            Sample { display: 4, ..s },
            Sample { dpi: 96, ..s },
            Sample { hz: Some(60), ..s },
            Sample { width: 1280, ..s },
            Sample { height: 720, ..s },
        ] {
            assert_eq!(
                start
                    .observe(Some(next), false)
                    .observe(Some(s), true)
                    .line(),
                "changed"
            );
        }
        for h in [None, Some(0.), Some(1.), Some(f32::NAN)] {
            let u = Sample { hz: rate(h), ..s };
            assert_eq!(
                State::Waiting
                    .observe(Some(u), false)
                    .observe(Some(u), true)
                    .record(),
                "TEXZI_DISPLAY1 unknown 2560 1440 120 1.25 unknown\n"
            );
        }
        assert_eq!(start.observe(None, true).line(), "unknown");
        assert_eq!(start.line(), "unknown");
        assert_eq!(State::Waiting.observe(Some(s), true).line(), "unknown");
    }
}
