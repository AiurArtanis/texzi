use super::*;
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, MountItem, NodeId, Outline,
    desktop::{WindowMode, WindowPlacement, WindowState},
    element::{Environment, JsEvent, Root, provide_context},
    geometry::point,
    platform::Os,
    tailwind::state::{FOCUS_WITHIN, FOCUSED},
    time::{Clock, Instant},
};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

thread_local! {
    static SAMPLE: Cell<Option<SystemVisuals>> = const { Cell::new(None) };
    static READS: Cell<usize> = const { Cell::new(0) };
    static PUBLICATIONS: Cell<usize> = const { Cell::new(0) };
    static SCROLLBAR_SAMPLE: Cell<Option<Option<bool>>> = const { Cell::new(None) };
    static SCROLLBAR_READS: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn read_sample() -> Option<SystemVisuals> {
    let sample = SAMPLE.get()?;
    READS.set(READS.get() + 1);
    Some(sample)
}

pub(super) fn read_auto_hide_scrollbars() -> Option<bool> {
    let sample = SCROLLBAR_SAMPLE.get()?;
    SCROLLBAR_READS.set(SCROLLBAR_READS.get() + 1);
    sample
}

struct ScopedSample(Option<SystemVisuals>);

impl Drop for ScopedSample {
    fn drop(&mut self) {
        SAMPLE.set(self.0);
    }
}

pub(crate) fn install_material_watch(root: ElementRef) {
    let preferences = VisualPreferences::watch(root);
    provide_context(preferences);
    effect(move || {
        preferences.0.get();
        PUBLICATIONS.set(PUBLICATIONS.get() + 1);
    });
}

pub(crate) fn install_material_poll(root: ElementRef) {
    install_material_watch(root);
    install(PaletteId::default);
}

#[component]
fn MaterialSettings() -> impl IntoElement {
    let root = element_ref();
    install_material_poll(root);
    view()
        .size_full()
        .element_ref(&root)
        .child(crate::app_shell::settings_material_fixture())
}

#[component]
fn MaterialScrollbar() -> impl IntoElement {
    let root = element_ref();
    install_material_poll(root);
    nsh_core::element::scroll()
        .size_full()
        .element_ref(&root)
        .on_layout(nsh_base::native_overlay_scrollbar(root))
        .child(view().h(px(1000.0)))
}

fn normal_sample() -> SystemVisuals {
    SystemVisuals {
        transparency: Some(true),
        ..Default::default()
    }
}

const CONTRAST: SystemColors = SystemColors {
    surface: 0x193553,
    text: 0xeff1ec,
    highlight: 0xff9359,
    highlight_text: 0x17110d,
    button_face: 0x193553,
    button_text: 0xeff1ec,
    disabled_text: 0xbdc0c5,
};

pub(crate) struct MaterialClock {
    clock: Clock,
    start: Instant,
}

pub(crate) fn with_material_clock(test: impl FnOnce(&MaterialClock)) {
    let _sample = ScopedSample(SAMPLE.replace(Some(normal_sample())));
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let start = clock.now();
    test(&MaterialClock { clock, start });
}

impl MaterialClock {
    pub(crate) fn environment(&self, width: f32, height: f32) -> Environment {
        visible_environment(width, height)
    }

    pub(crate) fn advance(&self, ms: u64, high_contrast: bool) {
        self.advance_accessibility(ms, true, high_contrast);
    }

    pub(crate) fn advance_accessibility(&self, ms: u64, transparency: bool, high_contrast: bool) {
        SAMPLE.set(Some(SystemVisuals {
            transparency: Some(transparency),
            high_contrast: high_contrast.then_some(CONTRAST),
            ..normal_sample()
        }));
        self.clock
            .advance_to(self.start + Duration::from_millis(ms));
    }

    pub(crate) fn counts(&self) -> (usize, usize) {
        (READS.get(), PUBLICATIONS.get())
    }
}

fn visible_environment(width: f32, height: f32) -> Environment {
    let bounds = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(width), px(height)),
    };
    let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    window.visible = true;
    window.focused = true;
    Environment {
        os: Os::Windows,
        window: bounds.size,
        window_state: Some(window),
        ..Default::default()
    }
}

