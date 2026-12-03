use super::*;
use std::{cell::Cell, fs, path::PathBuf, time::SystemTime};

thread_local! {
    static SAVE_NODE: Cell<Option<u32>> = const { Cell::new(None) };
    static SAVE_ACTION: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::default();
}

#[component]
fn EdgeWorkbench() -> impl IntoElement {
    let target = element_ref();
    view()
        .size_full()
        .element_ref(&target)
        .on_layout(move |_: &Bounds<Points>| SAVE_NODE.set(target.node()))
        .on_press(|_: &()| {
            if let Some(action) = SAVE_ACTION.with(|slot| slot.take()) {
                action();
            }
        })
        .child(NavigationWorkbench::element(()))
}

struct Saved(PathBuf);
impl Drop for Saved {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn repeated_shift_end_on_a_cjk_wrap_retains_its_visual_row() {
    let text = "中甲乙界丁文段落本可折行𠮷中甲乙界丁文段落本可折行𠮷".repeat(7);
    TEXT.with(|slot| *slot.borrow_mut() = text.clone());
    let runtime = Rc::new(
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap(),
    );
    let _enter = runtime.enter();
    let mut core = Core::new(DWriteTextEngine::default(), Size::new(px(210.), px(650.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<EdgeWorkbench>(|| ()));
    let mut surface = Surface::default();
    surface.settle(&mut core);
    let sink = surface.sink.unwrap();
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    surface.settle(&mut core);
    let (source, gate) = DOCUMENT.with(|slot| slot.take().unwrap());
    let session = gate.session();
    let rows = row_geometry(&session, &text);
    assert!(rows.len() > 4 && surface.text_layouts > 0);
    let row = &rows[1];
    let index = row.len() / 2;
    let mid = row[index].0;
    let home = row[0].0;
    let end = rows[2][0].0;

    surface.place(&mut core, mid, mid);
    for key in ["shift+end", "shift+end", "shift+home", "shift+home"] {
        surface.key(&mut core, key);
        let expected = if key == "shift+end" { end } else { home };
        assert_eq!(
            selection(&session),
            (mid, expected),
            "{key} targets original row"
        );
    }
    surface.place(&mut core, mid, mid);
    surface.key(&mut core, "left");
    assert_eq!(selection(&session).1, row[index - 1].0);
    surface.key(&mut core, "right");
    assert_eq!(selection(&session), (mid, mid));
    surface.key(&mut core, "ctrl+shift+home");
    assert_eq!(selection(&session), (mid, 1));
    surface.key(&mut core, "ctrl+shift+end");
    assert_eq!(selection(&session), (mid, 1 + text.encode_utf16().count()));
    assert_eq!(
        source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
        (0, 0)
    );

    surface.place(&mut core, mid, mid);
    for _ in 0..2 {
        surface.key(&mut core, "shift+end");
    }
    assert!(core.component_event(
        sink,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "Q".into(),
            count: 1
        }
    ));
    surface.settle(&mut core);
    let code_units: Vec<_> = text.encode_utf16().collect();
    let expected = format!(
        "{}Q{}",
        String::from_utf16(&code_units[..mid - 1]).unwrap(),
        String::from_utf16(&code_units[end - 1..]).unwrap()
    );
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let file =
        Saved(std::env::temp_dir().join(format!("texzi-wrap-{}-{stamp}.md", std::process::id())));
    let checked = Rc::new(Cell::new(false));
    let finished = checked.clone();
    let rt = runtime.clone();
    SAVE_ACTION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            let save = |replace| {
                rt.block_on(source.save_file(file.0.clone(), replace, false))
                    .unwrap();
                fs::read(&file.0).unwrap()
            };
            assert_eq!(save(false), expected.as_bytes());
            gate.shell_history(true).unwrap();
            assert_eq!(save(true), text.as_bytes());
            gate.shell_history(false).unwrap();
            assert_eq!(save(true), expected.as_bytes());
            finished.set(true);
        }))
    });
    assert!(core.component_event(
        SAVE_NODE.get().unwrap(),
        EventKind::Press,
        &EventPayload::None
    ));
    assert!(
        checked.get(),
        "the mounted owner saved, undid and redid the exact range"
    );
}
