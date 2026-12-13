//! One private local profile, two libtest processes and the real send/receive protocol.
use super::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind,
    element::{Environment, JsEvent, Root},
    platform::Os,
};
use std::{cell::Cell, fs, process::Stdio};

mod responder;
const RESPONDER: &str = "app_shell::tab_handoff::named_commit::dragging_the_mounted_tab_outside_commits_to_the_receiver";

const ROLE: &str = "TEXZI_TEST_NAMED_TRANSFER_ROLE";
const LAUNCH_FAILURE: &str =
    "app_shell::tab_handoff::named_commit::launch_failure_highlights_the_retained_source";
const CASE: &str = "TEXZI_TEST_NAMED_TRANSFER_CASE";
const ORIGINAL: &[u8] = b"alpha beta\r\n";
const DRAFT: &[u8] = b"alXpha beta\r\n";

thread_local! {
    static DONE: Cell<bool> = const {Cell::new(false)};
    static REPLACE: Cell<Option<bool>> = const {Cell::new(None)};
}

fn command(name: &str) -> io::Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["--exact", name, "--nocapture", "--test-threads=1"]);
    Ok(cmd)
}

pub(super) fn launch_receiver(token: &Token) -> io::Result<Option<Child>> {
    if std::env::var(ROLE).as_deref() != Ok("sender") {
        return Ok(None);
    }
    let name = std::env::var(CASE).unwrap();
    if name == LAUNCH_FAILURE {
        return Err(io::Error::other("simulated launch failure"));
    }
    Ok(Some(command(&name)?.env(ROLE, token.as_str()).spawn()?))
}

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
}

// ACCEPTED has been observed by the sender and RELEASED by this mounted receiver.
// The sender cannot publish FINAL yet because COMPLETED is still absent.
pub(super) fn after_release(claim: &Claim<Payload>) {
    let Some(replace) = REPLACE.take() else {
        return;
    };
    let Payload::Document {
        file: Some(file), ..
    } = claim.payload()
    else {
        panic!()
    };
    let path = file.path();
    assert_eq!(path, root().join("origin.md"));
    assert_eq!(claim.poll_final(false).unwrap(), Decision::Pending);
    assert_eq!(FileIdentity::read(&path).unwrap(), file.identity);
    if replace {
        fs::rename(&path, root().join("old.md")).unwrap();
        fs::write(&path, ORIGINAL).unwrap();
        assert_eq!(fs::read(root().join("old.md")).unwrap(), ORIGINAL);
    }
    let now = FileIdentity::read(&path).unwrap();
    assert_eq!(now != file.identity, replace);
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    eprintln!(
        "AFTER_ACCEPTED_RELEASED original={:?} now={now:?} same_bytes=true",
        file.identity
    );
}

#[component]
fn NamedWindow() -> impl IntoElement {
    let shell = Shell::new();
    let role = std::env::var(ROLE).unwrap();
    let s = shell.clone();
    spawn(async move {
        if role == "sender" {
            let path = root().join("origin.md");
            let doc = s.open_canonical_with_view(path, None).unwrap();
            doc.gate.to_source();
            while !mounted(&s, Some(&doc)) {
                let _ = next_frame().await;
            }
            for _ in 0..8 {
                let _ = next_frame().await;
            }
            let before = doc.source.snapshot().unwrap();
            doc.source
                .edit(
                    before.revision,
                    before.view_epoch,
                    vec![(2..2, "X".into())],
                    ExternalSelections {
                        ranges: vec![(3, 3)],
                        primary: 0,
                    },
                    nsh_base::editor::ExternalEditKind::Typing,
                )
                .unwrap();
            for _ in 0..12 {
                let _ = next_frame().await;
            }
            let typed = doc.source.snapshot().unwrap();
            assert_eq!(doc.source.current_body().unwrap().to_utf8(), DRAFT);
            assert!(doc.needs_close_confirmation());
            eprintln!(
                "BEFORE rev={} epoch={} view={}",
                typed.revision,
                typed.view_epoch,
                serde_json::to_string(&session_recovery::EditorView::capture(&doc)).unwrap()
            );
            if std::env::var(CASE).as_deref() == Ok(RESPONDER) {
                responder::detach(&s, Target::Document(doc.id)).await;
            } else {
                tab_drag::detach_mounted(&s, Target::Document(doc.id));
            }
            assert!(s.handoff_pending.get());
            while s.handoff_pending.get() {
                let _ = next_frame().await;
            }
            let retained =
                document(&s, Target::Document(doc.id)).is_some_and(|d| Rc::ptr_eq(&d, &doc));
            eprintln!("SOURCE retained={retained} notice={}", s.notice.get());
            if retained {
                let after = doc.source.snapshot().unwrap();
                eprintln!(
                    "AFTER rev={} epoch={} view={}",
                    after.revision,
                    after.view_epoch,
                    serde_json::to_string(&session_recovery::EditorView::capture(&doc)).unwrap()
                );
                assert!(s.current().is_some_and(|active| Rc::ptr_eq(&active, &doc)));
                assert_eq!(after.revision, typed.revision);
                assert_eq!(after.selections.ranges, typed.selections.ranges);
                assert_eq!(doc.source.current_body().unwrap().to_utf8(), DRAFT);
                assert!(doc.needs_close_confirmation());
            }
        } else {
            s.handoff_pending.set(true);
            let result = receive_inner(&s, Token::parse(&role).unwrap()).await;
            if let Err(error) = &result {
                eprintln!("RECEIVER error={error}");
            }
            let doc = s.current().unwrap();
            assert!(mounted(&s, Some(&doc)));
            assert!(doc.needs_close_confirmation());
            assert_eq!(doc.source.current_body().unwrap().to_utf8(), DRAFT);
            assert_eq!(REPLACE.get(), None);
            match result {
                Ok(Received::Confirmed) => eprintln!("RECEIVER FINAL=Commit"),
                Err(error) if error == "标签交接已取消" => eprintln!("RECEIVER FINAL=Abort"),
                _ => panic!("receiver never saw a terminal decision"),
            }
        }
        DONE.set(true);
    });
    view()
        .test_id("named-window")
        .size_full()
        .flex_col()
        .child(
            view()
                .h(px(36.))
                .flex_row()
                .child(super::super::workbench_tabs(shell.clone(), false)),
        )
        .child(view().flex_1().child(super::super::groups(shell.clone())))
        .child(tab_drag::preview(shell))
}

