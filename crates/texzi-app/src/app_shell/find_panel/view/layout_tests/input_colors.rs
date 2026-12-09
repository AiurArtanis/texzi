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

#[test]
fn find_and_replace_input_colors_preserve_appearance_except_in_high_contrast() {
    let mut results = Vec::new();
    for dark in [false, true] {
        with_material_clock(|clock| {
            let env = clock.environment(900.0, 600.0);
            let mut core = Core::new(ApproxTextEngine, env.window);
            core.set_environment(env);
            core.set_appearance(if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            });
            core.mount_root(&Root::of::<MaterialFind>().tokens(crate::origami::initial_tokens()));
            let mut mounted = FindReplace::default();
            mounted.pump(&mut core);
            let shell = SHELL.with(|slot| slot.take().unwrap());
            inspect(&mut core, move || {
                shell.owner.run(|| shell.run("texzi.find.open"))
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
            let (reads, publications) = clock.counts();
            for (ms, transparency, high_contrast) in [
                (0, true, false),
                (1000, false, false),
                (2000, false, true),
                (3000, true, false),
            ] {
                clock.advance_accessibility(ms, transparency, high_contrast);
                mounted.pump(&mut core);
                let fields = mounted.pair();
                let (r, p) = clock.counts();
                let counts = (r - reads, p - publications);
                let values = ids.map(|id| mounted.values.get(&id).map(String::as_str));
                eprintln!(
                    "FIND_REPLACE_INK dark={dark} t={ms} transparency={transparency} high_contrast={high_contrast} counts={counts:?} values={values:?} fields={fields:?}"
                );
                assert_eq!(counts, (ms as usize / 1000, ms as usize / 1000));
                assert_eq!(fields.map(|f| f.id), ids);
                assert!(ids.iter().all(|id| !mounted.removed.contains(id)));
                assert_eq!(values, VALUES.map(Some));
                results.push(fields);
            }
        });
    }
    for (stages, normal_ink) in results
        .chunks_exact(4)
        .zip([Color(0x20242bff), Color(0xe5e9f0ff)])
    {
        let normal = stages[0];
        assert_eq!(stages[1], normal, "reduced transparency keeps normal ink");
        assert_eq!(
            stages[3], normal,
            "restoring both preferences restores both fields"
        );
        for (ordinary, contrast) in normal.into_iter().zip(stages[2]) {
            assert_eq!(ordinary.ink, normal_ink);
            assert!(ordinary.placeholder.is_some());
            assert_eq!(contrast.placeholder, Some(Color(0xeff1ecff)));
            assert_ne!(contrast.placeholder, ordinary.placeholder);
            for field in [ordinary, contrast] {
                assert_eq!((field.selection, field.caret), (None, None));
            }
        }
    }
    for contrast in [results[2], results[6]] {
        assert_eq!(contrast.map(|f| f.ink), [Color(0xeff1ecff); 2]);
    }
}
