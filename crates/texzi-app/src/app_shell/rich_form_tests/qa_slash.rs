//! Exercise the two actual shell routes. The editor-only slash helper forces 3x2.
use super::*;

thread_local! {
    static SAVE: RefCell<Option<(std::path::PathBuf, bool)>> = const { RefCell::new(None) };
}

#[component]
fn TableOwner() -> impl IntoElement {
    let (doc, editor) = workbench("\n\nQA-tail\n", |doc| {
        let session = doc.gate.session();
        let state = session.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), 1, None));
        session.dispatch(tr).unwrap();
    });
    let undo = doc.gate.clone();
    let redo = doc.gate.clone();
    view()
        .child(editor)
        .child(
            nsh_base::button()
                .accessibility_label("QA save")
                .on_press(move |_: &()| {
                    // Store publishes its save completion to the mounted signal graph.
                    let (path, existing) = SAVE.take().unwrap();
                    tokio::runtime::Handle::current()
                        .block_on(doc.source.save_file(path.clone(), existing, false))
                        .unwrap();
                    let reopened = NativeView::open_file(&path).unwrap();
                    let raw = reopened.snapshot().unwrap().rope.to_string();
                    assert_eq!(raw, doc.source.snapshot().unwrap().rope.to_string());
                    let current = doc.gate.session().state();
                    let parsed = Projection::parse(current.schema(), raw).unwrap();
                    assert_eq!(parsed.doc.to_json(), current.doc().to_json());
                }),
        )
        .child(
            nsh_base::button()
                .accessibility_label("QA undo")
                .on_press(move |_: &()| undo.shell_history(true).unwrap()),
        )
        .child(
            nsh_base::button()
                .accessibility_label("QA redo")
                .on_press(move |_: &()| redo.shell_history(false).unwrap()),
        )
}

fn change(core: &mut Core<ApproxTextEngine>, controls: &mut Controls, id: NodeId, value: &str) {
    assert!(core.component_event(
        id,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: value.into(),
            count: 1
        },
    ));
    controls.settle(core);
}

fn mounted_table(sized: bool) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(900.0), px(600.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<TableOwner>(|| ()));
    let mut controls = Controls::default();
    controls.settle(&mut core);
    let doc = DOCUMENT.with(|d| d.take().unwrap());
    let input = controls.first_input.unwrap();
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    let source = || doc.source.snapshot().unwrap().rope.to_string();
    let history = || {
        doc.source
            .inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap())
    };
    change(&mut core, &mut controls, input, "/");
    let query = if sized { "/biaoge" } else { "/table" };
    change(&mut core, &mut controls, input, query);
    let before = source();
    let prior = history();
    assert_eq!(before, format!("{query}\n\nQA-tail\n"));
    controls.id("表格");
    let key = if sized { "right" } else { "enter" };
    let cmd = controls.input_binding(key).expect("mounted slash command");
    assert!(core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(f64::from(cmd))),
    ));
    controls.settle(&mut core);
    // Accepting a command consumes its trigger before the form commits.
    let cleared = "\n\nQA-tail\n";
    if sized {
        assert_eq!(source(), cleared);
        assert_eq!(history(), (prior.0 + 1, 0));
        for (label, value) in [("行数", "0"), ("列数", "4"), ("行数", "2")] {
            let id = controls.id(label);
            change(&mut core, &mut controls, id, value);
            if value == "0" {
                controls.press(&mut core, "插入");
            }
            assert_eq!(source(), cleared);
            assert_eq!(history(), (prior.0 + 1, 0));
        }
        controls.press(&mut core, "插入");
    }
    let state = doc.gate.session().state();
    let table = state.doc().child(0);
    let (rows, cols) = if sized { (2, 4) } else { (3, 3) };
    assert_eq!(table.ty().name(), "table");
    assert_eq!(table.child_count(), rows);
    assert!((0..rows).all(|r| table.child(r).child_count() == cols));
    let after = source();
    assert!(after.ends_with("\n\nQA-tail\n"));
    assert!(!after.contains(query));
    assert_eq!(history(), (prior.0 + 2, 0));
    let dir = std::env::temp_dir().join(format!(
        "qa-table-{}-{sized}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("table.md");
    for (index, expected) in [
        after.as_str(),
        cleared,
        before.as_str(),
        cleared,
        after.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            controls.press(&mut core, if index <= 2 { "QA undo" } else { "QA redo" });
        }
        let redos = index.min(4 - index);
        assert_eq!(history(), (prior.0 + 2 - redos, redos));
        assert_eq!(source(), expected);
        SAVE.set(Some((path.clone(), index != 0)));
        controls.press(&mut core, "QA save");
        assert!(SAVE.take().is_none());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes, expected.as_bytes());
        eprintln!("QA_TABLE {key} {rows}x{cols} stage={index} disk={expected:?}");
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn p0_table_default_enter_uses_three_by_three() {
    mounted_table(false);
}

#[test]
fn p0_table_right_rejects_zero_then_accepts_two_by_four() {
    mounted_table(true);
}
