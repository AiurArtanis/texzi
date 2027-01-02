use super::{file_location::FileIdentity, session_recovery::EditorHandoff, tab_actions::Target, *};
use crate::tab_transfer::{Claim, Decision, FLAG, Offer, Token};
use nsh_base::editor::ExternalDocument;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    process::{Child, Command},
    time::{Duration, Instant},
};
use texzi_document::files::{paged::FileSource, save::SaveFileIdentity};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

mod existing;
mod pipe;
pub(super) use existing::Hover;
#[cfg(not(test))]
pub(super) use existing::install;

enum Receiver {
    Child(Child),
    Existing(pipe::Channel),
}

impl Receiver {
    fn exited(&mut self) -> io::Result<bool> {
        match self {
            Self::Child(child) => Ok(child.try_wait()?.is_some()),
            Self::Existing(channel) => channel.disconnected(),
        }
    }
}

fn moved_notice(shell: &Rc<Shell>, existing: bool) {
    let message = crate::i18n::text(if existing {
        "transfer.movedToExisting"
    } else {
        "transfer.movedToNewWindow"
    })
    .to_owned();
    let serial = shell.tab_drag.notice_serial.get().wrapping_add(1);
    shell.tab_drag.notice_serial.set(serial);
    shell.notice.set(message.clone());
    let weak = Rc::downgrade(shell);
    set_timeout(Duration::from_secs(5), move || {
        if let Some(shell) = weak.upgrade()
            && shell.tab_drag.notice_serial.get() == serial
            && shell.notice.get_untracked() == message
        {
            shell.notice.set(String::new());
        }
    });
}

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

    fn path(&self) -> PathBuf {
        PathBuf::from(std::ffi::OsString::from_wide(&self.path))
    }

    fn verify_original(&self, expected: Option<SaveFileIdentity>) -> io::Result<()> {
        let expected = expected.ok_or_else(|| {
            io::Error::other(crate::i18n::text(
                "transfer.cannotVerifyFileIdentityReopenTryAgain",
            ))
        })?;
        if self.identity
            != (FileIdentity::Wide {
                volume: expected.volume,
                file: expected.file,
            })
        {
            return Err(io::Error::other(crate::i18n::text(
                "transfer.originalFileReplaced",
            )));
        }
        Ok(())
    }

    fn open(&self) -> io::Result<(PathBuf, FileSource)> {
        let path = self.path();
        if FileIdentity::read(&path)? != self.identity {
            return Err(io::Error::other(crate::i18n::text("transfer.fileReplaced")));
        }
        let file = FileSource::open(&path)?;
        file.verify_path(&path)?;
        if FileIdentity::read(&path)? != self.identity {
            return Err(io::Error::other(crate::i18n::text("transfer.fileReplaced")));
        }
        Ok((path, file))
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Workspace {
    path: Vec<u16>,
    identity: FileIdentity,
}

impl Workspace {
    fn capture(path: &Path) -> io::Result<(Self, File)> {
        let pin = Self::pin(path)?;
        let identity = FileIdentity::of(&pin)?;
        Ok((
            Self {
                path: path.as_os_str().encode_wide().collect(),
                identity,
            },
            pin,
        ))
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(std::ffi::OsString::from_wide(&self.path))
    }

    fn open(&self) -> io::Result<(PathBuf, File)> {
        let path = self.path();
        let pin = Self::pin(&path)?;
        if FileIdentity::of(&pin)? != self.identity {
            return Err(io::Error::other(crate::i18n::text(
                "transfer.originalSettingsWorkspaceReplaced",
            )));
        }
        Ok((path, pin))
    }

    fn pin(path: &Path) -> io::Result<File> {
        if !path.is_absolute() {
            return Err(io::Error::other(crate::i18n::text(
                "transfer.invalidSettingsWorkspacePath",
            )));
        }
        let canonical = resolve_workspace_root(path).map_err(io::Error::other)?;
        // The folder preference key uses the exact stored path spelling.
        if canonical.as_os_str() != path.as_os_str() {
            return Err(io::Error::other(crate::i18n::text(
                "transfer.settingsWorkspacePathChanged",
            )));
        }
        // Both participants can read attributes while the directory entry is
        // held against deletion or rename during the handoff.
        let pin = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = pin.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other(crate::i18n::text(
                "transfer.settingsWorkspaceFolderChanged",
            )));
        }
        Ok(pin)
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Payload {
    Document {
        file: Option<NamedFile>,
        state: EditorHandoff,
    },
    Settings {
        state: settings_view::Handoff,
        workspace: Option<Workspace>,
    },
}

struct DocumentStamp {
    revision: u64,
    view_epoch: u64,
    dirty: bool,
    path: Option<PathBuf>,
    language: source_highlight::LanguageMode,
    view: session_recovery::EditorView,
    shared_draft_id: Option<Token>,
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
                || shell.split.with(|split| {
                    split.as_ref().is_some_and(|secondary| {
                        shell.docs.with(|docs| {
                            docs.iter()
                                .any(|doc| doc.id == id && !Rc::ptr_eq(doc, secondary))
                        })
                    })
                })
        }
        Target::Settings => false,
    }
}

fn other_document_view(
    shell: &Shell,
    target: Target,
    origin: &Rc<Document>,
) -> Option<Rc<Document>> {
    let is_peer = |doc: &Rc<Document>| doc.id == origin.id && !Rc::ptr_eq(doc, origin);
    match target {
        Target::Document(_) => shell.split.get().filter(is_peer),
        Target::Secondary(_) => shell
            .docs
            .with(|docs| docs.iter().find(|doc| is_peer(doc)).cloned()),
        Target::Settings => None,
    }
}

fn same_local_document(left: &Document, right: &Document) -> bool {
    let identify = |source: &crate::editor_owner::NativeView| {
        source.inspect(|store, view| {
            store
                .view(view)
                .ok()
                .map(|view| (std::ptr::from_ref(store), view.doc))
        })
    };
    identify(&left.source).is_some_and(|identity| identify(&right.source) == Some(identity))
}

