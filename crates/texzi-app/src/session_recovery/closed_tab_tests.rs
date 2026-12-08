//! Single-tab close through the mounted Shell, its dialog bridge, and Disk.
use super::*;
use crate::app_shell::bind_shell_shortcuts;
use nsh_base::editor::ExternalEditKind;
use nsh_core::{
    ApproxTextEngine, Command as CoreCommand, Core, EventKind, EventPayload, MountItem, Op,
    PayloadValue, ROOT_ID, Size,
    element::{Environment, Root, RustCall, RustOp, ToJs},
    keymap::{Keymap, Keystroke},
    platform::Os,
};
use std::{ffi::OsStr, time::Instant};

const A: &str = "A.txt";
const B: &str = "B.txt";
const NEIGHBOR: &str = "neighbor.txt";
const A_ORIGINAL: &str = "A original\r\nline two\n";
const B_ORIGINAL: &str = "B original\n";
const NEIGHBOR_ORIGINAL: &str = "on disk only\r\n";
const A_CHANGE: &str = "草稿甲：";
const B_CHANGE: &str = "草稿乙：";
const RECORD_ID: &str = "730";

struct Fixture {
    folder: PathBuf,
    disk: Arc<Disk>,
    capture: Rc<RefCell<Option<Rc<Shell>>>>,
    unsaved: bool,
}

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
}

#[component]
fn CloseTabWorkbench() -> impl IntoElement {
    let Fixture {
        folder,
        disk,
        capture,
        unsaved,
    } = FIXTURE.with(|fixture| fixture.take().unwrap());
    let shell = Shell::new();
    assert!(enabled(&shell));
    let startup = shell.current().expect("startup blank");
    assert!(startup.path.get().is_none() && !startup.needs_close_confirmation());
    for (name, edit) in [(A, A_CHANGE), (B, B_CHANGE), (NEIGHBOR, "")] {
        let path = folder.join(name).canonicalize().unwrap();
        let source = NativeView::open_file(&path).unwrap();
        let doc = shell.add_with_mode(source, Some(path), Some(false));
        if unsaved && !edit.is_empty() {
            let snapshot = doc.source.snapshot().unwrap();
            doc.source
                .edit(
                    snapshot.revision,
                    snapshot.view_epoch,
                    vec![(0..0, edit.into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(edit.len(), edit.len())],
                    },
                    ExternalEditKind::Other,
                )
                .unwrap();
        }
    }
    shell.remove_tab(startup.id, super::super::CloseHistory::Forget);
    shell.activate_primary(tab(&shell, B).id);
    let (signature, bodies) = collect(&shell, true);
    write_snapshot(&disk, 1, signature.0, bodies, unsaved).unwrap();
    let session = Rc::new(Session::new(disk));
    session.sequence.set(1);
    shell.session.replace(Some(session));
    let commands = shell.clone();
    bind_shell_shortcuts(Rc::new(move |id| commands.run(id)));
    capture.replace(Some(shell));
    view()
}

fn tab(shell: &Shell, name: &str) -> Rc<Document> {
    shell.docs.with(|docs| {
        docs.iter()
            .find(|doc| {
                doc.path.get().as_deref().and_then(Path::file_name) == Some(OsStr::new(name))
            })
            .unwrap_or_else(|| panic!("missing {name}"))
            .clone()
    })
}

fn tabs(shell: &Shell) -> Vec<(String, Vec<u8>, bool)> {
    shell.docs.with(|docs| {
        docs.iter()
            .map(|doc| {
                let name = doc
                    .path
                    .get()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into();
                let body = doc.source.current_body().unwrap().to_utf8();
                (name, body, doc.source.is_dirty().unwrap())
            })
            .collect()
    })
}

fn draft_at(record: &WindowRecord, name: &str) -> Option<String> {
    record.tabs.iter().find_map(|tab| {
        let path = tab.path.as_ref()?.to_path();
        if path.file_name()? != OsStr::new(name) {
            return None;
        }
        Some(tab.draft.as_ref()?.text.to_string())
    })
}

fn has_tab(record: &WindowRecord, name: &str) -> bool {
    record.tabs.iter().any(|tab| {
        tab.path
            .as_ref()
            .is_some_and(|path| path.to_path().file_name() == Some(OsStr::new(name)))
    })
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let record = self.0.join(format!("{RECORD_ID}.json"));
        let temporary = record.with_extension("tmp");
        if temporary.is_dir() {
            let _ = fs::remove_dir(temporary);
        } else {
            let _ = fs::remove_file(temporary);
        }
        for name in [A, B, NEIGHBOR] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_file(record.with_extension("lock"));
        let _ = fs::remove_file(record);
        let _ = fs::remove_dir(&self.0);
    }
}

