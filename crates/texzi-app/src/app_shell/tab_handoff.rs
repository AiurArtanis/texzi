use super::{file_location::FileIdentity, session_recovery::EditorHandoff, tab_actions::Target, *};
use crate::tab_transfer::{Claim, Decision, FLAG, Offer, Token};
use nsh_base::editor::ExternalDocument;
use serde::{Deserialize, Serialize};
use std::{
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    process::{Child, Command},
    time::{Duration, Instant},
};
use texzi_document::files::paged::FileSource;

const HANDOFF_DEADLINE: Duration = Duration::from_secs(18);

#[derive(Clone, Serialize, Deserialize)]
struct NamedFile {
    path: Vec<u16>,
    identity: FileIdentity,
}

impl NamedFile {
    fn capture(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        Ok(Self {
            identity: FileIdentity::read(&path)?,
            path: path.as_os_str().encode_wide().collect(),
        })
    }

    fn open(&self) -> io::Result<(PathBuf, FileSource)> {
        let path = PathBuf::from(std::ffi::OsString::from_wide(&self.path));
        if FileIdentity::read(&path)? != self.identity {
            return Err(io::Error::other("该文件已被替换"));
        }
        let file = FileSource::open(&path)?;
        file.verify_path(&path)?;
        if FileIdentity::read(&path)? != self.identity {
            return Err(io::Error::other("该文件已被替换"));
        }
        Ok((path, file))
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Payload {
    Document {
        file: Option<NamedFile>,
        state: EditorHandoff,
    },
    Settings(settings_view::Handoff),
}

struct DocumentStamp {
    revision: u64,
    view_epoch: u64,
    path: Option<PathBuf>,
    language: source_highlight::LanguageMode,
    view: session_recovery::EditorView,
}

fn document(shell: &Shell, target: Target) -> Option<Rc<Document>> {
    match target {
        Target::Document(id) => shell
            .docs
            .with(|docs| docs.iter().find(|doc| doc.id == id).cloned()),
        Target::Secondary(id) => shell.split.get().filter(|doc| doc.id == id),
        Target::Settings => None,
    }
}

fn has_other_view(shell: &Shell, target: Target) -> bool {
    match target {
        Target::Document(id) => shell
            .split
            .with(|doc| doc.as_ref().is_some_and(|doc| doc.id == id)),
        Target::Secondary(id) => {
            shell.primary().is_some_and(|doc| doc.id == id)
                || shell
                    .shelf_pair
                    .get()
                    .is_some_and(|pair| pair.primary == id)
        }
        Target::Settings => false,
    }
}

fn failure(shell: &Shell, error: impl std::fmt::Display) {
    shell.notice.set(format!("原标签已保留 · {error}"));
    shell.notifications.post(
        "tab-handoff-failed",
        notifications::Severity::Warning,
        "未能将标签移到新窗口",
        format!("原标签已保留。{error}"),
        None,
    );
}

fn valid_shell(shell: &Shell) -> bool {
    !shell.saving_explicitly.get()
        && shell.auto_saving.get().is_none()
        && !shell.handoff_pending.get()
        && !tab_actions::interactions_blocked(shell)
}

fn mounted(shell: &Shell, expected: Option<&Rc<Document>>) -> bool {
    match expected {
        Some(doc) => {
            shell
                .current()
                .is_some_and(|active| Rc::ptr_eq(&active, doc))
                && doc.body.node().is_some()
                && if doc.displayed_rich() {
                    doc.rich_reference.api::<RichEditorApi>().is_some()
                } else {
                    doc.source_editor_laid_out.get() && doc.reference.api::<EditorApi>().is_some()
                }
        }
        None => shell.settings_active() && shell.settings_view.handoff_mounted(),
    }
}

fn retire_source(shell: &Rc<Shell>, target: Target) {
    match target {
        Target::Settings => {
            shell.settings_view.clear_handoff_drafts();
            shell.settings_tab.set(SettingsTab::Closed);
            shell.settings_pane.set(None);
        }
        Target::Secondary(id) => {
            let first_uses_same_file = shell.primary().is_some_and(|doc| doc.id == id);
            shell.leave_second_group();
            if !first_uses_same_file {
                shell.docs.update(|docs| docs.retain(|doc| doc.id != id));
            }
        }
        Target::Document(id) => {
            if let Some(second) = shell.split.get().filter(|second| second.id == id) {
                shell.docs.update(|docs| {
                    if let Some(doc) = docs.iter_mut().find(|doc| doc.id == id) {
                        *doc = second;
                    }
                });
                shell.leave_second_group();
            } else {
                if shell
                    .shelf_pair
                    .get()
                    .is_some_and(|pair| pair.primary == id)
                {
                    shell.leave_second_group();
                }
                shell.docs.update(|docs| docs.retain(|doc| doc.id != id));
                if shell.active.get() == id {
                    shell
                        .active
                        .set(shell.docs.with(|docs| docs.last().map_or(0, |doc| doc.id)));
                }
                if shell.docs.with(Vec::is_empty) {
                    shell.add_blank();
                }
            }
        }
    }
    session_recovery::checkpoint(shell, true);
}

async fn wait_for(
    deadline: Instant,
    child: &mut Child,
    is_unchanged: impl Fn() -> bool,
    condition: impl Fn() -> io::Result<bool>,
) -> io::Result<()> {
    loop {
        if child.try_wait()?.is_some() {
            return Err(io::Error::other("新窗口没有完成交接"));
        }
        if !is_unchanged() {
            return Err(io::Error::other("原标签已更改，请重试"));
        }
        if condition()? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "新窗口未及时接收"));
        }
        let _ = next_frame().await;
    }
}

