//! #160 uses independent files and Core roots. Each route starts with a real dirty checkpoint.
use super::*;
use crate::app_shell::session_recovery::{
    checkpoint, checkpoint_idle_fixture, claim_update_fixture, finish, resume_window_fixture,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    Discard,
    Retain,
    Save,
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    DeleteMiddle,
    Heading,
}

const LIST: &str = "\u{feff}- A\r\n- B\r\n- C\r\n- D\r\n- E\r\n\r\nTail __keep__\r\n";
const SHORT: &str = "\u{feff}- A\r\n- D\r\n- E\r\n\r\nTail __keep__\r\n";
const H2: &str = "\u{feff}## 示例标题\r\n\r\n- Next\r\n- More\r\n";
const BULLET: &str = "\u{feff}## 示例标题\r\n\r\n\r\n\r\n- \r\n\r\n- Next\r\n- More\r\n";

#[component]
fn RetainedWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let record = FILE.with(|slot| slot.take().unwrap());
    resume_window_fixture(&shell, &record);
    let doc = shell.current().expect("restored edited document");
    WORKBENCH.with(|slot| slot.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

fn edit_in_rich(m: &mut Mounted, doc: &Rc<Document>, edit: Edit) {
    match edit {
        Edit::DeleteMiddle => {
            focus_input(m);
            let view = doc.clone();
            observe(m, move || {
                let snap = view.source.snapshot().unwrap();
                view.source
                    .select(
                        snap.revision,
                        snap.view_epoch,
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(6, 11)],
                        },
                    )
                    .unwrap();
            });
            switch_rich(m, doc);
            let view = doc.clone();
            observe(m, move || {
                let state = view.gate.session().state();
                let selection = state.selection();
                let p = Projection::parse(state.schema(), view.source.text().unwrap()).unwrap();
                assert_eq!(p.source_position(selection.from()), Some(6));
                assert_eq!(p.source_position(selection.to()), Some(11));
            });
            m.key_in("delete", true);
            assert_eq!(history(doc), (1, 0));
        }
        Edit::Heading => {
            jump(m, doc, "1:8", "## 示例标题".len());
            m.key_in("enter", true);
            m.key_in("enter", true);
            for value in ["-", "- "] {
                m.event(
                    *m.inputs.first().unwrap(),
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: value.into(),
                        count: 1,
                    },
                );
            }
        }
    }
}

fn verify(m: &mut Mounted, doc: &Rc<Document>, path: &Path, expected: &str, dirty: bool) -> u64 {
    let body = expected.strip_prefix('\u{feff}').unwrap();
    let snap = doc.source.snapshot().unwrap();
    assert_eq!(snap.rope.to_string(), body.replace("\r\n", "\n"));
    assert_eq!(body_bytes(m, doc), body.as_bytes());
    assert_eq!(doc.source.is_dirty().unwrap(), dirty);
    let view = doc.clone();
    let path = path.to_owned();
    let active = observe(m, move || {
        assert!(view.displayed_rich());
        assert_eq!(view.path.get(), Some(path));
        assert_eq!(view.source.file_status().unwrap().0, "UTF-8 BOM");
        assert_eq!(view.source.dirty_revision(), dirty.then_some(snap.revision));
        view.gate
            .selection_view()
            .snapshot()
            .unwrap()
            .selections
            .ranges
    });
    let lines: &[u32] = match expected {
        LIST => &[1, 2, 3, 4, 5, 7],
        SHORT => &[1, 2, 3, 5],
        H2 => &[1, 3, 4],
        BULLET => &[1, 3, 5, 7, 8],
        _ => unreachable!(),
    };
    let marks = lines
        .iter()
        .enumerate()
        .map(|(i, &n)| (i as u32 + 1, n))
        .collect::<Vec<_>>();
    assert_painted_marks(m, &marks);
    eprintln!(
        "160-state revision={} dirty={dirty} history={:?} source={lines:?} rich={active:?} source_view={:?} body={body:?}",
        snap.revision,
        history(doc),
        snap.selections.ranges
    );
    snap.revision
}

fn settle(m: &mut Mounted, shell: &Rc<Shell>) {
    wait_for(m, "checkpoint or close did not settle", |m| {
        let shell = shell.clone();
        observe(m, move || {
            !shell.modal.get() && !shell.saving_explicitly.get() && checkpoint_idle_fixture(&shell)
        })
    });
}

fn close(m: &mut Mounted, shell: &Rc<Shell>, doc: &Document, route: Route) {
    let s = shell.clone();
    observe(m, move || s.run("texzi.tab.close"));
    if route != Route::Save {
        wait_for(m, "missing unsaved tab dialog", |m| !m.dialogs.is_empty());
        let (id, title, buttons) = m.dialogs.pop().unwrap();
        assert_eq!(title, "关闭前保留未保存内容");
        let choice = if route == Route::Discard {
            "放弃并关闭"
        } else {
            "保留草稿并关闭"
        };
        let button = buttons.iter().position(|label| label == choice).unwrap();
        eprintln!("160-dialog id={id} selected={choice} options={buttons:?}");
        m.event(
            ROOT_ID,
            EventKind::Dialog,
            EventPayload::Map(vec![
                ("id", PayloadValue::Number(id as f64)),
                ("index", PayloadValue::Number(button as f64)),
            ]),
        );
    }
    settle(m, shell);
    assert!(m.dialogs.is_empty());
    let s = shell.clone();
    let id = doc.id;
    observe(m, move || {
        assert!(s.docs.with(|tabs| tabs.iter().all(|tab| tab.id != id)));
        finish(&s, false).unwrap();
    });
}

