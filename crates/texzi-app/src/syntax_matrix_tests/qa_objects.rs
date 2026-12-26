//! Alternate routes for catalog ranges that cannot be ordinary rich text selections.
//! Exercise production editors and disk history without fetching image targets.
use super::*;
use crate::{
    rich_controls::ResourceControls, rich_owner::test_equation_action,
    rich_projection::ResourceKind,
};
use serde_json::json;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const CATALOG: &str =
    include_str!("../../../../experiments/markdown-core/qa-regression/catalog.json");

fn image(gate: &Rc<ModeGate>, source: &Rc<NativeView>, raw: &str) {
    let session = gate.session();
    let state = session.state();
    let projection = Projection::parse(state.schema(), raw.to_owned()).unwrap();
    let pos = projection.rich_position(raw.find("![").unwrap()).unwrap();
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(state.doc(), pos, None));
    session.dispatch(tr).unwrap();
    let c = ResourceControls::new(gate.clone(), source.clone());
    let url = if raw.contains("./qa-pixel.png") {
        "./qa-pixel.png"
    } else {
        "https://example.invalid/qa.png"
    };
    let before = audit(source);
    for cancel in [true, false] {
        c.begin(ResourceKind::Image).unwrap();
        assert!(c.open.get());
        assert_eq!(c.alt.get(), "altext");
        assert_eq!(c.url.get(), url);
        assert_eq!(
            c.title.get(),
            if url.starts_with('.') { "QA title" } else { "" }
        );
        if cancel {
            c.alt.set("discard me".into());
            c.cancel();
            assert_eq!(before, audit(source));
        } else {
            c.alt.set("alz".into());
            c.apply().unwrap();
        }
        assert!(!c.open.get());
    }
}

fn equation(id: &str, gate: &ModeGate, source: &NativeView) {
    let (latex, new, block) = match id {
        "MD14-inline" => ("x+y", "x+z", false),
        "MD14-block" => ("QA + xy", "QA + xz", true),
        "MD14-display-single" => ("x", "z", true),
        "MD14-formula-neighbor" => ("x", "z", false),
        _ => unreachable!(),
    };
    let click = json!({"click":0,"latex":latex,"block":block});
    let before = audit(source);
    test_equation_action(gate, &click);
    // The field commits live. Dismiss before typing must not create history.
    test_equation_action(gate, &json!({"dismiss":true}));
    assert_eq!(before, audit(source));
    test_equation_action(gate, &click);
    test_equation_action(gate, &json!({"set":new}));
    test_equation_action(gate, &json!({"close":true}));
}

fn fixture_dir() -> std::io::Result<std::path::PathBuf> {
    static NEXT_ROUTE: AtomicU64 = AtomicU64::new(0);
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    reserve_dir(&std::env::temp_dir(), tick, &NEXT_ROUTE)
}

fn reserve_dir(
    root: &std::path::Path,
    tick: u128,
    next: &AtomicU64,
) -> std::io::Result<std::path::PathBuf> {
    // Parallel routes can observe the same Windows clock tick. Never adopt a stale directory.
    for attempt in 0..16 {
        let seq = next.fetch_add(1, Ordering::Relaxed);
        let dir = root.join(format!(
            "texzi-qa-object-{}-{tick}-{seq}",
            std::process::id()
        ));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && attempt < 15 => continue,
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}

#[test]
fn concurrent_routes_skip_a_preexisting_directory_at_the_same_tick() {
    let root = fixture_dir().unwrap();
    let seq = AtomicU64::new(0);
    let old = reserve_dir(&root, 42, &AtomicU64::new(0)).unwrap();
    let marker = old.join("preserve");
    fs::write(&marker, b"existing").unwrap();
    let start = std::sync::Barrier::new(4);
    let paths = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    reserve_dir(&root, 42, &seq).unwrap()
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<std::collections::HashSet<_>>()
    });
    assert_eq!(paths.len(), 4);
    assert!(!paths.contains(&old));
    assert_eq!(fs::read(&marker).unwrap(), b"existing");
    for dir in paths {
        fs::remove_dir(dir).unwrap();
    }
    fs::remove_file(marker).unwrap();
    fs::remove_dir(old).unwrap();
    fs::remove_dir(root).unwrap();
}

