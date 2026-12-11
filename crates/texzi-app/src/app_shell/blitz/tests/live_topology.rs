use super::*;
use nsh_core::{
    desktop::{WindowEvent, WindowMode, WindowPlacement, WindowState},
    storage::{StorageBackend, StorageChange},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const PRIMARY: DisplayId = DisplayId(1);
const DETACHED: DisplayId = DisplayId(42);
const SURVIVOR: DisplayId = DisplayId(84);
const DRAFT: &str = "原草稿 😀\n第二行";
const PLACEMENT_KEY: &str = "nsh.window:texzi-blitz";

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn displays_with_detached() -> [Display; 3] {
    let primary = rect(0.0, 0.0, 800.0, 600.0);
    let detached = rect(800.0, 0.0, 1600.0, 1100.0);
    let survivor = rect(-800.0, 0.0, 800.0, 600.0);
    [
        Display::new(PRIMARY, primary, primary, true),
        Display::new(DETACHED, detached, detached, false),
        Display::new(SURVIVOR, survivor, survivor, false),
    ]
}

#[derive(Default)]
struct TestStorage(Mutex<BTreeMap<String, String>>);

impl StorageBackend for TestStorage {
    fn load(&self) -> Result<BTreeMap<String, String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, change: StorageChange) -> Result<(), String> {
        let mut values = self.0.lock().unwrap();
        match change {
            StorageChange::Set(key, value) => {
                values.insert(key, value);
            }
            StorageChange::Remove(key) => {
                values.remove(&key);
            }
            StorageChange::Clear => values.clear(),
        }
        Ok(())
    }
}

thread_local! {
    static BLITZ: RefCell<Option<Rc<Blitz>>> = const { RefCell::new(None) };
}

#[component]
fn LiveDisplayHost() -> impl IntoElement {
    let blitz = Blitz::new();
    let snapshot = blitz.source.snapshot().unwrap();
    blitz
        .source
        .edit_scoped(
            snapshot.revision,
            snapshot.view_epoch,
            vec![(0..0, DRAFT.into())],
            ExternalSelections {
                ranges: vec![(0, 0)],
                primary: 0,
            },
            texzi_document::InputKind::Structural,
        )
        .unwrap();
    BLITZ.with(|slot| slot.replace(Some(blitz.clone())));
    button()
        .accessibility_label("打开拓扑夹具")
        .on_press(move |_: &()| blitz.open_internal())
}

struct Mounted {
    core: Core<ApproxTextEngine>,
    storage: Arc<TestStorage>,
    blitz: Rc<Blitz>,
    window: NodeId,
    close: NodeId,
}

