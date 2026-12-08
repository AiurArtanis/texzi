use super::*;
use crate::app_shell::reading_column_tests::inspect;
use nsh_core::{
    ApproxTextEngine, Core,
    element::{Environment, Root},
    platform::Os,
    time::{Clock, Instant, now},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

const TOGGLE: &str = "texzi.view.toggleZen";
const EXIT: &str = "texzi.view.exitZen";

thread_local! {
    static ZEN_TEST_SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

#[component]
fn ZenClockWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let zen = shell.zen;
    ZEN_TEST_SHELL.with(|slot| slot.replace(Some(shell.clone())));
    view()
        .child(animate_chrome(view(), &shell, Chrome::Title))
        .child(animate_chrome(view(), &shell, Chrome::Activity))
        .child(animate_chrome(view(), &shell, Chrome::Sidebar))
        .child(animate_chrome(view(), &shell, Chrome::Status))
        .child(animate_chrome(view(), &shell, Chrome::Prose))
        .child(when(move || zen.get(), move || exit_pill(shell.clone())))
}

#[derive(Debug)]
struct Sample {
    time: Duration,
    zen: bool,
    motion: Option<f32>,
    busy: bool,
    fractions: [f32; 6],
}

struct Workbench {
    core: Core<ApproxTextEngine>,
    shell: Rc<Shell>,
    clock: Clock,
    start: Instant,
    frame: u64,
    native: Arc<Mutex<Vec<(bool, Duration)>>>,
}

impl Workbench {
    fn new(clock: Clock, reduced: bool) -> Self {
        let dimensions = size(px(1100.0), px(720.0));
        let mut core = Core::new(ApproxTextEngine, dimensions);
        core.set_environment(Environment {
            os: Os::Windows,
            window: dimensions,
            reduce_motion: reduced,
            ..Default::default()
        });
        core.mount_root(&Root::of::<ZenClockWorkbench>());
        core.commit();
        let shell = ZEN_TEST_SHELL.with(|slot| slot.take().expect("mounted Zen workbench"));
        let start = now();
        let native = Arc::new(Mutex::new(Vec::new()));
        shell.zen_window.native_probe.replace(Some({
            let native = native.clone();
            Arc::new(move |enter| {
                native.lock().unwrap().push((enter, now() - start));
                (None, Ok(None))
            })
        }));
        let mut workbench = Self {
            core,
            shell,
            clock,
            start,
            frame: 0,
            native,
        };
        workbench.pump();
        workbench
    }

    fn pump(&mut self) {
        for _ in 0..4 {
            self.core.run_component_tasks();
            self.core.commit();
            for task in self.core.take_main_thread_tasks() {
                task.run();
            }
        }
    }

    fn command(&mut self, command: &'static str) {
        let shell = self.shell.clone();
        inspect(&mut self.core, move || shell.run(command));
        self.pump();
    }

    fn next(&mut self) -> Sample {
        self.frame += 1;
        let at = self.start + Duration::from_nanos(self.frame * 1_000_000_000 / 60);
        self.clock.advance_to(at);
        self.core.run_frame(at);
        self.pump();
        self.sample()
    }

    fn sample(&mut self) -> Sample {
        let time = now() - self.start;
        let shell = self.shell.clone();
        inspect(&mut self.core, move || {
            let zen = shell.zen.get();
            let motion = shell.zen_window.motion.get();
            let capsule = match (zen, motion) {
                (false, _) => 0.0,
                (true, None) => 1.0,
                (true, Some(_)) => 1.0 - visible_fraction(&shell, Chrome::Exit)(),
            };
            Sample {
                time,
                zen,
                motion,
                busy: shell.writing_modes.changing_layout.get(),
                fractions: [
                    visible_fraction(&shell, Chrome::Title)(),
                    visible_fraction(&shell, Chrome::Activity)(),
                    visible_fraction(&shell, Chrome::Sidebar)(),
                    visible_fraction(&shell, Chrome::Status)(),
                    shell.zen_inactive_pane_concealment(),
                    capsule,
                ],
            }
        })
    }

    fn frames(&mut self, count: usize) -> Vec<Sample> {
        (0..count).map(|_| self.next()).collect()
    }
}

#[test]
fn zen_clock_enter_staggers_chrome_and_reaches_its_target_by_360_ms() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    let frames = workbench.frames(28);
    let check = &frames[1];
    assert!(check.fractions[0] < check.fractions[1]);
    assert!(check.fractions[1] < check.fractions[2]);
    assert!(check.fractions[0] < check.fractions[3]);
    assert_eq!(check.fractions[4], 0.0);
    assert_eq!(check.fractions[5], 0.0);
    let native = workbench.native.lock().unwrap().clone();
    let [(true, switched)] = native.as_slice() else {
        panic!("expected one native entry");
    };
    let settled = frames
        .iter()
        .find(|frame| frame.zen && matches!(frame.motion, None | Some(1.0)))
        .unwrap();
    eprintln!("enter native={switched:?} visual_target={:?}", settled.time);
    assert!(*switched > Duration::ZERO && *switched < settled.time);
    assert!((Duration::from_millis(260)..=Duration::from_millis(360)).contains(&settled.time));
}

