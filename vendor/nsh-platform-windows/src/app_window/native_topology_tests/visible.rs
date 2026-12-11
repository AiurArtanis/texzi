use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};

use super::*;

const NONCE_VAR: &str = "TEXZI_QA_VISIBLE_TOPOLOGY_NONCE";
const DIR_VAR: &str = "TEXZI_QA_VISIBLE_TOPOLOGY_DIR";
const SCENE_VAR: &str = "TEXZI_QA_VISIBLE_TOPOLOGY_SCENE";
const OWN_FOREGROUND_VAR: &str = "TEXZI_QA_VISIBLE_TOPOLOGY_OWN_FOREGROUND";
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

fn foreground() -> HWND {
    // SAFETY: compare HWND identity only, without reading any window content.
    unsafe { GetForegroundWindow() }
}

fn assert_plain(path: &Path, directory: bool) -> std::fs::Metadata {
    let meta = fs::symlink_metadata(path).expect("read fixture rendezvous metadata");
    assert!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "expected a plain fixture rendezvous path: {path:?}"
    );
    meta
}

fn new_receipt(path: &Path) -> File {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .expect("create a new fixture receipt")
}

pub(super) struct VisibleRun {
    nonce: String,
    root: PathBuf,
    original_foreground: HWND,
    own_foreground: bool,
    trace: RefCell<File>,
}

impl VisibleRun {
    fn from_env() -> Self {
        assert!(std::env::var_os("TEXZI_QA_PROVISIONED_DESKTOP").is_none());
        let nonce = std::env::var(NONCE_VAR).expect("visible testing needs an explicit run nonce");
        assert!(nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()));
        let root = PathBuf::from(std::env::var_os(DIR_VAR).expect("absolute nonce directory"));
        assert!(
            root.is_absolute() && root.file_name().and_then(|s| s.to_str()) == Some(nonce.as_str()),
            "visible fixture must use a directory named with its nonce"
        );
        assert_plain(&root, true);
        for name in ["ready.txt", "go.txt", "done.txt"] {
            assert!(
                matches!(fs::symlink_metadata(root.join(name)), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "visible fixture can only start in a fresh nonce directory"
            );
        }
        let own_foreground = match std::env::var_os(OWN_FOREGROUND_VAR) {
            None => false,
            Some(value) => {
                assert_eq!(
                    value.to_str(),
                    Some(nonce.as_str()),
                    "own HWND mode requires the same explicit nonce"
                );
                true
            }
        };
        Self::assert_input_desktop();
        let original_foreground = foreground();
        assert!(
            !original_foreground.is_invalid(),
            "no original foreground to preserve"
        );
        let trace = RefCell::new(new_receipt(&root.join("trace.log")));
        Self {
            nonce,
            root,
            original_foreground,
            own_foreground,
            trace,
        }
    }

    fn assert_input_desktop() {
        let (thread_name, input_name) = checked_desktops();
        assert!(
            thread_name.eq_ignore_ascii_case(&input_name),
            "visible fixture must already be on the input desktop"
        );
    }

    pub(super) fn title(&self) -> String {
        format!("Texzi 69 topology {}", self.nonce)
    }

    pub(super) fn expects_own_foreground(&self) -> bool {
        self.own_foreground
    }

    pub(super) fn log(&self, message: std::fmt::Arguments<'_>) {
        let mut trace = self.trace.borrow_mut();
        trace
            .write_fmt(message)
            .expect("write visible fixture trace");
        writeln!(trace).expect("terminate visible fixture trace line");
        trace.flush().expect("flush visible fixture trace");
    }

    fn expected_foreground(&self, hwnd: HWND) -> HWND {
        if self.own_foreground {
            hwnd
        } else {
            self.original_foreground
        }
    }