fn failure(shell: &Shell, error: impl std::fmt::Display) {
    shell.notice.set(crate::i18n::format(
        "transfer.retained",
        &[("error", &error)],
    ));
    shell.notifications.post(
        "tab-handoff-failed",
        notifications::Severity::Warning,
        crate::i18n::Message::Resource("transfer.cannotMoveTab"),
        crate::i18n::Message::template("transfer.failed", &[("error", &error)]),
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
        Target::Secondary(_) => {
            let Some(moved) = document(shell, target) else {
                return;
            };
            shell.leave_second_group();
            shell
                .docs
                .update(|docs| docs.retain(|doc| !Rc::ptr_eq(doc, &moved)));
        }
        Target::Document(id) => {
            if let Some(second) = shell.split.get().filter(|second| second.id == id) {
                session_recovery::keep_scroll(&second);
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
                    // The other document remounts as a primary editor after the pair closes.
                    if let Some(peer) = shell.split.get() {
                        session_recovery::keep_scroll(&peer);
                    }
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
    child: &mut Receiver,
    is_unchanged: impl Fn() -> bool,
    condition: impl Fn() -> io::Result<bool>,
) -> io::Result<()> {
    loop {
        if child.exited()? {
            return Err(io::Error::other(crate::i18n::text(
                if matches!(child, Receiver::Existing(_)) {
                    "transfer.unavailable"
                } else {
                    "transfer.newWindowDidNotCompleteTheTransfer"
                },
            )));
        }
        if !is_unchanged() {
            return Err(io::Error::other(crate::i18n::text(
                "transfer.originalTabChangedTryAgain",
            )));
        }
        if condition()? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                crate::i18n::text(if matches!(child, Receiver::Existing(_)) {
                    "transfer.unavailable"
                } else {
                    "transfer.newWindowTimedOut"
                }),
            ));
        }
        let _ = next_frame().await;
    }
}

async fn prepare_peer(origin: &Document, peer: &Document, payload: &mut Payload) -> io::Result<()> {
    let Payload::Document { file, state } = payload else {
        return Err(io::Error::other(crate::i18n::text(
            "transfer.cannotVerifySourceTabForSharedSave",
        )));
    };
    if let Some(file) = file {
        let path = file.path();
        origin.source.activate_shared_save(&path).await?;
        return state.bind_shared_save(origin, &path);
    }
    if origin.source.shared_draft_id() != state.shared_draft_id {
        return Err(io::Error::other(crate::i18n::text(
            "transfer.sharedDraftIdentityChangedTryAgain",
        )));
    }
    let id = origin.source.establish_shared_draft().await?;
    if peer.source.shared_draft_id().as_ref() != Some(&id) {
        return Err(io::Error::other(crate::i18n::text(
            "transfer.cannotVerifySharedDraftForSplitView",
        )));
    }
    state.shared_draft_id = Some(id);
    Ok(())
}

pub(super) fn send(shell: &Rc<Shell>, target: Target, origin: Option<tab_drag::Origin>) {
    send_to(shell, target, origin, None);
}

