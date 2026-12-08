use super::{Harness, rich_origin::checked};
use crate::{app_shell::Document, editor_owner::NativeView, rich_links::OPEN_COMMAND};
use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorApi};
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

const COMMAND: &str = "打开当前链接";
const UNAVAILABLE: &str = "打开当前链接 · 请将光标放在链接内";
const URL: &str = "https://example.com/texzi-wiki?origin=spotlight&n=2#原文";
const TARGET: &str = "本地文件.md";
const DESTINATION: &str = "# Wiki 本地目标\n\n邻档保持原样。\n";
const DECOY: &str = "# 同名反例\n\n[[别的目标|其它链接]]\n";

struct Workspace {
    root: PathBuf,
    origin: PathBuf,
    target: PathBuf,
    decoy: PathBuf,
    source: String,
}

impl Workspace {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "texzi-spotlight-wiki-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fs::create_dir(root.join("富文")).unwrap();
        fs::create_dir(root.join("别处")).unwrap();
        let origin = root.join("富文/命令入口对照.md");
        let target = root.join("富文").join(TARGET);
        let decoy = root.join("别处").join(TARGET);
        let source = format!(
            "\u{feff}# 命令入口\r\n\r\n普通正文与 [外链]({URL})、[[本地文件|Wiki 别名]] 和 [[未找到|失效链接]]。\n"
        );
        fs::write(&origin, &source).unwrap();
        fs::write(&target, DESTINATION).unwrap();
        fs::write(&decoy, DECOY).unwrap();
        Self {
            root,
            origin,
            target,
            decoy,
            source,
        }
    }

    fn mount(&self, second: bool, existing: bool) -> Harness {
        let mut harness = Harness::new();
        assert!(harness.press("escape").consumed());
        let (origin, target, decoy) =
            (self.origin.clone(), self.target.clone(), self.decoy.clone());
        checked(&mut harness, move |shell| {
            let decoy = shell.add_with_mode(
                NativeView::open_file(&decoy).unwrap(),
                Some(decoy),
                Some(false),
            );
            if existing {
                shell.add_with_mode(
                    NativeView::open_file(&target).unwrap(),
                    Some(target),
                    Some(false),
                );
            }
            let origin = shell.add_with_mode(
                NativeView::open_file(&origin).unwrap(),
                Some(origin),
                Some(true),
            );
            if second {
                shell.activate_primary(decoy.id);
                let right = shell.secondary_document_view(&origin).unwrap();
                right.gate.to_rich();
                shell.split.set(Some(right));
                shell.focus_group(2);
            }
        });
        harness
    }

    fn assert_unchanged(&self) {
        assert_eq!(fs::read(&self.origin).unwrap(), self.source.as_bytes());
        assert_eq!(fs::read(&self.target).unwrap(), DESTINATION.as_bytes());
        assert_eq!(fs::read(&self.decoy).unwrap(), DECOY.as_bytes());
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn place_caret(doc: &Document, text: &str) {
    let source = doc.source.snapshot().unwrap();
    let raw = source.rope.to_string();
    let byte = raw.find(text).unwrap() + text.chars().next().unwrap().len_utf8();
    let rich = doc
        .gate
        .with_visible_projection(source.revision, |projection| {
            projection.rich_position(byte).unwrap()
        })
        .unwrap();
    let editor = doc
        .rich_reference
        .api::<RichEditorApi>()
        .expect("mounted rich editor");
    let caret = u32::try_from(rich).unwrap();
    editor.set_selection(caret, caret);
    assert_eq!(doc.gate.session().state().selection().head(), rich);
}

fn select_link_command(harness: &mut Harness, text: &'static str, label: &str) {
    checked(harness, move |shell| {
        place_caret(&shell.current().unwrap(), text)
    });
    harness.reopen();
    harness.query(OPEN_COMMAND);
    let _ = harness.option_row(label, false);
}

fn open_count(harness: &mut Harness, path: &Path, expected: usize) {
    let path = path.to_owned();
    checked(harness, move |shell| {
        let count = shell.docs.with(|docs| {
            docs.iter()
                .filter(|doc| doc.path.with(|p| p.as_ref() == Some(&path)))
                .count()
        });
        assert_eq!(count, expected, "registered tabs for {}", path.display());
    });
}

#[test]
fn spotlight_opens_wiki_alias_in_its_group_and_reuses_the_exact_target() {
    let workspace = Workspace::new();
    for second in [false, true] {
        let mut harness = workspace.mount(second, second);
        open_count(&mut harness, &workspace.target, usize::from(second));
        select_link_command(&mut harness, "Wiki 别名", COMMAND);
        assert!(harness.press("enter").consumed());
        assert!(harness.state().panel.is_empty());
        assert_eq!(
            harness.state().current_path.as_deref(),
            Some(workspace.target.as_path())
        );
        open_count(&mut harness, &workspace.target, 1);
        let decoy = workspace.decoy.clone();
        checked(&mut harness, move |shell| {
            assert_eq!(shell.second_active.get(), second);
            if second {
                assert_eq!(shell.primary().unwrap().path.get(), Some(decoy));
            }
            assert_eq!(
                shell
                    .current()
                    .unwrap()
                    .source
                    .snapshot()
                    .unwrap()
                    .rope
                    .to_string(),
                DESTINATION
            );
        });
        workspace.assert_unchanged();
    }
}

#[test]
fn spotlight_keeps_plain_disabled_reports_broken_wiki_and_relays_the_original_https_url() {
    let workspace = Workspace::new();
    let mut harness = workspace.mount(false, false);
    select_link_command(&mut harness, "普通正文", UNAVAILABLE);
    assert!(harness.press("escape").consumed());

    select_link_command(&mut harness, "外链", COMMAND);
    assert!(harness.press("enter").consumed());
    let mut urls = Vec::new();
    harness.core.take_url_opens(&mut urls);
    assert_eq!(urls.len(), 1);
    assert_eq!(urls[0].1, URL);
    assert!(harness.state().panel.is_empty());

    select_link_command(&mut harness, "失效链接", COMMAND);
    assert!(harness.press("enter").consumed());
    checked(&mut harness, |shell| {
        assert!(shell.notice.get().starts_with("找不到 Wiki 链接目标"));
    });
    assert_eq!(
        harness.state().current_path.as_deref(),
        Some(workspace.origin.as_path())
    );
    open_count(&mut harness, &workspace.target, 0);
    open_count(&mut harness, &workspace.decoy, 1);
    workspace.assert_unchanged();
}

#[test]
fn spotlight_rejects_a_link_command_after_the_caret_revision_or_group_changes() {
    let workspace = Workspace::new();
    let mut harness = workspace.mount(true, false);
    checked(&mut harness, |shell| shell.focus_group(2));
    let origin_body = harness
        .focus_request
        .expect("right rich editor focus request");
    select_link_command(&mut harness, "Wiki 别名", COMMAND);
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        place_caret(&doc, "普通正文");
        place_caret(&doc, "Wiki 别名");
    });
    harness.focus_request = None;
    assert!(harness.press("enter").consumed());
    assert_eq!(harness.focus_request, Some(origin_body));
    assert_eq!(
        harness.state().current_path.as_deref(),
        Some(workspace.origin.as_path())
    );
    open_count(&mut harness, &workspace.target, 0);

    select_link_command(&mut harness, "Wiki 别名", COMMAND);
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        let before = doc.source.snapshot().unwrap().revision;
        place_caret(&doc, "普通正文");
        doc.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .insert_text("Q".into());
        assert!(doc.source.snapshot().unwrap().revision > before);
        place_caret(&doc, "Wiki 别名");
    });
    harness.focus_request = None;
    assert!(harness.press("enter").consumed());
    assert_eq!(harness.focus_request, Some(origin_body));
    open_count(&mut harness, &workspace.target, 0);

    select_link_command(&mut harness, "Wiki 别名", COMMAND);
    checked(&mut harness, |shell| {
        let primary = shell.primary().unwrap();
        primary.gate.to_rich();
        shell.focus_group(1);
    });
    checked(&mut harness, |shell| {
        // The other group's current document could also offer a valid link.
        let doc = shell.current().unwrap();
        place_caret(&doc, "其它链接");
    });
    harness.focus_query();
    let _ = harness.option_row(COMMAND, false);
    harness.focus_request = None;
    assert!(harness.press("enter").consumed());
    assert_ne!(harness.focus_request, Some(origin_body));
    checked(&mut harness, |shell| {
        assert!(!shell.second_active.get());
        assert!(shell.notice.get().contains("编辑视图已变化"));
    });
    assert_eq!(
        harness.state().current_path.as_deref(),
        Some(workspace.decoy.as_path())
    );
    open_count(&mut harness, &workspace.target, 0);
    workspace.assert_unchanged();
}
