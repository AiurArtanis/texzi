use super::{
    reading_column_tests::{inspect, settle_layout},
    *,
};
use crate::{origami::PaletteId, table_controls::TableAction};
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::{
    ApproxTextEngine, Borders, Color, Core, EventKind, MountItem, MouseEvent, NodeId,
    element::{JsEvent, Root},
    platform::{Idiom, InputModality, Os},
};
use std::collections::HashMap;

const SOURCE: &str = "| HdrA | HdrB |\r\n| ---- | ---- |\n| RowOneA | RowOneB |\r\n| RowTwoA | RowTwoB |\n| RowThreeA | RowThreeB |\n";
const COLUMN: [&str; 4] = ["HdrB", "RowOneB", "RowTwoB", "RowThreeB"];
const FIRST_BODY_LEFT: &str = "RowOneA";

thread_local! {
    static TABLE_WORKBENCH: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
    static TABLE_HIT_ROOT: Cell<Option<ElementRef>> = const { Cell::new(None) };
}

#[component]
fn TableFillWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let document = shell.add_with_mode(
        NativeView::fixture(SOURCE),
        Some("table-fill.md".into()),
        Some(true),
    );
    TABLE_WORKBENCH.with(|slot| slot.replace(Some((shell.clone(), document))));
    render_shell(shell)
}

#[component]
fn TableHoverWorkbench() -> impl IntoElement {
    let hit_root = element_ref();
    TABLE_HIT_ROOT.set(Some(hit_root));
    view()
        .element_ref(&hit_root)
        .size_full()
        .child(table_fill_workbench())
}

#[derive(Default)]
struct Cells {
    parents: HashMap<NodeId, NodeId>,
    styles: HashMap<NodeId, (Color, Borders)>,
    text: HashMap<NodeId, String>,
}

impl Cells {
    fn track(&mut self, item: MountItem) {
        match item {
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::ViewStyle { id, style } => {
                self.styles
                    .insert(id, (style.background_color, style.borders));
            }
            MountItem::Text { id, text, .. }
                if COLUMN.contains(&text.text.as_str()) || text.text == FIRST_BODY_LEFT =>
            {
                self.text.insert(id, text.text.clone());
            }
            MountItem::Text { id, .. } => {
                self.text.remove(&id);
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                self.parents.remove(&id);
                self.styles.remove(&id);
                self.text.remove(&id);
            }
            _ => {}
        }
    }

    fn cell(&self, core: &Core<ApproxTextEngine>, label: &str) -> (NodeId, Color) {
        let text = self
            .text
            .iter()
            .find(|(_, text)| *text == label)
            .unwrap_or_else(|| panic!("missing mounted text {label}"))
            .0;
        std::iter::successors(self.parents.get(text).copied(), |id| {
            self.parents.get(id).copied()
        })
        .find_map(|id| {
            let (fill, edges) = self.styles.get(&id)?;
            let frame = core.measure(id)?.frame;
            (edges.widths.right == px(1.0)
                && edges.widths.bottom == px(1.0)
                && edges.is_visible()
                && frame.size.width > px(40.0)
                && frame.size.height > px(12.0))
            .then_some((id, *fill))
        })
        .unwrap_or_else(|| panic!("missing drawn cell for {label}"))
    }

    fn fills(&self, core: &Core<ApproxTextEngine>) -> [Color; 4] {
        COLUMN.map(|label| self.cell(core, label).1)
    }