impl Mounted {
    fn new() -> Self {
        let dimensions = size(px(800.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, dimensions);
        let storage = Arc::new(TestStorage::default());
        core.set_storage(Some(storage.clone()));
        core.set_environment(Environment {
            os: Os::Windows,
            window: dimensions,
            ..Default::default()
        });
        core.set_displays(displays_with_detached().into());
        core.mount_root(&Root::of::<LiveDisplayHost>());
        let launcher = core
            .commit()
            .expect("host mounts")
            .items
            .iter()
            .find_map(|item| label(item, "打开拓扑夹具"))
            .unwrap();
        let blitz = BLITZ.with(|slot| slot.take().unwrap());
        assert!(core.component_event(launcher, EventKind::Press, &EventPayload::None));
        let opened = core.commit().expect("Blitz mounts");
        let window = opened
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } if matches!(command.as_ref(), DesktopCommand::OpenWindow(open) if open.options.id == WINDOW_ID) => Some(*id),
                _ => None,
            })
            .unwrap();
        let close = opened
            .items
            .iter()
            .find_map(|item| label(item, "关闭闪写"))
            .unwrap();

        Self {
            core,
            storage,
            blitz,
            window,
            close,
        }
    }

    fn report(&mut self, display: DisplayId, bounds: Bounds<Points>) {
        let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        state.display = Some(display);
        state.focused = false;
        self.core.component_event(
            self.window,
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
        );
        self.settle();
    }

    fn remove_display(&mut self) {
        let [primary, _, survivor] = displays_with_detached();
        self.core.set_displays([primary, survivor].into());
        self.settle();
    }

    fn settle(&mut self) {
        self.core.run_component_tasks();
        if let Some(batch) = self.core.commit() {
            for item in batch.items {
                if let MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } = item
                    && id == self.window
                {
                    assert!(
                        !matches!(
                            command.as_ref(),
                            DesktopCommand::OpenWindow(_)
                                | DesktopCommand::Request(
                                    WindowRequest::Focus
                                        | WindowRequest::Center { .. }
                                        | WindowRequest::SetBounds(_)
                                        | WindowRequest::SetPlacement(_)
                                )
                        ),
                        "receiving an ordinary window state must not re-open, focus, or move the window"
                    );
                }
            }
        }
    }

    fn assert_saved(&self, display: DisplayId, bounds: Bounds<Points>) {
        let values = self.storage.0.lock().unwrap();
        assert_eq!(values[LAST_DISPLAY_KEY], display.0.to_string());
        let placement: WindowPlacement = serde_json::from_str(&values[PLACEMENT_KEY]).unwrap();
        assert_eq!(placement, WindowPlacement::new(WindowMode::Normal, bounds));
    }

    fn close_with_draft(mut self) {
        assert_eq!(self.blitz.draft().unwrap(), DRAFT);
        assert!(
            self.core
                .component_event(self.close, EventKind::Press, &EventPayload::None)
        );
        let closed = self.core.commit().expect("the same window closes");
        assert!(closed.items.iter().any(|item| matches!(
            item, MountItem::Remove { id } | MountItem::Delete { id } if *id == self.window
        )));
    }
}

#[test]
fn mounted_blitz_persists_a_native_ack_after_both_display_event_orders() {
    let before = rect(880.0, 40.0, 1000.0, 850.0);
    let provisional = rect(-780.0, 24.0, 720.0, 560.0);
    let fitted = rect(0.0, 0.0, 800.0, 600.0);

    for state_first in [true, false] {
        let mut mounted = Mounted::new();
        mounted.report(DETACHED, before);
        mounted.assert_saved(DETACHED, before);

        if state_first {
            mounted.report(SURVIVOR, provisional);
            // A bare state report overwrites both keys before a topology
            // subscriber can see that the original display was removed.
            mounted.assert_saved(SURVIVOR, provisional);
            mounted.remove_display();
        } else {
            mounted.remove_display();
            mounted.assert_saved(DETACHED, before);
            mounted.report(SURVIVOR, provisional);
        }
        mounted.assert_saved(SURVIVOR, provisional);

        // This is an injected native acknowledgement, not a claim that the
        // platform issued a correction or kept the original display ID.
        mounted.report(PRIMARY, fitted);
        mounted.assert_saved(PRIMARY, fitted);
        mounted.close_with_draft();
    }
}

#[test]
fn mounted_blitz_keeps_a_settled_move_when_the_new_work_area_still_fits() {
    let mut mounted = Mounted::new();
    let before = rect(880.0, 40.0, 560.0, 420.0);
    let moved = rect(-704.0, 42.0, 560.0, 420.0);
    mounted.report(DETACHED, before);
    mounted.assert_saved(DETACHED, before);
    mounted.report(SURVIVOR, moved);
    mounted.assert_saved(SURVIVOR, moved);

    let [primary, detached, survivor] = displays_with_detached();
    let smaller = Display::new(
        survivor.id,
        survivor.bounds,
        rect(-800.0, 0.0, 800.0, 520.0),
        false,
    );
    mounted
        .core
        .set_displays([primary, detached, smaller].into());
    mounted.settle();
    mounted.assert_saved(SURVIVOR, moved);
    mounted.close_with_draft();
}