pub(super) fn send(shell: &Rc<Shell>, target: Target) {
    if !valid_shell(shell) || !tab_actions::exists(shell, target) {
        return;
    }
    if has_other_view(shell, target) {
        failure(
            shell,
            "此文档仍在拆分组中打开。请先合并为单组，再拖出标签。",
        );
        return;
    }
    let document = document(shell, target);
    let capture = || -> Result<_, String> {
        match document.as_ref() {
            Some(doc)
                if doc.editable_body_ready()
                    && !doc.gate.busy()
                    && doc.pending_mode.get().is_none() =>
            {
                let disk = doc
                    .path
                    .get()
                    .as_deref()
                    .map(NamedFile::capture)
                    .transpose()
                    .map_err(|error| error.to_string())?;
                let snapshot = doc.gate.selection_view().snapshot()?;
                let state = EditorHandoff::capture(doc)?;
                let stamp = DocumentStamp {
                    revision: snapshot.revision,
                    view_epoch: snapshot.view_epoch,
                    path: doc.path.get(),
                    language: doc.language_mode.get(),
                    view: state.view.clone(),
                };
                Ok((Payload::Document { file: disk, state }, Some(stamp)))
            }
            None if target == Target::Settings => {
                Ok((Payload::Settings(shell.settings_view.handoff()?), None))
            }
            _ => Err("请先载入全文并完成当前编辑。".into()),
        }
    };
    let (payload, stamp) = match capture() {
        Ok(capture) => capture,
        Err(error) => {
            failure(shell, error);
            return;
        }
    };
    let expected_settings = match &payload {
        Payload::Settings(settings) => Some(settings.clone()),
        _ => None,
    };
    shell.handoff_pending.set(true);
    if expected_settings.is_some() {
        shell.settings_view.set_transfer_pending(true);
    }
    shell.notice.set("正在把标签移到新窗口…".into());
    let shell = shell.clone();
    shell.owner.run(|| {
        let shell = shell.clone();
        spawn(async move {
            let is_unchanged = || {
                if let Some(origin) = &document {
                    document_in_shell(&shell, target, origin, stamp.as_ref())
                } else {
                    tab_actions::exists(&shell, target)
                        && expected_settings.as_ref().is_some_and(|settings| {
                            shell
                                .settings_view
                                .handoff()
                                .is_ok_and(|now| &now == settings)
                        })
                }
            };
            let started = blocking(move || {
                let offer = Offer::create(&payload)?;
                let child = Command::new(std::env::current_exe()?)
                    .arg(format!("{FLAG}{}", offer.token()))
                    .spawn()?;
                Ok::<_, io::Error>((offer, child))
            })
            .await;
            let result = match started {
                Ok(Ok((offer, mut child))) => {
                    let deadline = Instant::now() + HANDOFF_DEADLINE;
                    let sent = async {
                        wait_for(deadline, &mut child, is_unchanged, || offer.acknowledged())
                            .await?;
                        offer.commit()?;
                        wait_for(deadline, &mut child, is_unchanged, || offer.accepted()).await?;
                        offer.release()?;
                        wait_for(deadline, &mut child, is_unchanged, || offer.completed()).await?;
                        offer.acknowledge_completion()
                    }
                    .await;
                    if sent.is_err() {
                        let _ = offer.abort();
                        let _ = std::thread::Builder::new()
                            .name("tab-handoff-cleanup".into())
                            .spawn(move || {
                                if child.wait().is_ok() {
                                    let _ = offer.reclaim_after_receiver_exit();
                                }
                            });
                    }
                    sent
                }
                Ok(Err(error)) => Err(error),
                Err(error) => Err(io::Error::other(error)),
            };
            shell.handoff_pending.set(false);
            if result.is_ok() {
                retire_source(&shell, target);
            }
            if expected_settings.is_some() {
                shell.settings_view.set_transfer_pending(false);
            }
            match result {
                Ok(()) => shell.notice.set("已移到新窗口".into()),
                Err(error) => failure(&shell, error),
            }
            if shell.settings_active() {
                let _ = next_frame().await;
                if shell.settings_active() && !shell.handoff_pending.get_untracked() {
                    shell.settings_view.focus_after_handoff();
                }
            } else {
                shell.restore_editor_focus();
            }
        });
    });
}

