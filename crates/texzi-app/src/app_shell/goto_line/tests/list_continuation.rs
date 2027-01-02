use super::*;
#[path = "heading_gutter.rs"]
mod heading_gutter;
#[path = "reading.rs"]
mod reading_tests;
#[path = "source_edits.rs"]
mod source_edits;
#[path = "templates.rs"]
mod template_tests;
use crate::{app_shell::session_recovery::EditorView, rich_projection::Projection};
use nsh_core::element::{RustCall, RustOp, ToJs};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

const VARIANTS: &str = concat!(
    "# 列表续行\n\n",
    "- 普通第一项 Alpha\n- 普通第二项 Beta\n\n",
    "1. 编号第一项 Alpha\n2. 编号第二项 Beta\n\n",
    "- 父项\n  - 嵌套项 Alpha\n  - 嵌套项 Beta\n\n",
    "- [ ] 任务第一项 Alpha\n- [x] 任务第二项 Beta\n\n",
    "列表之外的守卫段。\n"
);
const MAIN: &str = concat!(
    "# Q95 同测\n\n",
    "Alpha 中国 beta.\n\n",
    "- First 一\n- Second 二\n\n",
    "| Key | Value |\n| --- | --- |\n| A | 甲 |\n\n",
    "Tail END.\n"
);

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct FixtureFile(PathBuf);

impl FixtureFile {
    fn new(original: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "texzi-85-b-{}-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let file = root.canonicalize().unwrap().join("列表换行.md");
        fs::write(&file, original).unwrap();
        Self(file)
    }
}

impl Drop for FixtureFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}

thread_local! {
    static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static WORKBENCH: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
}

#[component]
fn ListWorkbench() -> impl IntoElement {
    let file = FILE.with(|file| file.take().unwrap());
    let shell = Shell::new();
    let doc = shell
        .open_canonical_with_view(file, Some(EditorView::for_pending(false, None)))
        .unwrap();
    WORKBENCH.with(|workbench| workbench.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

fn observe<T: 'static>(mounted: &mut Mounted, read: impl FnOnce() -> T + 'static) -> T {
    let completed = Rc::new(RefCell::new(None));
    let result = completed.clone();
    mounted
        .core
        .apply(nsh_core::Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                result.replace(Some(read()));
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }))
        .unwrap();
    completed.take().expect("editor observation completed")
}

fn wait_for(mounted: &mut Mounted, label: &str, mut ready: impl FnMut(&mut Mounted) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        mounted.pump();
        if ready(mounted) {
            return;
        }
        assert!(Instant::now() < deadline, "{label}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn mount(file: &Path, runtime: &tokio::runtime::Runtime) -> (Mounted, Rc<Shell>, Rc<Document>) {
    FILE.with(|path| path.replace(Some(file.to_owned())));
    let root = Root::new::<ListWorkbench>(|| ()).tokens(crate::origami::initial_tokens());
    let mounted = Mounted::mount(960.0, &root, Some(runtime.handle().clone()));
    let (shell, doc) = WORKBENCH.with(|workbench| workbench.take().unwrap());
    (mounted, shell, doc)
}

fn focus_input(mounted: &mut Mounted) {
    assert_eq!(mounted.inputs.len(), 1, "{:?}", mounted.inputs);
    let sink = *mounted.inputs.first().unwrap();
    mounted
        .core
        .set_states(sink, nsh_core::tailwind::state::FOCUSED);
    mounted.event(sink, EventKind::Focus, EventPayload::None);
}

fn switch_rich(mounted: &mut Mounted, doc: &Rc<Document>) {
    let source = doc.clone();
    observe(mounted, move || {
        assert_eq!(source.editing_focus.get(), Some(false));
        assert!(!source.displayed_rich());
    });
    mounted.key_in("ctrl+e", true);
    let target = doc.clone();
    observe(mounted, move || {
        assert!(
            target.pending_mode.get() == Some(true) || target.displayed_rich(),
            "the native key binding did not request rich mode: {}",
            target.gate.status.get()
        );
    });
    wait_for(mounted, "Ctrl+E commits the rich mode switch", |mounted| {
        let doc = doc.clone();
        observe(mounted, move || {
            doc.displayed_rich() && doc.pending_mode.get().is_none()
        })
    });
    focus_input(mounted);
}

fn jump(mounted: &mut Mounted, doc: &Rc<Document>, coordinate: &str, byte: usize) {
    focus_input(mounted);
    mounted.key_in("ctrl+g", true);
    mounted.input_event(EventKind::SubmitEditing, coordinate);
    assert!(mounted.node(INPUT).is_none());
    let selection = doc.source.snapshot().unwrap().selections;
    assert_eq!(selection.ranges, [(byte, byte)], "{coordinate}");
    focus_input(mounted);
    switch_rich(mounted, doc);
}

fn history(doc: &Document) -> (usize, usize) {
    doc.source
        .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap())
}

