use super::*;
use nsh_core::{
    ApproxTextEngine, Core, MountItem, NodeId, Outline,
    desktop::{WindowMode, WindowPlacement, WindowState},
    element::{Environment, Root, provide_context},
    geometry::point,
    platform::Os,
    tailwind::state::{FOCUS_WITHIN, FOCUSED},
    time::Clock,
};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

thread_local! {
    static SAMPLE: Cell<Option<SystemVisuals>> = const { Cell::new(None) };
    static READS: Cell<usize> = const { Cell::new(0) };
    static PUBLICATIONS: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn read_sample() -> Option<SystemVisuals> {
    let sample = SAMPLE.get()?;
    READS.set(READS.get() + 1);
    Some(sample)
}

struct ScopedSample(Option<SystemVisuals>);

impl Drop for ScopedSample {
    fn drop(&mut self) {
        SAMPLE.set(self.0);
    }
}

#[component]
fn MaterialSettings() -> impl IntoElement {
    let root = element_ref();
    let preferences = VisualPreferences::watch(root);
    provide_context(preferences);
    effect(move || {
        preferences.0.get();
        PUBLICATIONS.set(PUBLICATIONS.get() + 1);
    });
    install(PaletteId::default);
    view()
        .size_full()
        .element_ref(&root)
        .child(crate::app_shell::settings_material_fixture())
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
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Input { id, config }
                            if config.placeholder == "搜索设置项或键名…" =>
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
                    }
                }
            }
            for task in core.take_main_thread_tasks() {
                task.run();
            }
        }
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
    let normal = SystemVisuals {
        transparency: Some(true),
        ..Default::default()
    };
    let contrast = SystemColors {
        surface: 0x193553,
        text: 0xeff1ec,
        highlight: 0xff9359,
        highlight_text: 0x17110d,
        button_face: 0x193553,
        button_text: 0xeff1ec,
        disabled_text: 0xbdc0c5,
    };
    let _sample = ScopedSample(SAMPLE.replace(Some(normal)));
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let start = clock.now();
    let bounds = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(900.0), px(600.0)),
    };
    let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    window.visible = true;
    window.focused = true;
    let environment = Environment {
        os: Os::Windows,
        window: bounds.size,
        window_state: Some(window),
        ..Default::default()
    };
    let mut core = Core::new(ApproxTextEngine, bounds.size);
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
