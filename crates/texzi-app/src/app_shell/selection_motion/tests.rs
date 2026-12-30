use super::*;
use crate::app_shell::reading_column_tests::inspect;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, MountItem, NodeId,
    animation::{AnimationProp, Animator},
    element::{Environment, JsEvent, Root},
    platform::Os,
    time::{Clock, Instant},
};
use std::time::SystemTime;

type Place = Option<(u8, Option<Target>)>;

thread_local! {
    static LIST: Cell<Option<(Signal<Place>, Signal<Option<(f32, f32)>>)>> =
        const { Cell::new(None) };
    static CARRIED: Cell<Option<Carried>> = const { Cell::new(None) };
}

const BAR: &str = "bar";

#[component]
fn ListFixture() -> impl IntoElement {
    let place = signal(None);
    let viewport = signal(None);
    LIST.set(Some((place, viewport)));
    let indicator = Indicator::new();
    indicator.follow(computed(move || place.get()), move || viewport.get());
    view()
        .size_full()
        .child(indicator.vertical(edge_bar().test_id(BAR)))
}

#[component]
fn CarriedFixture() -> impl IntoElement {
    let carried = Carried::new();
    CARRIED.set(Some(carried));
    view().size_full().children(
        ["a", "b", "c"]
            .into_iter()
            .map(|id| {
                carried
                    .row(id.into(), view().h(px(38.0)), || edge_bar().test_id(BAR))
                    .into_element()
            })
            .collect::<Vec<_>>(),
    )
}

/// A mounted list on a clock of its own.
pub(in crate::app_shell) struct Mounted {
    pub(in crate::app_shell) core: Core<ApproxTextEngine>,
    clock: Clock,
    now: Instant,
    animator: Animator,
    name: &'static str,
    bars: Vec<NodeId>,
    pub(in crate::app_shell) labels: HashMap<NodeId, String>,
    bindings: HashMap<NodeId, Vec<(AnimationProp, NodeId)>>,
}

impl Mounted {
    pub(in crate::app_shell) fn new(
        root: &Root,
        clock: &Clock,
        reduced: bool,
        name: &'static str,
    ) -> Self {
        let size = Size::new(px(1100.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            reduce_motion: reduced,
            ..Default::default()
        });
        core.mount_root(root);
        let mut mounted = Self {
            core,
            clock: clock.clone(),
            now: nsh_core::time::now(),
            animator: Animator::default(),
            name,
            bars: Vec::new(),
            labels: HashMap::new(),
            bindings: HashMap::new(),
        };
        mounted.settle();
        mounted
    }