fn run(replace: bool, launch_failure: bool, drag: bool) {
    if let Ok(role) = std::env::var(ROLE) {
        if role != "sender" {
            REPLACE.set(Some(replace));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let size = Size::new(px(800.), px(600.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<NamedWindow>(|| ()).tokens(crate::origami::initial_tokens()));
        let deadline = Instant::now() + Duration::from_secs(28);
        let mut pointer = responder::Pointer::default();
        while !DONE.get() {
            assert!(Instant::now() < deadline, "protocol timed out");
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if drag {
                        pointer.observe(&item);
                    }
                    if let nsh_core::MountItem::ViewProps { props, .. } = item
                        && props.test_id.as_deref() == Some("texzi.tabs.detach-return")
                    {
                        eprintln!("RETURN_OUTLINE");
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        payload,
                    ) => {
                        core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
            if drag {
                pointer.step(&mut core);
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        return;
    }
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(Token::random().unwrap().as_str());
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("origin.md"), ORIGINAL).unwrap();
    let name = if drag {
        RESPONDER
    } else if launch_failure {
        LAUNCH_FAILURE
    } else if replace {
        "app_shell::tab_handoff::named_commit::replacement_after_acceptance_keeps_the_dirty_source"
    } else {
        "app_shell::tab_handoff::named_commit::unchanged_named_file_retires_only_after_final_commit"
    };
    let output = command(name)
        .unwrap()
        .env(CASE, name)
        .env(ROLE, "sender")
        .env("LOCALAPPDATA", &dir)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr);
    eprintln!("{log}");
    assert!(output.status.success() && !log.contains("panicked"));
    if drag {
        assert_eq!(log.matches("RESPONDER detach-preview=1 end").count(), 1);
    }
    assert_eq!(log.contains("RETURN_OUTLINE"), replace || launch_failure);
    if launch_failure {
        assert!(log.contains("simulated launch failure") && log.contains("SOURCE retained=true"));
        assert!(!log.contains("AFTER_ACCEPTED_RELEASED"));
    } else {
        assert!(log.contains("AFTER_ACCEPTED_RELEASED") && log.contains("same_bytes=true"));
    }
    assert_eq!(fs::read(dir.join("origin.md")).unwrap(), ORIGINAL);
    if replace {
        assert_eq!(fs::read(dir.join("old.md")).unwrap(), ORIGINAL);
        assert!(log.contains("RECEIVER FINAL=Abort") && log.contains("SOURCE retained=true"));
    } else if !launch_failure {
        assert!(log.contains("RECEIVER FINAL=Commit") && log.contains("SOURCE retained=false"));
    }
    let temp = std::env::temp_dir().canonicalize().unwrap();
    assert_eq!(dir.canonicalize().unwrap().parent(), Some(temp.as_path()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replacement_after_acceptance_keeps_the_dirty_source() {
    run(true, false, false)
}
#[test]
fn unchanged_named_file_retires_only_after_final_commit() {
    run(false, false, false)
}

#[test]
fn launch_failure_highlights_the_retained_source() {
    run(false, true, false)
}

#[test]
fn dragging_the_mounted_tab_outside_commits_to_the_receiver() {
    run(false, false, true)
}