pub(crate) fn drain_material(
    core: &mut Core<ApproxTextEngine>,
    mut observe: impl FnMut(MountItem),
) {
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                observe(item);
            }
        }
        for task in core.take_main_thread_tasks() {
            task.run();
        }
    }
}

#[derive(Default)]
struct MountedField {
    input: Option<NodeId>,
    parents: HashMap<NodeId, NodeId>,
    paint: HashMap<NodeId, (Color, Outline)>,
    values: HashMap<NodeId, String>,
    pinned: Option<(NodeId, NodeId)>,
}

impl MountedField {
    fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        drain_material(core, |item| match item {
            MountItem::Input { id, config } if config.placeholder == "搜索设置项或键名…" =>
            {
                self.input = Some(id);
            }
            MountItem::Insert { child, parent, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                assert!(
                    !self
                        .pinned
                        .is_some_and(|(input, parent)| id == input || id == parent),
                    "settings search was detached during the poll"
                );
                self.parents.remove(&id);
                self.paint.remove(&id);
                self.values.remove(&id);
                if self.input == Some(id) {
                    self.input = None;
                }
            }
            MountItem::ViewStyle { id, style } => {
                self.paint
                    .insert(id, (style.background_color, style.outline));
            }
            MountItem::InputValue { id, text, .. } => {
                self.values.insert(id, text);
            }
            _ => {}
        });
    }

    fn style(&self) -> (Color, Outline) {
        let (input, parent) = self.pinned.unwrap();
        assert_eq!(self.input, Some(input));
        assert_eq!(self.parents[&input], parent);
        assert_eq!(self.values[&input], crate::settings::PALETTE);
        let style = self.paint[&parent];
        assert_eq!((style.1.width, style.1.offset), (px(2.0), px(-3.0)));
        style
    }
}

#[test]
fn settings_search_repaints_on_system_poll_and_skips_unchanged_sample() {
    let normal = normal_sample();
    let contrast = CONTRAST;
    let _sample = ScopedSample(SAMPLE.replace(Some(normal)));
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let start = clock.now();
    let environment = visible_environment(900.0, 600.0);
    let mut core = Core::new(ApproxTextEngine, environment.window);
    core.set_environment(environment);
    core.mount_root(&Root::of::<MaterialSettings>().tokens(initial_tokens()));
    let mut field = MountedField::default();
    field.pump(&mut core);
    let input = field.input.expect("real settings search field");
    let parent = field.parents[&input];
    field.pinned = Some((input, parent));
    // Report the field's focus as a native backend would. Keep this state through every poll.
    core.set_states(input, FOCUSED);
    core.set_states(parent, FOCUS_WITHIN);
    field.pump(&mut core);
    let initial = field.style();
    let reads = READS.get();
    let publications = PUBLICATIONS.get();
    let counts = || (READS.get() - reads, PUBLICATIONS.get() - publications);
    let at = |ms| clock.advance_to(start + Duration::from_millis(ms));

    SAMPLE.set(Some(SystemVisuals {
        high_contrast: Some(contrast),
        ..normal
    }));
    core.set_environment(environment);
    field.pump(&mut core);
    assert_eq!((counts(), field.style()), ((0, 0), initial));
    at(999);
    field.pump(&mut core);
    assert_eq!((counts(), field.style()), ((0, 0), initial));

    at(1000);
    core.run_component_tasks();
    let tasks = core.take_main_thread_tasks();
    assert!(
        !tasks.is_empty(),
        "production interval must queue its main-thread read"
    );
    assert_eq!(counts(), (0, 0));
    for task in tasks {
        task.run();
    }
    assert_eq!(counts(), (1, 0));
    field.pump(&mut core);
    assert_eq!(counts(), (1, 1));
    let (fill, outline) = field.style();
    assert_eq!(
        (fill, outline.color),
        (Color(0x193553ff), Color(0xff9359ff))
    );
    assert_ne!(fill, initial.0);
    assert_ne!(outline.color, initial.1.color);

    SAMPLE.set(Some(normal));
    at(2000);
    field.pump(&mut core);
    assert_eq!((counts(), field.style()), ((2, 2), initial));
    core.set_environment(environment);
    at(3000);
    field.pump(&mut core);
    assert_eq!((counts(), field.style()), ((3, 2), initial));
    eprintln!(
        "settings material poll input={input:?} parent={parent:?} normal={initial:?} high_contrast={fill:?}/{outline:?} restored={:?} reads={} publications={}",
        field.style(),
        counts().0,
        counts().1
    );
}