    fn settle_hover(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..12 {
            core.run_component_tasks();
            core.run_frame(std::time::Instant::now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    self.track(item);
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout
                        | EventKind::TextLayout
                        | EventKind::MouseEnter
                        | EventKind::MouseLeave
                        | EventKind::MouseMove),
                        payload,
                    ) => {
                        core.component_event(id, kind, &payload);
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
    }
}

#[test]
fn rich_markdown_table_paints_recessed_header_with_existing_body_stripes() {
    use nsh_core::element::Environment;
    let size = size(px(1120.0), px(670.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::of::<TableFillWorkbench>());
    let mut cells = Cells::default();
    settle_layout(&mut core, |item| cells.track(item));
    let (shell, document) =
        TABLE_WORKBENCH.with(|slot| slot.take().expect("mounted table workbench"));

    for palette in PaletteId::ALL {
        for dark in [false, true] {
            let preferences = shell.settings.clone();
            inspect(&mut core, move || {
                assert!(preferences.apply(settings::PALETTE, None, Some(palette.key().into())));
                let appearance = if dark { "dark" } else { "light" };
                assert!(preferences.apply(settings::THEME, None, Some(appearance.into())));
            });
            settle_layout(&mut core, |item| cells.track(item));
            let for_appearance = |name| {
                let sample = crate::origami::palette_sample(palette, name);
                if dark { sample.dark } else { sample.light }
            };
            let recessed = for_appearance("surface-recessed");
            let paper = for_appearance("paper");
            let stripe = paper.blend(recessed.alpha(0.62));
            let fills = cells.fills(&core);
            eprintln!(
                "table palette={} dark={dark} fills={fills:?}",
                palette.key()
            );
            assert_eq!(
                fills,
                [recessed.into(), paper.into(), stripe.into(), paper.into()]
            );
        }
    }

    let preferences = shell.settings.clone();
    let edit = document.clone();
    inspect(&mut core, move || {
        assert!(preferences.apply(settings::PALETTE, None, Some("soft-ribbon".into())));
        assert!(preferences.apply(settings::THEME, None, Some("light".into())));
        let session = edit.gate.session();
        let state = session.state();
        let at = crate::table_controls::cell_position(state.doc(), 0, 0, 1).unwrap();
        let mut transaction = state.tr();
        transaction.set_selection(TextSelection::create(state.doc(), at, None));
        session.dispatch(transaction).unwrap();
        edit.controls.table.begin().unwrap();
        edit.controls
            .table
            .apply(TableAction::CancelHeader)
            .unwrap();
    });
    settle_layout(&mut core, |item| cells.track(item));
    let paper = Color(0xfcfcfeff);
    let stripe = Color(0xf3f5faff);
    let headerless = cells.fills(&core);
    eprintln!("table headerless fills={headerless:?}");
    assert_eq!(headerless, [paper, stripe, paper, stripe]);

    inspect(&mut core, move || {
        document.gate.shell_history(true).unwrap();
        document.source.inspect(|store, view| {
            let snapshot = store.snapshot(store.view(view).unwrap().doc).unwrap();
            assert_eq!(snapshot.body.to_utf8(), SOURCE.as_bytes());
        });
    });
    settle_layout(&mut core, |item| cells.track(item));
    let restored = cells.fills(&core);
    eprintln!("table restored fills={restored:?}");
    assert_eq!(restored, [Color(0xeef0f7ff), paper, stripe, paper]);
}

#[test]
fn rich_markdown_table_hover_replaces_the_stripe_in_either_body_row() {
    use nsh_core::element::Environment;

    let size = size(px(1120.0), px(670.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size,
        ..Default::default()
    });
    core.set_input_modality(InputModality::Pointer);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::of::<TableHoverWorkbench>());
    let mut cells = Cells::default();
    cells.settle_hover(&mut core);
    let (shell, _) = TABLE_WORKBENCH.with(|slot| slot.take().expect("mounted table workbench"));
    let hit_root = TABLE_HIT_ROOT.take().expect("mounted pointer root");

    let mut mismatches = Vec::new();
    for (appearance, dark) in [("light", false), ("dark", true)] {
        let preferences = shell.settings.clone();
        inspect(&mut core, move || {
            assert!(preferences.apply(settings::PALETTE, None, Some("soft-ribbon".into())));
            assert!(preferences.apply(settings::THEME, None, Some(appearance.into())));
        });
        cells.settle_hover(&mut core);
        let ink = |name| {
            let sample = crate::origami::palette_sample(PaletteId::SoftRibbon, name);
            if dark { sample.dark } else { sample.light }
        };
        let header = ink("surface-recessed");
        let paper = ink("paper");
        let stripe = paper.blend(header.alpha(0.62));
        let hover = paper.blend(ink("pill-hover"));
        assert_ne!(hover, stripe.blend(ink("pill-hover")));

        let rest = [header.into(), paper.into(), stripe.into(), paper.into()];
        assert_eq!(cells.fills(&core), rest);
        for (over, expected) in [
            (
                Some("RowOneB"),
                [header.into(), hover.into(), stripe.into(), paper.into()],
            ),
            (
                Some(FIRST_BODY_LEFT),
                [header.into(), hover.into(), stripe.into(), paper.into()],
            ),
            (
                Some("RowTwoB"),
                [header.into(), paper.into(), hover.into(), paper.into()],
            ),
            (None, rest),
        ] {
            let mouse = over.map(|label| {
                let (id, _) = cells.cell(&core, label);
                let bounds = core.measure(id).expect("mounted cell geometry");
                MouseEvent {
                    page_position: bounds.page
                        + Point::new(
                            bounds.frame.size.width / 2.0,
                            bounds.frame.size.height / 2.0,
                        ),
                    ..Default::default()
                }
            });
            inspect(&mut core, move || hit_root.hover_at(mouse));
            cells.settle_hover(&mut core);
            let actual = cells.fills(&core);
            eprintln!(
                "table {appearance} pointer over {over:?}: {actual:?}, expected {expected:?}"
            );
            if actual != expected {
                mismatches.push((appearance, over, actual, expected));
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}