    /// Lets everything due at this instant happen.
    fn settle(&mut self) {
        for _ in 0..8 {
            self.core.run_component_tasks();
            let batch = self.core.commit();
            for item in batch.into_iter().flat_map(|batch| batch.items) {
                self.animator.apply(&item);
                match item {
                    MountItem::ViewProps { id, props } => {
                        // A list made again can turn an old view into another.
                        self.bars.retain(|&bar| bar != id);
                        if props.test_id.as_deref() == Some(self.name) {
                            self.bars.push(id);
                        }
                        if let Some(label) = props.accessibility.label {
                            self.labels.insert(id, label.to_string());
                        }
                    }
                    MountItem::AnimationBindings { id, bindings } => {
                        self.bindings.insert(id, bindings);
                    }
                    MountItem::Delete { id } => {
                        self.bars.retain(|&bar| bar != id);
                        self.labels.remove(&id);
                    }
                    _ => {}
                }
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(id, kind @ EventKind::Layout, payload) => {
                        self.core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => self.core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
        }
    }

    pub(in crate::app_shell) fn frame(&mut self, ms: u64) {
        self.now += std::time::Duration::from_millis(ms);
        self.clock.advance_to(self.now);
        self.core.run_frame(self.now);
        self.settle();
    }

    pub(in crate::app_shell) fn act(&mut self, f: impl FnOnce() + 'static) {
        inspect(&mut self.core, f);
        self.settle();
    }

    fn go(&mut self, place: Place) {
        let (list, _) = LIST.get().unwrap();
        self.act(move || list.set(place));
    }

    /// The bar's offset and opacity.
    pub(in crate::app_shell) fn bar(&self) -> (f32, f32) {
        let &[bar] = self.bars.as_slice() else {
            panic!("one bar: {:?}", self.bars);
        };
        let value = |prop| {
            let &(_, node) = self.bindings[&bar]
                .iter()
                .find(|(kind, _)| *kind == prop)
                .unwrap();
            self.animator.value(node)
        };
        (
            value(AnimationProp::Transform(0)),
            value(AnimationProp::Opacity),
        )
    }
}

fn row(key: u8) -> Place {
    Some((key, Some(Target::new(f32::from(key) * 25.0, 24.0, 25.0))))
}

fn list(reduced: bool, test: impl FnOnce(&mut Mounted)) {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    test(&mut Mounted::new(
        &Root::new::<ListFixture>(|| ()),
        &clock,
        reduced,
        BAR,
    ));
}

#[test]
fn a_selection_fades_in_travels_and_settles() {
    list(false, |m| {
        assert_eq!(m.bar().1, 0.0);
        m.go(row(2));
        assert_eq!(m.bar(), (50.0, 0.0));
        m.frame(45);
        assert_eq!(m.bar(), (50.0, 0.5));
        m.frame(45);
        assert_eq!(m.bar(), (50.0, 1.0));

        m.go(row(6));
        assert_eq!(m.bar(), (50.0, 1.0), "it leaves from where it is");
        let mut highest = 0.0_f32;
        for _ in 0..4 {
            m.frame(16);
            highest = highest.max(m.bar().0);
        }
        let at = m.bar().0;
        assert!(at > 60.0 && at < 150.0, "{at}");
        // The next selection comes before the first one is reached.
        m.go(row(7));
        assert_eq!(m.bar().0, at);
        for _ in 0..27 {
            m.frame(16);
            highest = highest.max(m.bar().0);
        }
        assert_eq!(m.bar(), (175.0, 1.0));
        assert!(highest > 175.0 && highest <= 179.0, "{highest}");
    });
}

#[test]
fn layout_changes_and_lost_selections_have_no_trip() {
    list(false, |m| {
        m.go(row(2));
        m.frame(45);
        m.frame(45);
        // The same row, moved by the list.
        m.go(Some((2, Some(Target::new(90.0, 24.0, 25.0)))));
        assert_eq!(m.bar(), (90.0, 1.0));
        // A row that is not laid out yet leaves the bar alone.
        m.go(Some((3, None)));
        assert_eq!(m.bar(), (90.0, 1.0));
        // One row goes and another comes in a single update.
        let (list, _) = LIST.get().unwrap();
        m.act(move || {
            list.set(None);
            list.set(row(4));
        });
        assert_eq!(m.bar(), (90.0, 1.0));
        for _ in 0..30 {
            m.frame(16);
        }
        assert_eq!(m.bar(), (100.0, 1.0));
        m.go(None);
        assert_eq!(m.bar().1, 0.0);
        m.go(row(1));
        assert_eq!(m.bar(), (25.0, 0.0), "no origin: it fades in in place");
    });
}

#[test]
fn an_origin_out_of_view_enters_from_the_nearer_edge() {
    list(false, |m| {
        m.go(row(1));
        m.frame(45);
        m.frame(45);
        let (_, viewport) = LIST.get().unwrap();
        m.act(move || viewport.set(Some((300.0, 500.0))));
        m.go(row(16));
        assert_eq!(m.bar(), (276.0, 0.0));
        for _ in 0..30 {
            m.frame(16);
            assert!(m.bar().0 >= 276.0);
        }
        assert_eq!(m.bar(), (400.0, 1.0));
        m.act(move || viewport.set(Some((0.0, 200.0))));
        m.go(row(3));
        assert_eq!(m.bar(), (200.0, 0.0));
    });
}

#[test]
fn a_stall_or_steady_relayout_cannot_hold_the_bar_past_its_deadline() {
    list(false, |m| {
        m.go(row(2));
        m.frame(45);
        m.frame(45);
        // One frame after a long stall: there at once, not 64 ms further.
        m.go(row(9));
        m.frame(420);
        assert_eq!(m.bar(), (225.0, 1.0));
        // Short of the deadline a late frame is still only one step.
        m.go(row(2));
        m.frame(419);
        assert!(m.bar().0 > 60.0, "{:?}", m.bar());
        m.frame(1);
        assert_eq!(m.bar(), (50.0, 1.0));
        // The row is laid out anew every frame. It keeps its first deadline.
        m.go(row(9));
        for frame in 1..=27_u8 {
            let nudged = Target::new(225.0 + f32::from(frame % 2), 24.0, 25.0);
            m.go(Some((9, Some(nudged))));
            m.frame(16);
        }
        assert_eq!(m.bar(), (226.0, 1.0));
        // A new selection during a stall has its own time.
        m.go(row(2));
        m.frame(300);
        m.go(row(9));
        m.frame(200);
        assert_ne!(m.bar(), (225.0, 1.0));
        m.frame(220);
        assert_eq!(m.bar(), (225.0, 1.0));
    });
}

#[test]
fn reduced_motion_only_places_the_bar() {
    list(true, |m| {
        for key in [2, 9, 0, 30] {
            m.go(row(key));
            assert_eq!(m.bar(), (f32::from(key) * 25.0, 1.0));
        }
    });
}

#[test]
fn a_carried_bar_starts_at_the_last_row_and_ends_in_its_own() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut m = Mounted::new(&Root::new::<CarriedFixture>(|| ()), &clock, false, BAR);
    let carried = CARRIED.get().unwrap();
    let target = Target {
        range: (f32::NEG_INFINITY, f32::INFINITY),
        ..Target::new(6.0, 26.0, 38.0)
    };
    let mut select = |m: &mut Mounted, id: Option<&'static str>, direct| {
        m.act(move || carried.select(id.map(Into::into), direct, target));
    };
    assert!(m.bars.is_empty());
    select(&mut m, Some("a"), true);
    assert_eq!(m.bar(), (6.0, 1.0));
    let first = m.bars[0];
    select(&mut m, Some("c"), false);
    assert_eq!(m.bar(), (6.0 - 76.0, 1.0), "two rows up, over the first");
    assert_ne!(m.bars[0], first, "the new row carries it");
    for _ in 0..30 {
        m.frame(16);
    }
    assert_eq!(m.bar(), (6.0, 1.0));
    // A new list places it at once, and a row out of sight fades it in.
    select(&mut m, Some("b"), true);
    assert_eq!(m.bar(), (6.0, 1.0));
    select(&mut m, Some("unmounted"), false);
    assert!(m.bars.is_empty());
    select(&mut m, Some("a"), false);
    assert_eq!(m.bar(), (6.0, 0.0));
    m.frame(45);
    m.frame(45);
    assert_eq!(m.bar(), (6.0, 1.0));
    select(&mut m, None, false);
    assert!(m.bars.is_empty());
}