fn body_bytes(mounted: &mut Mounted, doc: &Rc<Document>) -> Vec<u8> {
    let doc = doc.clone();
    observe(mounted, move || {
        doc.source.current_body().unwrap().to_utf8()
    })
}

fn assert_caret(mounted: &mut Mounted, doc: &Rc<Document>, byte: usize, list: &[&str]) {
    let doc = doc.clone();
    let list = list.iter().map(|item| item.to_string()).collect::<Vec<_>>();
    observe(mounted, move || {
        let state = doc.gate.session().state();
        let snapshot = doc.source.snapshot().unwrap();
        let head = state.selection().head();
        assert!(state.selection().empty());
        // The view may show more blank lines around the caret than a fresh
        // import does, so its own mapping counts.
        let (rich, source) = doc
            .gate
            .with_visible_projection(snapshot.revision, |p| {
                assert_eq!(p.source, snapshot.rope.to_string());
                (p.rich_position(byte), p.source_position(head))
            })
            .unwrap();
        assert_eq!(rich, Some(head));
        assert_eq!(source, Some(byte));
        let caret = state.selection().resolved_head();
        let ancestors = (0..=caret.depth)
            .map(|depth| caret.node(depth).ty().name())
            .collect::<Vec<_>>();
        assert_eq!(ancestors, list);
    });
}

fn save(mounted: &mut Mounted, shell: &Rc<Shell>, doc: &Document, file: &Path, expected: &str) {
    let action = shell.clone();
    observe(mounted, move || action.run("texzi.file.save"));
    wait_for(
        mounted,
        "save did not write independently expected bytes",
        |_| {
            fs::read(file).is_ok_and(|actual| actual == expected.as_bytes())
                && !doc.source.is_dirty().unwrap()
        },
    );
    assert_eq!(fs::read(file).unwrap(), expected.as_bytes());
}

struct Case {
    seed: &'static str,
    coordinate: &'static str,
    before_caret: &'static str,
    ancestry: &'static [&'static str],
    enter: &'static str,
    shift_enter: &'static str,
}