pub(super) fn send_to(
    shell: &Rc<Shell>,
    target: Target,
    origin: Option<tab_drag::Origin>,
    destination: Option<pipe::Channel>,
) {
    let existing = destination.is_some();
    if !valid_shell(shell) || !tab_actions::exists(shell, target) {
        return;
    }
    let document = document(shell, target);
    let peer = document
        .as_ref()
        .and_then(|doc| other_document_view(shell, target, doc));
    if has_other_view(shell, target)
        && !document
            .as_ref()
            .zip(peer.as_ref())
            .is_some_and(|(doc, peer)| {
                doc.path.with(Option::is_some) || same_local_document(doc, peer)
            })
    {
        failure(
            shell,
            crate::i18n::text("transfer.cannotConfirmTheseViewsBelongTryAgain"),
        );
        return;
    }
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
                    .map(|path| {
                        let file = NamedFile::capture(path)?;
                        file.verify_original(doc.source.save_baseline_identity())?;
                        Ok::<_, io::Error>(file)
                    })
                    .transpose()
                    .map_err(|error| error.to_string())?;
                let snapshot = doc.gate.selection_view().snapshot()?;
                let (state, body) = EditorHandoff::capture(doc)?;
                let stamp = DocumentStamp {
                    revision: snapshot.revision,
                    view_epoch: snapshot.view_epoch,
                    dirty: state.dirty,
                    path: doc.path.get(),
                    language: doc.language_mode.get(),
                    view: state.view.clone(),
                    shared_draft_id: state.shared_draft_id.clone(),
                };
                Ok((
                    Payload::Document { file: disk, state },
                    body,
                    Some(stamp),
                    None,
                ))
            }
            None if target == Target::Settings => {
                let (state, scope) = shell.settings_view.handoff(shell.root.get().as_deref())?;
                let captured = scope
                    .as_deref()
                    .map(Workspace::capture)
                    .transpose()
                    .map_err(|error| error.to_string())?;
                let (workspace, pin) = match captured {
                    Some((workspace, pin)) => (Some(workspace), Some(pin)),
                    None => (None, None),
                };
                Ok((
                    Payload::Settings { state, workspace },
                    String::new(),
                    None,
                    pin,
                ))
            }
            _ => Err(crate::i18n::text("transfer.loadTheFullTextAndEditingFirst").into()),
        }
    };
    let (mut payload, body, mut stamp, workspace_pin) = match capture() {
        Ok(capture) => capture,
        Err(error) => {
            failure(shell, error);
            return;
        }
    };
    let expected_file = match &payload {
        Payload::Document { file, .. } => file.clone(),
        Payload::Settings { .. } => None,
    };
    let expected_settings = match &payload {
        Payload::Settings { state, workspace } => Some((state.clone(), workspace.clone())),
        _ => None,
    };
    shell.handoff_pending.set(true);
    if expected_settings.is_some() {
        shell.settings_view.set_transfer_pending(true);
    }
    shell.notice.set(
        crate::i18n::text(if existing {
            "transfer.movingToExisting"
        } else {
            "transfer.movingTabToNewWindow"
        })
        .into(),
    );
    let shell = shell.clone();
    shell.owner.run(|| {
        let shell = shell.clone();
        spawn(async move {
            let _workspace_pin = workspace_pin;
            let protection = if let Some((origin, peer)) = document.as_ref().zip(peer.as_ref()) {
                prepare_peer(origin, peer, &mut payload).await
            } else {
                Ok(())
            };
            if let (Some(stamp), Payload::Document { state, .. }) = (&mut stamp, &payload) {
                stamp.shared_draft_id.clone_from(&state.shared_draft_id);
            }
            let is_unchanged = || {
                if let Some(origin) = &document {
                    document_in_shell(&shell, target, origin, stamp.as_ref(), peer.as_ref())
                } else {
                    tab_actions::exists(&shell, target)
                        && expected_settings
                            .as_ref()
                            .is_some_and(|(state, workspace)| {
                                shell
                                    .settings_view
                                    .handoff(shell.root.get().as_deref())
                                    .is_ok_and(|(current, scope)| {
                                        let expected = workspace.as_ref().map(Workspace::path);
                                        &current == state
                                            && scope.as_deref().map(Path::as_os_str)
                                                == expected.as_deref().map(Path::as_os_str)
                                    })
                            })
                }
            };
            let mut confirmed_return = false;
            let started = async {
                protection?;
                if !is_unchanged() {
                    return Err(io::Error::other(crate::i18n::text(
                        "transfer.originalTabChangedTryAgain",
                    )));
                }
                if stamp
                    .as_ref()
                    .is_some_and(|stamp| stamp.shared_draft_id.is_some())
                    && session_recovery::can_keep_drafts(&shell)
                {
                    session_recovery::finish_shared_handoff(&shell).await?;
                    if !is_unchanged() {
                        return Err(io::Error::other(crate::i18n::text(
                            "transfer.originalTabChangedTryAgain",
                        )));
                    }
                }
                let launch = blocking(move || {
                    let offer = Offer::create(&payload, &body)?;
                    if let Some(mut channel) = destination {
                        channel.write(offer.token().as_str().as_bytes())?;
                        return Ok((offer, Receiver::Existing(channel)));
                    }
                    #[cfg(test)]
                    if let Some(child) = named_commit::launch_receiver(offer.token())? {
                        return Ok((offer, Receiver::Child(child)));
                    }
                    let child = Command::new(std::env::current_exe()?)
                        .arg(format!("{FLAG}{}", offer.token()))
                        .spawn()?;
                    Ok::<_, io::Error>((offer, Receiver::Child(child)))
                })
                .await
                .map_err(io::Error::other)?;
                // A worker failure alone does not prove whether a child started.
                confirmed_return = launch.is_err();
                launch
            }
            .await;
            let result = match started {
                Ok((offer, mut child)) => {
                    let deadline = Instant::now() + HANDOFF_DEADLINE;
                    let mut publishing_final = false;
                    let mut sent = async {
                        wait_for(deadline, &mut child, is_unchanged, || offer.acknowledged())
                            .await?;
                        offer.commit()?;
                        wait_for(deadline, &mut child, is_unchanged, || offer.accepted()).await?;
                        offer.release()?;
                        wait_for(deadline, &mut child, is_unchanged, || offer.completed()).await?;
                        if let Some((_, Some(workspace))) = &expected_settings {
                            workspace.open()?;
                        }
                        // The receiver opened the file before ACCEPTED. Its path
                        // may now denote a different file with identical bytes.
                        if let Some(file) = &expected_file {
                            file.open()?;
                        }
                        publishing_final = true;
                        offer.acknowledge_completion()
                    }
                    .await;
                    if sent.is_err() && publishing_final {
                        // Never send a new Commit after waiting for user intervention.
                        match resolve_final(&shell, document.as_ref(), || {
                            offer.cancel_or_read_final()
                        })
                        .await
                        {
                            Ok(Decision::Commit) => sent = Ok(()),
                            Ok(Decision::Abort) => confirmed_return = true,
                            _ => return,
                        }
                    }
                    if sent.is_err() {
                        if !publishing_final {
                            confirmed_return = offer.abort().is_ok();
                        }
                        let _ = std::thread::Builder::new()
                            .name("tab-handoff-cleanup".into())
                            .spawn(move || {
                                let ended = match child {
                                    Receiver::Child(mut child) => child.wait().is_ok(),
                                    Receiver::Existing(channel) => {
                                        // The receiver drops the pipe only after rollback.
                                        let deadline = Instant::now() + HANDOFF_DEADLINE;
                                        while matches!(channel.disconnected(), Ok(false))
                                            && Instant::now() < deadline
                                        {
                                            std::thread::sleep(Duration::from_millis(50));
                                        }
                                        matches!(channel.disconnected(), Ok(true))
                                    }
                                };
                                if ended {
                                    let _ = offer.reclaim_after_receiver_exit();
                                }
                            });
                    }
                    sent
                }
                Err(error) => Err(error),
            };
            let retained = confirmed_return && is_unchanged();
            shell.handoff_pending.set(false);
            if retained && let Some(origin) = origin {
                origin.retained(&shell);
            }
            if result.is_ok() {
                retire_source(&shell, target);
            }
            if expected_settings.is_some() {
                shell.settings_view.set_transfer_pending(false);
            }
            match result {
                Ok(()) => moved_notice(&shell, existing),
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
    peer: Option<&Rc<Document>>,
) -> bool {
    let Some(stamp) = stamp else { return false };
    let peer_unchanged = match peer {
        Some(peer) => other_document_view(shell, target, origin)
            .is_some_and(|current| Rc::ptr_eq(&current, peer)),
        None => !has_other_view(shell, target),
    };
    peer_unchanged
        && document(shell, target).is_some_and(|active| Rc::ptr_eq(&active, origin))
        && stamp.path == origin.path.get()
        && stamp.language == origin.language_mode.get()
        && stamp.shared_draft_id == origin.source.shared_draft_id()
        && stamp.view == session_recovery::EditorView::capture(origin)
        && origin
            .source
            .is_dirty()
            .is_ok_and(|dirty| dirty == stamp.dirty)
        && origin.gate.selection_view().snapshot().is_ok_and(|state| {
            (stamp.revision, stamp.view_epoch) == (state.revision, state.view_epoch)
        })
}

// Keep both the original receipt and the editor protected across transient
// I/O failures. No timeout here grants write authority to either window.
pub(super) async fn resolve_final(
    shell: &Shell,
    doc: Option<&Rc<Document>>,
    mut poll: impl FnMut() -> io::Result<Decision>,
) -> Result<Decision, String> {
    let mut failures = 0;
    loop {
        match poll() {
            Ok(Decision::Pending) => {}
            Ok(terminal) => return Ok(terminal),
            Err(error) => {
                failures += 1;
                if failures >= 4 {
                    hold_unresolved(shell, &error.to_string());
                    recover_unresolved(shell, doc).await?;
                    failures = 0;
                    continue;
                }
            }
        }
        let _ = next_frame().await;
    }
}

async fn recover_unresolved(shell: &Shell, doc: Option<&Rc<Document>>) -> Result<(), String> {
    let mut message =
        crate::i18n::text("transfer.tabOwnershipIsUncertainContentCheckAgain").to_owned();
    loop {
        let mut prompt = nsh_base::alert_dialog()
            .title(crate::i18n::text("transfer.tabTransferNotConfirmed"))
            .description(message);
        if doc.is_some() {
            prompt = prompt.action("copy", crate::i18n::text("transfer.saveACopy"));
        }
        let answer = shell
            .save_dialog(|| {
                prompt
                    .action("retry", crate::i18n::text("transfer.checkAgain"))
                    .cancel("later", crate::i18n::text("transfer.tryLater"))
                    .close_on_escape(true)
                    .show()
            })
            .await;
        match (answer.as_ref().ok().and_then(|v| v.action.as_deref()), doc) {
            (Some("retry"), _) => return Ok(()),
            (Some("copy"), Some(doc)) => {
                message = match export_protected(shell, doc).await {
                    Ok(Some(path)) => {
                        crate::i18n::format("handoff.savedCopy", &[("path", &display_path(&path))])
                    }
                    Ok(None) => {
                        crate::i18n::text("transfer.saveAsCanceledOriginalTabStillProtected").into()
                    }
                    Err(e) => crate::i18n::format("transfer.saveFailed", &[("e", &e)]),
                };
            }
            _ => {
                shell.notice.set(
                    crate::i18n::text("transfer.transferUnconfirmedReadOnlyUntilACopy").into(),
                );
                let (resume, wait) = tokio::sync::oneshot::channel();
                shell.handoff_resume.replace(Some(resume));
                return wait.await.map_err(|_| {
                    crate::i18n::text("transfer.transferConfirmationInterrupted").to_owned()
                });
            }
        }
    }
}

async fn export_protected(shell: &Shell, doc: &Document) -> Result<Option<PathBuf>, String> {
    let revision = doc.source.snapshot()?.revision;
    let original = doc.path.get();
    let picker = save_path_dialog(original.as_deref(), true);
    #[cfg(not(test))]
    let chosen = shell
        .save_dialog(|| {
            nsh_platform_windows::pick_recovered_draft_save_path(&shell.draft_dialog_host, picker)
        })
        .await?;
    #[cfg(test)]
    let chosen = shell.save_dialog(|| pick_save_path(picker)).await?;
    let Some(path) = chosen else { return Ok(None) };
    let (path, _pin) = NativeView::protected_copy_target(original, path)
        .await
        .map_err(|error| error.to_string())?;
    let mut utf8 = false;
    loop {
        match doc
            .source
            .write_draft_copy(path.clone(), revision, utf8)
            .await
        {
            Ok(Some(_)) => return Ok(Some(path)),
            Ok(None) => return Err(crate::i18n::text("transfer.draftChanged").into()),
            Err(SaveError::Encoding) if !utf8 => {
                if !shell.confirm_save_as_utf8().await? {
                    return Ok(None);
                }
                utf8 = true;
            }
            Err(SaveError::Encoding) => {
                return Err(crate::i18n::text("transfer.cannotEncodeDraft").into());
            }
            Err(SaveError::Other(message)) => return Err(message),
        }
    }
}

// Neither a failed write nor an unreadable receipt authorizes thawing
// this editor or deleting the recovery state captured before COMPLETED.
fn hold_unresolved(shell: &Shell, error: &str) {
    log::warn!("tab handoff final decision unavailable: {error}");
    shell
        .notice
        .set(crate::i18n::text("transfer.tabOwnershipUnknownContentPreservedEditingPaused").into());
}

pub(super) enum Received {
    Confirmed,
    Uncertain(String),
}

pub(super) fn receiver_confirmed(shell: &Shell, result: Result<Received, String>) -> bool {
    match result {
        Ok(Received::Confirmed) => {
            shell.handoff_pending.set(false);
            shell.settings_view.set_transfer_pending(false);
            true
        }
        Ok(Received::Uncertain(error)) => {
            hold_unresolved(shell, &error);
            false
        }
        Err(error) => {
            log::warn!("tab handoff receiver: {error}");
            if let Some(doc) = shell.current() {
                let _ = session_recovery::remove_closed_tab(shell, doc.id);
            }
            shell.close_for_good();
            false
        }
    }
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
            if !receiver_confirmed(&shell, result) {
                return;
            }
            if shell.settings_active() {
                let _ = next_frame().await;
                if shell.settings_active() && !shell.handoff_pending.get_untracked() {
                    shell.settings_view.focus_after_handoff();
                }
            } else {
                shell.restore_editor_focus();
            }
            session_recovery::checkpoint(&shell, true);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_transfer::roundtrip;

    thread_local! {
        static WORKSPACE_SCOPE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    fn handoff_test_directory() -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "texzi-settings-handoff-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        root.canonicalize().unwrap()
    }

    #[component]
    fn WorkspaceSettingsAttachFixture() -> impl IntoElement {
        let root = WORKSPACE_SCOPE.with(|stored| stored.take().unwrap());
        let (binding, _source_pin) = Workspace::capture(&root).unwrap();
        let settings = serde_json::from_value::<settings_view::Handoff>(serde_json::json!({
            "folder_scope": true,
            "category": "常用",
            "query": "",
            "target": null,
            "drafts": {(settings::FONT_SIZE): "23"},
            "focus": settings::FONT_SIZE,
            "selection": [1, 2],
            "scroll_y": 92.0
        }))
        .unwrap();
        let payload = Payload::Settings {
            state: settings,
            workspace: Some(binding),
        };
        let (payload, body) = roundtrip(&payload, "");
        assert!(body.is_empty());
        let Payload::Settings { state, workspace } = &payload else {
            unreachable!()
        };

        let child = Shell::new();
        assert!(attach_settings(&child, state, None).is_err());
        assert!(child.root.get().is_none());
        assert!(!child.settings_active());

        let other = root.join("different");
        child.root.set(Some(other.clone()));
        assert!(attach_settings(&child, state, workspace.as_ref()).is_err());
        assert_eq!(child.root.get(), Some(other));
        assert!(!child.settings_active());

        child.root.set(None);
        let _receiver_pin = attach_settings(&child, state, workspace.as_ref())
            .unwrap()
            .unwrap();
        assert_eq!(child.root.get(), Some(root.clone()));
        assert!(child.settings_active());
        let (restored, scope) = child.settings_view.handoff(Some(&root)).unwrap();
        assert!(&restored == state);
        assert_eq!(scope, Some(root));
        assert_eq!(
            child.settings.effective(settings::FONT_SIZE, None).0,
            serde_json::json!(16)
        );
        verify_settings_workspace(&child, &payload).unwrap();
        child.root.set(None);
        assert!(verify_settings_workspace(&child, &payload).is_err());
        view()
    }

    #[test]
    fn a_scoped_settings_offer_attaches_only_to_the_verified_workspace() {
        let root = handoff_test_directory();
        WORKSPACE_SCOPE.set(Some(root.clone()));
        let window = size(px(800.0), px(600.0));
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, window);
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&nsh_core::element::Root::of::<WorkspaceSettingsAttachFixture>());
        let _ = core.commit();
        assert!(WORKSPACE_SCOPE.with(|stored| stored.borrow().is_none()));
        drop(core);
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_scoped_settings_offer_rejects_a_replacement_at_the_same_canonical_path() {
        let test_root = handoff_test_directory();
        let named = test_root.join("workspace");
        let displaced = test_root.join("displaced");
        std::fs::create_dir(&named).unwrap();
        let (binding, pin) = Workspace::capture(&named.canonicalize().unwrap()).unwrap();
        assert!(binding.open().is_ok());
        drop(pin);
        std::fs::rename(&named, &displaced).unwrap();
        std::fs::create_dir(&named).unwrap();
        let error = binding.open().unwrap_err();
        assert_eq!(error.to_string(), "设置原工作区已被替换");
        assert!(named.is_dir() && displaced.is_dir());
        std::fs::remove_dir(named).unwrap();
        std::fs::remove_dir(displaced).unwrap();
        std::fs::remove_dir(test_root).unwrap();
    }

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
        let source = NativeView::recover_file(
            "# mount proof\n\n收稿\n\n".repeat(60).into(),
            settings::new_document_format("utf-8", "LF").0,
            texzi_document::Eol::Lf,
            None,
            None,
        )
        .unwrap();
        use super::super::source_highlight::{LanguageMode, MARKDOWN};
        // The receiver below has no file pin. Carry Markdown as a language
        // choice instead of relying on a fictitious path's extension.
        let doc = shell.add_with_mode(source, None, Some(false));
        doc.language_mode.set(LanguageMode::Override(MARKDOWN));
        if rich {
            doc.gate.to_rich();
        }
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
                    let ready = (
                        doc.displayed_rich(),
                        doc.body.node().is_some(),
                        mounted(&shell, Some(&doc)),
                    );
                    if rich {
                        let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
                        editor.set_selection(3, 8);
                        editor.set_scroll_top(96.0);
                    } else {
                        let editor = doc.reference.api::<EditorApi>().unwrap();
                        editor.set_selections(vec![nsh_base::editor::EditorSelection::new(
                            nsh_base::editor::EditorPosition::new(0, 3),
                            nsh_base::editor::EditorPosition::new(0, 8),
                        )]);
                        editor.set_scroll_offset(point(px(0.0), px(96.0)));
                    }
                    let selection = doc.gate.recovery_selection().unwrap();
                    let (moved, body) = EditorHandoff::capture(&doc).unwrap();
                    assert!(moved.view.has_scroll());
                    let (moved, body) = roundtrip(&moved, &body);
                    let attached = moved.attach(&Shell::new(), None, None, body).unwrap();
                    assert!(attached.needs_close_confirmation());
                    assert_eq!(attached.retained_scroll.get(), Some((rich, 0.0, 96.0)));
                    assert_eq!(attached.gate.recovery_selection().unwrap(), selection);
                    assert_eq!(
                        attached.source.current_body().unwrap().to_utf8(),
                        doc.source.current_body().unwrap().to_utf8()
                    );
                    readback.set(Some(ready));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
            let mut events = Vec::new();
            core.take_events(&mut events);
            let mut replies = events.into_iter().filter_map(|event| match event {
                JsEvent::Reply { call: 1, result } => Some(result),
                _ => None,
            });
            assert!(replies.next().is_some_and(|reply| reply.is_ok()));
            assert!(replies.next().is_none());
            assert_eq!(result.get(), Some((rich, true, true)));
        }
    }

    #[component]
    fn PairedHandoffFixture() -> impl IntoElement {
        let shell = Shell::new();
        let doc = shell.add_with_mode(NativeView::fixture("# 保持原样\n"), None, Some(false));
        let paired = shell.mount_split(&doc, false).unwrap();
        assert_eq!(doc.id, paired.id);
        assert!(same_local_document(&doc, &paired));
        let mismatched = shell.make_document(
            doc.id,
            NativeView::fixture("# 独立文档\n"),
            None,
            None,
            false,
        );
        shell.split.set(Some(mismatched.clone()));
        assert!(!same_local_document(&doc, &mismatched));
        for target in [Target::Document(doc.id), Target::Secondary(doc.id)] {
            assert!(has_other_view(&shell, target));
            send(&shell, target, None);
            assert!(!shell.handoff_pending.get());
            assert!(shell.notice.get().contains("属于同一文档"));
            assert!(
                shell
                    .primary()
                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
            );
            assert!(
                shell
                    .split
                    .get()
                    .is_some_and(|current| Rc::ptr_eq(&current, &mismatched))
            );
            assert_eq!(
                doc.source.snapshot().unwrap().rope.to_string(),
                "# 保持原样\n"
            );
        }
        shell.split.set(Some(paired.clone()));

        let other = shell.add_with_mode(NativeView::fixture("# 另一个标签\n"), None, Some(false));
        shell.activate_primary(other.id);
        assert!(
            shell
                .primary()
                .is_some_and(|active| Rc::ptr_eq(&active, &other))
        );
        assert_eq!(shell.shelf_pair.get().unwrap().primary, other.id);
        let before = paired.gate.recovery_selection().unwrap();
        let target = Target::Secondary(doc.id);
        assert!(has_other_view(&shell, target));
        assert!(
            shell
                .docs
                .with(|docs| docs.iter().any(|entry| Rc::ptr_eq(entry, &doc)))
        );
        assert!(
            shell
                .split
                .get()
                .is_some_and(|entry| Rc::ptr_eq(&entry, &paired))
        );
        assert_eq!(paired.gate.recovery_selection().unwrap(), before);

        // Success removes the exact transferred view without touching the active tab.
        retire_source(&shell, target);
        assert!(shell.split.get().is_none());
        assert!(
            shell
                .docs
                .with(|docs| docs.iter().any(|entry| Rc::ptr_eq(entry, &doc)))
        );
        assert!(
            shell
                .primary()
                .is_some_and(|active| Rc::ptr_eq(&active, &other))
        );
        ATTACHED.set(true);
        view()
    }

    #[test]
    fn a_mismatched_untitled_split_refuses_to_retire_either_view() {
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
    fn UnknownReceiptFixture() -> impl IntoElement {
        let profile = WORKSPACE_SCOPE.with(|slot| slot.take().unwrap());
        let worker = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for restore in [false, true] {
            let shell = Shell::new();
            assert!(
                shell
                    .settings
                    .apply(settings::RESTORE, None, Some(restore.into()))
            );
            let path = session_recovery::claim_update_fixture(&shell, &profile).unwrap();
            let text = "unconfirmed draft";
            let source = NativeView::recover_file(
                text.into(),
                settings::new_document_format("utf-8", "LF").0,
                texzi_document::Eol::Lf,
                None,
                None,
            )
            .unwrap();
            let doc = shell.add_with_mode(source, None, Some(false));
            assert!(doc.needs_close_confirmation());
            shell.handoff_pending.set(true);
            assert_eq!(session_recovery::can_keep_drafts(&shell), restore);
            if restore {
                worker
                    .block_on(session_recovery::finish_retaining_drafts(&shell))
                    .unwrap();
            }
            let saved = std::fs::read(&path).ok();
            assert_eq!(saved.is_some(), restore);
            assert!(!receiver_confirmed(
                &shell,
                Ok(Received::Uncertain("unreadable FINAL".into()))
            ));
            assert!(shell.handoff_pending.get());
            assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc));
            assert!(doc.needs_close_confirmation());
            assert_eq!(
                doc.source.current_body().unwrap().to_utf8(),
                text.as_bytes()
            );
            assert_eq!(std::fs::read(&path).ok(), saved);
        }
        ATTACHED.set(true);
        view()
    }

    #[test]
    fn unresolved_final_preserves_the_protected_draft_with_or_without_recovery() {
        let profile = handoff_test_directory();
        WORKSPACE_SCOPE.with(|slot| slot.replace(Some(profile.clone())));
        ATTACHED.set(false);
        let mut core =
            nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(800.), px(600.)));
        core.mount_root(&nsh_core::element::Root::new::<UnknownReceiptFixture>(
            || (),
        ));
        let _ = core.commit();
        assert!(ATTACHED.get());
        drop(core);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[component]
    fn SharedUntitledHandoffFixture() -> impl IntoElement {
        let profile = WORKSPACE_SCOPE.with(|slot| slot.take().unwrap());
        let worker = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        NativeView::with_shared_save_profile(&profile, || {
            let shell = Shell::new();
            let source = NativeView::recover_file(
                "# 同一未命名稿\r\n第二行\n".into(),
                settings::new_document_format("utf-8", "LF").0,
                texzi_document::Eol::Lf,
                None,
                None,
            )
            .unwrap();
            let origin = shell.add_with_mode(source, None, Some(false));
            let paired = shell.mount_split(&origin, false).unwrap();
            paired.source.go_to_line_column(2, 2).unwrap();
            paired.retained_scroll.set(Some((false, 14.0, 96.0)));
            let selection = paired.gate.recovery_selection().unwrap();
            let body = origin.source.current_body().unwrap().to_utf8();
            let (state, offered_body) = EditorHandoff::capture(&paired).unwrap();
            let mut payload = Payload::Document { file: None, state };
            worker
                .block_on(prepare_peer(&paired, &origin, &mut payload))
                .unwrap();
            let id = origin.source.shared_draft_id().unwrap();
            assert_eq!(paired.source.shared_draft_id().as_ref(), Some(&id));
            let (payload, received_body) = roundtrip(&payload, &offered_body);
            let Payload::Document {
                file: None,
                state: moved,
            } = payload
            else {
                panic!("untitled handoff must have no named file");
            };
            let mut unregistered = moved.clone();
            unregistered.shared_draft_id = Token::parse(&"0".repeat(64));
            assert!(
                unregistered
                    .attach(&Shell::new(), None, None, received_body.clone())
                    .is_err()
            );
            let destination = Shell::new();
            let attached = moved
                .attach(&destination, None, None, received_body)
                .unwrap();
            assert_eq!(attached.source.shared_draft_id().as_ref(), Some(&id));
            assert!(!same_local_document(&origin, &attached));
            assert!(attached.path.get().is_none() && attached.needs_close_confirmation());
            assert_eq!(attached.gate.recovery_selection().unwrap(), selection);
            assert_eq!(attached.retained_scroll.get(), Some((false, 14.0, 96.0)));
            assert_eq!(attached.source.current_body().unwrap().to_utf8(), body);

            let view = attached.source.snapshot().unwrap();
            attached
                .source
                .edit(
                    view.revision,
                    view.view_epoch,
                    vec![(0..0, "B ".into())],
                    ExternalSelections {
                        ranges: vec![(2, 2)],
                        primary: 0,
                    },
                    nsh_base::editor::ExternalEditKind::Typing,
                )
                .unwrap();
            assert_eq!(origin.source.current_body().unwrap().to_utf8(), body);
            assert_eq!(paired.source.current_body().unwrap().to_utf8(), body);
            retire_source(&shell, Target::Secondary(paired.id));
            assert!(shell.split.get().is_none());
            assert!(shell.primary().is_some_and(|doc| Rc::ptr_eq(&doc, &origin)));

            let (reoffered, reoffered_body) = EditorHandoff::capture(&attached).unwrap();
            assert_eq!(reoffered.shared_draft_id.as_ref(), Some(&id));
            let reattached = reoffered
                .attach(&Shell::new(), None, None, reoffered_body)
                .unwrap();
            assert_eq!(reattached.source.shared_draft_id().as_ref(), Some(&id));
            assert!(
                reattached
                    .source
                    .current_body()
                    .unwrap()
                    .to_utf8()
                    .starts_with(b"B ")
            );
        });
        ATTACHED.set(true);
        view()
    }

    #[test]
    fn shared_untitled_handoff_preserves_the_local_peer_and_the_wire_identity() {
        let profile = handoff_test_directory();
        WORKSPACE_SCOPE.set(Some(profile.clone()));
        ATTACHED.set(false);
        let window = size(px(800.0), px(600.0));
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, window);
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&nsh_core::element::Root::of::<SharedUntitledHandoffFixture>());
        let _ = core.commit();
        assert!(ATTACHED.get());
        drop(core);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[component]
    fn HandoffFixture() -> impl IntoElement {
        let path = DOCUMENT.with(|document| document.borrow().clone().unwrap());
        let source_shell = Shell::new();
        let doc = source_shell
            .open_canonical_with_view(path.clone(), None)
            .unwrap();
        doc.gate.to_source();
        let destination = Shell::new();
        let alias = path.canonicalize().unwrap();
        let (clean, clean_body) = EditorHandoff::capture(&doc).unwrap();
        let (clean, clean_body) = roundtrip(&clean, &clean_body);
        let clean = clean
            .attach(
                &destination,
                Some(alias.clone()),
                Some(FileSource::open(&alias).unwrap()),
                clean_body,
            )
            .unwrap();
        assert!(!clean.needs_close_confirmation());
        assert_eq!(clean.source.recovery_format(), doc.source.recovery_format());
        assert_eq!(
            clean.source.current_body().unwrap().to_utf8(),
            doc.source.current_body().unwrap().to_utf8()
        );

        let blank = source_shell.unlisted_document(
            NativeView::new_file(
                settings::new_document_format("utf-8", "LF").0,
                texzi_document::Eol::Lf,
            ),
            None,
            Some(false),
        );
        let (blank, blank_body) = EditorHandoff::capture(&blank).unwrap();
        let (blank, blank_body) = roundtrip(&blank, &blank_body);
        let blank = blank.attach(&destination, None, None, blank_body).unwrap();
        assert!(!blank.needs_close_confirmation());
        assert_eq!(
            blank.source.current_body().unwrap().default_eol(),
            texzi_document::Eol::Lf
        );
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
        let (state, body) = EditorHandoff::capture(&doc).unwrap();
        let duplicate = Payload::Document {
            file: Some(NamedFile::capture(&alias).unwrap()),
            state: state.clone(),
        };
        let existing = existing::Stage::new(&source_shell, false).unwrap();
        assert!(existing.check(&source_shell, &duplicate).is_err());
        assert!(Rc::ptr_eq(&source_shell.current().unwrap(), &doc));
        let (moved, body) = roundtrip(&state, &body);
        let reopened = source_shell
            .open_canonical_with_view(alias.clone(), None)
            .unwrap();
        assert!(Rc::ptr_eq(&reopened, &doc));
        let child = moved
            .attach(
                &destination,
                Some(alias.clone()),
                Some(FileSource::open(&alias).unwrap()),
                body,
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

    #[component]
    fn LargeSourceHandoffFixture() -> impl IntoElement {
        let path = DOCUMENT.with(|document| document.borrow_mut().take().unwrap());
        let source = Shell::new();
        let doc = source.open_canonical_with_view(path.clone(), None).unwrap();
        assert!(doc.editable_body_ready());
        assert!(!doc.displayed_rich());
        let before = doc.source.snapshot().unwrap();
        let edit = doc
            .source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(0..0, "!".into())],
                ExternalSelections {
                    ranges: vec![(1, 1)],
                    primary: 0,
                },
                nsh_base::editor::ExternalEditKind::Typing,
            )
            .unwrap();

        let (state, body) = EditorHandoff::capture(&doc).unwrap();
        assert_eq!(body.len(), 16_793_600);
        let file = NamedFile::capture(&path).unwrap();
        file.verify_original(doc.source.save_baseline_identity())
            .unwrap();
        let payload = Payload::Document {
            file: Some(file),
            state,
        };
        let (decoded, received_body) = roundtrip(&payload, &body);
        assert!(received_body == body, "offered body changed on the wire");
        let Payload::Document {
            file: Some(file),
            state,
        } = decoded
        else {
            panic!("named source offer became a different payload");
        };
        let (path, pinned) = file.open().unwrap();
        let destination = Shell::new();
        let child = state
            .attach(
                &destination,
                Some(path.clone()),
                Some(pinned),
                received_body,
            )
            .unwrap();
        assert!(child.needs_close_confirmation());
        assert_eq!(child.path.get(), Some(path));
        assert!(
            child.source.current_body().unwrap().to_utf8().as_slice() == body.as_bytes(),
            "received document changed"
        );
        assert_eq!(
            child.source.snapshot().unwrap().selections.ranges,
            edit.snapshot.selections.ranges
        );
        ATTACHED.set(true);
        view()
    }

    #[test]
    fn source_handoff_accepts_text_whose_json_escapes_exceed_the_old_offer_limit() {
        const ROWS: usize = 16_384;
        const ROW_BYTES: usize = 1_024;
        let dir = handoff_test_directory();
        let path = dir.join("large-source.txt");
        // U+0001 is valid Source text. Its six-byte JSON escape took the old
        // offer beyond 96 MiB even for this file under the normal open cutoff.
        let mut original = vec![1; ROWS * (ROW_BYTES + 1) - 1];
        for byte in original[ROW_BYTES..].iter_mut().step_by(ROW_BYTES + 1) {
            *byte = b'\n';
        }
        std::fs::write(&path, &original).unwrap();
        DOCUMENT.with(|document| document.replace(Some(path.clone())));
        ATTACHED.set(false);
        let mut core =
            nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(335.0), px(240.0)));
        core.mount_root(&nsh_core::element::Root::new::<LargeSourceHandoffFixture>(
            || (),
        ));
        core.run_component_tasks();
        let _ = core.commit();
        let attached = ATTACHED.get();
        drop(core);
        DOCUMENT.with(|document| document.borrow_mut().take());
        assert!(
            std::fs::read(&path).unwrap() == original,
            "handoff changed the original file"
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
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
        let original_identity = FileSource::open(&document)
            .unwrap()
            .save_identity()
            .unwrap();
        let named = NamedFile::capture(&document).unwrap();
        named.verify_original(Some(original_identity)).unwrap();
        assert!(named.open().unwrap().1.verify_path(&document).is_ok());

        std::fs::rename(&document, &displaced).unwrap();
        std::fs::write(&document, bytes).unwrap();
        assert!(named.open().is_err());
        assert!(
            NamedFile::capture(&document)
                .unwrap()
                .verify_original(Some(original_identity))
                .is_err()
        );
        assert_eq!(std::fs::read(&document).unwrap(), bytes);
        assert_eq!(std::fs::read(&displaced).unwrap(), bytes);
        std::fs::remove_file(document).unwrap();
        std::fs::remove_file(displaced).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}