#[test]
fn scrollbar_system_preference_follows_the_first_visible_commit() {
    struct RestoreScrollbarSample(Option<Option<bool>>);
    impl Drop for RestoreScrollbarSample {
        fn drop(&mut self) {
            SCROLLBAR_SAMPLE.set(self.0);
        }
    }
    let _scrollbar = RestoreScrollbarSample(SCROLLBAR_SAMPLE.replace(Some(None)));
    with_material_clock(|clock| {
        let reads = SCROLLBAR_READS.get();
        let visible = clock.environment(680.0, 480.0);
        let mut hidden = visible;
        hidden.window_state.as_mut().unwrap().visible = false;
        let mut core = Core::new(ApproxTextEngine, visible.window);
        core.set_environment(hidden);
        core.mount_root(&Root::of::<MaterialScrollbar>().tokens(initial_tokens()));

        let pump = |core: &mut Core<ApproxTextEngine>| {
            let mut commands = Vec::new();
            for _ in 0..3 {
                drain_material(core, |item| {
                    if let MountItem::Command {
                        id,
                        command: Command::Native { name, args },
                    } = item
                        && name.as_ref() == "texziOverlayScrollbar"
                    {
                        commands.push((id, args[0].as_bool().unwrap()));
                    }
                });
                let mut events = Vec::new();
                core.take_events(&mut events);
                for event in events {
                    match event {
                        JsEvent::Event(id, EventKind::Layout, payload) => {
                            core.component_event(id, EventKind::Layout, &payload);
                        }
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => {
                            core.component_layout(host, id, &listener, frame);
                        }
                        _ => {}
                    }
                }
            }
            commands
        };

        let initial = pump(&mut core);
        let &(scroll, false) = initial.last().expect("mounted native scrollbar policy") else {
            panic!("the initial preference must use the default auto-hide policy");
        };
        core.run_frame(clock.start);
        pump(&mut core);
        assert_eq!(SCROLLBAR_READS.get(), reads);

        core.set_environment(visible);
        assert!(pump(&mut core).is_empty());
        assert_eq!(SCROLLBAR_READS.get(), reads);
        assert!(core.wants_frame());
        core.run_frame(clock.start + Duration::from_millis(16));
        assert!(pump(&mut core).is_empty());
        assert_eq!(SCROLLBAR_READS.get(), reads + 1);

        SCROLLBAR_SAMPLE.set(Some(Some(false)));
        clock.advance(1000, false);
        assert!(pump(&mut core).is_empty());
        clock.advance(2000, false);
        assert!(pump(&mut core).is_empty());
        assert_eq!(SCROLLBAR_READS.get(), reads + 1);
        core.run_frame(clock.start + Duration::from_millis(2000));
        assert_eq!(pump(&mut core), [(scroll, true)]);
        assert_eq!(SCROLLBAR_READS.get(), reads + 2);

        SCROLLBAR_SAMPLE.set(Some(None));
        clock.advance(3000, false);
        assert!(pump(&mut core).is_empty());
        core.run_frame(clock.start + Duration::from_millis(3000));
        assert!(
            pump(&mut core).is_empty(),
            "a failed read must retain the always-on preference"
        );
        assert_eq!(SCROLLBAR_READS.get(), reads + 3);

        SCROLLBAR_SAMPLE.set(Some(Some(true)));
        clock.advance(4000, false);
        assert!(pump(&mut core).is_empty());
        core.run_frame(clock.start + Duration::from_millis(4000));
        assert_eq!(pump(&mut core), [(scroll, false)]);
        assert_eq!(SCROLLBAR_READS.get(), reads + 4);
    });
}
