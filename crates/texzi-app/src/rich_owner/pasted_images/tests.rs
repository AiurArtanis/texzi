use super::*;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::{
        state::TextSelection,
        view::{RichEditorFile, RichEditorPastedFiles, rich_editor},
    },
};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, PasteEvent, Size, ViewKind,
    element::{Environment, Root},
    geometry::px,
    platform::Os,
};
use std::{
    cell::RefCell,
    fs,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "Texzi 图片 试验-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn doc(&self) -> PathBuf {
        self.0.join("中 文.md")
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn png() -> Vec<u8> {
    // A one-pixel, fully encoded RGBA PNG.
    nsh_core::platform::clipboard::decode_data_uri("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgSGj4DwADJAHgh2eUVgAAAABJRU5ErkJggg==").unwrap().1
}
fn qa_png() -> Vec<u8> {
    nsh_core::platform::clipboard::decode_data_uri("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAGElEQVR42mNgaGj7TxEeNWDUgFEDhosBAOf4BR8Ue1sSAAAAAElFTkSuQmCC").unwrap().1
}
fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
fn blob(bytes: Vec<u8>) -> RichEditorFile {
    let mut f = RichEditorFile::default();
    f.name = "image.png".into();
    f.mime = "image/png".into();
    f.data = bytes;
    f
}
fn files(data: Vec<Vec<u8>>) -> RichEditorPastedFiles {
    let mut p = RichEditorPastedFiles::default();
    p.files = data.into_iter().map(blob).collect();
    p
}
fn uri(path: &Path) -> String {
    Url::from_file_path(path).unwrap().to_string()
}

#[test]
fn same_volume_uri_uses_existing_encoded_relative_path_and_never_downloads() {
    let root = Sandbox::new();
    let doc = root.doc();
    fs::write(&doc, b"doc").unwrap();
    let pic = root.0.join("猫 (x)#.png");
    fs::write(&pic, png()).unwrap();
    let mut p = RichEditorPastedFiles::default();
    p.uris.push(uri(&pic));
    let staged = Prepared::from_paste(&doc, &p).unwrap();
    assert!(staged.files.is_empty());
    let (url, alt) = &staged.links[0];
    assert!(!url.contains(' ') && !url.contains('(') && url.contains("%23"));
    assert_eq!(alt, "猫 (x)#");
    assert_eq!(
        Url::from_file_path(&doc)
            .unwrap()
            .join(url)
            .unwrap()
            .to_file_path()
            .unwrap(),
        pic
    );
    for bad in [
        "https://example.invalid/p.png",
        "file://example.invalid/share/p.png",
        "file:///Z:/no.exe",
    ] {
        p.uris = vec![bad.into()];
        assert!(Prepared::from_paste(&doc, &p).is_err());
    }
    assert!(relative_href(Path::new(r"C:\a\doc.md"), Path::new(r"D:\img.png")).is_none());
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
}

#[test]
#[ignore = "requires an explicitly assigned writable folder on a different local drive"]
fn explicitly_supplied_second_volume_stages_a_relative_copy() {
    let other_root = std::env::var_os("TEXZI_TEST_SECOND_VOLUME")
        .expect("supply an isolated writable second volume");
    let root = Sandbox::new();
    let doc = root.doc();
    let second = PathBuf::from(other_root).join(format!(
        "fixture-image-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&second).unwrap();
    let source = Sandbox(second);
    let picture = source.0.join("跨盘 图.png");
    fs::write(&picture, qa_png()).unwrap();
    assert!(
        relative_href(&doc, &picture).is_none(),
        "the supplied root must be on a separate volume"
    );
    let mut payload = RichEditorPastedFiles::default();
    payload.uris.push(uri(&picture));
    let mut prepared = Prepared::from_paste(&doc, &payload).unwrap();
    assert_eq!(prepared.files.len(), 1);
    let dest = Url::from_file_path(&doc)
        .unwrap()
        .join(&prepared.links[0].0)
        .unwrap()
        .to_file_path()
        .unwrap();
    assert!(dest.starts_with(root.0.join("中 文.assets")));
    prepared.commit();
    drop(prepared);
    assert_eq!(fs::read(&dest).unwrap(), fs::read(&picture).unwrap());
    println!(
        "quiet-bitmap cross_volume_href={} original_sha256={} copy_sha256={}",
        relative_href(&doc, &dest).unwrap(),
        sha(&fs::read(&picture).unwrap()),
        sha(&fs::read(&dest).unwrap())
    );
}

#[test]
fn no_clobber_and_failed_batch_discards_only_its_own_bytes() {
    let root = Sandbox::new();
    let doc = root.doc();
    let assets = root.0.join("中 文.assets");
    fs::create_dir(&assets).unwrap();
    let prior = assets.join("中 文-1.png");
    fs::write(&prior, b"prior").unwrap();
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&prior)
        .unwrap();
    let batch = Prepared::from_paste(&doc, &files(vec![png(), png()])).unwrap();
    assert_eq!(batch.files.len(), 2);
    assert_ne!(batch.links[0].0, batch.links[1].0);
    drop(batch);
    assert_eq!(fs::read_dir(&assets).unwrap().count(), 1);
    assert!(Prepared::from_paste(&doc, &files(vec![png(), vec![0; 67]])).is_err());
    assert_eq!(fs::read_dir(&assets).unwrap().count(), 1);
    drop(lock);
    assert_eq!(fs::read(&prior).unwrap(), b"prior");
    let other = root.0.join("other.md");
    let new = root.0.join("other.assets");
    assert!(Prepared::from_paste(&other, &files(vec![png(), vec![0; 12]])).is_err());
    assert!(!new.exists());
    fs::write(&new, b"occupied").unwrap();
    assert!(Prepared::from_paste(&other, &files(vec![png()])).is_err());
    assert_eq!(fs::read(&new).unwrap(), b"occupied");
}

type Call = Box<dyn FnOnce(&NativeView, &Rc<ModeGate>, Signal<Option<PathBuf>>)>;
thread_local! {
    static INPUT:RefCell<PathBuf>=RefCell::default();
    static ACTION:RefCell<Option<Call>>=RefCell::default();
}
#[component]
fn PasteWorkbench() -> impl IntoElement {
    let original = INPUT.with(|p| p.borrow().clone());
    let (source, original) = if original.as_os_str().is_empty() {
        (NativeView::fixture(""), None)
    } else {
        (NativeView::open_file(&original).unwrap(), Some(original))
    };
    let path = signal(original);
    let g = ModeGate::new(source.clone(), source.sibling().unwrap());
    g.to_rich();
    let paste = g.clone();
    view()
        .child(rich_editor().editor(g.session()).on_paste_files(
            move |data: &RichEditorPastedFiles| paste.paste_quiet_images(path, data),
        ))
        .child(
            view()
                .label("image fixture action")
                .on_press(move |_: &()| {
                    ACTION.with(|act| act.borrow_mut().take().unwrap()(&source, &g, path))
                }),
        )
}

#[test]
fn mounted_native_paste_files_writes_adjacent_images_reopens_and_undo_redoes_once() {
    mounted(Scenario::Selected);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scenario {
    Selected,
    Qa,
    Occupied,
    Blocked,
    Untitled,
    ExistingReference(Change),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    Current,
    ReportedExpired,
}

#[test]
fn mounted_same_volume_unchanged_publishes_both_references() {
    mounted(Scenario::ExistingReference(Change::Current))
}
#[test]
fn mounted_same_volume_expired_validation_cancels_every_reference() {
    mounted(Scenario::ExistingReference(Change::ReportedExpired))
}

#[test]
fn mounted_qa_shared_seed_keeps_original_link_and_image_bytes() {
    mounted(Scenario::Qa);
}
#[test]
fn mounted_qa_preexisting_and_blocked_directory_and_untitled_paths() {
    for kind in [Scenario::Occupied, Scenario::Blocked, Scenario::Untitled] {
        mounted(kind)
    }
}

fn mounted(kind: Scenario) {
    let root = Sandbox::new();
    let doc = root.doc();
    let assets = root.0.join("中 文.assets");
    let existing = assets.join("中 文-1.png");
    let input = root.0.join("qa-pixel.png");
    let raw = match kind {
        Scenario::Selected => "前 old 后\r\n\r\n邻 &amp; 文",
        Scenario::Qa => {
            "![QA-original](<./qa-pixel.png> \"keep spelling\")\n\nQA-before \n\nQA-tail\n"
        }
        Scenario::Untitled => "",
        Scenario::ExistingReference(_) => "QA-before tail\r\n\r\nQA-tail",
        _ => "QA-before \n\nQA-tail\n",
    };
    if kind == Scenario::Qa {
        fs::write(&input, png()).unwrap();
    }
    if kind == Scenario::Occupied {
        fs::create_dir(&assets).unwrap();
        fs::write(&existing, png()).unwrap();
    }
    if kind == Scenario::Blocked {
        fs::write(&assets, b"occupied directory path").unwrap();
    }
    if kind != Scenario::Untitled {
        fs::write(&doc, raw).unwrap();
    }
    INPUT.with(|p| {
        *p.borrow_mut() = if kind == Scenario::Untitled {
            PathBuf::new()
        } else {
            doc.clone()
        }
    });
    let rt = Rc::new(
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap(),
    );
    let _enter = rt.enter();
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.), px(600.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<PasteWorkbench>(|| ()));
    let (mut sink, mut action) = (None, None);
    for _ in 0..6 {
        core.run_component_tasks();
        if let Some(b) = core.commit() {
            for item in b.items {
                match item {
                    MountItem::Create {
                        id,
                        kind: ViewKind::Input,
                    } => sink = Some(id),
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some("image fixture action") =>
                    {
                        action = Some(id)
                    }
                    _ => (),
                }
            }
        }
    }
    let sink = sink.unwrap();
    let action = action.unwrap();
    macro_rules! in_owner {
        ($f:expr) => {{
            let result = Rc::new(RefCell::new(None));
            let slot = result.clone();
            ACTION.with(|cell| {
                *cell.borrow_mut() = Some(Box::new(move |s, g, p| {
                    *slot.borrow_mut() = Some(($f)(s, g, p))
                }))
            });
            assert!(core.component_event(action, EventKind::Press, &EventPayload::None));
            result.take().unwrap()
        }};
    }
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    let at = if kind == Scenario::Selected {
        "前 ".len()
    } else if kind == Scenario::Untitled {
        0
    } else {
        raw.find("QA-before ").unwrap() + "QA-before ".len()
    };
    let end = if kind == Scenario::Selected {
        "前 old".len()
    } else {
        at
    };
    let rev = in_owner!(move |s: &NativeView, g: &Rc<ModeGate>, _| {
        let rich = g.active.borrow().clone().unwrap();
        let p = rich.projection.borrow();
        let state = rich.session.state();
        let mut tr = state.tr();
        // A terminal source space in the shared seed is not a caret stop in
        // the visible paragraph. Place the actual caret at its visible end;
        // the disk assertions still require the original trailing space.
        let pos = |byte| {
            p.rich_position(byte).or_else(|| {
                matches!(kind, Scenario::Qa | Scenario::Occupied | Scenario::Blocked)
                    .then(|| byte.checked_sub(1).and_then(|b| p.rich_position(b)))
                    .flatten()
            })
        };
        tr.set_selection(TextSelection::create(
            state.doc(),
            pos(at).unwrap(),
            pos(end),
        ));
        drop(p);
        rich.session.dispatch(tr).unwrap();
        s.snapshot().unwrap().revision
    });
    let selection = |_: &NativeView, g: &Rc<ModeGate>, _| {
        let s = g.session().state();
        (s.selection().anchor(), s.selection().head())
    };
    let starting_selection = in_owner!(selection);
    if let Scenario::ExistingReference(change) = kind {
        let target = in_owner!(|_: &NativeView,
                                g: &Rc<ModeGate>,
                                path: Signal<Option<PathBuf>>| {
            Destination::capture(
                g.active.borrow().as_ref().unwrap(),
                path.get_untracked().unwrap(),
            )
            .unwrap()
        });
        let first = root.0.join("first.png");
        let second = root.0.join("图 二.png");
        fs::write(&first, qa_png()).unwrap();
        fs::write(&second, png()).unwrap();
        fs::create_dir(&assets).unwrap();
        fs::write(&existing, b"prior asset").unwrap();
        let mut event = RichEditorPastedFiles::default();
        event.uris = vec![uri(&first), uri(&second)];
        let ready = Prepared::from_paste(&doc, &event).unwrap();
        in_owner!(
            move |_: &NativeView, g: &Rc<ModeGate>, p: Signal<Option<PathBuf>>| {
                match change {
                    Change::Current => target.finish(g, p, Ok(ready)),
                    Change::ReportedExpired => target.finish_checked(g, p, Ok(ready), |prepared| {
                        assert_eq!(prepared.references.len(), 2);
                        Err::<Vec<File>, String>("图片来源已失效。".into())
                    }),
                }
            }
        );
        let path = doc.clone();
        let runtime = rt.clone();
        let (revision, history, status) = in_owner!(move |s: &NativeView, g: &Rc<ModeGate>, _| {
            let revision = s.snapshot().unwrap().revision;
            let history = s.can_history();
            runtime.block_on(s.save_file(path, true, false)).unwrap();
            (revision, history, g.status.get_untracked())
        });
        let after = fs::read_to_string(&doc).unwrap();
        eprintln!(
            "quiet-image-identity {change:?} revision={revision} history={history:?} doc={after:?} status={status:?}"
        );
        assert_eq!(fs::read(&first).unwrap(), qa_png());
        assert_eq!(fs::read(&existing).unwrap(), b"prior asset");
        assert_eq!(fs::read_dir(&assets).unwrap().count(), 1);
        assert_eq!(fs::read(&second).unwrap(), png());
        if change == Change::Current {
            let expected = "QA-before ![first](<first.png>)![图 二](<%E5%9B%BE%20%E4%BA%8C.png>)tail\r\n\r\nQA-tail";
            assert_eq!(after, expected);
            assert!(status.is_empty());
            assert_eq!(history, (true, false));
            let path = doc.clone();
            in_owner!(move |s: &NativeView, g: &Rc<ModeGate>, _| {
                g.shell_history(true).unwrap();
                rt.block_on(s.save_file(path, true, false)).unwrap();
            });
            assert_eq!(fs::read(&doc).unwrap(), raw.as_bytes());
            assert_eq!(fs::read(&second).unwrap(), png());
        } else {
            assert_eq!(after, raw);
            assert_eq!(revision, rev);
            assert_eq!(history, (false, false));
            assert_eq!(in_owner!(selection), starting_selection);
            assert!(!status.is_empty());
        }
        return;
    }
    if kind == Scenario::Selected {
        let late = in_owner!(
            |_: &NativeView, g: &Rc<ModeGate>, p: Signal<Option<PathBuf>>| Destination::capture(
                g.active.borrow().as_ref().unwrap(),
                p.get_untracked().unwrap()
            )
            .unwrap()
        );
        let staged = Prepared::from_paste(&doc, &files(vec![png()])).unwrap();
        assert_eq!(
            fs::read_dir(root.0.join("中 文.assets")).unwrap().count(),
            1
        );
        assert!(core.component_event(sink, EventKind::Blur, &EventPayload::None));
        in_owner!(
            move |_: &NativeView, g: &Rc<ModeGate>, p: Signal<Option<PathBuf>>| late.finish(
                g,
                p,
                Ok(staged)
            )
        );
        assert!(!root.0.join("中 文.assets").exists());
        assert_eq!(
            in_owner!(|s: &NativeView, _: &Rc<ModeGate>, _| s.snapshot().unwrap().revision),
            rev
        );
        assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    }
    let event = || {
        let mut p = PasteEvent::new("co-advertised text");
        p.html = "<p>co-advertised text</p>".into();
        p.files = if kind == Scenario::Selected {
            vec![
                nsh_core::PastedFile::image(png()),
                nsh_core::PastedFile::image(png()),
            ]
        } else {
            vec![nsh_core::PastedFile::image(qa_png())]
        };
        EventPayload::Paste(Box::new(p))
    };
    if kind == Scenario::Untitled {
        assert!(core.component_event(sink, EventKind::Paste, &event()));
        assert!(
            in_owner!(|_: &NativeView, g: &Rc<ModeGate>, _| g.status.get_untracked())
                .contains("先保存")
        );
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
        assert_eq!(
            in_owner!(|s: &NativeView, _: &Rc<ModeGate>, _| (
                s.has_disk_baseline(),
                s.snapshot().unwrap().revision
            )),
            (false, rev)
        );
        assert_eq!(in_owner!(selection), starting_selection);
        assert_eq!(
            in_owner!(|s: &NativeView, _: &Rc<ModeGate>, _| s.can_history()),
            (false, false)
        );
        eprintln!("quiet-bitmap scenario={kind:?} files=0 unchanged_revision={rev}");
        return;
    }
    let rounds = if kind == Scenario::Occupied { 2 } else { 1 };
    let mut current_rev = rev;
    for _ in 0..rounds {
        assert!(core.component_event(sink, EventKind::Paste, &event()));
        let limit = Instant::now() + Duration::from_secs(8);
        loop {
            core.run_component_tasks();
            let _ = core.commit();
            let (now, error) = in_owner!(|s: &NativeView, g: &Rc<ModeGate>, _| (
                s.snapshot().unwrap().revision,
                g.status.get_untracked()
            ));
            if kind == Scenario::Blocked && !error.is_empty() {
                assert_eq!(now, rev);
                assert_eq!(in_owner!(selection), starting_selection);
                assert_eq!(
                    in_owner!(|s: &NativeView, _: &Rc<ModeGate>, _| s.can_history()),
                    (false, false)
                );
                assert_eq!(fs::read(&assets).unwrap(), b"occupied directory path");
                assert_eq!(fs::read(&doc).unwrap(), raw.as_bytes());
                eprintln!(
                    "quiet-bitmap scenario={kind:?} unchanged_markdown={} preserved_blocker={}",
                    sha(raw.as_bytes()),
                    sha(&fs::read(&assets).unwrap())
                );
                return;
            }
            if now > current_rev {
                current_rev = now;
                break;
            }
            assert!(Instant::now() < limit, "paste did not commit: {error}");
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    let save =
        |s: &NativeView, g: &Rc<ModeGate>, op: i8, rt: &tokio::runtime::Runtime, path: PathBuf| {
            if op != 0 {
                g.shell_history(op < 0).unwrap();
            }
            rt.block_on(s.save_file(path.clone(), true, false)).unwrap();
            let opened = NativeView::open_file(&path).unwrap();
            let expected = g.session().state();
            let parsed = crate::rich_projection::Projection::parse(
                expected.schema(),
                opened.snapshot().unwrap().rope.to_string(),
            )
            .unwrap();
            assert_eq!(expected.doc(), &parsed.doc);
            fs::read(&path).unwrap()
        };
    let states: &[(i8, usize)] = match kind {
        Scenario::Occupied => &[(0, 2), (-1, 1), (-1, 0), (1, 1), (1, 2)],
        Scenario::Selected => &[(0, 2), (-1, 0), (1, 2)],
        _ => &[(0, 1), (-1, 0), (1, 1)],
    };
    for &(op, visible) in states {
        let r = rt.clone();
        let path = doc.clone();
        let bytes = in_owner!(move |s: &NativeView, g: &Rc<ModeGate>, _| save(s, g, op, &r, path));
        eprintln!(
            "quiet-bitmap scenario={kind:?} history={op} links={visible} markdown_sha256={}",
            sha(&bytes)
        );
        let expected = if visible == 0 {
            raw.to_owned()
        } else {
            let (prefix, suffix) = if kind == Scenario::Selected {
                ("前 ", " 后\r\n\r\n邻 &amp; 文")
            } else {
                let end = raw.find("\n\nQA-tail").unwrap();
                raw.split_at(end)
            };
            let mut expected = prefix.to_owned();
            for i in 0..visible {
                let n = 1 + i + usize::from(kind == Scenario::Occupied);
                let href = format!("%E4%B8%AD%20%E6%96%87.assets/%E4%B8%AD%20%E6%96%87-{n}.png");
                expected.push_str(&format!("![](<{href}>)"));
            }
            expected.push_str(suffix);
            expected
        };
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), expected);
        let count = match kind {
            Scenario::Selected => 2,
            Scenario::Occupied => 3,
            _ => 1,
        };
        assert_eq!(fs::read_dir(&assets).unwrap().count(), count);
        for item in fs::read_dir(&assets).unwrap() {
            let path = item.unwrap().path();
            let observed = fs::read(&path).unwrap();
            assert_eq!(
                observed,
                if kind == Scenario::Selected || (kind == Scenario::Occupied && path == existing) {
                    png()
                } else {
                    qa_png()
                }
            );
            eprintln!(
                "quiet-bitmap scenario={kind:?} history={op} artifact={:?} sha256={}",
                path.file_name().unwrap(),
                sha(&observed)
            );
        }
        if kind == Scenario::Qa {
            let original = fs::read(&input).unwrap();
            assert_eq!(original, png());
            eprintln!(
                "quiet-bitmap scenario={kind:?} history={op} original_image_sha256={}",
                sha(&original)
            );
        }
    }
}