fn run(edit: Edit, route: Route) {
    eprintln!("160-route {edit:?} {route:?}");
    let (original, edited) = match edit {
        Edit::DeleteMiddle => (LIST, SHORT),
        Edit::Heading => (H2, BULLET),
    };
    let file = FixtureFile::new(original);
    let path = file.0.as_path();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let receipts = std::env::var_os("TEXZI_OUTLINE_RECEIPTS").map(|root| {
        let dst = PathBuf::from(root).join(format!("draft160-{edit:?}-{route:?}"));
        fs::create_dir(&dst).unwrap();
        dst
    });
    let preserve = |src: &Path, name: &str| {
        if let Some(dst) = &receipts {
            fs::copy(src, dst.join(name)).unwrap();
        }
    };
    let target_disk = if route == Route::Save {
        edited
    } else {
        original
    };
    let record;
    // The inactive source pane keeps its own selection. Check the displayed rich
    // caret and its persisted UTF-8 offset independently of that pane.
    let expected_caret = match edit {
        Edit::DeleteMiddle => "- A\n- ".len(),
        Edit::Heading => "## 示例标题\n\n\n\n- ".len(),
    };
    {
        let (mut m, shell, doc) = mount(path, &runtime);
        let dir = path.parent().unwrap().to_owned();
        let s = shell.clone();
        record = observe(&mut m, move || claim_update_fixture(&s, &dir).unwrap());
        assert_eq!(doc.source.snapshot().unwrap().revision, 0);
        assert!(!doc.source.is_dirty().unwrap());
        edit_in_rich(&mut m, &doc, edit);
        let rev = verify(&mut m, &doc, path, edited, true);
        assert!(rev > 0);
        assert_caret(
            &mut m,
            &doc,
            expected_caret,
            &["doc", "bulletList", "listItem", "paragraph"],
        );
        let s = shell.clone();
        observe(&mut m, move || checkpoint(&s, true));
        settle(&mut m, &shell);
        assert_eq!(fs::read(path).unwrap(), original.as_bytes());
        preserve(path, "before.md");
        let checkpoint = || -> serde_json::Value {
            serde_json::from_slice(&fs::read(&record).unwrap()).unwrap()
        };
        let expected_text = edited.strip_prefix('\u{feff}').unwrap();
        let entry = checkpoint();
        let tabs = entry["tabs"].as_array().unwrap();
        let saved = tabs.iter().find(|tab| tab["id"] == doc.id).unwrap();
        assert_eq!(saved["draft"]["text"], expected_text);
        assert_eq!(saved["draft"]["bom"], true);
        assert_eq!(
            saved["view"]["selection"],
            serde_json::json!([[[expected_caret, expected_caret]], 0])
        );
        preserve(&record, "dirty.json");
        if route == Route::Save {
            save(&mut m, &shell, &doc, path, edited);
            settle(&mut m, &shell);
            assert_eq!(verify(&mut m, &doc, path, edited, false), rev);
        }
        close(&mut m, &shell, &doc, route);
        let closed = checkpoint();
        let tabs = closed["tabs"].as_array().unwrap();
        if route == Route::Retain {
            let retained = tabs.iter().find(|tab| tab["id"] == doc.id).unwrap();
            assert_eq!(retained["draft"], saved["draft"]);
        } else {
            assert!(
                tabs.iter()
                    .all(|tab| tab["id"] != doc.id && tab["draft"].is_null())
            );
        }
        assert_eq!(fs::read(path).unwrap(), target_disk.as_bytes());
        preserve(path, "closed.md");
        preserve(&record, "closed.json");
    }
    {
        let (mut m, _shell, doc) = if route == Route::Retain {
            FILE.with(|slot| slot.replace(Some(record.clone())));
            let root =
                Root::new::<RetainedWorkbench>(|| ()).tokens(crate::origami::initial_tokens());
            let m = Mounted::mount(960.0, &root, Some(runtime.handle().clone()));
            let (s, d) = WORKBENCH.with(|slot| slot.take().unwrap());
            assert!(d.source.is_recovered_draft());
            assert_eq!(
                d.source.snapshot().unwrap().selections.ranges,
                [(expected_caret, expected_caret)]
            );
            (m, s, d)
        } else {
            let (mut m, s, d) = mount(path, &runtime);
            assert!(!d.source.is_recovered_draft());
            focus_input(&mut m);
            switch_rich(&mut m, &d);
            (m, s, d)
        };
        let expected = if route == Route::Discard {
            original
        } else {
            edited
        };
        assert_eq!(
            verify(&mut m, &doc, path, expected, route == Route::Retain),
            0
        );
        if route == Route::Retain {
            assert_caret(
                &mut m,
                &doc,
                expected_caret,
                &["doc", "bulletList", "listItem", "paragraph"],
            );
        }
        assert_eq!(history(&doc), (0, 0));
        assert_eq!(fs::read(path).unwrap(), target_disk.as_bytes());
        preserve(path, "reopened.md");
    }
    fs::remove_file(record.with_extension("lock")).unwrap();
    fs::remove_file(record).unwrap();
}

#[test]
fn middle_delete_close_choices_and_durable_reopen() {
    for route in [Route::Discard, Route::Retain, Route::Save] {
        run(Edit::DeleteMiddle, route);
    }
}

#[test]
fn h2_bullet_close_choices_and_durable_reopen() {
    for route in [Route::Discard, Route::Retain, Route::Save] {
        run(Edit::Heading, route);
    }
}