#[test]
fn goto_line_rich_list_breaks_preserve_exact_lf_and_crlf_files() {
    assert_eq!(VARIANTS.len(), 247);
    assert_eq!(MAIN.len(), 113);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for case in [
        Case {
            seed: MAIN,
            coordinate: "5:5",
            before_caret: "- Fi",
            ancestry: &["doc", "bulletList", "listItem", "paragraph"],
            enter: "\n- ",
            shift_enter: "\n  ",
        },
        Case {
            seed: VARIANTS,
            coordinate: "6:12",
            before_caret: "1. 编号第一项 Al",
            ancestry: &["doc", "orderedList", "listItem", "paragraph"],
            enter: "\n2. ",
            shift_enter: "\n   ",
        },
        Case {
            seed: VARIANTS,
            coordinate: "10:11",
            before_caret: "  - 嵌套项 Al",
            ancestry: &[
                "doc",
                "bulletList",
                "listItem",
                "bulletList",
                "listItem",
                "paragraph",
            ],
            enter: "\n  - ",
            shift_enter: "\n    ",
        },
        Case {
            seed: VARIANTS,
            coordinate: "13:15",
            before_caret: "- [ ] 任务第一项 Al",
            ancestry: &["doc", "taskList", "taskItem", "paragraph"],
            enter: "\n- [ ] ",
            shift_enter: "\n  ",
        },
    ] {
        let byte = case.seed.find(case.before_caret).unwrap() + case.before_caret.len();
        for eol in ["\n", "\r\n"] {
            let original = case.seed.replace('\n', eol);
            for (key, insertion) in [("enter", case.enter), ("shift+enter", case.shift_enter)] {
                eprintln!(
                    "85-B {coordinate} {key} {eol:?}",
                    coordinate = case.coordinate
                );
                let mut changed = case.seed.to_owned();
                changed.insert_str(byte, insertion);
                let changed = changed.replace('\n', eol);
                let file = FixtureFile::new(&original);
                let (mut mounted, shell, doc) = mount(&file.0, &runtime);
                jump(&mut mounted, &doc, case.coordinate, byte);
                assert_caret(&mut mounted, &doc, byte, case.ancestry);
                assert_eq!(history(&doc), (0, 0));
                assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());

                mounted.key_in(key, true);
                assert_eq!(history(&doc), (1, 0));
                save(&mut mounted, &shell, &doc, &file.0, &changed);
                mounted.key_in("ctrl+z", true);
                assert_eq!(history(&doc), (0, 1));
                assert_caret(&mut mounted, &doc, byte, case.ancestry);
                save(&mut mounted, &shell, &doc, &file.0, &original);
                mounted.key_in("ctrl+y", true);
                assert_eq!(history(&doc), (1, 0));
                save(&mut mounted, &shell, &doc, &file.0, &changed);
                drop(mounted);

                let (mut reopened, _, doc) = mount(&file.0, &runtime);
                assert_eq!(history(&doc), (0, 0));
                assert_eq!(body_bytes(&mut reopened, &doc), changed.as_bytes());
                focus_input(&mut reopened);
                switch_rich(&mut reopened, &doc);
                let doc = doc.clone();
                observe(&mut reopened, move || {
                    assert!(
                        doc.gate.status.get().is_empty(),
                        "{}",
                        doc.gate.status.get()
                    );
                });
                assert_eq!(fs::read(&file.0).unwrap(), changed.as_bytes());
            }
        }
    }
}

#[test]
fn goto_line_in_raw_html_beside_mixed_lists_edits_its_source_alone() {
    let original = "- Alpha\n- [x] Beta\n\n<div>\nopaque &amp; content\n</div>\n\nOutside guard.\n";
    let byte = original.find("&amp;").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let file = FixtureFile::new(original);
    let (mut mounted, _, doc) = mount(&file.0, &runtime);
    jump(&mut mounted, &doc, "5:8", byte);
    assert_caret(&mut mounted, &doc, byte, &["doc", "codeBlock"]);
    mounted.key_in("enter", true);
    // #330: a raw block at the caret is its own source.
    let mut edited = original.to_owned();
    edited.insert(byte, '\n');
    let target = doc.clone();
    let status = observe(&mut mounted, move || target.gate.status.get());
    assert!(status.is_empty(), "{status}");
    assert_eq!(history(&doc), (1, 0));
    assert_eq!(body_bytes(&mut mounted, &doc), edited.as_bytes());
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
    mounted.key_in("ctrl+z", true);
    assert_eq!(history(&doc), (0, 1));
    assert_eq!(body_bytes(&mut mounted, &doc), original.as_bytes());
}

