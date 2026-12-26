//! One private local profile, two libtest processes and the real send/receive protocol.
use super::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind,
    element::{Environment, JsEvent, Root},
    platform::Os,
};
use std::{cell::Cell, fs, process::Stdio};

mod responder;
const EXISTING: &str =
    "app_shell::tab_handoff::named_commit::another_running_workbench_keeps_both_tabs_after_commit";
const EXISTING_ABORT: &str = "app_shell::tab_handoff::named_commit::another_running_workbench_rolls_back_only_the_incoming_tab";
const RESPONDER: &str = "app_shell::tab_handoff::named_commit::dragging_the_mounted_tab_outside_commits_to_the_receiver";

const PEER: &str =
    "app_shell::tab_handoff::named_commit::detaching_primary_keeps_the_other_documents_live_scroll";
const RIGHT: f32 = 735.0;
const UNAVAILABLE: &str =
    "app_shell::tab_handoff::named_commit::unavailable_recovery_keeps_the_dirty_source";
const WRITE_FAILURE: &str =
    "app_shell::tab_handoff::named_commit::failed_recovery_write_keeps_the_dirty_source";
const HEALTHY: &str =
    "app_shell::tab_handoff::named_commit::enabled_recovery_snapshots_the_draft_before_completion";

fn receiver_recovery(s: &Shell) {
    let case = std::env::var(CASE).unwrap();
    // The original protocol-only cases deliberately opt out. A missing
    // session alone must never stand in for this preference.
    let restore = matches!(case.as_str(), UNAVAILABLE | WRITE_FAILURE | HEALTHY);
    assert!(
        s.settings
            .apply(settings::RESTORE, None, Some(restore.into()))
    );
    assert_eq!(s.settings.effective(settings::RESTORE, None).0, restore);
    let profile = root().join("receiver-recovery");
    if case == UNAVAILABLE {
        fs::write(&profile, b"not a directory").unwrap();
        let error = session_recovery::claim_update_fixture(s, &profile).unwrap_err();
        eprintln!("RECEIVER recovery claim failed {:?}", error.kind());
    } else if matches!(case.as_str(), HEALTHY | WRITE_FAILURE) {
        fs::create_dir(&profile).unwrap();
        let path = session_recovery::claim_update_fixture(s, &profile).unwrap();
        assert!(!path.exists());
        if case == WRITE_FAILURE {
            // A real session, but the snapshot temporary cannot be created.
            fs::create_dir(path.with_extension("tmp")).unwrap();
        }
    }
    let session = s.session.borrow().is_some();
    assert_eq!(session, matches!(case.as_str(), HEALTHY | WRITE_FAILURE));
    eprintln!("RECEIVER restore={restore} session={session}");
}

fn named_bytes(first: &[u8], paired: bool) -> Vec<u8> {
    let mut bytes = first.to_vec();
    if paired {
        bytes.extend(b"alpha line\r\n".repeat(160));
    }
    bytes
}

