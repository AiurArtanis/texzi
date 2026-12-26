//! Exercise the actual rich editor mount batches while withholding the
//! Windows mount fence and native offset receipt independently.
mod markdown_composition;

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorApi};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    ROOT_ID, ViewKind,
    element::{Environment, JsEvent, Root},
    keymap::{Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use serde_json::{Value, json};

use crate::{editor_owner::NativeView, rich_owner::ModeGate};

#[component]
fn ThumbFixture() -> impl IntoElement {
    let blocks = (1..=4096)
        .map(|n| json!({"type":"paragraph","content":[{"type":"text","text":format!("row-{n}")}]}))
        .collect::<Vec<_>>();
    nsh_base::rich_editor::view::rich_editor()
        .content(json!({"type":"doc","content":blocks}))
        .classes(crate::app::rich_classes())
        .size_full()
}

#[derive(Default)]
struct Mounted {
    input: Option<NodeId>,
    keys: Option<Arc<Keymap>>,
    scroll_to: Option<f32>,
    scroll_commands: Vec<(NodeId, f32, f32)>,
    receiver: Option<NodeId>,
    gap_probe: Option<NodeId>,
    scroll: Option<NodeId>,
    scrolls: HashSet<NodeId>,
    parents: HashMap<NodeId, NodeId>,
    rows: HashMap<NodeId, usize>,
    table_nodes: HashSet<NodeId>,
    table_headers: HashMap<u32, NodeId>,
    frames: HashMap<NodeId, Bounds<Points>>,
    content: HashMap<NodeId, Size<Points>>,
    requests: Vec<(NodeId, u32, u64, f32)>,
}

impl Mounted {
    fn flush(&mut self, core: &mut Core<ApproxTextEngine>) {
        self.drive(core, 8);
    }

    fn drive(&mut self, core: &mut Core<ApproxTextEngine>, commits: usize) {
        for _ in 0..commits {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.input = Some(id),
                        MountItem::Command {
                            id,
                            command: Command::ScrollTo { x, y, .. },
                        } => {
                            self.scroll_commands.push((id, x.0, y.0));
                            if Some(id) == self.scroll {
                                self.scroll_to = Some(y.0);
                            }
                        }
                        MountItem::Create {
                            id,
                            kind: ViewKind::Scroll,
                        } => {
                            self.scrolls.insert(id);
                        }
                        MountItem::Insert { parent, child, .. } => {
                            self.parents.insert(child, parent);
                        }
                        MountItem::Frame { id, frame } => {
                            self.frames.insert(id, frame);
                        }
                        MountItem::ScrollContent { id, size } => {
                            self.content.insert(id, size);
                        }
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("texzi.rich.thumb-target") =>
                        {
                            self.receiver = Some(id)
                        }
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("test.rich-gap-reveal") =>
                        {
                            self.gap_probe = Some(id)
                        }
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("rich-editor-table-scroll") =>
                        {
                            self.table_nodes.insert(id);
                        }
                        MountItem::Text { id, text, .. } => {
                            if let Some(n) = text.text.strip_prefix("QA-COLUMN-") {
                                self.table_headers.insert(n.parse().unwrap(), id);
                            }
                            if let Some(n) = text.text.strip_prefix("row-") {
                                self.rows.insert(
                                    id,
                                    n.split_ascii_whitespace().next().unwrap().parse().unwrap(),
                                );
                            }
                        }
                        MountItem::Delete { id } => {
                            self.rows.remove(&id);
                            self.table_nodes.remove(&id);
                            self.table_headers.retain(|_, node| *node != id);
                        }
                        MountItem::Command {
                            id,
                            command: Command::Native { name, args },
                        } if Some(id) == self.scroll && name.as_ref() == "texziApplyRichThumb" => {
                            self.requests.push((
                                args[0].as_u64().unwrap() as NodeId,
                                args[1].as_u64().unwrap() as u32,
                                args[2].as_u64().unwrap(),
                                args[3].as_f64().unwrap() as f32,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(id, kind, payload) => {
                        core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
        }
    }

    fn event(&self, core: &mut Core<ApproxTextEngine>, name: &str, data: Value) {
        assert!(core.component_event(
            self.receiver.unwrap(),
            EventKind::NativeEvent,
            &EventPayload::Native {
                name: name.into(),
                data
            }
        ));
    }

    fn contains(&self, row: usize) -> bool {
        self.rows.values().any(|&n| n == row)
    }

    fn row_top(&self, mut id: NodeId, scroller: NodeId) -> f32 {
        let mut y = 0.0;
        while id != scroller {
            y += self.frames.get(&id).map_or(0.0, |frame| frame.origin.y.0);
            id = self.parents[&id];
        }
        y
    }
}

thread_local! {
    static VISIBLE_GAP_TOP: Cell<Option<f32>> = const { Cell::new(None) };
}

#[component]
fn GapRevealFixture() -> impl IntoElement {
    let raw = format!("{}\n", ["***"; 80].join("\n\n"));
    let source = NativeView::fixture(&raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    let snapshot = source.snapshot().unwrap();
    let at = raw.match_indices("***").nth(59).unwrap().0 + 1;
    source
        .select(
            snapshot.revision,
            snapshot.view_epoch,
            nsh_base::editor::ExternalSelections {
                primary: 0,
                ranges: vec![(at, at)],
            },
        )
        .unwrap();
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    assert!(session.state().selection().is_gap_cursor());

    let reference = component_ref::<nsh_base::rich_editor::view::RichEditor>();
    let mut classes = crate::app::rich_classes();
    classes
        .nodes
        .get_or_insert_with(Default::default)
        .insert("horizontalRule".into(), "h-[20px]".into());
    view()
        .relative()
        .size_full()
        .child(
            nsh_base::rich_editor::view::rich_editor()
                .editor(session)
                .component_ref(&reference)
                .classes(classes)
                .size_full(),
        )
        .child(
            nsh_base::button()
                .test_id("test.rich-gap-reveal")
                .on_press(move |_: &()| {
                    assert!(gate.session().is_focused());
                    let api = reference.api::<RichEditorApi>().unwrap();
                    VISIBLE_GAP_TOP.set(api.viewport_caret_top());
                    api.reveal_primary_caret(Some(90.0));
                }),
        )
}

#[test]
fn reveal_moves_a_focused_gap_cursor_into_the_requested_viewport_position() {
    let size = Size::new(px(600.0), px(330.0));
    let mut core = Core::new(ApproxTextEngine, size);
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.window = size;
    core.set_environment(environment);
    VISIBLE_GAP_TOP.set(None);
    core.mount_root(&Root::new::<GapRevealFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.flush(&mut core);
    assert_eq!(mounted.scrolls.len(), 1);
    let outer = *mounted.scrolls.iter().next().unwrap();
    mounted.scroll = Some(outer);
    assert!(core.component_event(
        mounted.input.unwrap(),
        EventKind::Focus,
        &EventPayload::None
    ));
    mounted.flush(&mut core);
    let trigger = mounted.gap_probe.unwrap();
    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    mounted.flush(&mut core);
    assert_eq!(
        VISIBLE_GAP_TOP.get(),
        None,
        "the initial gap is below the viewport"
    );
    let y = mounted
        .scroll_to
        .expect("reveal sends a native scroll command");
    assert!(y > 0.0);
    core.set_scroll_offset(outer, Point::new(px(0.0), px(y)), 0);
    mounted.flush(&mut core);
    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    assert!(
        VISIBLE_GAP_TOP
            .get()
            .is_some_and(|top| (top - 90.0).abs() <= 1.0),
        "the painted gap edge is captured at the requested viewport position"
    );
}

#[component]
fn TableRevealFixture(props: TableRevealProps) -> impl IntoElement {
    const TABLE: &str = "| A | B |\n| --- | --- |\n| row-900 | tail |\n";
    let mut raw = String::new();
    for n in 1..props.blocks {
        raw.push_str(&format!("row-{n}\n\n"));
    }
    let at = raw.len() + TABLE.find("row-900").unwrap();
    raw.push_str(TABLE);
    let source = NativeView::fixture(&raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    let snapshot = source.snapshot().unwrap();
    source
        .select(
            snapshot.revision,
            snapshot.view_epoch,
            nsh_base::editor::ExternalSelections {
                primary: 0,
                ranges: vec![(at, at)],
            },
        )
        .unwrap();
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    gate.to_source();
    assert_eq!(source.snapshot().unwrap().selections.ranges, [(at, at)]);
    gate.source_mounted();
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    let state = session.state();
    assert_eq!(state.doc().child_count(), props.blocks);
    let mut tables = 0;
    state.doc().descendants(&mut |node, _, _, _| {
        if node.ty().name() == "table" {
            tables += 1;
            assert_eq!(node.child_count(), 2);
            assert!(node.content().iter().all(|row| row.child_count() == 2));
        }
        true
    });
    assert_eq!(tables, 1);

    let reference = component_ref::<nsh_base::rich_editor::view::RichEditor>();
    view()
        .relative()
        .size_full()
        .child(
            nsh_base::rich_editor::view::rich_editor()
                .editor(session)
                .component_ref(&reference)
                .classes(crate::app::rich_classes())
                .size_full(),
        )
        .child(
            nsh_base::button()
                .test_id("test.rich-gap-reveal")
                .on_press(move |_: &()| {
                    let session = gate.session();
                    assert!(session.is_focused());
                    let state = session.state();
                    assert_eq!(
                        state.selection().resolved_head().parent().text_content(),
                        "row-900"
                    );
                    let api = reference.api::<RichEditorApi>().unwrap();
                    VISIBLE_GAP_TOP.set(api.viewport_caret_top());
                    api.reveal_primary_caret(Some(90.0));
                }),
        )
}

#[derive(Clone, PartialEq, Props)]
struct TableRevealProps {
    blocks: usize,
}

#[test]
fn feedback_table_remounts_and_reveals_the_selected_cell_at_299_and_301_blocks() {
    for blocks in [299, 301] {
        let size = Size::new(px(600.0), px(330.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        core.set_environment(environment);
        VISIBLE_GAP_TOP.set(None);
        core.mount_root(&Root::new::<TableRevealFixture>(move || TableRevealProps {
            blocks,
        }));
        let mut mounted = Mounted::default();
        mounted.flush(&mut core);
        assert_eq!(mounted.receiver.is_some(), blocks == 301);
        let outer = if let Some(receiver) = mounted.receiver {
            mounted.parents[&receiver]
        } else {
            let mut row = *mounted.rows.iter().find(|(_, n)| **n == 1).unwrap().0;
            while !mounted.scrolls.contains(&row) {
                row = mounted.parents[&row];
            }
            row
        };
        mounted.scroll = Some(outer);
        assert!(core.component_event(
            mounted.input.unwrap(),
            EventKind::Focus,
            &EventPayload::None
        ));
        mounted.flush(&mut core);
        let trigger = mounted.gap_probe.unwrap();
        assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
        mounted.flush(&mut core);
        assert_eq!(VISIBLE_GAP_TOP.get(), None, "offscreen at {blocks} blocks");
        for _ in 0..4 {
            let y = mounted.scroll_to.expect("reveal emits a native scroll");
            assert!(y > 0.0);
            core.set_scroll_offset(outer, Point::new(px(0.0), px(y)), 0);
            mounted.flush(&mut core);
            assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
            if VISIBLE_GAP_TOP.get().is_some() {
                break;
            }
            mounted.flush(&mut core);
        }
        assert_eq!(
            mounted.table_nodes.len(),
            1,
            "native table layout at {blocks} blocks"
        );
        assert!(
            VISIBLE_GAP_TOP.get().is_some(),
            "selected table cell visible at {blocks} blocks"
        );
    }
}

#[derive(Clone, PartialEq, Props)]
struct TableWidthProps {
    restored: Option<usize>,
    columns: u32,
    width: Points,
}

#[component]
fn TableWidthFixture(props: TableWidthProps) -> impl IntoElement {
    let columns = if props.columns == 11 {
        (1..=props.columns)
            .map(|n| format!("QA-COLUMN-{n:02}"))
            .collect::<Vec<_>>()
    } else {
        ["ID", "Qty", "OK"][..props.columns as usize]
            .iter()
            .map(|&label| label.to_owned())
            .collect()
    };
    let row = if props.restored.is_some() {
        (0..props.columns)
            .map(|column| match column {
                1 => "汉字e\u{301}".to_owned(),
                3 => "https://example.invalid/abcdef0123456789abcdef".to_owned(),
                _ => format!("Q{column:02}"),
            })
            .collect::<Vec<_>>()
    } else {
        vec![String::from("data"); columns.len()]
    };
    let text = format!(
        "| {} |\n| {} |\n| {} |\n\nUnchanged following paragraph.\n",
        columns.join(" | "),
        vec!["---"; columns.len()].join(" | "),
        row.join(" | "),
    );
    let source = NativeView::fixture(&text);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    if let Some(index) = props.restored {
        let byte = text.find(&format!("Q{index:02}")).unwrap() + 1;
        let snapshot = source.snapshot().unwrap();
        source
            .select(
                snapshot.revision,
                snapshot.view_epoch,
                nsh_base::editor::ExternalSelections {
                    primary: 0,
                    ranges: vec![(byte, byte)],
                },
            )
            .unwrap();
    }
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    nsh_base::rich_editor::view::rich_editor()
        .editor(gate.session())
        .markdown_table_layout(true)
        .table_display_width(move || Some(props.width))
        .classes(crate::app::rich_classes_with_inset(
            crate::origami::font_size("richBody"),
            "p-0",
            false,
        ))
        .w(props.width)
        .h_full()
}

#[test]
fn restored_table_caret_reveals_only_its_column_once_before_input() {
    for column in [0, 9] {
        let window = Size::new(px(462.), px(400.));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<TableWidthFixture>(move || TableWidthProps {
            columns: 11,
            width: window.width,
            restored: Some(column),
        }));
        let mut mounted = Mounted::default();
        mounted.flush(&mut core);
        let [table] = mounted.table_nodes.iter().copied().collect::<Vec<_>>()[..] else {
            panic!("expected one horizontal table viewport");
        };
        let viewport = mounted.frames[&table].size.width.0;
        assert!(mounted.content[&table].width.0 > viewport * 2.);
        if column == 0 {
            assert!(
                mounted.scroll_commands.is_empty(),
                "{:?}",
                mounted.scroll_commands
            );
            continue;
        }
        let &[(target, x, y)] = mounted.scroll_commands.as_slice() else {
            panic!(
                "expected one reveal before typing, got {:?}",
                mounted.scroll_commands
            );
        };
        assert_eq!((target, y), (table, 0.));
        // Offscreen column text may mount only on native scroll feedback.
        core.set_scroll_offset(table, Point::new(px(x), px(0.)), 0);
        mounted.flush(&mut core);
        let header = mounted.table_headers[&10];
        let mut left = 0.;
        let mut node = header;
        while node != table {
            left += mounted.frames.get(&node).map_or(0., |f| f.origin.x.0);
            node = mounted.parents[&node];
        }
        let width = mounted.frames[&header].size.width.0;
        assert!(
            left > viewport && x > 0. && left >= x - 1. && left + width <= x + viewport + 1.,
            "column {left}..{}, requested {x} for {viewport}",
            left + width
        );
        core.set_scroll_offset(table, Point::new(px(0.), px(0.)), 0);
        mounted.flush(&mut core);
        core.set_viewport(Size::new(px(460.), window.height));
        mounted.flush(&mut core);
        assert_eq!(
            mounted.scroll_commands.len(),
            1,
            "do not chase a manual horizontal scroll"
        );
    }
}

#[test]
fn wide_markdown_table_scrolls_without_squeezing_the_first_column() {
    for (columns, width) in [(2, 213.0), (3, 300.0), (11, 376.0)] {
        let width = px(width);
        let size = Size::new(width, px(400.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        core.set_environment(environment);
        core.mount_root(&Root::new::<TableWidthFixture>(move || TableWidthProps {
            restored: None,
            columns,
            width,
        }));
        let mut mounted = Mounted::default();
        mounted.flush(&mut core);
        let [table] = mounted.table_nodes.iter().copied().collect::<Vec<_>>()[..] else {
            panic!("one table viewport should be mounted");
        };
        let viewport = mounted.frames[&table].size.width.0;
        let content = mounted.content[&table].width.0;
        eprintln!("{columns} columns: viewport={viewport}, content={content}");
        assert!((viewport - width.0).abs() < 2.0, "{viewport}");
        if columns != 11 {
            assert!(
                (content - viewport).abs() < 2.0,
                "ordinary table: {content}"
            );
            continue;
        }
        assert!(content > viewport * 2.0, "wide table: {content}");
        let assert_header = |mounted: &Mounted, column| {
            let id = mounted.table_headers[&column];
            let text = mounted.frames[&id].size;
            eprintln!("column {column}: {text:?}");
            assert!(text.width.0 >= 64.0 && text.height.0 < 30.0);
        };
        assert_header(&mounted, 1);
        core.set_scroll_offset(table, Point::new(px(content - viewport), px(0.0)), 0);
        mounted.flush(&mut core);
        assert_header(&mounted, columns);
        core.set_scroll_offset(table, Point::new(px(0.0), px(0.0)), 0);
        mounted.flush(&mut core);
        assert_header(&mounted, 1);
    }
}

#[component]
fn MixedThumbFixture() -> impl IntoElement {
    let blocks = (1..=4097)
        .map(|n| {
            let extra = if n <= 64 {
                " wrapped text".repeat(80)
            } else {
                String::new()
            };
            json!({"type":"paragraph","content":[{"type":"text","text":format!("row-{n}{extra}")}]})
        })
        .collect::<Vec<_>>();
    nsh_base::rich_editor::view::rich_editor()
        .content(json!({"type":"doc","content":blocks}))
        .classes(crate::app::rich_classes())
        .size_full()
}

fn measured_mixed_page(fraction: f64) -> (Mounted, NodeId, f32) {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.mount_root(&Root::new::<MixedThumbFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.flush(&mut core);
    let outer = mounted.parents[&mounted.receiver.unwrap()];
    mounted.scroll = Some(outer);
    let initial_max = mounted.content[&outer].height.0 - mounted.frames[&outer].size.height.0;
    mounted.event(&mut core, "thumbBegin", json!([7]));
    mounted.event(&mut core, "thumbTarget", json!([7, fraction]));
    mounted.flush(&mut core);
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    mounted.flush(&mut core);
    (mounted, outer, initial_max)
}

#[test]
fn a_short_final_block_keeps_the_clamped_viewport_covered_after_heights_change() {
    let (mounted, outer, initial_max) = measured_mixed_page(1.0);
    assert_eq!(mounted.requests.last().unwrap().3, 1.0);
    let height = mounted.frames[&outer].size.height.0;
    let bottom = mounted.content[&outer].height.0;
    let top = bottom - height;
    let mut visible: Vec<_> = mounted
        .rows
        .iter()
        .filter_map(|(&id, &n)| {
            let y = mounted.row_top(id, outer);
            (y >= top && y < bottom).then_some((n, y))
        })
        .collect();
    visible.sort_by_key(|&(row, _)| row);
    eprintln!(
        "clamped thumb initial={initial_max} max={top} viewport={height} visible={visible:?}"
    );
    assert!(
        initial_max > top + height,
        "the measured short blocks must shrink the estimated content"
    );
    assert!(
        visible.iter().any(|&(_, y)| y < top + height * 0.25),
        "top quarter of the clamped page is empty"
    );
    assert!(
        visible.iter().any(|&(_, y)| y > top + height * 0.75),
        "bottom quarter of the clamped page is empty"
    );
    assert!(visible.windows(2).all(|rows| rows[0].0 + 1 == rows[1].0));
    assert!(mounted.contains(4097));
}

#[test]
fn a_released_half_track_grab_keeps_its_fraction_after_measuring_shorter_blocks() {
    let (mounted, outer, initial_max) = measured_mixed_page(0.5);
    let height = mounted.frames[&outer].size.height.0;
    let max = mounted.content[&outer].height.0 - height;
    let fraction = mounted.requests.last().unwrap().3;
    assert_eq!(fraction, 0.5);
    assert!(initial_max - max > height);
    let top = max * fraction;
    let mut rows: Vec<_> = mounted
        .rows
        .iter()
        .filter_map(|(&id, &n)| {
            let y = mounted.row_top(id, outer) - top;
            (0.0 <= y && y < height).then_some((n, y))
        })
        .collect();
    rows.sort_by_key(|&(n, _)| n);
    eprintln!("half track initial={initial_max} max={max} actual={top} visible={rows:?}");
    assert!(rows.first().is_some_and(|&(_, y)| y < height * 0.25));
    assert!(rows.last().is_some_and(|&(_, y)| y > height * 0.75));
    assert!(rows.windows(2).all(|pair| pair[0].0 + 1 == pair[1].0));
}

#[test]
fn translating_the_mounted_page_after_release_does_not_resize_or_move_the_document() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.mount_root(&Root::new::<ThumbFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.flush(&mut core);
    let outer = mounted.parents[&mounted.receiver.unwrap()];
    let flow = mounted
        .scrolls
        .iter()
        .copied()
        .find(|&s| s != outer)
        .unwrap();
    mounted.scroll = Some(outer);
    mounted.event(&mut core, "thumbBegin", json!([9]));
    let mut actual_y = 0.0;
    // Overlapping pages leave measurements of neighbours that just unmounted.
    for fraction in [0.87, 0.875, 0.882, 0.89, 0.897] {
        mounted.event(&mut core, "thumbTarget", json!([9, fraction]));
        mounted.flush(&mut core);
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        mounted.flush(&mut core);
        let &(_, _, ticket, target) = mounted.requests.last().unwrap();
        actual_y = target * (mounted.content[&outer].height - mounted.frames[&outer].size.height).0;
        mounted.event(&mut core, "thumbApplied", json!([9, ticket, actual_y]));
        mounted.flush(&mut core);
    }
    let height = mounted.content[&outer].height;
    let (&anchor, &number) = mounted
        .rows
        .iter()
        .filter(|(id, _)| {
            let y = mounted.row_top(**id, outer);
            y >= actual_y && y < actual_y + 600.0
        })
        .min_by_key(|(_, n)| **n)
        .unwrap();
    let top = mounted.row_top(anchor, outer);
    let mut row_boxes = HashSet::new();
    for &text in mounted.rows.keys() {
        let mut row = text;
        while mounted.parents[&row] != flow {
            row = mounted.parents[&row];
        }
        row_boxes.insert(row);
    }
    assert!((16..160).contains(&row_boxes.len()));
    // Replay a common translation for the current row layout callbacks.
    // Cached offscreen neighbours receive no callback. No scrolling, input
    // or change to text, margins or block heights occurs in this period.
    for &row in &row_boxes {
        let mut frame = mounted.frames[&row];
        frame.origin.y += px(1.0);
        assert!(core.component_event(row, EventKind::Layout, &EventPayload::Layout(frame)));
    }
    for _ in 0..24 {
        mounted.drive(&mut core, 1);
        assert_eq!(mounted.content[&outer].height, height);
        assert_eq!(mounted.rows.get(&anchor), Some(&number));
        assert_eq!(mounted.row_top(anchor, outer), top);
    }
}

#[test]
fn control_home_reveals_the_unchanged_caret_after_a_scrollbar_drag() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.mount_root(&Root::new::<ThumbFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.flush(&mut core);
    let outer = mounted.parents[&mounted.receiver.unwrap()];
    mounted.scroll = Some(outer);
    assert!(core.component_event(
        mounted.input.unwrap(),
        EventKind::Focus,
        &EventPayload::None
    ));
    mounted.flush(&mut core);
    let home = Keystroke::parse_with("ctrl+home", false).unwrap();
    let press_home = |core: &mut Core<ApproxTextEngine>, mounted: &mut Mounted| {
        let binding = mounted
            .keys
            .as_ref()
            .unwrap()
            .find(home, true, false)
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64))
        ));
        mounted.flush(core);
    };
    press_home(&mut core, &mut mounted);
    mounted.scroll_to = None;

    mounted.event(&mut core, "thumbBegin", json!([1]));
    mounted.event(&mut core, "thumbTarget", json!([1, 0.9]));
    mounted.flush(&mut core);
    for fence in core.take_main_thread_tasks() {
        fence.run();
    }
    mounted.flush(&mut core);
    let (_, _, ticket, fraction) = *mounted.requests.last().unwrap();
    let max = mounted.content[&outer].height.0 - mounted.frames[&outer].size.height.0;
    let y = fraction * max;
    core.set_scroll_offset(outer, Point::new(px(0.0), px(y)), 0);
    mounted.event(&mut core, "thumbApplied", json!([1, ticket, y]));
    mounted.flush(&mut core);
    assert!(!mounted.contains(1));
    assert_eq!(
        mounted.scroll_to, None,
        "manual scrolling keeps the viewport at the thumb"
    );

    press_home(&mut core, &mut mounted);
    assert_eq!(mounted.scroll_to, Some(0.0));
    assert!(mounted.contains(1));
}

#[test]
fn a_fast_thumb_keeps_both_pages_until_their_mount_and_scroll_are_acknowledged() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.mount_root(&Root::new::<ThumbFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.flush(&mut core);
    let outer = mounted.parents[&mounted.receiver.unwrap()];
    assert!(mounted.scrolls.contains(&outer));
    mounted.scroll = Some(outer);
    assert!(mounted.contains(1) && !mounted.contains(4096));
    mounted.requests.clear();

    let receiver = mounted.receiver.unwrap();
    mounted.event(&mut core, "thumbBegin", json!([21]));
    mounted.event(&mut core, "thumbTarget", json!([21, 1.0]));
    mounted.flush(&mut core);
    assert!(
        mounted.contains(1) && mounted.contains(4096),
        "mounted {} rows from {:?} to {:?}, viewport {:?}",
        mounted.rows.len(),
        mounted.rows.values().min(),
        mounted.rows.values().max(),
        core.scroll_listener(mounted.scroll.unwrap())
    );
    assert!(!mounted.contains(2048) && mounted.rows.len() < 512);
    assert!(
        mounted.requests.is_empty(),
        "the platform has not applied the target mount"
    );

    mounted.event(&mut core, "thumbTarget", json!([21, 0.5]));
    mounted.event(&mut core, "thumbTarget", json!([21, 0.25]));
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    mounted.flush(&mut core);
    let [(node, 21, ticket, fraction)] = mounted.requests[..] else {
        panic!("expected one mounted target: {:?}", mounted.requests)
    };
    assert_eq!(node, receiver);
    assert_eq!(fraction, 1.0);
    let to = mounted.content[&outer].height.0 - mounted.frames[&outer].size.height.0;
    assert!(to > 10_000.0 && mounted.contains(1) && mounted.contains(4096));
    mounted.event(&mut core, "thumbApplied", json!([20, ticket, to]));
    mounted.event(&mut core, "thumbApplied", json!([21, ticket + 1, to]));
    mounted.flush(&mut core);
    assert!(mounted.contains(1) && mounted.contains(4096));
    mounted.event(&mut core, "thumbApplied", json!([21, ticket, to]));
    mounted.flush(&mut core);
    assert!(!mounted.contains(1) && !mounted.contains(2048) && mounted.contains(4096));
    assert!(
        mounted.rows.values().any(|&n| (900..1150).contains(&n)),
        "latest queued target"
    );
    assert!(mounted.rows.len() < 512);

    // The quarter-page request is waiting for its mount. A reflow must
    // discard that destination even when its earlier fence runs later.
    core.set_viewport(Size::new(px(520.0), px(420.0)));
    mounted.flush(&mut core);
    assert_ne!(mounted.receiver, Some(receiver));
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    mounted.flush(&mut core);
    assert_eq!(mounted.requests.len(), 1, "stale layout issued a command");
    assert!(!mounted.rows.values().any(|&n| (900..1150).contains(&n)));

    mounted.event(&mut core, "thumbBegin", json!([22]));
    mounted.event(&mut core, "thumbTarget", json!([22, 0.5]));
    mounted.flush(&mut core);
    mounted.event(&mut core, "thumbCancel", json!([22]));
    mounted.event(&mut core, "thumbBegin", json!([23]));
    mounted.event(&mut core, "thumbTarget", json!([23, 0.25]));
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    mounted.flush(&mut core);
    assert_eq!(mounted.requests.len(), 2);
    let (new_node, new_grab, _, _) = mounted.requests[1];
    assert_eq!(Some(new_node), mounted.receiver);
    assert_eq!(new_grab, 23);
}
