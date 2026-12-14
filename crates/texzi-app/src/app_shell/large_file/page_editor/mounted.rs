use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId,
    element::{Environment, Root},
    platform::Os,
};
use std::fs;

thread_local! {
    static PATH: RefCell<PathBuf> = RefCell::default();
    static MOUNTED: RefCell<Option<(Rc<Shell>,Rc<Document>)>> = const {RefCell::new(None)};
}
#[component]
fn PageWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    hints::install();
    hints::install_keys(&shell.settings);
    let path = PATH.with(|p| p.borrow().clone());
    let source = Arc::new(FileSource::open(&path).unwrap());
    let book = Book::open(
        path.clone(),
        &source,
        None,
        1,
        &path.parent().unwrap().join("drafts"),
        &AtomicBool::new(false),
    )
    .unwrap();
    let page = Prepared::read(&book, 0).unwrap();
    let file = LargeFile::new(
        path.clone(),
        source,
        false,
        None,
        None,
        PagingSettings::for_shell(&shell),
    );
    file.editing
        .set(Some(Session::mount(book, 0, page).unwrap()));
    let id = shell.next.get();
    shell.next.set(id + 1);
    let doc = shell.make_document(
        id,
        NativeView::reader_placeholder(),
        Some(path),
        Some(file.clone()),
        false,
    );
    shell.show_new(doc.clone());
    MOUNTED.with(|state| state.replace(Some((shell.clone(), doc.clone()))));
    viewer(shell, doc, file)
}

fn settle(core: &mut Core<ApproxTextEngine>, nodes: &mut HashMap<String, NodeId>) {
    settle_layout(core, |item| match item {
        MountItem::ViewProps { id, props } => {
            if let Some(name) = props.test_id.as_deref()
                && name.starts_with("texzi.paging.")
            {
                if let Some(label) = props.accessibility.label.as_ref() {
                    let prefix = format!("{name}:");
                    nodes.retain(|key, _| !key.starts_with(&prefix));
                    nodes.insert(format!("{prefix}{label}"), id);
                }
                nodes.insert(name.to_owned(), id);
            }
        }
        MountItem::Delete { id } => nodes.retain(|_, node| *node != id),
        _ => (),
    });
}

fn wait(core: &mut Core<ApproxTextEngine>, nodes: &mut HashMap<String, NodeId>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        settle(core, nodes);
        if !inspect(core, || {
            MOUNTED.with(|state| state.borrow().as_ref().unwrap().0.saving_explicitly.get())
        }) {
            settle(core, nodes);
            return;
        }
        assert!(Instant::now() < deadline, "page operation timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn current(core: &mut Core<ApproxTextEngine>) -> (usize, String, bool, bool) {
    inspect(core, || {
        MOUNTED.with(|state| {
            let state = state.borrow();
            let (shell, doc) = state.as_ref().unwrap();
            assert!(shell.blocked("texzi.file.save").is_none());
            assert!(shell.blocked("texzi.markdown.toggleSource").is_some());
            let file = doc.large.as_ref().unwrap();
            let session = file.editing.get().unwrap();
            (
                session.n,
                session.source.text().unwrap(),
                session.dirty(),
                doc.needs_close_confirmation(),
            )
        })
    })
}

fn type_text(core: &mut Core<ApproxTextEngine>, nodes: &mut HashMap<String, NodeId>, value: &str) {
    let input = nodes["texzi.paging.input"];
    core.input_changed(input, value, 1);
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: value.into(),
            count: 1
        }
    ));
    settle(core, nodes);
}

fn press(core: &mut Core<ApproxTextEngine>, nodes: &mut HashMap<String, NodeId>, id: &str) {
    let target = nodes[&format!("texzi.paging.{id}")];
    assert!(core.component_event(target, EventKind::Press, &EventPayload::None));
    wait(core, nodes);
}

