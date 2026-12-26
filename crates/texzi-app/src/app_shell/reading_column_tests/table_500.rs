//! #239: the first 500 data rows of windows_performance_fixtures.py.
//! Workbench + DirectWrite, without a platform window, disk I/O or IME.
use super::*;
use nsh_core::{EventPayload, PayloadValue};
thread_local! { static SIDEBAR: Cell<f32> = const { Cell::new(232.) }; }

fn sample() -> String {
    let mut raw = String::from("| name | payload |\n| --- | --- |\n");
    for i in 0..500 {
        raw.push_str(&format!(
            "| {i:05} | 中文 **bold** {:02} {}|\n",
            i % 100,
            "x".repeat(28)
        ));
    }
    assert_eq!(raw.len(), 29533);
    raw
}

#[component]
fn Table500Fixture() -> impl IntoElement {
    let shell = Shell::new();
    shell.sidebar_width.set(SIDEBAR.get());
    let doc = shell.add_with_mode(
        NativeView::fixture(&sample()),
        Some("table.md".into()),
        Some(true),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

fn position(doc: &Document, byte: usize) -> usize {
    let revision = doc.source.snapshot().unwrap().revision;
    doc.gate
        .with_visible_projection(revision, |p| p.rich_position(byte))
        .flatten()
        .unwrap()
}

#[test]
fn rich_table_500_first_input_keeps_grid_and_recovers_remote_rows() {
    for side in [232., 240.] {
        SIDEBAR.set(side);
        NO_TABLE_HINT.set(false);
        let normal = run_table(side);
        NO_TABLE_HINT.set(true);
        let control = run_table(side);
        NO_TABLE_HINT.set(false);
        assert_eq!(normal, control);
    }
}
fn run_table(side: f32) -> u64 {
    MOUNTED.with(|fixture| fixture.take());
    let window = Size::new(px(960.), px(720.));
    let engine = super::first_width::ReadingEngine::default();
    let calls = engine.table.clone();
    let mut core = Core::new(engine, window);
    let mut leaves = HashMap::new();
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    core.set_task_runtime(rt.handle().clone());
    let start = Instant::now();
    core.mount_root(&Root::new::<Table500Fixture>(|| ()));
    let mut scroll = None;
    let mut extents = HashMap::new();
    let mut mount_items = 0;
    let mut mounted_texts = 0;
    settle_layout(&mut core, |item| {
        mount_items += 1;
        match item {
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("rich-editor-document-scroll") =>
            {
                scroll = Some(id)
            }
            MountItem::Text { id, text, .. } => {
                mounted_texts += 1;
                if text.text.starts_with("中文 bold")
                    || text.text.len() == 5 && text.text.bytes().all(|b| b.is_ascii_digit())
                    || matches!(text.text.as_str(), "name" | "payload")
                {
                    *leaves.entry(id).or_insert(0usize) += 1;
                }
            }
            MountItem::ScrollContent { id, size } => {
                extents.insert(id, size);
            }
            _ => {}
        }
    });
    let scroll = scroll.unwrap();
    let content = extents[&scroll];
    let viewport = core.measure(scroll).unwrap().frame.size;
    let max = (content.height - viewport.height).0;
    assert!(max > 0.);
    let (shell, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());
    let raw = sample();
    let file = doc.clone();
    let (grid, positions) = inspect(&mut core, move || {
        let state = file.gate.session().state();
        let table = state.doc().child(0);
        assert_eq!(table.ty().name(), "table");
        assert_eq!(table.child_count(), 501);
        let session = file.gate.session();
        let mut y = f32::NEG_INFINITY;
        let mut base = 1;
        let mut grid = Vec::new();
        for i in 0..501 {
            let row = table.child(i);
            assert_eq!(row.child_count(), 2);
            let first = base + 1;
            let last = first + row.child(0).node_size();
            let left = session.node_rect(first).expect("measured column one");
            let right = session.node_rect(last).expect("measured column two");
            assert!(left.origin.y.0 > y && left.size.height.0 > 0.);
            assert!(left.size.width.0 > 0. && right.size.width.0 > 0.);
            assert!(right.origin.x > left.origin.x);
            assert!((left.origin.y - right.origin.y).0.abs() < 1.);
            y = left.origin.y.0;
            grid.push([left, right]);
            base += row.node_size();
        }
        let positions =
            [36, 63, 63 + 250 * 59, 63 + 499 * 59, 3, 10].map(|byte| position(&file, byte));
        (grid, positions)
    });
    eprintln!(
        "#239 rows={} cells={} mounted_texts={mounted_texts} mount_items={mount_items} extent={content:?} elapsed_to_geometry={:?}",
        grid.len(),
        2 * grid.len(),
        start.elapsed()
    );
    let mut groups = std::collections::BTreeMap::new();
    for (kind, w, us) in calls.take() {
        let item = groups.entry((kind, w.to_bits())).or_insert((w, 0, 0u128));
        item.1 += 1;
        item.2 += us;
    }
    use std::hash::{Hash, Hasher};
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    format!("{grid:?}{content:?}{viewport:?}").hash(&mut digest);
    eprintln!(
        "side={side} distinct={} repeated={} DWrite={:?} first={:?} grid={:x}",
        leaves.len(),
        leaves.values().filter(|n| **n > 1).count(),
        groups.values(),
        grid[0],
        digest.finish()
    );
    assert_eq!(leaves.len(), 1002);
    assert_eq!(grid[0][0].size.width.0, (818. - side) * 0.5);
    let count = groups
        .iter()
        .filter(|((k, _), _)| *k == 'l')
        .map(|(_, (_, n, _))| n)
        .sum::<usize>();
    eprintln!("no_hint={} layout_count={count}", NO_TABLE_HINT.get());
    assert_eq!(count, if NO_TABLE_HINT.get() { 2004 } else { 1002 });
    let mut before_edit = 0.;
    for (index, pos) in [4, 5, 2, 3, 0, 1].map(|idx| (idx, positions[idx])) {
        let file = doc.clone();
        let y = inspect(&mut core, move || {
            let api = file.rich_reference.api::<RichEditorApi>().unwrap();
            api.set_selection(pos as u32, pos as u32);
            assert_eq!(api.selection().head as usize, pos);
            let caret = file.gate.session().coords_at_pos(pos).unwrap();
            assert!(caret.size.height.0 > 0.);
            let hit = file.gate.session().pos_at_coords(Point::new(
                caret.origin.x,
                caret.origin.y + caret.size.height * 0.5,
            ));
            eprintln!("pos={pos} hit={hit:?} caret={caret:?}");
            assert_eq!(hit, Some(pos));
            let y = (caret.origin.y.0 - 100.).clamp(0., max);
            api.set_scroll_top(y);
            y
        });
        before_edit = y;
        let offset = Point::new(px(0.), px(y));
        core.set_scroll_offset(scroll, offset, u32::MAX);
        core.component_event(
            scroll,
            EventKind::Scroll,
            &EventPayload::Map(vec![
                ("offset", PayloadValue::Point(offset)),
                ("contentSize", PayloadValue::Size(content)),
                ("size", PayloadValue::Size(viewport)),
            ]),
        );
        settle_layout(&mut core, |_| {});
        let file = doc.clone();
        inspect(&mut core, move || {
            let api = file.rich_reference.api::<RichEditorApi>().unwrap();
            let top = api.viewport_caret_top().unwrap();
            assert!(
                top >= 0. && top < viewport.height.0,
                "{index} top={top} y={y}"
            );
            assert!((api.scroll_top() - y).abs() < 1.);
        });
    }
    let file = doc.clone();
    inspect(&mut core, move || {
        file.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .insert_text("X".into())
    });
    let mut edit_items = 0;
    settle_layout(&mut core, |_| edit_items += 1);
    let mut expected = raw.clone();
    expected.insert(63, 'X');
    eprintln!(
        "#239 edit_items={edit_items} elapsed_to_edit={:?}",
        start.elapsed()
    );
    let file = doc.clone();
    inspect(&mut core, move || {
        assert_eq!(file.source.snapshot().unwrap().rope.to_string(), expected);
        let session = file.gate.session();
        let api = file.rich_reference.api::<RichEditorApi>().unwrap();
        assert_eq!(api.selection().head as usize, position(&file, 64));
        assert_eq!(session.node_rect(2), Some(grid[0][0]));
        assert_eq!(api.scroll_top(), before_edit);
        shell.run("texzi.edit.undo");
    });
    settle_layout(&mut core, |_| {});
    assert_eq!(
        inspect(&mut core, move || doc
            .source
            .snapshot()
            .unwrap()
            .rope
            .to_string()),
        raw
    );
    digest.finish()
}

// Dispatch to the mounted cells directly. This measures row-highlight work,
// not wheel delivery, native hit testing or presentation.
#[test]
#[ignore = "opt-in large Markdown grid timings"]
fn large_table_hover_tracks_the_current_row() {
    use nsh_core::{
        MouseEvent,
        platform::{Idiom, InputModality},
    };
    let size = Size::new(px(960.), px(720.));
    let mut core = Core::new(nsh_platform_windows::DWriteTextEngine::default(), size);
    core.set_environment(Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size,
        ..Default::default()
    });
    core.set_input_modality(InputModality::Pointer);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::of::<Table500Fixture>());
    let mut parents = HashMap::new();
    let mut styles = HashMap::new();
    let mut labels = HashMap::new();
    settle_layout(&mut core, |item| match item {
        MountItem::Insert { parent, child, .. } => {
            parents.insert(child, parent);
        }
        MountItem::ViewStyle { id, style }
            if style.borders.widths.right == px(1.) && style.borders.widths.bottom == px(1.) =>
        {
            styles.insert(id, style.background_color);
        }
        MountItem::Text { id, text, .. }
            if matches!(text.text.as_str(), "00000" | "00250" | "00499") =>
        {
            labels.insert(text.text.to_string(), id);
        }
        _ => {}
    });
    let cells = ["00000", "00250", "00499"].map(|label| {
        std::iter::successors(parents.get(&labels[label]).copied(), |id| {
            parents.get(id).copied()
        })
        .find(|id| styles.contains_key(id) && core.measure(*id).unwrap().frame.size.width > px(40.))
        .unwrap()
    });
    let initial = cells.map(|id| styles[&id]);
    let mut first_hover = None;
    for index in [0, 1, 2, 0, 1, 2, 0, 1, 2] {
        let start = Instant::now();
        assert!(core.component_event(
            cells[index],
            EventKind::MouseEnter,
            &EventPayload::Mouse(MouseEvent::default())
        ));
        let dispatch = start.elapsed();
        settle_layout(&mut core, |item| {
            if let MountItem::ViewStyle { id, style } = item {
                styles.insert(id, style.background_color);
            }
        });
        eprintln!(
            "GRID target={index} dispatch_us={} settled_us={}",
            dispatch.as_micros(),
            start.elapsed().as_micros()
        );
        let current = cells.map(|id| styles[&id]);
        assert_ne!(initial[index], current[index]);
        let mut expected = initial;
        expected[index] = *first_hover.get_or_insert(current[index]);
        assert_eq!(current, expected);
    }
    MOUNTED.with(|slot| slot.take());
}