    fn assert_window_owner(hwnd: HWND) {
        let mut pid = 0;
        // SAFETY: query the exact fixture HWND, its thread/process IDs only.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        assert_eq!(
            pid,
            std::process::id(),
            "visible HWND must belong to this test process"
        );
        assert_eq!(
            thread,
            unsafe { GetCurrentThreadId() },
            "visible HWND must belong to this test thread"
        );
    }

    pub(super) fn ready(&self, hwnd: HWND, topology: &Topology) {
        Self::assert_input_desktop();
        Self::assert_window_owner(hwnd);
        assert_eq!(
            foreground(),
            self.original_foreground,
            "fixture creation changed foreground"
        );
        self.assert_work_area(hwnd, topology);

        // Agent Desktop can now attach to this exact PID/HWND/title. The
        // fixture only watches the rendezvous. It never requests activation.
        let mut ready = new_receipt(&self.root.join("ready.txt"));
        writeln!(
            ready,
            "nonce={}\npid={}\nhwnd={:#x}\ntitle={}\ncreated_without_activation=true\nown_foreground_opt_in={}",
            self.nonce, std::process::id(), hwnd.0 as usize, self.title(), self.own_foreground
        ).expect("write visible fixture readiness");
        ready.flush().expect("flush fixture identity");
        let go = self.root.join("go.txt");
        let passed = wait_until(hwnd, Duration::from_secs(30), || {
            let observed = foreground();
            assert!(
                observed == self.original_foreground || (self.own_foreground && observed == hwnd),
                "foreground left the permitted window(s) during rendezvous"
            );
            if let Err(error) = fs::symlink_metadata(&go) {
                assert_eq!(
                    error.kind(),
                    std::io::ErrorKind::NotFound,
                    "cannot read fixture rendezvous"
                );
                return false;
            }
            let meta = assert_plain(&go, false);
            assert_eq!(
                meta.len(),
                self.nonce.len() as u64,
                "unexpected fixture rendezvous size"
            );
            assert_eq!(
                fs::read_to_string(&go).unwrap(),
                self.nonce,
                "wrong fixture rendezvous nonce"
            );
            observed == self.expected_foreground(hwnd)
        });
        assert!(
            passed,
            "no authorized handoff for this visible HWND and nonce"
        );
        self.checkpoint("after-rendezvous", hwnd, topology);
    }

    pub(super) fn assert_foreground(&self, hwnd: HWND) {
        assert_eq!(
            foreground(),
            self.expected_foreground(hwnd),
            "visible fixture foreground changed"
        );
    }

    pub(super) fn checkpoint(&self, phase: &str, hwnd: HWND, topology: &Topology) {
        Self::assert_input_desktop();
        Self::assert_window_owner(hwnd);
        assert_eq!(
            foreground(),
            self.expected_foreground(hwnd),
            "foreground changed at {phase}"
        );
        self.assert_work_area(hwnd, topology);
        self.log(format_args!(
            "guard phase={phase} foreground_matches=true physical_work_area={:?}",
            topology.physical.work
        ));
    }

    fn assert_work_area(&self, hwnd: HWND, topology: &Topology) {
        // SAFETY: read the monitor of this fixture HWND, then its OS work area.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        assert_eq!(monitor, topology.physical.monitor);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        assert!(
            unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool(),
            "read actual monitor geometry"
        );
        assert_eq!(info.rcMonitor, topology.physical.native);
        assert_eq!(info.rcWork, topology.physical.work);
    }

    pub(super) fn finished(&self, topology: &Topology) {
        Self::assert_input_desktop();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: read the same retained physical monitor descriptor.
        assert!(unsafe { GetMonitorInfoW(topology.physical.monitor, &mut info) }.as_bool());
        assert_eq!(info.rcMonitor, topology.physical.native);
        assert_eq!(info.rcWork, topology.physical.work);
        let deadline = Instant::now() + Duration::from_secs(2);
        while foreground() != self.original_foreground && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            foreground(),
            self.original_foreground,
            "Windows did not return the original foreground after fixture close"
        );
        let mut done = new_receipt(&self.root.join("done.txt"));
        writeln!(done, "nonce={}\npid={}\nwindow_destroyed=true\noriginal_foreground_restored=true\ninput_desktop_unchanged=true\nactual_work_area_unchanged=true", self.nonce, std::process::id())
            .expect("write visible fixture completion");
    }
}

#[test]
#[ignore = "requires a separately authorized Agent Desktop run on the input desktop"]
fn native_topology_visible_dwm_scene() {
    let (position_first, late_move) = match std::env::var(SCENE_VAR).as_deref() {
        Ok("position-first") => (true, false),
        Ok("display-first") => (false, false),
        Ok("late-move") => (false, true),
        _ => panic!("select exactly one visible scene with {SCENE_VAR}"),
    };
    let run = VisibleRun::from_env();
    run_order(position_first, late_move, Some(&run));
}
