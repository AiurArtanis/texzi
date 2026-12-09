use super::live_material::{MaterialFind, SHELL};
use super::*;
use crate::app_shell::reading_column_tests::inspect;
use crate::origami::live_material_tests::{drain_material, with_material_clock};
use nsh_core::Color;

const FIELDS: [&str; 2] = ["查找文字", "替换为"];
const VALUES: [&str; 2] = ["Needle", "Thread"];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Field {
    id: NodeId,
    ink: Color,
    placeholder: Option<Color>,
    selection: Option<Color>,
    caret: Option<Color>,
}

#[derive(Default)]
struct FindReplace {
    expand: Option<NodeId>,
    fields: [Option<Field>; 2],
    values: HashMap<NodeId, String>,
    removed: Vec<NodeId>,
}

impl FindReplace {
    fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        drain_material(core, |item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("显示或收起替换") =>
            {
                self.expand = Some(id);
            }
            MountItem::Input { id, config } => {
                if let Some(i) = FIELDS.iter().position(|&name| name == config.placeholder) {
                    self.fields[i] = Some(Field {
                        id,
                        ink: config.style.color,
                        placeholder: config.placeholder_color,
                        selection: config.selection_color,
                        caret: config.caret_color,
                    });
                }
            }
            MountItem::InputValue { id, text, .. } => {
                self.values.insert(id, text);
            }
            MountItem::Delete { id } | MountItem::Remove { id } => self.removed.push(id),
            _ => {}
        });
    }

    fn pair(&self) -> [Field; 2] {
        self.fields
            .map(|field| field.expect("both Find/Replace inputs mounted"))
    }
}

fn system_appearance(
    core: &mut Core<ApproxTextEngine>,
    mounted: &mut FindReplace,
    mut env: Environment,
    dark: bool,
) -> [Field; 2] {
    env.dark = dark;
    core.set_environment(env);
    mounted.pump(core);
    assert_eq!(inspect(core, nsh_core::element::dark), dark);
    let pair = mounted.pair();
    let expected = if dark {
        Color(0xe5e9f0ff)
    } else {
        Color(0x20242bff)
    };
    assert_eq!(pair.map(|f| f.ink), [expected; 2]);
    pair
}

#[test]
fn find_and_replace_input_colors_preserve_appearance_except_in_high_contrast() {
    with_material_clock(|clock| {
        let env = clock.environment(900.0, 600.0);
        let mut core = Core::new(ApproxTextEngine, env.window);
        core.set_environment(env);
        core.mount_root(&Root::of::<MaterialFind>().tokens(crate::origami::initial_tokens()));
        let mut mounted = FindReplace::default();
        mounted.pump(&mut core);
        let shell = SHELL.with(|slot| slot.take().unwrap());
        inspect(&mut core, move || {
            shell.owner.run(|| {
                assert_eq!(
                    shell.settings.effective(settings::THEME, None).0.as_str(),
                    Some("system")
                );
                shell.run("texzi.find.open");
            })
        });
        mounted.pump(&mut core);
        assert!(core.component_event(
            mounted.expand.expect("Find's replace disclosure"),
            EventKind::Press,
            &EventPayload::None,
        ));
        mounted.pump(&mut core);
        let ids = mounted.pair().map(|field| field.id);
        for (id, value) in ids.into_iter().zip(VALUES) {
            assert!(core.component_event(
                id,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: value.into(),
                    count: 1
                },
            ));
        }
        mounted.pump(&mut core);
        mounted.removed.clear();

        // Prove both appearances on these same inputs before changing accessibility preferences.
        let light = system_appearance(&mut core, &mut mounted, env, false);
        let dark = system_appearance(&mut core, &mut mounted, env, true);
        assert_eq!(light.map(|f| f.id), ids);
        assert_eq!(dark.map(|f| f.id), ids);
        assert_ne!(light.map(|f| f.ink), dark.map(|f| f.ink));
        eprintln!("FIND_REPLACE_SYSTEM ids={ids:?} light={light:?} dark={dark:?}");

        for (dark, start) in [(false, 0), (true, 3000)] {
            let normal = system_appearance(&mut core, &mut mounted, env, dark);
            let (reads, publications) = clock.counts();
            for (step, transparency, high_contrast) in [
                (0, true, false),
                (1, false, false),
                (2, false, true),
                (3, true, false),
            ] {
                let ms = start + step * 1000;
                clock.advance_accessibility(ms, transparency, high_contrast);
                mounted.pump(&mut core);
                let actual_dark = inspect(&mut core, nsh_core::element::dark);
                let fields = mounted.pair();
                let (r, p) = clock.counts();
                let counts = (r - reads, p - publications);
                let values = ids.map(|id| mounted.values.get(&id).map(String::as_str));
                eprintln!(
                    "FIND_REPLACE_INK actual_dark={actual_dark} t={ms} transparency={transparency} high_contrast={high_contrast} counts={counts:?} values={values:?} fields={fields:?}"
                );
                assert_eq!(actual_dark, dark);
                assert_eq!(counts, (step as usize, step as usize));
                assert_eq!(fields.map(|f| f.id), ids);
                assert!(ids.iter().all(|id| !mounted.removed.contains(id)));
                assert_eq!(values, VALUES.map(Some));
                for (field, ordinary) in fields.into_iter().zip(normal) {
                    assert_eq!((field.selection, field.caret), (None, None));
                    assert!(ordinary.placeholder.is_some());
                    if high_contrast {
                        let system_text = Color(0xeff1ecff);
                        assert_eq!(
                            (field.ink, field.placeholder),
                            (system_text, Some(system_text))
                        );
                        assert_ne!(field.placeholder, ordinary.placeholder);
                    } else {
                        assert_eq!(field, ordinary);
                    }
                }
            }
        }
    });
}
