use super::{
    reading_column_tests::{inspect, settle_layout},
    *,
};
use crate::{origami::PaletteId, table_controls::TableAction};
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::{
    ApproxTextEngine, Borders, Color, Core, MountItem, NodeId, element::Root, platform::Os,
};
use std::collections::HashMap;

const SOURCE: &str = "| HdrA | HdrB |\r\n| ---- | ---- |\n| RowOneA | RowOneB |\r\n| RowTwoA | RowTwoB |\n| RowThreeA | RowThreeB |\n";
const COLUMN: [&str; 4] = ["HdrB", "RowOneB", "RowTwoB", "RowThreeB"];

thread_local! {
    static TABLE_WORKBENCH: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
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
            MountItem::Text { id, text, .. } if COLUMN.contains(&text.text.as_str()) => {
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

    fn fills(&self, core: &Core<ApproxTextEngine>) -> [Color; 4] {
        COLUMN.map(|needle| {
            let text = self
                .text
                .iter()
                .find(|(_, text)| *text == needle)
                .unwrap()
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
                .then_some(*fill)
            })
            .unwrap_or_else(|| panic!("missing drawn cell for {needle}"))
        })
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