#[test]
fn only_the_latest_selection_of_the_present_list_counts_its_measurement() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let target = Target {
        range: (f32::NEG_INFINITY, f32::INFINITY),
        ..Target::new(6.0, 26.0, 38.0)
    };
    for reduced in [false, true] {
        let mut m = Mounted::new(&Root::new::<CarriedFixture>(|| ()), &clock, reduced, BAR);
        let carried = CARRIED.get().unwrap();
        m.act(move || carried.select(Some("a".into()), true, target));
        // A, B, C and B again before any row is measured: one trip, once.
        m.act(move || {
            for id in ["b", "c", "b"] {
                carried.select(Some(id.into()), false, target);
                let now = carried.carrier.get_untracked().unwrap();
                assert_eq!(now, if reduced { id } else { "a" });
            }
        });
        assert_eq!(m.bar(), (if reduced { 6.0 } else { 6.0 - 38.0 }, 1.0));
        for _ in 0..30 {
            m.frame(16);
        }
        // Every one of these overtakes the measurement under way.
        for (overtake, on) in [("direct", Some("a")), ("list", Some("c")), ("none", None)] {
            m.act(move || carried.select(Some("b".into()), true, target));
            m.act(move || {
                carried.select(Some("c".into()), false, target);
                match overtake {
                    "direct" => carried.select(Some("a".into()), true, target),
                    "list" => carried.relist(),
                    _ => carried.select(None, false, target),
                }
                assert_eq!(carried.carrier.get_untracked().as_deref(), on);
            });
            m.act(move || {
                assert_eq!(carried.carrier.get_untracked().as_deref(), on);
                assert!(!carried.indicator.moving(), "{overtake}");
            });
            if on.is_some() {
                assert_eq!(m.bar(), (6.0, 1.0), "{overtake}");
            }
        }
    }
}