#[test]
fn zen_clock_exit_reverses_the_capsule_before_restoring_the_window() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    workbench.frames(28);
    let start = workbench.sample().time;
    workbench.command(EXIT);
    let frames = workbench.frames(27);
    let native = workbench.native.lock().unwrap().clone();
    assert_eq!(
        native.iter().map(|entry| entry.0).collect::<Vec<_>>(),
        [true, false]
    );
    let switched = native[1].1;
    eprintln!("exit native_at={:?}", switched - start);
    assert!(
        frames.iter().any(|frame| {
            frame.zen
                && frame.time < switched
                && frame.fractions[5] > 0.0
                && frame.fractions[5] < 1.0
        }),
        "capsule must fade on the fullscreen layout before restoring the window"
    );
    let end = frames
        .iter()
        .find(|frame| !frame.zen && matches!(frame.motion, None | Some(0.0)))
        .unwrap();
    assert!(
        frames
            .iter()
            .any(|frame| { !frame.zen && frame.fractions[2] > 0.0 && frame.fractions[0] == 0.0 }),
        "the sidebar must start returning before the title"
    );
    eprintln!("exit visual_target={:?}", end.time - start);
    assert!(
        (Duration::from_millis(260)..=Duration::from_millis(360)).contains(&(end.time - start))
    );
}

#[test]
fn zen_clock_reduced_motion_switches_with_no_animation_frame() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, true);
    workbench.command(TOGGLE);
    let entered = workbench.sample();
    assert!(entered.zen);
    assert_eq!(entered.time, Duration::ZERO);
    assert!(entered.motion.is_none());
    workbench.next(); // Let the committed layout restore focus.
    let start = workbench.sample().time;
    workbench.command(EXIT);
    let exited = workbench.sample();
    assert!(!exited.zen);
    assert_eq!(exited.time, start);
    assert!(exited.motion.is_none());
    assert_eq!(
        *workbench.native.lock().unwrap(),
        [(true, Duration::ZERO), (false, start)]
    );
    eprintln!(
        "reduced-motion enter=0ns exit_delta={:?}",
        exited.time - start
    );
}

#[test]
fn zen_clock_exit_requested_during_entry_is_not_lost() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    let switching = workbench.frames(14).pop().unwrap();
    assert!(switching.zen && switching.busy);
    assert!(switching.fractions[5] > 0.0);
    workbench.command(EXIT);
    workbench.command(EXIT); // Repeated explicit exit has the same intent.
    let settled = workbench.frames(48).pop().unwrap();
    let calls = workbench
        .native
        .lock()
        .unwrap()
        .iter()
        .map(|entry| entry.0)
        .collect::<Vec<_>>();
    eprintln!("early exit calls={calls:?}, settled={settled:?}");
    assert_eq!(calls, [true, false]);
    assert!(!settled.zen && !settled.busy && settled.motion.is_none());
}

#[test]
fn zen_clock_toggle_during_both_handoffs_keeps_the_latest_target() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut workbench = Workbench::new(clock, false);
    workbench.command(TOGGLE);
    workbench.frames(5);
    workbench.command(TOGGLE); // Queue a return while the workbench is still normal.
    workbench.frames(20);
    let leaving = workbench.sample();
    assert!(leaving.zen && leaving.busy && leaving.fractions[5] < 1.0);
    workbench.command(TOGGLE); // Re-enter after the in-flight exit.
    let settled = workbench.frames(50).pop().unwrap();
    let calls = workbench
        .native
        .lock()
        .unwrap()
        .iter()
        .map(|entry| entry.0)
        .collect::<Vec<_>>();
    eprintln!("mid-transition toggles={calls:?}, settled={settled:?}");
    assert_eq!(calls, [true, false, true]);
    assert!(settled.zen && !settled.busy && settled.motion.is_none());
}