fn exercise(id: &str, eol: &str, route: &str) {
    let catalog: Value = serde_json::from_str(CATALOG).unwrap();
    let rows: Vec<_> = catalog["syntax"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["id"] == id)
        .collect();
    assert_eq!(rows.len(), 1);
    let (left, rest) = text(rows[0], "seed").split_once("¦⟦").unwrap();
    let (selected, right) = rest.split_once('⟧').unwrap();
    let raw = format!("{left}{selected}{right}");
    let literal = format!("{left}z{right}");
    let (a, b) = (left.len(), left.len() + selected.len());
    assert!(a < b);
    let (anchor, head) = if route == "reverse" { (b, a) } else { (a, b) };
    let original = raw.replace('\n', eol);
    let dir = fixture_dir().unwrap();
    let file = dir.join("fixture.md");
    fs::write(&file, &original).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _enter = rt.enter();
    runtime(|| {
        let source = NativeView::open_file(&file).unwrap();
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let initial = gate.session().state().doc().to_json();
        let before = audit(&source);
        assert_eq!(before.bytes, original.as_bytes());
        assert_eq!(before.history, (0, 0));
        assert!(!before.dirty);
        match route {
            "image" => image(&gate, &source, &raw),
            "equation" => {
                equation(id, &gate, &source);
            }
            "forward" | "reverse" => {
                gate.to_source();
                gate.source_mounted();
                assert!(!gate.rich_mode.get());
                let s = source.snapshot().unwrap();
                assert_eq!(s.rope.to_string(), raw);
                let s = source
                    .select(
                        s.revision,
                        s.view_epoch,
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(anchor, head)],
                        },
                    )
                    .unwrap();
                assert_eq!(s.selections.ranges, vec![(anchor, head)]);
                assert_eq!(audit(&source), before);
                source
                    .edit(
                        s.revision,
                        s.view_epoch,
                        vec![(a..b, "z".into())],
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(a + 1, a + 1)],
                        },
                        ExternalEditKind::Other,
                    )
                    .unwrap();
            }
            _ => unreachable!(),
        }
        // All routes must retain every byte outside the marked source range.
        let expected = literal.replace('\n', eol);
        let mut previous = &original;
        let mut after = None;
        for (phase, body, history) in [
            ("save", &expected, (1, 0)),
            ("undo", &original, (0, 1)),
            ("redo", &expected, (1, 0)),
        ] {
            if phase != "save" {
                gate.shell_history(phase == "undo").unwrap();
            }
            let actual = audit(&source);
            assert_eq!(
                actual.bytes,
                body.as_bytes(),
                "{phase}: {}",
                String::from_utf8_lossy(&actual.bytes)
            );
            assert_eq!(actual.history, history);
            assert!(actual.dirty);
            assert_eq!(fs::read(&file).unwrap(), previous.as_bytes());
            let selection = gate.selection_view().snapshot().unwrap().selections.ranges;
            if !gate.rich_mode.get() {
                assert_eq!(
                    selection,
                    vec![if phase == "undo" {
                        (anchor, head)
                    } else {
                        (a + 1, a + 1)
                    }]
                );
            }
            rt.block_on(source.save_file(file.clone(), true, false))
                .unwrap();
            let disk = fs::read_to_string(&file).unwrap();
            assert_eq!(&disk, body);
            assert!(!audit(&source).dirty);
            let cold = NativeView::open_file(&file).unwrap();
            assert_eq!(bytes(&cold), disk.as_bytes());
            assert_eq!(audit(&cold).history, (0, 0));
            let reopened = ModeGate::new(cold.clone(), cold.sibling().unwrap());
            reopened.to_rich();
            assert!(reopened.rich_mode.get(), "{}", reopened.status.get());
            let model = reopened.session().state().doc().to_json();
            match phase {
                "save" => {
                    assert_ne!(model, initial);
                    after = Some(model.clone());
                }
                "undo" => assert_eq!(model, initial),
                _ => assert_eq!(Some(&model), after.as_ref()),
            }
            eprintln!(
                "QA_OBJECT {}",
                json!({"id":id,"route":route,"eol":eol,"phase":phase,
                "source":original,"selection":selection,"history":history,"range":[a,b],"disk":disk,
                "reopened":model,"literal":literal.replace('\n',eol),"revision":actual.revision})
            );
            previous = body;
        }
    });
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}

// One failure must not hide the other ending, direction or object action.
macro_rules! fixture {
    ($name:ident,$id:literal $(,$object:literal)?)=>{
        #[test]
        fn $name() {
            let mut routes=Vec::new();
            for eol in ["\n","\r\n"] {
                for route in ["forward","reverse" $(,$object)?] {
                    routes.push(json!({"id":format!("{} {route} {eol:?}",$id),"route":route,"eol":eol}));
                }
            }
            check_all(routes.iter(),|r|{
                eprintln!("QA_ROUTE {}",r["id"]);
                exercise($id,text(r,"eol"),text(r,"route"));
            });
        }
    }
}
fixture!(rule, "MD07-rule");
fixture!(relative_image, "MD11-image", "image");
fixture!(remote_image, "MD12-image", "image");
fixture!(inline_math, "MD14-inline", "equation");
fixture!(block_math, "MD14-block", "equation");
fixture!(display_math, "MD14-display-single", "equation");
fixture!(adjacent_math, "MD14-formula-neighbor", "equation");
fixture!(metadata, "MD16-meta");