thread_local! {
    static TREE: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

#[component]
fn TreeFixture() -> impl IntoElement {
    let shell = Shell::new();
    TREE.set(Some(shell.clone()));
    let selection = folder_motion::Selection::new();
    dynamic(move || folder(shell.clone(), true, selection))
}

#[test]
fn the_tree_bar_follows_its_row_through_folds_and_lost_roots() {
    let dir = std::env::temp_dir().join(format!("texzi-263-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    let root = dir.canonicalize().unwrap();
    let names = [root.join("a").join("inner.txt"), root.join("z.txt")];
    for name in &names {
        std::fs::write(name, "text").unwrap();
    }
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    for reduced in [false, true] {
        let mut m = Mounted::new(
            &Root::new::<TreeFixture>(|| ()).tokens(crate::origami::initial_tokens()),
            &clock,
            reduced,
            "texzi.tree.selection",
        );
        let shell = TREE.take().unwrap();
        let settle = |m: &mut Mounted| (0..32).for_each(|_| m.frame(16));
        let tabs = inspect(&mut m.core, {
            let (shell, root, names) = (shell.clone(), root.clone(), names.clone());
            move || {
                let tabs = names.map(|name| {
                    shell
                        .add_with_mode(NativeView::fixture("text"), Some(name), Some(false))
                        .id
                });
                shell.expanded.set(vec![root.join("a")]);
                shell.root.set(Some(root));
                shell.activate_primary(tabs[0]);
                tabs
            }
        });
        settle(&mut m);
        // a, a/inner.txt, z.txt: 25 DIP apart, the bar 4 DIP inside its row.
        assert_eq!(m.bar(), (29.0, 1.0));
        let select = |m: &mut Mounted, id: u64| {
            let shell = shell.clone();
            m.act(move || shell.activate_primary(id));
        };
        select(&mut m, tabs[1]);
        assert_eq!(m.bar(), (if reduced { 54.0 } else { 29.0 }, 1.0));
        settle(&mut m);
        assert_eq!(m.bar(), (54.0, 1.0));
        // The folder above closes: the bar stays with its row all the way.
        let fold = {
            let (shell, path) = (shell.clone(), root.join("a"));
            move || folder_motion::toggle(&shell, &path)
        };
        m.act(fold.clone());
        let mut last = m.bar().0;
        for _ in 0..16 {
            m.frame(16);
            assert!(m.bar().0 <= last && m.bar().1 == 1.0);
            last = m.bar().0;
        }
        assert_eq!(last, 29.0);
        // A selected file in a closed folder has no row to mark.
        select(&mut m, tabs[0]);
        settle(&mut m);
        assert_eq!(m.bar().1, 0.0);
        m.act(fold);
        settle(&mut m);
        assert_eq!(m.bar(), (29.0, 1.0));
        m.act({
            let shell = shell.clone();
            move || shell.root.set(None)
        });
        assert!(m.bars.is_empty());
        m.act({
            let (shell, root) = (shell.clone(), root.clone());
            move || shell.root.set(Some(root))
        });
        settle(&mut m);
        assert_eq!(m.bar(), (29.0, 1.0));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