async fn receive_inner(shell: &Rc<Shell>, token: Token) -> Result<Received, String> {
    receive_into(shell, token, None).await
}

async fn receive_into(
    shell: &Rc<Shell>,
    token: Token,
    mut stage: Option<&mut existing::Stage>,
) -> Result<Received, String> {
    let (claim, body) = Claim::<Payload>::open(token).map_err(|error| error.to_string())?;
    if let Some(stage) = stage.as_ref() {
        stage.check(shell, claim.payload())?;
    }
    let (expected, _workspace_pin) = match claim.payload() {
        Payload::Document { file, state } => {
            let (path, pinned) = match file {
                Some(file) => {
                    let (path, pinned) = file.open().map_err(|error| error.to_string())?;
                    (Some(path), Some(pinned))
                }
                None => (None, None),
            };
            let doc = state.attach(shell, path, pinned, body)?;
            if let Some(stage) = stage.as_mut() {
                stage.attach(shell, doc.clone());
            } else {
                shell.docs.set(vec![doc.clone()]);
                shell.active.set(doc.id);
            }
            (Some(doc), None)
        }
        Payload::Settings { state, workspace } => {
            if !body.is_empty() {
                return Err(crate::i18n::text("handoff.unexpectedText").into());
            }
            let pin = attach_settings(shell, state, workspace.as_ref())?;
            if stage.is_some() {
                tab_actions::move_before(shell, Target::Settings, None);
            }
            (None, pin)
        }
    };
    let deadline = Instant::now() + HANDOFF_DEADLINE;
    while !mounted(shell, expected.as_ref()) {
        if Instant::now() >= deadline {
            return Err(crate::i18n::text("handoff.mount").into());
        }
        let _ = next_frame().await;
    }
    if let (Some(doc), Payload::Document { state, .. }) = (&expected, claim.payload()) {
        state.view.restore_reading_anchor(doc);
    }
    verify_settings_workspace(shell, claim.payload())?;
    claim.acknowledge().map_err(|error| error.to_string())?;
    let mut accepted = false;
    loop {
        match claim.decision().map_err(|error| error.to_string())? {
            Decision::Abort => {
                let _ = claim.finish();
                return Err(crate::i18n::text("handoff.sourceCancelled").into());
            }
            Decision::Commit if !accepted => {
                if !mounted(shell, expected.as_ref()) {
                    return Err(crate::i18n::text("handoff.expired").into());
                }
                verify_settings_workspace(shell, claim.payload())?;
                claim.accept().map_err(|error| error.to_string())?;
                accepted = true;
            }
            Decision::Commit if claim.released().map_err(|error| error.to_string())? => {
                verify_settings_workspace(shell, claim.payload())?;
                // Only an explicit opt-out may skip the recovery barrier.
                // The snapshot writers reject an unavailable session.
                if let Some(doc) = &expected
                    && session_recovery::enabled(shell)
                {
                    if doc.source.shared_draft_id().is_some() {
                        session_recovery::finish_shared_handoff(shell)
                            .await
                            .map_err(|error| error.to_string())?;
                    } else if doc.needs_close_confirmation() {
                        session_recovery::finish_retaining_drafts(shell)
                            .await
                            .map_err(|error| error.to_string())?;
                    }
                }
                // Even an ambiguous COMPLETED write must go through FINAL:
                // the sender could already have observed the durable receipt.
                #[cfg(test)]
                named_commit::after_release(&claim);
                let failed = claim.complete().is_err();
                return match resolve_final(shell, expected.as_ref(), || {
                    claim.poll_final(failed || Instant::now() >= deadline)
                })
                .await
                {
                    Ok(Decision::Commit) => {
                        let _ = claim.finish();
                        Ok(Received::Confirmed)
                    }
                    Ok(Decision::Abort) => Err(crate::i18n::text("handoff.aborted").into()),
                    Ok(Decision::Pending) => {
                        unreachable!("resolve_final waits for a terminal receipt")
                    }
                    Err(error) => Ok(Received::Uncertain(error)),
                };
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err(crate::i18n::text("handoff.incomplete").into());
        }
        let _ = next_frame().await;
    }
}

fn attach_settings(
    shell: &Shell,
    state: &settings_view::Handoff,
    workspace: Option<&Workspace>,
) -> Result<Option<File>, String> {
    let pinned = workspace
        .map(Workspace::open)
        .transpose()
        .map_err(|error| error.to_string())?;
    let scope = pinned.as_ref().map(|(root, _)| root.as_path());
    if let (Some(expected), Some(current)) = (scope, shell.root.get_untracked())
        && current.as_os_str() != expected.as_os_str()
    {
        return Err(crate::i18n::text("handoff.workspaceMismatch").into());
    }
    // Scope and the imported drafts become observable together; no setting
    // action runs while the receiver is waiting for the final receipt.
    batch(|| -> Result<(), String> {
        if !shell.settings_view.receive_handoff(state, scope) {
            return Err(crate::i18n::text("handoff.invalidSettings").into());
        }
        shell.settings_view.set_transfer_pending(true);
        if let Some(scope) = scope {
            shell.root.set(Some(scope.to_owned()));
        }
        shell.settings_tab.set(SettingsTab::Active);
        Ok(())
    })?;
    Ok(pinned.map(|(_, pin)| pin))
}

fn verify_settings_workspace(shell: &Shell, payload: &Payload) -> Result<(), String> {
    if let Payload::Settings {
        workspace: Some(workspace),
        ..
    } = payload
    {
        let (expected, _pin) = workspace.open().map_err(|error| error.to_string())?;
        if !shell.root.with(|root| {
            root.as_ref()
                .is_some_and(|root| root.as_os_str() == expected.as_os_str())
        }) {
            return Err(crate::i18n::text("handoff.removed").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod named_commit;