#[test]
fn nested_ordered_enter_retains_siblings_caret_and_display_modes() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let ancestry = &[
        "doc",
        "orderedList",
        "listItem",
        "orderedList",
        "listItem",
        "paragraph",
    ];
    let raw = "1. parent\n   1. Item\n      - child __keep__\n   7. later\n2. next\n\nTail &amp;\n";
    let start = raw.find("Item").unwrap();
    for (offset, replacement) in [
        (0, "\n   1. \n   2. Item"),
        (2, "   1. It\n   2. em"),
        (4, "   1. Item\n   2. "),
    ] {
        let edited = raw.replacen("   1. Item", replacement, 1);
        let at = edited.find("   2. ").unwrap() + 6;
        for (bom, eol) in [("", "\n"), ("\u{feff}", "\r\n")] {
            let disk = |s: &str| format!("{}{}", bom, s.replace('\n', eol));
            let file = FixtureFile::new(&disk(raw));
            eprintln!("265 {offset} {eol:?}");
            {
                let (mut view, shell, doc) = mount(&file.0, &runtime);
                jump(
                    &mut view,
                    &doc,
                    &format!("2:{}", 7 + offset),
                    start + offset,
                );
                assert_caret(&mut view, &doc, start + offset, ancestry);
                view.key_in("enter", true);
                assert_eq!(history(&doc), (1, 0));
                assert_eq!(
                    body_bytes(&mut view, &doc),
                    edited.replace('\n', eol).as_bytes()
                );
                if !bom.is_empty() {
                    let target = doc.clone();
                    observe(&mut view, move || {
                        assert_eq!(target.source.file_status().unwrap().0, "UTF-8 BOM")
                    });
                }
                assert_caret(&mut view, &doc, at, ancestry);
                for (mode, labels) in [
                    // #330: the item at the caret shows its own marker.
                    ("cycle", ["a.", "2.", "c."]),
                    ("path", ["1-1.", "2.", "1-3."]),
                    ("numeric", ["1.", "2.", "3."]),
                ] {
                    let config = shell.clone();
                    observe(&mut view, move || {
                        config.settings.apply(
                            crate::settings::ORDERED_STYLE,
                            None,
                            Some(serde_json::json!(mode)),
                        );
                    });
                    view.pump();
                    let drawn = view
                        .drawn_text
                        .iter()
                        .filter_map(|(id, t)| {
                            let frame = view.core.measure(*id)?.frame;
                            (frame.size.width > px(0.) && frame.size.height > px(0.))
                                .then_some(t.trim())
                        })
                        .collect::<Vec<_>>();
                    assert!(
                        labels.iter().all(|label| drawn.contains(label)),
                        "{mode}: {drawn:?}"
                    );
                    assert_eq!(history(&doc), (1, 0));
                }
                save(&mut view, &shell, &doc, &file.0, &disk(&edited));
                focus_input(&mut view);
                view.key_in("ctrl+z", true);
                assert_eq!(history(&doc), (0, 1));
                assert_caret(&mut view, &doc, start + offset, ancestry);
                save(&mut view, &shell, &doc, &file.0, &disk(raw));
                view.key_in("ctrl+y", true);
                assert_eq!(history(&doc), (1, 0));
                assert_caret(&mut view, &doc, at, ancestry);
                save(&mut view, &shell, &doc, &file.0, &disk(&edited));
                view.key_in("ctrl+e", true);
                assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(at, at)]);
                focus_input(&mut view);
                switch_rich(&mut view, &doc);
                assert_caret(&mut view, &doc, at, ancestry);
            }
            let (mut view, _, doc) = mount(&file.0, &runtime);
            assert_eq!(
                body_bytes(&mut view, &doc),
                edited.replace('\n', eol).as_bytes()
            );
            if !bom.is_empty() {
                let target = doc.clone();
                observe(&mut view, move || {
                    assert_eq!(target.source.file_status().unwrap().0, "UTF-8 BOM")
                });
            }
            jump(&mut view, &doc, if offset == 0 { "4:7" } else { "3:7" }, at);
            assert_caret(&mut view, &doc, at, ancestry);
            assert_eq!(history(&doc), (0, 0));
        }
    }
}
