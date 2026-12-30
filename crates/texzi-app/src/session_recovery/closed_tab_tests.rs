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
        let deadline = Instant::now() + Duration::from_secs(12);
        while self.shell.reopening.get().is_some() {
            assert!(Instant::now() < deadline, "reopening did not finish");
            std::thread::sleep(Duration::from_millis(5));
            let _ = self.pump();
        }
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

    fn finish_update_checkpoint(&mut self) -> bool {
        let completed = Rc::<RefCell<Option<io::Result<bool>>>>::default();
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
                return result.unwrap();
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
        assert!(workbench.finish_update_checkpoint());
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
    interrupted_update_reopens_own_workspace(false);
}

#[test]
fn interrupted_update_reopens_own_workspace_despite_a_foreign_receipt() {
    interrupted_update_reopens_own_workspace(true);
}

fn interrupted_update_reopens_own_workspace(with_foreign_receipt: bool) {
    use super::super::updates::{
        InterruptedRecovery, RecoveryTarget, attempt_recovery_target,
        complete_interrupted_recovery, expired_attempt_can_retire,
    };
    use crate::{
        settings::{Settings, UpdateAttempt},
        update_deploy::{WorkerStatus, worker_status},
    };
    use std::{
        io::Read,
        os::windows::{io::AsRawHandle, process::CommandExt},
        process::Stdio,
    };
    use windows::Win32::{
        Foundation::{FILETIME, HANDLE},
        System::Threading::{CREATE_NO_WINDOW, GetProcessTimes},
    };

    const WAIT_PIPE: &str = "TEXZI_UPDATE_RECOVERY_FIXTURE_WAIT_PIPE";
    if std::env::var_os(WAIT_PIPE).is_some() {
        let _ = io::stdin().read(&mut [0]);
        return;
    }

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
    let checkpoint_written = workbench.finish_update_checkpoint();
    assert!(checkpoint_written);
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
    let mut worker = Command::new(std::env::current_exe().unwrap())
        .arg("interrupted_update_reopens_the_durable_workspace_without_a_receipt")
        .env(WAIT_PIPE, "1")
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe {
        GetProcessTimes(
            HANDLE(worker.as_raw_handle()),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .unwrap();
    let worker_created = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    let mut attempt = UpdateAttempt {
        staging_directory: format!("texzi-update-{}-{serial}-0", std::process::id()),
        version: [0, 6, 1, 0],
        started: 0,
        family: family.into(),
        window,
        worker_pid: worker.id(),
        worker_created,
        helper: format!("texzi-update-{}-0.exe", std::process::id()),
        checkpoint_written: Some(checkpoint_written),
    };
    let stage = std::env::temp_dir().join(&attempt.staging_directory);
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("texzi-update.msix"), b"staged artifact fixture").unwrap();
    let own_helper = stage.join(&attempt.helper);
    fs::write(&own_helper, b"helper artifact fixture").unwrap();
    let foreign = with_foreign_receipt.then(|| {
        let helper = format!("texzi-update-{}-1.exe", std::process::id());
        let foreign_helper = stage.join(&helper);
        fs::write(&foreign_helper, b"foreign helper fixture").unwrap();
        let receipt_path = stage.join(crate::update_deploy::RECEIPT);
        let receipt = serde_json::json!({
            "version": attempt.version, "family": family, "installed": false,
            "uncertain": false, "error": "Foreign deployment fixture", "helper": helper,
        });
        let receipt_bytes = serde_json::to_vec(&receipt).unwrap();
        fs::write(&receipt_path, &receipt_bytes).unwrap();
        (foreign_helper, receipt_path, receipt_bytes)
    });
    assert_eq!(
        worker_status(attempt.worker_pid, worker_created),
        WorkerStatus::Running
    );
    assert_eq!(attempt_recovery_target(&attempt, family), None);
    worker.kill().unwrap();
    assert!(!worker.wait().unwrap().success());
    assert_eq!(
        worker_status(attempt.worker_pid, worker_created),
        WorkerStatus::Exited
    );
    drop(worker);
    assert_eq!(
        worker_status(attempt.worker_pid, worker_created),
        WorkerStatus::Exited
    );
    assert_eq!(
        attempt_recovery_target(&attempt, "Texzi.Other_family"),
        None
    );
    attempt.checkpoint_written = Some(false);
    assert_eq!(attempt_recovery_target(&attempt, family), None);
    if with_foreign_receipt {
        assert!(!expired_attempt_can_retire(&attempt, family, 3_601, |_| {
            true
        }));
    }
    attempt.checkpoint_written = Some(true);
    attempt.worker_created = 0;
    assert_eq!(worker_status(attempt.worker_pid, 0), WorkerStatus::Unknown);
    assert_eq!(attempt_recovery_target(&attempt, family), None);
    attempt.worker_created = worker_created;
    if !with_foreign_receipt {
        let folder_path = &workbench.folder.0;
        let absent = |id: &str| checkpoint_absent(folder_path, id);
        let expired = 3600;
        let mut legacy = serde_json::to_value(&attempt).unwrap();
        legacy.as_object_mut().unwrap().remove("checkpoint_written");
        let mut legacy: UpdateAttempt = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.checkpoint_written, None);
        assert!(
            serde_json::to_value(&legacy)
                .unwrap()
                .get("checkpoint_written")
                .is_none()
        );
        assert_eq!(attempt_recovery_target(&legacy, family), Some(RECORD_ID));
        assert!(!expired_attempt_can_retire(
            &legacy, family, expired, absent
        ));
        assert!(!expired_attempt_can_retire(
            &attempt, family, expired, absent
        ));
        let missing_lease = Disk::claim(folder_path, "734").unwrap().unwrap();
        legacy.window = "734".into();
        assert!(!expired_attempt_can_retire(
            &legacy, family, expired, absent
        ));
        drop(missing_lease);
        assert!(!expired_attempt_can_retire(
            &legacy,
            family,
            expired - 1,
            absent
        ));
        assert!(!expired_attempt_can_retire(
            &legacy,
            "Texzi.Other_family",
            expired,
            absent
        ));
        assert!(expired_attempt_can_retire(&legacy, family, expired, absent));
        fs::write(folder_path.join("734.json"), b"corrupt recovery fixture").unwrap();
        assert!(!expired_attempt_can_retire(
            &legacy, family, expired, absent
        ));
        fs::remove_file(folder_path.join("734.json")).unwrap();
        legacy.checkpoint_written = Some(true);
        assert!(expired_attempt_can_retire(&legacy, family, expired, absent));
        fs::remove_file(folder_path.join("734.lock")).unwrap();
        let receipt_path = stage.join(crate::update_deploy::RECEIPT);
        let receipt = |installed, error| {
            serde_json::json!({
                "version": attempt.version, "family": family,
                "installed": installed, "uncertain": false, "error": error, "helper": attempt.helper,
            })
        };
        fs::write(&receipt_path, receipt(true, None::<&str>).to_string()).unwrap();
        assert_eq!(
            attempt_recovery_target(&attempt, family),
            None,
            "an installed receipt cannot be consumed from the unversioned test image"
        );
        fs::write(
            &receipt_path,
            receipt(false, Some("deployment rejected")).to_string(),
        )
        .unwrap();
        assert_eq!(attempt_recovery_target(&attempt, family), Some(RECORD_ID));
        fs::remove_file(receipt_path).unwrap();
    }

    let fixture_settings = workbench.folder.0.join("update-settings.json");
    let written_settings = fixture_settings.clone();
    workbench.in_shell(move |_| {
        let settings = Settings::update_fixture(written_settings);
        assert!(settings.apply(settings::RESTORE, None, Some(false.into())));
        settings
            .write_update_preferences(|state| state.awaiting_result = Some(attempt))
            .unwrap();
    });
    let read_settings = fixture_settings.clone();
    let target = workbench.in_shell(move |_| {
        let settings = Settings::update_fixture(read_settings);
        let attempt = settings.update_preferences().awaiting_result.unwrap();
        assert!(complete_interrupted_recovery(&settings, family, None).is_none());
        assert!(
            complete_interrupted_recovery(
                &settings,
                "Texzi.Other_family",
                Some(&RecoveryTarget::for_attempt(&attempt))
            )
            .is_none()
        );
        attempt_recovery_target(&attempt, family).map(str::to_owned)
    });
    let (held, claimed) = select_application_startup(
        &workbench.folder.0,
        &StartupMode::RestoreAll,
        false,
        target.as_deref(),
    )
    .unwrap();
    assert!(!claimed && held.record.is_none());
    let spare_lock = held.disk.path.with_extension("lock");
    drop(held);
    fs::remove_file(spare_lock).unwrap();
    assert!(stage.is_dir());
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
    for id in ["731", "732"] {
        let path = folder.0.join(format!("{id}.json"));
        if id == "732" {
            fs::write(&path, b"invalid recovery record").unwrap();
        }
        let (missing, claimed) =
            select_application_startup(&folder.0, &StartupMode::RestoreAll, false, Some(id))
                .unwrap();
        assert!(!claimed && missing.record.is_none());
        let fallback_lock = missing.disk.path.with_extension("lock");
        drop(missing);
        fs::remove_file(fallback_lock).unwrap();
        fs::remove_file(path.with_extension("lock")).unwrap();
        if path.is_file() {
            fs::remove_file(path).unwrap();
        }
    }
    let (startup, claimed) = select_application_startup(
        &folder.0,
        &StartupMode::RestoreAll,
        false,
        target.as_deref(),
    )
    .unwrap();
    assert!(
        claimed && startup.record.is_some() && startup.disk.path.ends_with("730.json"),
        "dead worker's checkpoint was skipped with ordinary recovery disabled (target={target:?})"
    );
    let mut reopened = Workbench::with_drafts(false);
    let settings_path = fixture_settings.clone();
    let staged_files = stage.clone();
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
        let settings = Settings::update_fixture(settings_path.clone());
        let attempt = settings.update_preferences().awaiting_result.unwrap();
        let selected = RecoveryTarget::for_attempt(&attempt);
        let mut wrong_attempt = attempt.clone();
        wrong_attempt.staging_directory.push('9');
        let wrong_stage = RecoveryTarget::for_attempt(&wrong_attempt);
        assert!(complete_interrupted_recovery(&settings, family, Some(&wrong_stage)).is_none());
        let settings_lock = settings_path.with_file_name("settings.lock");
        fs::remove_file(&settings_lock).unwrap();
        fs::create_dir(&settings_lock).unwrap();
        assert!(complete_interrupted_recovery(&settings, family, Some(&selected)).is_none());
        assert!(
            Settings::update_fixture(settings_path.clone())
                .update_preferences()
                .awaiting_result
                .is_some()
        );
        assert!(staged_files.is_dir());
        fs::remove_dir(settings_lock).unwrap();
        let expected = if with_foreign_receipt {
            InterruptedRecovery::OtherHelperReceipt
        } else {
            InterruptedRecovery::MissingReceipt
        };
        assert_eq!(
            complete_interrupted_recovery(&settings, family, Some(&selected)),
            Some(expected)
        );
        let reread = Settings::update_fixture(settings_path);
        assert!(reread.update_preferences().awaiting_result.is_none());
        assert_eq!(
            reread.effective(settings::RESTORE, None).0.as_bool(),
            Some(false)
        );
        assert!(complete_interrupted_recovery(&reread, family, Some(&selected)).is_none());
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
    if let Some((foreign_helper, receipt_path, receipt_bytes)) = foreign {
        let payload = stage.join("texzi-update.msix");
        assert_eq!(fs::read(&receipt_path).unwrap(), receipt_bytes);
        assert_eq!(fs::read(&own_helper).unwrap(), b"helper artifact fixture");
        assert_eq!(
            fs::read(&foreign_helper).unwrap(),
            b"foreign helper fixture"
        );
        assert_eq!(fs::read(&payload).unwrap(), b"staged artifact fixture");
        eprintln!(
            "Windows worker exited; checkpoint 730 restored two drafts while both helper files, the foreign receipt and package remained"
        );
        for file in [own_helper, foreign_helper, receipt_path, payload] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(stage).unwrap();
    } else {
        let deadline = Instant::now() + Duration::from_secs(12);
        while stage.exists() {
            assert!(
                Instant::now() < deadline,
                "only the claimed dead helper stage should be retired"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        eprintln!(
            "Windows worker was observed alive, terminated, and absent; exact checkpoint 730 restored two drafts and its stage was retired once"
        );
    }
    fs::remove_file(fixture_settings).unwrap();
    fs::remove_file(folder.0.join("settings.lock")).unwrap();
}

#[test]
fn update_receipt_waits_for_the_same_stage_and_claimed_window() {
    exercise_receipt(false);
}

#[test]
fn clean_older_installer_has_its_own_lease_without_reopening() {
    exercise_receipt(true);
}

fn exercise_receipt(clean: bool) {
    use super::super::updates::{
        RecoveryTarget, attempt_recovery_target, complete_interrupted_recovery, take_install_result,
    };
    use crate::settings::{Settings, UpdateAttempt};

    let mut workbench = Workbench::with_drafts(!clean);
    assert!(workbench.finish_update_checkpoint());
    let pid = std::process::id();
    let serial = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let family = "Texzi.UpdateLab_claim";
    let attempt = move |suffix| UpdateAttempt {
        staging_directory: format!("texzi-update-{pid}-{serial}-{suffix}"),
        version: [0, 6, 1, 0],
        started: 0,
        family: family.into(),
        window: RECORD_ID.into(),
        worker_pid: 0,
        worker_created: 0,
        helper: format!("texzi-update-{pid}-0.exe"),
        checkpoint_written: Some(true),
    };
    let exact = attempt(0);
    let stage = std::env::temp_dir().join(&exact.staging_directory);
    fs::create_dir(&stage).unwrap();
    let receipt = stage.join(crate::update_deploy::RECEIPT);
    let fixture_settings = workbench.folder.0.join("receipt-settings.json");
    let path = fixture_settings.clone();
    let folder = workbench.folder.0.clone();
    let receipt_path = receipt.clone();
    let (taken_late, taken_locked) = workbench.in_shell(move |_| {
        let settings = Settings::update_fixture(path);
        settings
            .write_update_preferences(|state| state.awaiting_result = Some(attempt(0)))
            .unwrap();
        let no_result = attempt_recovery_target(&exact, family);
        assert!(no_result.is_none());
        let late = select_application_startup(&folder, &StartupMode::RestoreAll, false, no_result)
            .unwrap();
        assert!(!late.1 && late.0.record.is_none());
        let late_lock = late.0.disk.path.with_extension("lock");
        drop(late);
        fs::remove_file(late_lock).unwrap();

        let write_result = |helper: &str| {
            fs::write(
                &receipt_path,
                serde_json::json!({
                    "version": exact.version, "family": family, "installed": false,
                    "uncertain": false, "error": "Known deployment failure", "helper": helper,
                })
                .to_string(),
            )
            .unwrap();
        };
        // The worker identity is unknown here. A valid-looking receipt from
        // another helper does not confer ownership of the saved window.
        write_result(&format!("texzi-update-{pid}-1.exe"));
        assert_eq!(
            attempt_recovery_target(&exact, family),
            None,
            "a different helper serial nominated the saved window"
        );
        assert!(Disk::claim(&folder, RECORD_ID).unwrap().is_none());
        let selected = RecoveryTarget::for_attempt(&exact);
        assert!(complete_interrupted_recovery(&settings, family, Some(&selected)).is_none());
        assert!(!take_install_result(
            &settings,
            &exact,
            Some(&selected),
            |id| checkpoint_absent(&folder, id),
        ));
        assert!(settings.update_preferences().awaiting_result.as_ref() == Some(&exact));
        assert!(receipt_path.is_file());
        write_result(&exact.helper);
        assert!(matches!(
            crate::update_deploy::read_result(
                &exact.staging_directory,
                exact.version,
                family,
                &exact.helper,
            ),
            crate::update_deploy::ReceiptRead::Matched(_)
        ));
        let absent = |id: &str| checkpoint_absent(&folder, id);
        let taken_late = take_install_result(&settings, &exact, None, absent);
        settings
            .write_update_preferences(|state| state.awaiting_result = Some(attempt(0)))
            .unwrap();

        let target = attempt_recovery_target(&exact, family);
        assert_eq!(target, Some(RECORD_ID));
        let locked =
            select_application_startup(&folder, &StartupMode::RestoreAll, false, target).unwrap();
        assert!(!locked.1 && locked.0.record.is_none());
        let fallback_lock = locked.0.disk.path.with_extension("lock");
        drop(locked);
        fs::remove_file(fallback_lock).unwrap();
        let taken_locked = take_install_result(&settings, &exact, None, absent);
        (taken_late, taken_locked)
    });
    assert!(
        !taken_late && !taken_locked,
        "a late result or a locked checkpoint consumed its exact recovery pointer: {taken_late}/{taken_locked}"
    );
    assert!(receipt.is_file());
    workbench.assert_original_files();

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
    let mut reopened = Workbench::with_drafts(false);
    let exact = attempt(0);
    let original = fs::read(folder.0.join("730.json")).unwrap();
    if clean {
        let mut newer: WindowRecord = serde_json::from_slice(&original).unwrap();
        newer.last_active_ns = Some(u64::MAX);
        fs::write(
            folder.0.join("731.json"),
            serde_json::to_vec(&newer).unwrap(),
        )
        .unwrap();
    }
    let (startup, claimed) =
        select_application_startup(&folder.0, &StartupMode::RestoreAll, clean, Some(RECORD_ID))
            .unwrap();
    assert!(claimed);
    if clean {
        assert!(startup.disk.path.ends_with("731.json"));
        assert!(startup.other_windows.is_empty());
        assert!(startup.receipt.as_ref().unwrap().path.ends_with("730.json"));
    }
    let lease = startup.receipt;
    let owner = startup.disk.clone();
    let path = fixture_settings.clone();
    let folder_path = folder.0.clone();
    let restored = reopened.in_shell(move |shell| {
        shell
            .session
            .replace(Some(Rc::new(Session::new(startup.disk))));
        restore(
            shell,
            startup.record.expect("claim named update checkpoint"),
        );
        let settings = Settings::update_fixture(path);
        let wrong = RecoveryTarget::for_attempt(&attempt(1));
        let absent = |id: &str| checkpoint_absent(&folder_path, id);
        assert!(!take_install_result(
            &settings,
            &exact,
            Some(&wrong),
            absent
        ));
        assert!(Disk::claim(&folder_path, RECORD_ID).unwrap().is_none());
        let selected = RecoveryTarget::for_attempt(&exact);
        assert!(take_install_result(
            &settings,
            &exact,
            Some(&selected),
            absent
        ));
        assert!(!take_install_result(
            &settings,
            &exact,
            Some(&selected),
            absent
        ));

        let mut no_checkpoint = attempt(2);
        no_checkpoint.checkpoint_written = Some(false);
        let persisted = no_checkpoint.clone();
        settings
            .write_update_preferences(|state| state.awaiting_result = Some(persisted))
            .unwrap();
        assert!(take_install_result(&settings, &no_checkpoint, None, absent));

        let mut legacy = attempt(3);
        legacy.checkpoint_written = None;
        let serialized = serde_json::to_value(&legacy).unwrap();
        assert_eq!(serialized["helper"].as_str(), Some(legacy.helper.as_str()));
        assert!(serialized.get("checkpoint_written").is_none());
        assert!(serde_json::from_value::<UpdateAttempt>(serialized).unwrap() == legacy);
        let persisted = legacy.clone();
        settings
            .write_update_preferences(|state| state.awaiting_result = Some(persisted))
            .unwrap();
        assert!(!take_install_result(&settings, &legacy, None, absent));
        assert!(settings.update_preferences().awaiting_result.is_some());
        legacy.window = "735".into();
        let persisted = legacy.clone();
        settings
            .write_update_preferences(|state| state.awaiting_result = Some(persisted))
            .unwrap();
        assert!(take_install_result(&settings, &legacy, None, absent));
        fs::remove_file(folder_path.join("735.lock")).unwrap();
        tabs(shell)
    });
    drop((lease, owner));
    if clean {
        assert_eq!(fs::read(folder.0.join("730.json")).unwrap(), original);
        assert!(Disk::claim(&folder.0, RECORD_ID).unwrap().is_some());
        fs::remove_file(folder.0.join("731.json")).unwrap();
        fs::remove_file(folder.0.join("731.lock")).unwrap();
    } else {
        assert!(restored.iter().any(|(name, bytes, dirty)| name == A
            && bytes == format!("{A_CHANGE}{A_ORIGINAL}").as_bytes()
            && *dirty));
        assert!(restored.iter().any(|(name, bytes, dirty)| name == B
            && bytes == format!("{B_CHANGE}{B_ORIGINAL}").as_bytes()
            && *dirty));
    }
    fs::remove_file(receipt).unwrap();
    fs::remove_dir(stage).unwrap();
    fs::remove_file(fixture_settings).unwrap();
    fs::remove_file(folder.0.join("settings.lock")).unwrap();
}

#[test]
fn locked_update_checkpoint_keeps_the_normal_restore_all_fallback() {
    let workbench = Workbench::new();
    let ordinary = Disk::claim(&workbench.folder.0, "733").unwrap().unwrap();
    let ordinary_record = workbench.disk.read().unwrap();
    ordinary.update(1, || Ok(Some(ordinary_record))).unwrap();
    drop(ordinary);
    let (selected, claimed) = select_application_startup(
        &workbench.folder.0,
        &StartupMode::RestoreAll,
        true,
        Some(RECORD_ID),
    )
    .unwrap();
    let selected_original = selected.disk.path.ends_with("733.json") && selected.record.is_some();
    let selected_lock = selected.disk.path.with_extension("lock");
    drop(selected);
    if !selected_original {
        fs::remove_file(selected_lock).unwrap();
    }
    fs::remove_file(workbench.folder.0.join("733.json")).unwrap();
    fs::remove_file(workbench.folder.0.join("733.lock")).unwrap();
    assert!(!claimed);
    assert!(
        selected_original,
        "the live update lease suppressed a different prior workspace"
    );
}

#[test]
fn toolbox_width_round_trips_while_a_legacy_window_keeps_its_sidebar_width() {
    let mut workbench = Workbench::with_drafts(false);
    let json_record = |disk: &Disk| -> serde_json::Value {
        serde_json::from_slice(&fs::read(&disk.path).unwrap()).unwrap()
    };
    let mut legacy = json_record(&workbench.disk);
    assert!(legacy.get("toolbox_width").is_none());
    legacy["sidebar_width"] = 296.0.into();
    fs::write(&workbench.disk.path, serde_json::to_vec(&legacy).unwrap()).unwrap();

    let old = workbench.disk.read().unwrap();
    let (signature, bodies) = workbench.in_shell(move |shell| {
        restore(shell, old);
        assert_eq!(shell.sidebar_width.get(), 296.0);
        assert_eq!(shell.toolbox_width.get(), None);
        collect(shell, false)
    });
    write_snapshot(&workbench.disk, 2, signature.0, bodies, false).unwrap();
    assert!(json_record(&workbench.disk).get("toolbox_width").is_none());

    let (signature, bodies) = workbench.in_shell(|shell| {
        shell.toolbox_width.set(Some(88.0));
        collect(shell, false)
    });
    write_snapshot(&workbench.disk, 3, signature.0, bodies, false).unwrap();
    let json = json_record(&workbench.disk);
    assert_eq!(json["toolbox_width"], 88.0);
    assert_eq!(json["sidebar_width"], 296.0);
    let saved = workbench.disk.read().unwrap();
    workbench.in_shell(move |_| {
        let reopened = Shell::new();
        restore(&reopened, saved.clone());
        assert_eq!(reopened.toolbox_width.get(), Some(88.0));
        assert_eq!(reopened.sidebar_width.get(), 296.0);
        for (width, expected) in [(80.0, 88.0), (600.0, 560.0)] {
            let mut record = saved.clone();
            record.toolbox_width = Some(width);
            record.sidebar_width = 600.0;
            restore(&reopened, record);
            assert_eq!(reopened.toolbox_width.get(), Some(expected));
            assert_eq!(reopened.sidebar_width.get(), 520.0);
        }
    });
    workbench.assert_original_files();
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
fn an_answer_about_closing_covers_only_the_changes_it_named() {
    let title = "关闭前保留未保存内容";
    let mut workbench = Workbench::new();
    let before = workbench.in_shell(|shell| {
        // Without a recovery record the only choice is to discard.
        shell.session.replace(None);
        shell.close_window();
        tabs(shell)
    });
    let first = workbench.await_dialog(title, None);
    // Meanwhile a clean tab changes, as a tab that came back would.
    workbench.in_shell(|shell| {
        let doc = tab(shell, NEIGHBOR);
        let snap = doc.source.snapshot().unwrap();
        doc.source
            .edit(
                snap.revision,
                snap.view_epoch,
                vec![(0..0, "X".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(1, 1)],
                },
                ExternalEditKind::Other,
            )
            .unwrap();
    });
    workbench.choose(first, "放弃并关闭");
    let second = workbench.await_dialog(title, None);
    let (now, leaving) = workbench.in_shell(|shell| (tabs(shell), shell.leaving.get()));
    assert_eq!(now.len(), before.len());
    assert!(!leaving, "the new change was never asked about");
    workbench.choose(second, "放弃并关闭");
    let deadline = Instant::now() + Duration::from_secs(12);
    while !workbench.shell.leaving.get() {
        assert!(Instant::now() < deadline, "the window never closed");
        let _ = workbench.pump();
    }
    workbench.assert_original_files();
}

#[test]
fn a_late_file_command_leaves_the_question_about_closing_alone() {
    use super::super::{file_actions, tab_actions::Target};
    let title = "关闭前保留未保存内容";
    // The command can still succeed or fail, while the question is open or
    // after the user went back to the text.
    for (fails, answered) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut workbench = Workbench::new();
        let (free, blocked) = std::sync::mpsc::channel::<()>();
        let (opening, begun) = std::sync::mpsc::channel();
        let ends = std::sync::Mutex::new((blocked, opening));
        let path = workbench.folder.0.join(A).canonicalize().unwrap();
        let away = path.with_extension("away");
        let (from, to) = (path.clone(), away.clone());
        workbench.in_shell(move |shell| {
            shell.session.replace(None);
            shell.files.before_opening(move |_| {
                let ends = ends.lock().unwrap();
                let _ = ends.1.send(());
                let _ = ends.0.recv();
                if fails && from.exists() {
                    fs::rename(&from, &to).unwrap();
                }
            });
            let target = Some(Target::Document(tab(shell, A).id));
            file_actions::spotlight_file(shell, path, target, shell.root.get(), "rename");
            assert!(shell.files.asking());
        });
        let _ = workbench.pump();
        begun.recv_timeout(Duration::from_secs(10)).unwrap();
        workbench.in_shell(|shell| shell.close_window());
        let mut question = Some(workbench.await_dialog(title, None));
        if answered {
            workbench.choose(question.take().unwrap(), "继续编辑");
            let _ = workbench.pump();
            assert!(!workbench.in_shell(|shell| shell.modal.get()));
        }
        drop(free);
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut quiet = 0;
        while quiet < 20 {
            assert!(Instant::now() < deadline, "the command did not finish");
            for command in workbench.pump() {
                assert!(
                    !matches!(command, CoreCommand::Dialog(_)),
                    "a second dialog"
                );
            }
            quiet += usize::from(!workbench.in_shell(|shell| shell.files.asking()));
            std::thread::sleep(Duration::from_millis(3));
        }
        let (modal, naming) =
            workbench.in_shell(|shell| (shell.modal.get(), file_actions::cancel(shell)));
        assert_eq!(modal, !answered, "the mark belongs to the open question");
        assert!(!naming, "nothing may ask for a name now");
        if fails {
            fs::rename(&away, workbench.folder.0.join(A)).unwrap();
        }
        if let Some(question) = question {
            workbench.choose(question, "放弃并关闭");
            let deadline = Instant::now() + Duration::from_secs(12);
            while !workbench.shell.leaving.get() {
                assert!(Instant::now() < deadline, "the window never closed");
                let _ = workbench.pump();
            }
        }
        workbench.assert_original_files();
    }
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

#[test]
fn reading_restore_never_overwrites_other_status_or_carries_a_failure_to_another_tab() {
    use crate::app_shell::{reading, workspace_motion::PortableReadingAnchor as Anchor};
    let mut workbench = Workbench::new();
    workbench.in_shell(|shell| {
        let current = tab(shell, B);
        let other = tab(shell, A);
        shell.activate_primary(current.id);
        let before = tabs(shell);
        let anchor = Anchor::Source {
            line: 0,
            column: 0,
            offset: 0.,
        };
        let wrong = reading::Saved::capture(&other, &anchor).unwrap();
        let failed = || {
            current
                .reading
                .queue(&current, anchor.clone(), Some(wrong.clone()));
            assert!(!reading::resume(shell, &current));
        };
        shell.notice.set("unrelated".into());
        failed();
        assert_eq!(shell.notice.get(), "unrelated");
        shell.notice.set(String::new());
        failed();
        assert_eq!(
            reading::hint(shell),
            crate::i18n::text("reading.approximate")
        );
        shell.activate_primary(other.id);
        assert_ne!(
            reading::hint(shell),
            crate::i18n::text("reading.approximate")
        );
        assert_eq!(tabs(shell), before);
    });
    workbench.assert_original_files();
}

#[test]
fn checkpoint_without_target_recovers_drafts_but_not_an_older_clean_window() {
    let mut wb = Workbench::new();
    wb.in_shell(|shell| {
        assert!(crate::app_shell::updates::native_guard(shell).is_err());
        record_activation(shell, UNIX_EPOCH + Duration::from_secs(123));
    });
    assert!(wb.finish_update_checkpoint());
    let before = wb.disk.read().unwrap();
    assert_eq!(before.last_active_ns, Some(123_000_000_000));
    let Workbench {
        core,
        _runtime,
        shell,
        disk,
        folder,
        ..
    } = wb;
    drop(core);
    drop(shell);
    drop(disk);
    drop(_runtime);
    let mut older = before.clone();
    older.last_active_ns = Some(1);
    for t in &mut older.tabs {
        t.draft = None;
    }
    let old = folder.0.join("738.json");
    fs::write(&old, serde_json::to_vec(&older).unwrap()).unwrap();
    let (startup, claimed) =
        select_application_startup(&folder.0, &StartupMode::RestoreAll, true, None).unwrap();
    assert!(!claimed);
    assert!(startup.disk.path.ends_with("730.json"));
    assert!(startup.other_windows.is_empty());
    let loaded = startup.record.unwrap();
    assert_eq!(
        draft_at(&loaded, A),
        Some(format!("{A_CHANGE}{A_ORIGINAL}"))
    );
    assert_eq!(
        draft_at(&loaded, B),
        Some(format!("{B_CHANGE}{B_ORIGINAL}"))
    );
    fs::remove_file(&old).unwrap();
    fs::remove_file(old.with_extension("lock")).unwrap();
}

#[test]
fn native_clean_requester_and_other_offline_draft_use_normal_restart_selection() {
    let mut wb = Workbench::with_drafts(false);
    wb.in_shell(|shell| {
        assert!(crate::app_shell::updates::native_guard(shell).is_ok());
        record_activation(shell, UNIX_EPOCH + Duration::from_secs(100));
    });
    assert!(wb.finish_update_checkpoint());
    let mut old = wb.disk.read().unwrap();
    assert!(old.tabs.iter().all(|t| t.draft.is_none()));
    let Workbench {
        core,
        _runtime,
        shell,
        disk,
        folder,
        ..
    } = wb;
    drop(core);
    drop(shell);
    drop(disk);
    drop(_runtime);
    let path = folder.0.join("730.json");
    assert_eq!(old.last_active_ns, Some(100_000_000_000));
    old.last_active_ns = None;
    let plain = folder.0.join("731.json");
    fs::write(&plain, serde_json::to_vec(&old).unwrap()).unwrap();
    old.tabs = vec![super::tests::recovery_tab(
        &folder.0.join(A),
        A_ORIGINAL.as_bytes(),
    )];
    let dirty = folder.0.join("732.json");
    fs::write(&dirty, serde_json::to_vec(&old).unwrap()).unwrap();
    let (selected, claimed) =
        select_application_startup(&folder.0, &StartupMode::RestoreAll, true, None).unwrap();
    assert!(!claimed);
    assert_eq!(selected.disk.path, path);
    assert_eq!(selected.other_windows, [RecoveryChild::Draft("732".into())]);
    let child = select_startup(&folder.0, &StartupMode::RestoreWindow("732".into()), true).unwrap();
    assert_eq!(
        draft_at(&child.record.unwrap(), A).unwrap(),
        "private draft\r\nsecond\n"
    );
    drop(child.disk);
    for path in [plain, dirty] {
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn activation_during_checkpoint_coalesces_real_window_transitions() {
    use nsh_core::desktop::{WindowMode, WindowState};
    let mut wb = Workbench::new();
    wb.in_shell(bind_activation);
    let report = |wb: &mut Workbench, focused, width| {
        let size = Size::new(px(width), px(640.0));
        let bounds = Bounds::new(point(px(0.), px(0.)), size);
        let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        state.visible = true;
        state.focused = focused;
        wb.core.set_environment(Environment {
            window: size,
            window_state: Some(state),
            os: Os::Windows,
            file_requests: true,
            ..Default::default()
        });
        wb.in_shell(|s| {
            let session = s.session.borrow();
            let session = session.as_ref().unwrap();
            (
                session.last_active_ns.get(),
                session.sequence.get(),
                session.writing.get(),
            )
        })
    };
    assert_eq!(report(&mut wb, false, 960.), (None, 1, false));
    let first = report(&mut wb, true, 960.);
    assert!(first.0.is_some() && first.2);
    assert_eq!(report(&mut wb, true, 965.), first);
    assert_eq!(report(&mut wb, false, 965.), first);
    std::thread::sleep(Duration::from_millis(2));
    let latest = report(&mut wb, true, 965.);
    assert!(latest.0 > first.0 && latest.1 == first.1 && latest.2);
    wb.await_settled();
    assert_eq!(wb.disk.read().unwrap().last_active_ns, latest.0);
    assert_eq!(
        wb.in_shell(|s| s.session.borrow().as_ref().unwrap().sequence.get()),
        first.1 + 1
    );
    wb.assert_original_files();
}