#[test]
fn mounted_page_edit_cancel_stage_save_turn_return_and_ctrl_s_route() {
    let dir = std::env::temp_dir().join(format!(
        "texzi-page-actions-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("paging.txt");
    fs::write(&path, b"\xef\xbb\xbfone\r\ntwo\nthree").unwrap();
    PATH.with(|p| p.replace(path.clone()));
    let size = Size::new(px(335.0), px(240.0));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<PageWorkbench>(|| ()));
    let mut nodes = HashMap::new();
    settle(&mut core, &mut nodes);
    assert_eq!(current(&mut core), (0, "one".into(), false, false));
    type_text(&mut core, &mut nodes, "文");
    assert_eq!(current(&mut core), (0, "文one".into(), true, true));
    press(&mut core, &mut nodes, "next");
    // A settings commit from a second window can arrive at this prompt.
    let editor = nodes["texzi.paging.input"];
    assert!(nodes.contains_key("texzi.paging.cancel:取消"), "{nodes:?}");
    inspect(&mut core, || {
        MOUNTED.with(|state| {
            let state = state.borrow();
            let shell = &state.as_ref().unwrap().0;
            assert!(shell.settings.apply(
                crate::settings::UI_LANGUAGE,
                None,
                Some(serde_json::json!("en"))
            ));
        });
    });
    settle(&mut core, &mut nodes);
    assert_eq!(
        inspect(&mut core, crate::i18n::current),
        crate::i18n::Language::English
    );
    assert!(
        nodes.contains_key("texzi.paging.cancel:Cancel"),
        "{nodes:?}"
    );
    assert!(
        nodes.contains_key("texzi.paging.save:Save current page"),
        "{nodes:?}"
    );
    assert_eq!(nodes["texzi.paging.input"], editor);
    assert_eq!(current(&mut core), (0, "文one".into(), true, true));
    press(&mut core, &mut nodes, "cancel");
    assert_eq!(current(&mut core), (0, "文one".into(), true, true));
    press(&mut core, &mut nodes, "next");
    press(&mut core, &mut nodes, "stage");
    assert_eq!(current(&mut core), (1, "two".into(), false, true));
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbfone\r\ntwo\nthree");
    type_text(&mut core, &mut nodes, "B");
    press(&mut core, &mut nodes, "prev");
    press(&mut core, &mut nodes, "save-turn");
    assert_eq!(current(&mut core), (0, "文one".into(), true, true));
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbfone\r\nBtwo\nthree");
    inspect(&mut core, || {
        MOUNTED.with(|state| {
            let state = state.borrow();
            let settings = &state.as_ref().unwrap().0.settings;
            let original = settings.app_shortcuts();
            let (next, conflicts) = original.assign("texzi.file.save", vec!["ctrl+alt+j".into()]);
            assert!(conflicts.is_empty());
            assert!(settings.save_shortcuts(&original, &next));
        })
    });
    let mut keys = None;
    let mut hint = None;
    settle_layout(&mut core, |item| match item {
        MountItem::Keymap(map) => keys = Some(map),
        MountItem::ViewProps { id, props } if id == nodes["texzi.paging.save"] => {
            assert_eq!(
                props.accessibility.label.as_deref(),
                Some("Save current page")
            );
            hint = props.accessibility.hint;
        }
        _ => (),
    });
    assert_eq!(hint.as_deref(), Some("Ctrl+Alt+J"));
    let keymap = keys.expect("the page uses the updated window keymap");
    let stroke = |key| {
        keymap.find(
            nsh_core::keymap::Keystroke::parse_with(key, false).unwrap(),
            true,
            false,
        )
    };
    assert!(!stroke("ctrl+s").consumed());
    let save = stroke("ctrl+alt+j").fired().expect("rebound Save");
    assert!(core.component_event(
        nsh_core::ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(nsh_core::PayloadValue::Number(save as f64)),
    ));
    wait(&mut core, &mut nodes);
    assert_eq!(current(&mut core), (0, "文one".into(), false, false));
    assert_eq!(
        fs::read(&path).unwrap(),
        "\u{feff}文one\r\nBtwo\nthree".as_bytes()
    );
    MOUNTED.with(|state| state.take());
    drop(core);
    fs::remove_dir_all(dir).unwrap();
}