fn document_in_shell(
    shell: &Shell,
    target: Target,
    origin: &Rc<Document>,
    stamp: Option<&DocumentStamp>,
) -> bool {
    let Some(stamp) = stamp else { return false };
    !has_other_view(shell, target)
        && document(shell, target).is_some_and(|active| Rc::ptr_eq(&active, origin))
        && stamp.path == origin.path.get()
        && stamp.language == origin.language_mode.get()
        && stamp.view == session_recovery::EditorView::capture(origin)
        && origin.gate.selection_view().snapshot().is_ok_and(|state| {
            (stamp.revision, stamp.view_epoch) == (state.revision, state.view_epoch)
        })
}

pub(super) fn receive(shell: &Rc<Shell>, token: &str) {
    let Some(token) = Token::parse(token) else {
        return;
    };
    shell.handoff_pending.set(true);
    let shell = shell.clone();
    shell.owner.run(|| {
        let shell = shell.clone();
        spawn(async move {
            let result = receive_inner(&shell, token).await;
            if result.is_ok() {
                shell.handoff_pending.set(false);
                shell.settings_view.set_transfer_pending(false);
                if shell.settings_active() {
                    let _ = next_frame().await;
                    if shell.settings_active() && !shell.handoff_pending.get_untracked() {
                        shell.settings_view.focus_after_handoff();
                    }
                } else {
                    shell.restore_editor_focus();
                }
                session_recovery::checkpoint(&shell, true);
                return;
            }
            if let Err(error) = result {
                log::warn!("tab handoff receiver: {error}");
                if let Some(doc) = shell.current() {
                    let _ = session_recovery::remove_closed_tab(&shell, doc.id);
                }
            }
            shell.window.close();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static DOCUMENT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        static ATTACHED: Cell<bool> = const { Cell::new(false) };
        static MOUNT_RICH: Cell<bool> = const { Cell::new(false) };
        static MOUNT_PROBE: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
    }

    #[component]
    fn HandoffMountFixture() -> impl IntoElement {
        let rich = MOUNT_RICH.get();
        let shell = Shell::new();
        let source = "# mount proof\n\n收稿\n\n".repeat(60);
        let doc = shell.add_with_mode(
            NativeView::fixture(&source),
            Some(r"C:\texzi-test\receiving.md".into()),
            Some(rich),
        );
        assert!(!mounted(&shell, Some(&doc)));
        MOUNT_PROBE.with(|probe| probe.replace(Some((shell.clone(), doc))));
        super::super::groups(shell)
    }

    #[test]
    fn transferred_document_is_ready_only_after_its_source_or_rich_editor_mounts() {
        use nsh_core::{
            ApproxTextEngine, Core, EventKind, Op,
            element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
            platform::Os,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime_guard = runtime.enter();
        let size = Size::new(px(800.0), px(600.0));
        for rich in [false, true] {
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(Environment {
                os: Os::Windows,
                window: size,
                ..Default::default()
            });
            MOUNT_RICH.set(rich);
            core.mount_root(&Root::new::<HandoffMountFixture>(|| ()));
            for _ in 0..12 {
                core.run_component_tasks();
                core.run_frame(Instant::now());
                let _ = core.commit();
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
            }
            let (shell, doc) =
                MOUNT_PROBE.with(|probe| probe.take().expect("destination document"));
            let result = Rc::new(Cell::new(None));
            let readback = result.clone();
            core.apply(Op::Rust(RustOp {
                call: 1,
                run: RustCall::Op(Box::new(move |_| {
                    readback.set(Some((
                        doc.displayed_rich(),
                        doc.body.node().is_some(),
                        mounted(&shell, Some(&doc)),
                    )));
                    if rich {
                        let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
                        editor.set_selection(3, 8);
                        editor.set_scroll_top(96.0);
                    } else {
                        let editor = doc.reference.api::<EditorApi>().unwrap();
                        editor.set_selections(vec![nsh_base::editor::EditorSelection {
                            anchor: nsh_base::editor::EditorPosition::new(0, 3),
                            head: nsh_base::editor::EditorPosition::new(0, 8),
                        }]);
                        editor.set_scroll_offset(point(px(0.0), px(96.0)));
                    }
                    let selection = doc.gate.recovery_selection().unwrap();
                    let moved = EditorHandoff::capture(&doc).unwrap();
                    assert!(moved.view.has_scroll());
                    let wire = serde_json::to_vec(&moved).unwrap();
                    let moved = serde_json::from_slice::<EditorHandoff>(&wire).unwrap();
                    let attached = moved.attach(&Shell::new(), None, None).unwrap();
                    assert_eq!(attached.retained_scroll.get(), Some((rich, 0.0, 96.0)));
                    assert_eq!(attached.gate.recovery_selection().unwrap(), selection);
                    assert_eq!(
                        attached.source.current_body().unwrap().to_utf8(),
                        doc.source.current_body().unwrap().to_utf8()
                    );
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
            assert_eq!(result.get(), Some((rich, true, true)));
        }
    }

    #[component]
    fn PairedHandoffFixture() -> impl IntoElement {
        let shell = Shell::new();
        let doc = shell.add_with_mode(NativeView::fixture("# 保持原样\n"), None, Some(false));
        let paired = shell.mount_split(&doc, false).unwrap();
        assert_eq!(doc.id, paired.id);
        for target in [Target::Document(doc.id), Target::Secondary(doc.id)] {
            assert!(has_other_view(&shell, target));
            send(&shell, target);
            assert!(!shell.handoff_pending.get());
            assert!(shell.notice.get().contains("先合并为单组"));
            assert!(
                shell
                    .primary()
                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
            );
            assert!(
                shell
                    .split
                    .get()
                    .is_some_and(|current| Rc::ptr_eq(&current, &paired))
            );
            assert_eq!(
                doc.source.snapshot().unwrap().rope.to_string(),
                "# 保持原样\n"
            );
        }
        ATTACHED.set(true);
        view()
    }

    #[test]
    fn same_document_in_two_panes_refuses_detach_without_retiring_either_view() {
        let window = size(px(800.0), px(600.0));
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, window);
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        ATTACHED.set(false);
        core.mount_root(&nsh_core::element::Root::new::<PairedHandoffFixture>(|| ()));
        let _ = core.commit();
        assert!(ATTACHED.get());
    }

    #[component]
    fn HandoffFixture() -> impl IntoElement {
        let path = DOCUMENT.with(|document| document.borrow().clone().unwrap());
        let source_shell = Shell::new();
        let doc = source_shell
            .open_canonical_with_view(path.clone(), None)
            .unwrap();
        doc.gate.to_source();
        let before = doc.source.snapshot().unwrap();
        let edit = doc
            .source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(0..0, "草稿 ".into())],
                ExternalSelections {
                    ranges: vec![(7, 7)],
                    primary: 0,
                },
                nsh_base::editor::ExternalEditKind::Typing,
            )
            .unwrap();
        doc.wrap.set(Some(false));
        doc.tab_size.set(Some(6));
        doc.page_zoom.restore_percent(150);
        let expected = doc.source.current_body().unwrap().to_utf8();
        let state = EditorHandoff::capture(&doc).unwrap();
        let moved =
            serde_json::from_slice::<EditorHandoff>(&serde_json::to_vec(&state).unwrap()).unwrap();
        let alias = path.canonicalize().unwrap();
        let reopened = source_shell
            .open_canonical_with_view(alias.clone(), None)
            .unwrap();
        assert!(Rc::ptr_eq(&reopened, &doc));
        let destination = Shell::new();
        let child = moved
            .attach(
                &destination,
                Some(alias.clone()),
                Some(FileSource::open(&alias).unwrap()),
            )
            .unwrap();
        assert_eq!(child.source.current_body().unwrap().to_utf8(), expected);
        assert_eq!(
            child.source.snapshot().unwrap().selections.ranges,
            edit.snapshot.selections.ranges
        );
        assert_eq!(
            child.source.recovery_format().0,
            doc.source.recovery_format().0
        );
        assert_eq!(child.page_zoom.percent(), 150);
        assert_eq!(child.wrap.get(), Some(false));
        assert_eq!(child.tab_size.get(), Some(6));
        assert!(child.needs_close_confirmation());
        ATTACHED.set(true);
        view()
    }

    #[test]
    fn dirty_handoff_rebuilds_bom_mixed_eol_while_preserving_disk_bytes_and_source_selection() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("texzi transfer 中文 {nonce}.md"));
        let original = b"\xef\xbb\xbf# title\r\n\nbody";
        std::fs::write(&path, original).unwrap();
        DOCUMENT.with(|stored| *stored.borrow_mut() = Some(path.clone()));
        ATTACHED.set(false);
        let size = Size::new(px(335.0), px(240.0));
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, size);
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&nsh_core::element::Root::new::<HandoffFixture>(|| ()));
        for _ in 0..4 {
            core.run_component_tasks();
            let _ = core.commit();
        }
        let attached = ATTACHED.get();
        drop(core);
        DOCUMENT.with(|stored| stored.borrow_mut().take());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_file(path).unwrap();
        assert!(attached);
    }

    #[test]
    fn named_handoff_rejects_a_replacement_even_with_identical_bytes() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("texzi-tab-identity-{nonce}"));
        std::fs::create_dir(&directory).unwrap();
        let document = directory.join("中文 handoff.md");
        let displaced = directory.join("original.md");
        let bytes = b"\xef\xbb\xbf# title\r\n\nbody";
        std::fs::write(&document, bytes).unwrap();
        let named = NamedFile::capture(&document).unwrap();
        assert!(named.open().unwrap().1.verify_path(&document).is_ok());

        std::fs::rename(&document, &displaced).unwrap();
        std::fs::write(&document, bytes).unwrap();
        assert!(named.open().is_err());
        assert_eq!(std::fs::read(&document).unwrap(), bytes);
        assert_eq!(std::fs::read(&displaced).unwrap(), bytes);
        std::fs::remove_file(document).unwrap();
        std::fs::remove_file(displaced).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}

async fn receive_inner(shell: &Rc<Shell>, token: Token) -> Result<(), String> {
    let claim = Claim::<Payload>::open(token).map_err(|error| error.to_string())?;
    let expected = match claim.payload() {
        Payload::Document { file, state } => {
            let (path, pinned) = match file {
                Some(file) => {
                    let (path, pinned) = file.open().map_err(|error| error.to_string())?;
                    (Some(path), Some(pinned))
                }
                None => (None, None),
            };
            let doc = state.attach(shell, path, pinned)?;
            shell.docs.set(vec![doc.clone()]);
            shell.active.set(doc.id);
            Some(doc)
        }
        Payload::Settings(state) => {
            shell.settings_view.set_transfer_pending(true);
            if !shell.settings_view.receive_handoff(state) {
                return Err("设置标签状态无效".into());
            }
            shell.settings_tab.set(SettingsTab::Active);
            None
        }
    };
    let deadline = Instant::now() + HANDOFF_DEADLINE;
    while !mounted(shell, expected.as_ref()) {
        if Instant::now() >= deadline {
            return Err("接收标签未能挂载".into());
        }
        let _ = next_frame().await;
    }
    if let (Some(doc), Payload::Document { state, .. }) = (&expected, claim.payload()) {
        state.view.restore_reading_anchor(doc);
    }
    claim.acknowledge().map_err(|error| error.to_string())?;
    let mut accepted = false;
    let mut completed = false;
    loop {
        match claim.decision().map_err(|error| error.to_string())? {
            Decision::Abort => {
                if completed && let Some(doc) = &expected {
                    let _ = session_recovery::remove_closed_tab(shell, doc.id);
                }
                let _ = claim.finish();
                return Err("原窗口已取消交接".into());
            }
            Decision::Commit if !accepted => {
                if !mounted(shell, expected.as_ref()) {
                    return Err("接收标签已失效".into());
                }
                claim.accept().map_err(|error| error.to_string())?;
                accepted = true;
            }
            Decision::Commit
                if !completed && claim.released().map_err(|error| error.to_string())? =>
            {
                if expected
                    .as_ref()
                    .is_some_and(|doc| doc.needs_close_confirmation())
                    && session_recovery::can_keep_drafts(shell)
                {
                    session_recovery::finish_retaining_drafts(shell)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                claim.complete().map_err(|error| error.to_string())?;
                completed = true;
            }
            Decision::Commit
                if completed
                    && claim
                        .completion_acknowledged()
                        .map_err(|error| error.to_string())? =>
            {
                let _ = claim.finish();
                return Ok(());
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err("原窗口未完成交接".into());
        }
        let _ = next_frame().await;
    }
}
