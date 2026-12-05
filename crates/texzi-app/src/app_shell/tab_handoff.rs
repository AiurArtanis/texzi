use super::{session_recovery::EditorHandoff, tab_actions::Target, *};
use crate::tab_transfer::{Claim, Decision, FLAG, Offer, Token};
use nsh_base::editor::ExternalDocument;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    process::{Child, Command},
    time::{Duration, Instant},
};
use texzi_document::files::paged::FileSource;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
};

const HANDOFF_DEADLINE: Duration = Duration::from_secs(18);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileIdentity {
    volume: u32,
    index: u64,
}

impl FileIdentity {
    fn read(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("不是普通文件"));
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The open file and output buffer live for this whole call.
        let read = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            volume: info.dwVolumeSerialNumber,
            index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        })
    }
}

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
        None => shell.settings_active() && shell.settings_view.search.node().is_some(),
    }
}

fn retire_source(shell: &Rc<Shell>, target: Target) {
    match target {
        Target::Settings => {
            shell.settings_view.discard_font_size_draft();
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
                Ok((Payload::Settings(shell.settings_view.handoff()), None))
            }
            _ => Err("请先载入全文并完成当前编辑。".into()),
        }
    };
    let (payload, stamp) = match capture() {
        Ok(capture) => capture,
        Err(error) => {
            shell.notice.set(error);
            return;
        }
    };
    let expected_settings = match &payload {
        Payload::Settings(settings) => Some(settings.clone()),
        _ => None,
    };
    shell.handoff_pending.set(true);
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
                        && expected_settings
                            .as_ref()
                            .is_some_and(|settings| *settings == shell.settings_view.handoff())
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
            if result.is_ok() {
                shell.handoff_pending.set(false);
                retire_source(&shell, target);
            } else {
                shell.handoff_pending.set(false);
            }
            match result {
                Ok(()) => shell.notice.set("已移到新窗口".into()),
                Err(error) => shell.notice.set(format!("原标签已保留 · {error}")),
            }
            shell.restore_editor_focus();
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
    document(shell, target).is_some_and(|active| Rc::ptr_eq(&active, origin))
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
                shell.restore_editor_focus();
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