fn paired() -> bool {
    std::env::var(CASE).as_deref() == Ok(PEER)
}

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
    cmd.args([
        "--exact",
        name,
        "--nocapture",
        "--test-threads=1",
        "--include-ignored",
    ]);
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
    let profile = root().join("receiver-recovery");
    if std::env::var(CASE).as_deref() == Ok(HEALTHY) {
        let records: Vec<_> = fs::read_dir(profile)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        assert_eq!(records.len(), 1);
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&records[0]).unwrap()).unwrap();
        let tabs = saved["tabs"].as_array().unwrap();
        assert_eq!(tabs.len(), 1);
        let tab = &tabs[0];
        assert_eq!(saved["active"], tab["id"]);
        assert!(!tab["path"].is_null());
        assert_eq!(tab["draft"]["text"].as_str().unwrap().as_bytes(), DRAFT);
        assert_eq!(tab["view"]["selection"], serde_json::json!([[[3, 3]], 0]));
        eprintln!("BEFORE_COMPLETED snapshot=true view={}", tab["view"]);
    } else {
        assert!(!profile.is_dir());
        eprintln!("BEFORE_COMPLETED snapshot=false");
    }
    if replace {
        fs::rename(&path, root().join("old.md")).unwrap();
        fs::write(&path, ORIGINAL).unwrap();
        assert_eq!(fs::read(root().join("old.md")).unwrap(), ORIGINAL);
    }
    let now = FileIdentity::read(&path).unwrap();
    assert_eq!(now != file.identity, replace);
    assert_eq!(fs::read(&path).unwrap(), named_bytes(ORIGINAL, paired()));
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
            let peer = paired().then(|| {
                let b = s
                    .open_canonical_with_view(root().join("peer.md"), None)
                    .unwrap();
                b.gate.to_source();
                b
            });
            let path = root().join("origin.md");
            let doc = s.open_canonical_with_view(path, None).unwrap();
            doc.gate.to_source();
            while !mounted(&s, Some(&doc)) {
                let _ = next_frame().await;
            }
            for _ in 0..8 {
                let _ = next_frame().await;
            }
            let peer_state = if let Some(b) = &peer {
                assert_ne!(doc.id, b.id);
                s.request_tab_split(Target::Document(b.id), tab_drag::Edge::Right);
                assert!(s.visible_split().is_some_and(|right| Rc::ptr_eq(&right, b)));
                s.focus_group(1);
                for _ in 0..12 {
                    let _ = next_frame().await;
                }
                assert!(mounted(&s, Some(&doc)));
                b.source.go_to_line_column(5, 5).unwrap();
                for _ in 0..6 {
                    let _ = next_frame().await;
                }
                let node = b.body.node().unwrap();
                b.reference
                    .api::<EditorApi>()
                    .unwrap()
                    .set_scroll_offset(point(px(0.), px(RIGHT)));
                for _ in 0..8 {
                    let _ = next_frame().await;
                }
                assert_eq!(session_recovery::scroll_position(b), Some((0., RIGHT)));
                assert_ne!(
                    session_recovery::initial_scroll(b, false),
                    Some(point(px(0.), px(RIGHT)))
                );
                Some((node, b.source.snapshot().unwrap().selections.ranges))
            } else {
                None
            };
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
            let initial_view = session_recovery::EditorView::capture(&doc);
            let initial_scroll = session_recovery::scroll_position(&doc);
            assert_eq!(
                doc.source.current_body().unwrap().to_utf8(),
                named_bytes(DRAFT, paired())
            );
            assert!(doc.needs_close_confirmation());
            eprintln!(
                "BEFORE rev={} epoch={} view={}",
                typed.revision,
                typed.view_epoch,
                serde_json::to_string(&session_recovery::EditorView::capture(&doc)).unwrap()
            );
            if let Some(b) = &peer {
                assert!(mounted(&s, Some(&doc)));
                assert_eq!(session_recovery::scroll_position(b), Some((0., RIGHT)));
                eprintln!(
                    "PEER before={:?} seed={:?}",
                    session_recovery::scroll_position(b),
                    b.retained_scroll.get()
                );
            }
            if std::env::var_os("TEXZI_TEST_TAB_RECEIVER").is_some() {
                let hwnd = pipe::under_pointer().unwrap();
                let deadline = Instant::now() + Duration::from_secs(6);
                let mut channel = loop {
                    if let pipe::Hit::Connected(channel) = pipe::connect(hwnd, false) {
                        break channel;
                    }
                    assert!(Instant::now() < deadline, "local receiver unavailable");
                    let _ = next_frame().await;
                };
                while channel.available().unwrap() == 0 {
                    assert!(Instant::now() < deadline);
                    let _ = next_frame().await;
                }
                assert_eq!(channel.read::<1>().unwrap(), Some([1]));
                channel.write(&[1]).unwrap();
                let target = Target::Document(doc.id);
                send_to(&s, target, None, Some(channel));
            } else if paired() || std::env::var(CASE).as_deref() == Ok(RESPONDER) {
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
            if matches!(
                std::env::var(CASE).as_deref(),
                Ok(UNAVAILABLE | WRITE_FAILURE)
            ) {
                assert_eq!(doc.source.current_body().unwrap().to_utf8(), DRAFT);
                eprintln!(
                    "SOURCE after draft={DRAFT:?} scroll={:?}",
                    session_recovery::scroll_position(&doc)
                );
                if retained {
                    assert!(
                        s.notice
                            .get()
                            .starts_with(crate::i18n::text("handoff.originalTabKept"))
                    );
                    assert!(session_recovery::EditorView::capture(&doc) == initial_view);
                    assert_eq!(session_recovery::scroll_position(&doc), initial_scroll);
                    assert_eq!(doc.source.snapshot().unwrap().view_epoch, typed.view_epoch);
                }
            }
            if let (Some(b), Some((old_node, ranges))) = (peer, peer_state) {
                assert!(!retained && s.visible_split().is_none());
                assert!(document(&s, Target::Document(doc.id)).is_none());
                for _ in 0..12 {
                    let _ = next_frame().await;
                }
                assert!(mounted(&s, Some(&b)));
                let node = b.body.node().unwrap();
                eprintln!(
                    "PEER after={:?} seed={:?} body={old_node:?}->{node:?}",
                    session_recovery::scroll_position(&b),
                    b.retained_scroll.get()
                );
                assert_eq!(b.source.snapshot().unwrap().selections.ranges, ranges);
                assert_eq!(
                    b.source.current_body().unwrap().to_utf8(),
                    fs::read(root().join("peer.md")).unwrap()
                );
                assert!(!b.needs_close_confirmation());
                assert_eq!(session_recovery::scroll_position(&b), Some((0., RIGHT)));
            }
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
                assert_eq!(
                    doc.source.current_body().unwrap().to_utf8(),
                    named_bytes(DRAFT, paired())
                );
                assert!(doc.needs_close_confirmation());
            }
        } else {
            receiver_recovery(&s);
            if role == "running" {
                let old = s.current().unwrap();
                let before = old.source.current_body().unwrap().to_utf8();
                let hwnd = pipe::under_pointer().unwrap();
                let mut listener = pipe::listen(hwnd);
                let mut peer = listener.recv().await.unwrap();
                let (token, settings) = existing::preview(&s, hwnd, &mut peer).await.unwrap();
                assert!(!settings);
                existing::receive(&s, token, settings).await;
                assert!(!s.handoff_pending.get());
                assert!(Rc::ptr_eq(&old, &s.docs.get()[0]));
                assert_eq!(old.source.current_body().unwrap().to_utf8(), before);
                if std::env::var(CASE).as_deref() == Ok(EXISTING_ABORT) {
                    assert_eq!(s.docs.get().len(), 1);
                    assert!(Rc::ptr_eq(&old, &s.current().unwrap()));
                    eprintln!("RECEIVER FINAL=Abort");
                } else {
                    assert_eq!(s.docs.get().len(), 2);
                    let doc = s.current().unwrap();
                    assert!(!Rc::ptr_eq(&old, &doc));
                    assert_eq!(doc.source.current_body().unwrap().to_utf8(), DRAFT);
                    assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(3, 3)]);
                    assert!(doc.needs_close_confirmation());
                    eprintln!("RECEIVER FINAL=Commit");
                }
                DONE.set(true);
                return;
            }
            s.handoff_pending.set(true);
            let result = receive_inner(&s, Token::parse(&role).unwrap()).await;
            if let Err(error) = &result {
                eprintln!("RECEIVER error={error}");
            }
            let doc = s.current().unwrap();
            assert!(mounted(&s, Some(&doc)));
            assert!(doc.needs_close_confirmation());
            assert_eq!(
                doc.source.current_body().unwrap().to_utf8(),
                named_bytes(DRAFT, paired())
            );
            assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(3, 3)]);
            if matches!(
                std::env::var(CASE).as_deref(),
                Ok(UNAVAILABLE | WRITE_FAILURE)
            ) && result.is_err()
            {
                assert_eq!(REPLACE.get(), Some(false));
                if std::env::var(CASE).as_deref() == Ok(UNAVAILABLE) {
                    assert!(
                        matches!(&result, Err(error) if error == crate::i18n::text("handoff.cannotSaveRecoveryDetailsForThisWindow"))
                    );
                } else {
                    assert!(matches!(&result, Err(error) if error.contains("os error")));
                }
                eprintln!("RECEIVER refused before COMPLETED");
                DONE.set(true);
                return;
            }
            assert_eq!(REPLACE.get(), None);
            match result {
                Ok(Received::Confirmed) => eprintln!("RECEIVER FINAL=Commit"),
                Err(error) if error == crate::i18n::text("handoff.tabTransferCanceled") => {
                    eprintln!("RECEIVER FINAL=Abort")
                }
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

fn run(replace: bool, launch_failure: bool, drag_case: Option<&str>) {
    let drag = matches!(drag_case, Some(PEER | RESPONDER));
    let with_peer = drag_case == Some(PEER);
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
                        if with_peer
                            && let nsh_core::MountItem::Command {
                                id,
                                command:
                                    nsh_core::Command::ScrollTo {
                                        x,
                                        y,
                                        animated: false,
                                    },
                            } = &item
                            && *y == px(RIGHT)
                        {
                            super::super::tab_scroll_tests::acknowledge_scroll(
                                &mut core,
                                *id,
                                point(*x, *y),
                            );
                            eprintln!("PEER acknowledged={id:?} y={RIGHT}");
                        }
                    }
                    if let nsh_core::MountItem::ViewProps { props, .. } = &item
                        && props.test_id.as_deref() == Some("texzi.tabs.drop-existing")
                    {
                        eprintln!("RECEIVER drop-preview");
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
    if with_peer {
        fs::write(dir.join("peer.md"), b"beta line\r\n".repeat(160)).unwrap();
    }
    let original = named_bytes(ORIGINAL, with_peer);
    fs::write(dir.join("origin.md"), &original).unwrap();
    let name = if let Some(case) = drag_case {
        case
    } else if launch_failure {
        LAUNCH_FAILURE
    } else if replace {
        "app_shell::tab_handoff::named_commit::replacement_after_acceptance_keeps_the_dirty_source"
    } else {
        "app_shell::tab_handoff::named_commit::unchanged_named_file_retires_only_after_final_commit"
    };
    let mut sender = command(name).unwrap();
    let running = matches!(name, EXISTING | EXISTING_ABORT).then(|| {
        let receiver = command(name)
            .unwrap()
            .env(ROLE, "running")
            .env(CASE, name)
            .env("LOCALAPPDATA", &dir)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        sender.env("TEXZI_TEST_TAB_RECEIVER", receiver.id().to_string());
        receiver
    });
    let output = sender
        .env(CASE, name)
        .env(ROLE, "sender")
        .env("LOCALAPPDATA", &dir)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let mut log = String::from_utf8_lossy(&output.stderr).into_owned();
    if let Some(running) = running {
        let result = running.wait_with_output().unwrap();
        log.push_str(&String::from_utf8_lossy(&result.stderr));
        assert!(result.status.success(), "{log}");
        assert!(log.contains("RECEIVER drop-preview"), "{log}");
    }
    eprintln!("{log}");
    assert!(output.status.success() && !log.contains("panicked"));
    if drag {
        assert_eq!(log.matches("RESPONDER detach-preview=1 end").count(), 1);
    }
    let refused = matches!(name, UNAVAILABLE | WRITE_FAILURE);
    if refused {
        if name == WRITE_FAILURE {
            assert!(log.contains("RECEIVER restore=true session=true"));
            assert!(
                fs::read_dir(dir.join("receiver-recovery"))
                    .unwrap()
                    .all(|entry| entry
                        .unwrap()
                        .path()
                        .extension()
                        .is_none_or(|ext| ext != "json"))
            );
        } else {
            assert!(log.contains("RECEIVER restore=true session=false"));
            assert_eq!(
                fs::read(dir.join("receiver-recovery")).unwrap(),
                b"not a directory"
            );
        }
        assert!(
            log.contains("RECEIVER refused before COMPLETED")
                && !log.contains("BEFORE_COMPLETED")
                && !log.contains("RECEIVER FINAL=Commit")
                && log.contains("SOURCE retained=true"),
            "{log}"
        );
    } else if name == HEALTHY {
        assert!(log.contains("RECEIVER restore=true session=true"));
        assert!(log.contains("BEFORE_COMPLETED snapshot=true"));
    } else if !launch_failure {
        assert!(log.contains("RECEIVER restore=false session=false"));
    }
    assert_eq!(
        log.contains("RETURN_OUTLINE"),
        (replace && name != EXISTING_ABORT) || launch_failure || refused
    );
    if launch_failure {
        assert!(log.contains("simulated launch failure") && log.contains("SOURCE retained=true"));
        assert!(!log.contains("AFTER_ACCEPTED_RELEASED"));
    } else if !refused {
        assert!(log.contains("AFTER_ACCEPTED_RELEASED") && log.contains("same_bytes=true"));
    }
    assert_eq!(fs::read(dir.join("origin.md")).unwrap(), original);
    if with_peer {
        assert!(log.contains("PEER acknowledged=") && log.contains("PEER after="));
        assert_eq!(
            fs::read(dir.join("peer.md")).unwrap(),
            b"beta line\r\n".repeat(160)
        );
    }
    if replace {
        assert_eq!(fs::read(dir.join("old.md")).unwrap(), ORIGINAL);
        assert!(log.contains("RECEIVER FINAL=Abort") && log.contains("SOURCE retained=true"));
    } else if !launch_failure && !refused {
        assert!(log.contains("RECEIVER FINAL=Commit") && log.contains("SOURCE retained=false"));
    }
    let temp = std::env::temp_dir().canonicalize().unwrap();
    assert_eq!(dir.canonicalize().unwrap().parent(), Some(temp.as_path()));
    fs::remove_dir_all(dir).unwrap();
}

// Real local IPC requires an ordinary interactive logon, not the elevated
// Windows CI service token. No actual window or cursor is accessed.
#[test]
#[ignore = "requires same-logon medium integrity"]
fn another_running_workbench_keeps_both_tabs_after_commit() {
    run(false, false, Some(EXISTING))
}
#[test]
#[ignore = "requires same-logon medium integrity"]
fn another_running_workbench_rolls_back_only_the_incoming_tab() {
    run(true, false, Some(EXISTING_ABORT))
}

#[test]
fn replacement_after_acceptance_keeps_the_dirty_source() {
    run(true, false, None)
}
#[test]
fn unchanged_named_file_retires_only_after_final_commit() {
    run(false, false, None)
}

#[test]
fn launch_failure_highlights_the_retained_source() {
    run(false, true, None)
}

#[test]
fn dragging_the_mounted_tab_outside_commits_to_the_receiver() {
    run(false, false, Some(RESPONDER))
}

#[test]
fn detaching_primary_keeps_the_other_documents_live_scroll() {
    run(false, false, Some(PEER))
}

#[test]
fn unavailable_recovery_keeps_the_dirty_source() {
    run(false, false, Some(UNAVAILABLE))
}

#[test]
fn enabled_recovery_snapshots_the_draft_before_completion() {
    run(false, false, Some(HEALTHY))
}

#[test]
fn failed_recovery_write_keeps_the_dirty_source() {
    run(false, false, Some(WRITE_FAILURE))
}
