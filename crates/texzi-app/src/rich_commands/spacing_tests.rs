use super::*;
use crate::{editor_owner::NativeView, rich_commands, rich_owner::ModeGate};
use nsh_base::editor::ExternalDocument;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

use nsh_base::rich_editor::view::rich_editor;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Size, ViewKind,
    element::{Environment, Root},
    geometry::px,
    platform::Os,
    prelude::*,
};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

type FixtureAction = Box<dyn FnOnce(&NativeView, &ModeGate)>;
thread_local! {
    static FILE: RefCell<PathBuf> = RefCell::default();
    static ACTION: RefCell<Option<FixtureAction>> = RefCell::new(None);
}

#[component]
fn SpacingWorkbench() -> impl IntoElement {
    let source = FILE.with(|f| NativeView::open_file(&f.borrow()).unwrap());
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    view().child(rich_editor().editor(gate.session())).child(
        view()
            .label("verify spacing")
            .on_press(move |_: &()| ACTION.with(|a| a.take().unwrap())(&source, &gate)),
    )
}

fn with_mounted_editor(path: PathBuf, io: &tokio::runtime::Runtime, run: FixtureAction) {
    FILE.with(|f| *f.borrow_mut() = path);
    ACTION.with(|a| *a.borrow_mut() = Some(run));
    let _enter = io.enter();
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.), px(600.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(io.handle().clone());
    core.mount_root(&Root::new::<SpacingWorkbench>(|| ()));
    let mut sink = None;
    let mut action = None;
    for _ in 0..5 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Create {
                        id,
                        kind: ViewKind::Input,
                    } => sink = Some(id),
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some("verify spacing") =>
                    {
                        action = Some(id)
                    }
                    _ => (),
                }
            }
        }
    }
    assert!(core.component_event(sink.unwrap(), EventKind::Focus, &EventPayload::None));
    assert!(core.component_event(action.unwrap(), EventKind::Press, &EventPayload::None));
}

#[test]
fn whole_document_command_uses_quiet_rules_preserves_source_selection_and_one_disk_undo() {
    let io = Rc::new(
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap(),
    );
    let salt = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("texzi-spacing-{}-{salt}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("mixed.md");
    let raw = "\u{feff}# 用iPhone拍了3张\r\n\r\n用**B粗体**C和`x中`Go，[A中][ref]好，&#x4e2d;A。𠀀x。かなabc 한국어abc。\n\n| 项h | 值 |\r\n| :--- | ---: |\r\n| **字**A | 测B |\r\n\r\n~~~rs\r\n代码X\r\n~~~\r\n\r\n<keep data='中A'>属性Z</keep>\n\n[ref]: <target.txt> '原A'\n";
    let expected = raw
        .replace("用iPhone拍了3张", "用 iPhone 拍了 3 张")
        .replace("用**B粗体**C和`x中`Go", "用 **B 粗体** C 和 `x中` Go")
        .replace("&#x4e2d;A。𠀀x", "&#x4e2d; A。𠀀 x")
        .replace("项h", "项 h")
        .replace("**字**A", "**字** A")
        .replace("测B", "测 B");
    fs::write(&path, raw).unwrap();
    let outer = io.clone();
    let fixture = path.clone();
    with_mounted_editor(
        fixture,
        &outer,
        Box::new(move |source, gate| {
            let session = gate.session();
            let old = session.state();
            let proj = Projection::parse(old.schema(), source.snapshot().unwrap().rope.to_string())
                .unwrap();
            let a = proj
                .rich_position(proj.source.find("iPhone").unwrap())
                .unwrap();
            let b = proj.rich_position(proj.source.find("拍").unwrap()).unwrap();
            let mut tr = old.tr();
            tr.set_selection(TextSelection::create(old.doc(), b, Some(a)));
            session.dispatch(tr).unwrap();
            let command = "texzi.markdown.spaceCjk";
            assert_eq!(
                rich_commands::run(&gate, &source, command, true).unwrap(),
                rich_commands::Outcome::Applied { body_changed: true }
            );
            let updated = session.state();
            assert_eq!(
                (updated.selection().anchor(), updated.selection().head()),
                (b + 1, a)
            );
            assert_eq!(
                source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
                (1, 0)
            );
            let saved = |stage: &str, expected: &str| {
                io.block_on(source.save_file(path.clone(), true, false))
                    .unwrap();
                let disk = fs::read(&path).unwrap();
                let actual = String::from_utf8(disk).unwrap();
                assert_eq!(actual, expected);
                eprintln!(
                    "CJK_SPACING {}",
                    serde_json::json!({"stage":stage,"disk":actual})
                );
                let reopen = NativeView::open_file(&path).unwrap();
                assert_eq!(
                    reopen.snapshot().unwrap().rope.to_string(),
                    source.snapshot().unwrap().rope.to_string()
                );
            };
            saved("saved", &expected);
            let revision = source.snapshot().unwrap().revision;
            assert_eq!(
                rich_commands::run(&gate, &source, command, true).unwrap(),
                rich_commands::Outcome::Applied {
                    body_changed: false
                }
            );
            assert_eq!(source.snapshot().unwrap().revision, revision);
            gate.shell_history(true).unwrap();
            saved("undo-saved", raw);
            gate.shell_history(false).unwrap();
            saved("redo-saved", &expected);
            fs::remove_file(path).unwrap();
        }),
    );
    fs::remove_dir(dir).unwrap();
}

#[test]
fn protected_text_context_read_only_and_ime_stay_unchanged() {
    let runtime = nsh_core::element::Runtime::default();
    let _guard = runtime.enter();
    let raw = "---\ntitle: 中A\n---\n\n`A中` [B文](<C字> 'D字')\n\n~~~lang\nE字\n~~~\n\n<raw>F字</raw>\n\nwww.a.com/路径abc\n";
    let source = NativeView::fixture(raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    let command = "texzi.markdown.spaceCjk";
    assert!(rich_commands::run(&gate, &source, command, true).is_err());
    gate.to_rich();
    assert!(rich_commands::run(&gate, &source, command, false).is_err());
    source.set_composing(true);
    assert!(rich_commands::run(&gate, &source, command, true).is_err());
    source.set_composing(false);
    assert_eq!(
        rich_commands::run(&gate, &source, command, true).unwrap(),
        rich_commands::Outcome::Applied {
            body_changed: false
        }
    );
    assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
    assert_eq!(
        source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
        (0, 0)
    );
}