struct Workbench {
    core: Core<ApproxTextEngine>,
    _runtime: tokio::runtime::Runtime,
    shell: Rc<Shell>,
    disk: Arc<Disk>,
    keys: Option<Arc<Keymap>>,
    folder: Directory,
}

impl Workbench {
    fn new() -> Self {
        Self::with_drafts(true)
    }

    fn with_drafts(unsaved: bool) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("texzi-close-tab-{}-{unique}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let folder = Directory(path);
        for (name, bytes) in [
            (A, A_ORIGINAL),
            (B, B_ORIGINAL),
            (NEIGHBOR, NEIGHBOR_ORIGINAL),
        ] {
            fs::write(folder.0.join(name), bytes).unwrap();
        }
        let disk = Disk::claim(&folder.0, RECORD_ID).unwrap().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let size = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            window: size,
            os: Os::Windows,
            file_requests: true,
            ..Default::default()
        });
        let capture = Rc::new(RefCell::new(None));
        FIXTURE.with(|slot| {
            slot.replace(Some(Fixture {
                folder: folder.0.clone(),
                disk: disk.clone(),
                capture: capture.clone(),
                unsaved,
            }));
        });
        core.mount_root(&Root::new::<CloseTabWorkbench>(|| ()));
        core.run_component_tasks();
        let initial = core.commit().unwrap();
        let keys = initial.items.into_iter().find_map(|item| match item {
            MountItem::Keymap(keys) => Some(keys),
            _ => None,
        });
        Self {
            core,
            _runtime: runtime,
            shell: capture.take().unwrap(),
            disk,
            keys,
            folder,
        }
    }

    fn in_shell<T: 'static>(&mut self, action: impl FnOnce(&Rc<Shell>) -> T + 'static) -> T {
        let shell = self.shell.clone();
        let result = Rc::new(RefCell::new(None));
        let output = result.clone();
        let action = RefCell::new(Some(action));
        self.core
            .apply(Op::Rust(RustOp {
                call: 1,
                run: RustCall::Op(Box::new(move |_| {
                    output.replace(Some(action.take().unwrap()(&shell)));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
        result.take().unwrap()
    }

    fn pump(&mut self) -> Vec<CoreCommand> {
        self.core.run_component_tasks();
        let Some(batch) = self.core.commit() else {
            return Vec::new();
        };
        batch
            .items
            .into_iter()
            .filter_map(|item| match item {
                MountItem::Keymap(keys) => {
                    self.keys = Some(keys);
                    None
                }
                MountItem::Command { command, .. } => Some(command),
                _ => None,
            })
            .collect()
    }

    fn await_dialog(&mut self, title: &str, description: Option<&str>) -> (u32, Vec<String>) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            for command in self.pump() {
                if let CoreCommand::Dialog(dialog) = command {
                    assert!(
                        dialog
                            .title
                            .as_deref()
                            .unwrap_or_default()
                            .starts_with(title)
                    );
                    if let Some(description) = description {
                        assert_eq!(dialog.message.as_deref(), Some(description));
                    }
                    return (
                        dialog.id,
                        dialog
                            .buttons
                            .iter()
                            .map(|button| button.text.clone())
                            .collect(),
                    );
                }
            }
            assert!(Instant::now() < deadline, "dialog never arrived: {title}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn choose(&mut self, (id, buttons): (u32, Vec<String>), label: &str) {
        let index = buttons.iter().position(|name| name == label).expect(label);
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::Dialog,
            &EventPayload::Map(vec![
                ("id", PayloadValue::Number(id as f64)),
                ("index", PayloadValue::Number(index as f64)),
            ])
        ));
    }

    fn close_a(&mut self) -> (u32, Vec<String>) {
        self.in_shell(|shell| shell.close_tab(tab(shell, A).id));
        let dialog = self.await_dialog(
            "关闭前保留未保存内容",
            Some("A.txt\n可以将修改保留为恢复草稿，或放弃修改。"),
        );
        for label in ["继续编辑", "放弃并关闭", "保留草稿并关闭"] {
            assert!(dialog.1.iter().any(|button| button == label));
        }
        dialog
    }

    fn await_settled(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let _ = self.pump();
            if self.in_shell(|shell| {
                let session = shell.session.borrow();
                let session = session.as_ref().unwrap();
                !shell.modal.get() && !session.closing_with_drafts.get() && !session.writing.get()
            }) {
                return;
            }
            assert!(Instant::now() < deadline, "close/checkpoint did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn reopen_shortcut(&mut self) {
        let _ = self.pump();
        let key = Keystroke::parse_with("ctrl+shift+t", false).unwrap();
        let binding = self
            .keys
            .as_ref()
            .unwrap()
            .find(key, true, false)
            .fired()
            .unwrap();
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64))
        ));
        self.await_settled();
    }

    fn assert_original_files(&self) {
        for (name, original) in [
            (A, A_ORIGINAL),
            (B, B_ORIGINAL),
            (NEIGHBOR, NEIGHBOR_ORIGINAL),
        ] {
            assert_eq!(
                fs::read(self.folder.0.join(name)).unwrap(),
                original.as_bytes()
            );
        }
    }

    fn finish_update_checkpoint(&mut self) {
        let completed = Rc::<RefCell<Option<io::Result<()>>>>::default();
        let output = completed.clone();
        self.in_shell(move |shell| {
            let target = shell.clone();
            shell.owner.run(|| {
                spawn(async move {
                    output.replace(Some(finish_for_update(&target).await));
                })
            });
        });
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let _ = self.pump();
            if let Some(result) = completed.take() {
                result.unwrap();
                break;
            }
            assert!(Instant::now() < deadline, "update snapshot did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn update_checkpoint_keeps_clean_tabs_and_exact_drafts_with_ordinary_recovery_disabled() {
    for unsaved in [false, true] {
        let mut workbench = Workbench::with_drafts(unsaved);
        let expected_active = workbench.in_shell(|shell| {
            assert!(
                shell
                    .settings
                    .apply(settings::RESTORE, None, Some(false.into()))
            );
            assert!(!enabled(shell));
            assert_eq!(update_window(shell).unwrap(), RECORD_ID);
            tab(shell, B).id
        });
        workbench.finish_update_checkpoint();
        let record = workbench.disk.read().unwrap();
        assert_eq!(record.active, expected_active);
        assert!(has_tab(&record, A) && has_tab(&record, B) && has_tab(&record, NEIGHBOR));
        assert_eq!(
            draft_at(&record, A),
            unsaved.then(|| format!("{A_CHANGE}{A_ORIGINAL}"))
        );
        assert_eq!(
            draft_at(&record, B),
            unsaved.then(|| format!("{B_CHANGE}{B_ORIGINAL}"))
        );
        assert!(draft_at(&record, NEIGHBOR).is_none());
        workbench.assert_original_files();
    }
}

#[test]
fn interrupted_update_reopens_the_durable_workspace_without_a_receipt() {
    use super::super::updates::attempt_recovery_target;
    use crate::settings::UpdateAttempt;

    let mut workbench = Workbench::new();
    let (window, expected, active) = workbench.in_shell(|shell| {
        assert!(
            shell
                .settings
                .apply(settings::RESTORE, None, Some(false.into()))
        );
        assert!(!enabled(shell));
        let first = tab(shell, A);
        let snapshot = first.source.snapshot().unwrap();
        let extra = "交接前最后一笔：";
        first
            .source
            .edit(
                snapshot.revision,
                snapshot.view_epoch,
                vec![(0..0, extra.into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(extra.len(), extra.len())],
                },
                ExternalEditKind::Other,
            )
            .unwrap();
        (update_window(shell).unwrap(), tabs(shell), tab(shell, B).id)
    });
    assert_eq!(
        draft_at(&workbench.disk.read().unwrap(), A),
        Some(format!("{A_CHANGE}{A_ORIGINAL}"))
    );
    workbench.finish_update_checkpoint();
    let checkpoint = workbench.disk.read().unwrap();
    assert_eq!(checkpoint.active, active);
    assert!(
        draft_at(&checkpoint, A)
            .unwrap()
            .starts_with("交接前最后一笔：")
    );
    workbench.assert_original_files();
    let serial = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let family = "Texzi.UpdateLab_checkpoint";
    let attempt = UpdateAttempt {
        staging_directory: format!("texzi-update-{}-{serial}-0", std::process::id()),
        version: [0, 6, 1, 0],
        started: 0,
        family: family.into(),
        window,
        worker_pid: std::process::id(),
        worker_created: u64::MAX,
        helper: format!("texzi-update-{}-0.exe", std::process::id()),
    };
    let Workbench {
        core,
        _runtime,
        shell,
        disk,
        folder,
        ..
    } = workbench;
    drop(core);
    drop(shell);
    drop(disk);
    drop(_runtime);
    let target = attempt_recovery_target(&attempt, family);
    assert_eq!(
        target,
        Some(RECORD_ID),
        "a stopped helper left no install receipt, but the update workspace is durable"
    );
    let startup =
        select_application_startup(&folder.0, &StartupMode::RestoreAll, false, target).unwrap();
    let mut reopened = Workbench::with_drafts(false);
    let (loaded, active) = reopened.in_shell(move |shell| {
        shell
            .session
            .replace(Some(Rc::new(Session::new(startup.disk))));
        restore(shell, startup.record.expect("claim the exact saved window"));
        let active = shell
            .current()
            .unwrap()
            .path
            .get()
            .unwrap()
            .file_name()
            .unwrap()
            .to_owned();
        (tabs(shell), active)
    });
    assert_eq!(loaded, expected);
    assert_eq!(active, B);
    for (name, original) in [
        (A, A_ORIGINAL),
        (B, B_ORIGINAL),
        (NEIGHBOR, NEIGHBOR_ORIGINAL),
    ] {
        assert_eq!(fs::read(folder.0.join(name)).unwrap(), original.as_bytes());
    }
}

#[test]
fn continue_then_keep_only_closes_the_chosen_tab_and_survives_a_checkpoint() {
    let mut workbench = Workbench::new();
    let initial = workbench.in_shell(|shell| tabs(shell));
    let before = fs::read(&workbench.disk.path).unwrap();
    let dialog = workbench.close_a();
    workbench.choose(dialog, "继续编辑");
    workbench.await_settled();
    assert_eq!(workbench.in_shell(|shell| tabs(shell)), initial);
    assert_eq!(fs::read(&workbench.disk.path).unwrap(), before);
    assert!(workbench.in_shell(|shell| shell.current().unwrap().id == tab(shell, B).id));

    let dialog = workbench.close_a();
    workbench.choose(dialog, "保留草稿并关闭");
    workbench.await_settled();
    assert_eq!(workbench.in_shell(|shell| tabs(shell)), initial[1..]);

    let before_next = *workbench.disk.committed.lock().unwrap();
    workbench.in_shell(|shell| checkpoint(shell, true));
    workbench.await_settled();
    assert!(*workbench.disk.committed.lock().unwrap() > before_next);
    let record = workbench.disk.read().unwrap();
    assert_eq!(
        draft_at(&record, A),
        Some(format!("{A_CHANGE}{A_ORIGINAL}"))
    );
    assert_eq!(
        draft_at(&record, B),
        Some(format!("{B_CHANGE}{B_ORIGINAL}"))
    );
    assert_eq!(draft_at(&record, NEIGHBOR), None);
    assert!(has_tab(&record, NEIGHBOR));
    let recovered = workbench.in_shell(move |_| {
        let shell = Shell::new();
        restore(&shell, record);
        tabs(&shell)
    });
    assert_eq!(recovered.len(), initial.len());
    for expected in initial {
        assert!(recovered.contains(&expected), "{recovered:?}");
    }
    workbench.assert_original_files();
}

#[test]
fn discard_excludes_the_draft_from_the_record_and_the_real_reopen_shortcut() {
    let mut workbench = Workbench::new();
    let original = workbench.in_shell(|shell| tabs(shell));
    workbench.in_shell(|shell| shell.close_tab(tab(shell, NEIGHBOR).id));
    workbench.await_settled();
    let dialog = workbench.close_a();
    workbench.choose(dialog, "放弃并关闭");
    workbench.await_settled();
    assert_eq!(workbench.in_shell(|shell| tabs(shell)), original[1..2]);
    let record = workbench.disk.read().unwrap();
    assert!(!has_tab(&record, A));
    assert_eq!(
        draft_at(&record, B),
        Some(format!("{B_CHANGE}{B_ORIGINAL}"))
    );
    workbench.reopen_shortcut();
    assert_eq!(workbench.in_shell(|shell| tabs(shell)), original[1..]);
    workbench.assert_original_files();
}

#[test]
fn failed_real_recovery_write_keeps_the_two_live_drafts_and_neighbour_untouched() {
    let mut workbench = Workbench::new();
    let before = fs::read(&workbench.disk.path).unwrap();
    let initial = workbench.in_shell(|shell| tabs(shell));
    let temporary = workbench.disk.path.with_extension("tmp");
    fs::create_dir(&temporary).unwrap();
    let dialog = workbench.close_a();
    workbench.choose(dialog, "保留草稿并关闭");
    let failure = workbench.await_dialog("无法关闭未保存标签", None);
    assert_eq!(workbench.in_shell(|shell| tabs(shell)), initial);
    assert_eq!(fs::read(&workbench.disk.path).unwrap(), before);
    assert!(workbench.in_shell(|shell| {
        shell
            .session
            .borrow()
            .as_ref()
            .unwrap()
            .retained
            .borrow()
            .is_empty()
    }));
    workbench.choose(failure, "知道了");
    workbench.await_settled();
    fs::remove_dir(temporary).unwrap();
    workbench.assert_original_files();
}
