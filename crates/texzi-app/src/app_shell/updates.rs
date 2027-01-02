//! Window-owned update requests. Cancelled and superseded replies cannot
//! reopen an earlier offer.

mod background;
mod indicator;
pub(super) use indicator::badge;

use super::{
    Shell,
    notifications::{self, Severity, log::Event},
    update_msix, update_native, update_release,
};
use crate::{
    origami::{CONTROL_STATES, color, ribbon},
    settings::{Settings, UpdateAttempt, UpdateReminder},
    update_deploy::{PrepareError, ReceiptRead, WorkerStatus, worker_status},
};
use nsh_core::{
    element::{blocking, set_interval},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use update_release::{CheckError, Distribution, Offer, RELEASE_PAGE};

// One deadline covers both GitHub requests, redirects and the worker queue.
const CHECK_DEADLINE: Duration = Duration::from_secs(20);
type CheckResult = Result<Option<Offer>, CheckError>;
const REMIND_AFTER: Duration = Duration::from_secs(24 * 3600);
const INSTALL_RECEIPT_TIMEOUT: Duration = Duration::from_secs(3600);
const CHECKSUM_NOTICE_KEY: &str = "updates.checksum-failed";
const READY_NOTICE_KEY: &str = "updates.ready";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Phase {
    Verify,
    Unpack,
    Stage,
    Protect,
    Seal,
    Restart,
}
impl Phase {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Verify => "updates.verifyingFiles",
            Self::Unpack => "updates.unpacking",
            Self::Stage => "updates.staging",
            Self::Protect => "updates.protecting",
            Self::Seal => "updates.sealing",
            Self::Restart => "updates.restarting",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Checking,
    Peer(&'static str),
    Preparing(Phase),
    Current,
    Available(Offer),
    Downloading {
        offer: Offer,
        received: Arc<Progress>,
    },
    Ready(Arc<update_msix::Staged>),
    Applying,
    CheckFailed(CheckError),
    Failed(String),
    ChecksumFailed {
        error: String,
        offer: Offer,
    },
}

#[derive(Debug, Default)]
struct Progress {
    bytes: AtomicU64,
}

impl PartialEq for Progress {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Progress {}

pub(super) struct Controller {
    background: background::Background,
    distribution: Distribution,
    state: Signal<State>,
    request: Cell<u64>,
    automatic: Cell<bool>,
    #[cfg(test)]
    replies: RefCell<std::collections::VecDeque<tokio::sync::oneshot::Receiver<CheckResult>>>,
    cancel_download: RefCell<Option<Arc<AtomicBool>>>,
    on_exit: Signal<Option<Arc<update_msix::Staged>>>,
}

pub(super) struct RecoveryTarget(UpdateAttempt);

impl RecoveryTarget {
    pub(super) fn for_attempt(attempt: &UpdateAttempt) -> Self {
        Self(attempt.clone())
    }

    pub(super) fn window(&self) -> &str {
        &self.0.window
    }

    fn matches(&self, attempt: &UpdateAttempt) -> bool {
        self.0 == *attempt
    }
}

impl Controller {
    pub(super) fn new() -> Rc<Self> {
        #[cfg(test)]
        let distribution = download_notice_tests::MOUNT_DISTRIBUTION
            .take()
            .unwrap_or_else(Distribution::running);
        #[cfg(not(test))]
        let distribution = Distribution::running();
        Rc::new(Self {
            background: background::Background::default(),
            distribution,
            state: signal(State::Idle),
            request: Cell::new(0),
            automatic: Cell::new(false),
            #[cfg(test)]
            replies: RefCell::default(),
            cancel_download: RefCell::new(None),
            on_exit: signal(None),
        })
    }

    fn can_check_native(&self) -> bool {
        #[cfg(test)]
        if !self.replies.borrow().is_empty() {
            return true;
        }
        update_native::public_key().is_some()
    }

    pub(super) fn check(self: &Rc<Self>, shell: &Rc<Shell>, automatic: bool) {
        if matches!(
            self.state.get_untracked(),
            State::Checking
                | State::Downloading { .. }
                | State::Ready(_)
                | State::Applying
                | State::Preparing(_)
        ) {
            return;
        }
        if automatic
            && (!auto_enabled(shell)
                || (self.distribution == Distribution::Native && !self.can_check_native()))
        {
            return;
        }
        if !self.acquire() {
            return;
        }
        self.automatic.set(automatic);
        let ticket = self.begin_request(shell);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.cancel_download.replace(Some(cancelled.clone()));
        shell.notifications.dismiss_source("updates.check-failed");
        shell.notifications.dismiss_source("updates.available");
        shell
            .notifications
            .log_update(Severity::Info, Event::Checking);
        let deadline = nsh_core::time::now() + CHECK_DEADLINE;
        self.state.set(State::Checking);
        // Changing state replaces the pressed row immediately. Neither the fetch nor
        // its watchdog may be owned by that row (or by a disposable settings pane).
        shell.owner.run(|| {
            let timeout = Rc::downgrade(shell);
            set_timeout(CHECK_DEADLINE, move || {
                if let Some(shell) = timeout.upgrade() {
                    shell
                        .updates
                        .finish_check(&shell, ticket, automatic, Err(CheckError::Timeout));
                }
            });
            let distribution = self.distribution;
            let active = Rc::downgrade(shell);
            #[cfg(test)]
            let reply = self.replies.borrow_mut().pop_front();
            spawn(async move {
                let fetch = async move {
                    blocking(move || update_release::check(distribution, &cancelled))
                        .await
                        .unwrap_or(Err(CheckError::Network))
                };
                #[cfg(test)]
                let result = match reply {
                    Some(reply) => reply.await.unwrap_or(Err(CheckError::Network)),
                    None => fetch.await,
                };
                #[cfg(not(test))]
                let result = fetch.await;
                if let Some(shell) = active.upgrade() {
                    let result = if nsh_core::time::now() >= deadline {
                        Err(CheckError::Timeout)
                    } else {
                        result
                    };
                    shell
                        .updates
                        .finish_check(&shell, ticket, automatic, result);
                }
            });
        });
    }

    fn finish_check(&self, shell: &Rc<Shell>, ticket: u64, automatic: bool, result: CheckResult) {
        if self.request.get() != ticket || self.state.get_untracked() != State::Checking {
            return;
        }
        if automatic && !auto_enabled(shell) {
            self.cancel();
            return;
        }
        if let Some(cancelled) = self.cancel_download.borrow_mut().take() {
            cancelled.store(true, Ordering::Release);
        }
        let (level, event) = match &result {
            Ok(Some(_)) => (Severity::Success, Event::Available),
            Ok(None) => (Severity::Success, Event::Current),
            Err(error) => (
                Severity::Error,
                match error {
                    CheckError::Timeout => Event::Timeout,
                    CheckError::Network => Event::Offline,
                    CheckError::InvalidRelease => Event::InvalidRelease,
                    CheckError::InvalidChecksum => Event::InvalidChecksum,
                    CheckError::WrongPackage => Event::WrongPackage,
                },
            ),
        };
        shell.notifications.log_update(level, event);
        if result.is_ok() {
            let _ = shell
                .settings
                .write_update_preferences(|state| state.last_check = Some(now()));
        }
        let next = match result {
            Ok(Some(offer)) if automatic && quietly_deferred(shell, &offer.version) => State::Idle,
            Ok(Some(offer)) if self.distribution == Distribution::Native => {
                let controller = shell.updates.clone();
                shell.owner.run(|| controller.start_download(shell, offer));
                return;
            }
            Ok(Some(offer)) => {
                let goto = Rc::downgrade(shell);
                shell.notifications.post(
                    "updates.available",
                    Severity::Info,
                    crate::i18n::Message::template(
                        "updates.available",
                        &[("version", &offer.version)],
                    ),
                    crate::i18n::Message::Resource("updates.openAboutUpdatesForDownloadOptions"),
                    Some(notifications::Action::new(
                        crate::i18n::Message::Resource("updates.viewUpdate"),
                        move || {
                            if let Some(shell) = goto.upgrade() {
                                shell.settings_view.open_updates();
                                shell.open_settings(true);
                            }
                        },
                    )),
                );
                State::Available(offer)
            }
            Ok(None) => State::Current,
            Err(_) if automatic && self.distribution != Distribution::Native => State::Idle,
            Err(error) => {
                let retry = Rc::downgrade(shell);
                shell.notifications.post(
                    "updates.check-failed",
                    Severity::Error,
                    crate::i18n::Message::Resource("updates.cannotCheckForUpdates"),
                    crate::i18n::Message::Resource(error.resource()),
                    Some(notifications::Action::new(
                        crate::i18n::Message::Resource("common.retry"),
                        move || {
                            if let Some(shell) = retry.upgrade() {
                                shell.updates.check(&shell, false);
                            }
                        },
                    )),
                );
                State::CheckFailed(error)
            }
        };
        self.background
            .release(matches!(next, State::CheckFailed(_)));
        self.state.set(next);
    }

    fn begin_request(&self, shell: &Shell) -> u64 {
        let id = self.next_request();
        shell.notifications.dismiss_source(CHECKSUM_NOTICE_KEY);
        id
    }

    fn next_request(&self) -> u64 {
        let ticket = self.request.get().wrapping_add(1);
        self.request.set(ticket);
        ticket
    }

    pub(super) fn cancel_background(&self) {
        if self.automatic.get() {
            self.cancel();
        }
    }

    fn cancel(&self) {
        let next = match self.state.get_untracked() {
            State::Checking => State::Idle,
            State::Downloading { offer, .. } => State::Available(offer),
            _ => return,
        };
        self.next_request();
        if let Some(cancel) = self.cancel_download.borrow_mut().take() {
            cancel.store(true, Ordering::Release);
        }
        self.background.release(false);
        self.state.set(next);
    }

    fn dismiss(self: &Rc<Self>, shell: &Rc<Shell>, version: &semver::Version, skip: bool) {
        let key = version.to_string();
        if let Err(error) = shell.settings.write_update_preferences(|state| {
            if skip {
                state.skipped_version = Some(key.clone());
                state.reminder = None;
            } else {
                state.reminder = Some(UpdateReminder {
                    version: key.clone(),
                    after: now().saturating_add(REMIND_AFTER.as_secs()),
                });
            }
        }) {
            shell
                .notice
                .set(crate::i18n::format("updates.choiceFailed", &[("error", &error)]).into());
            return;
        }
        // The signed, verified package belongs to this running session. Later
        // suppresses the notification, never drops the user's ready package.
        if !skip
            && self.distribution == Distribution::Native
            && matches!(self.state.get_untracked(), State::Ready(_))
        {
            shell
                .notice
                .set(crate::i18n::text("updates.keptReady").into());
            let weak = Rc::downgrade(shell);
            let ticket = self.request.get();
            shell.owner.run(|| {
                set_timeout(REMIND_AFTER, move || {
                    if let Some(shell) = weak.upgrade()
                        && auto_enabled(&shell)
                        && shell.updates.request.get() == ticket
                        && let State::Ready(ready) = shell.updates.state.get_untracked()
                        && ready.offer.version.to_string() == key
                        && !quietly_deferred(&shell, &ready.offer.version)
                    {
                        shell.updates.notify_ready(&shell);
                    }
                });
            });
            return;
        }
        self.state.set(State::Idle);
        if !skip {
            let shell = Rc::downgrade(shell);
            set_timeout(REMIND_AFTER, move || {
                if let Some(shell) = shell.upgrade()
                    && shell
                        .settings
                        .update_preferences()
                        .reminder
                        .is_some_and(|reminder| reminder.version == key)
                {
                    shell.updates.check(&shell, true);
                }
            });
        }
    }

    fn install_result(
        &self,
        shell: &Shell,
    ) -> Option<(UpdateAttempt, crate::update_deploy::UpdateResult)> {
        if self.distribution != Distribution::Installed {
            return None;
        }
        let attempt = shell.settings.update_preferences().awaiting_result?;
        let family = crate::update_deploy::installed_family().ok()?;
        let result = install_result_for(&attempt, &family)?;
        Some((attempt, result))
    }

    pub(super) fn recovery_target(&self, shell: &Shell) -> Option<RecoveryTarget> {
        if self.distribution != Distribution::Installed {
            return None;
        }
        let attempt = shell.settings.update_preferences().awaiting_result?;
        let family = crate::update_deploy::installed_family().ok()?;
        attempt_recovery_target(&attempt, &family)?;
        Some(RecoveryTarget::for_attempt(&attempt))
    }

    pub(super) fn watch_install_result(&self, shell: &Rc<Shell>) {
        if self.distribution != Distribution::Installed {
            return;
        }
        let Some(attempt) = shell.settings.update_preferences().awaiting_result else {
            return;
        };
        let Ok(family) = crate::update_deploy::installed_family() else {
            return;
        };
        if !family.eq_ignore_ascii_case(&attempt.family) {
            return;
        }
        if expired_attempt_can_retire(
            &attempt,
            &family,
            now(),
            super::session_recovery::update_checkpoint_absent,
        ) && take_attempt(&shell.settings, &attempt).is_some()
        {
            crate::update_deploy::retire_stage(&attempt.staging_directory, &attempt.helper);
            shell.notifications.post(
                "updates.result-missing",
                notifications::Severity::Warning,
                crate::i18n::Message::Resource("updates.cannotVerifyUpdateResult"),
                crate::i18n::Message::Resource("updates.noRecoveryRecordCheckYourInSettings"),
                None,
            );
        } else if self.install_result(shell).is_some() {
            shell.notifications.post(
                "updates.recovery-ready",
                notifications::Severity::Info,
                crate::i18n::Message::Resource("updates.updateResultReady"),
                crate::i18n::Message::Resource("updates.reopenTexziToSeeTheWorkspace"),
                None,
            );
        } else if attempt_worker_status(&attempt) != WorkerStatus::Exited {
            let shell = Rc::downgrade(shell);
            set_timeout(Duration::from_secs(2), move || {
                if let Some(shell) = shell.upgrade() {
                    shell.updates.watch_install_result(&shell);
                }
            });
        } else if let Some(recovery) = interrupted_checkpoint(&attempt) {
            let message = match recovery {
                InterruptedRecovery::MissingReceipt => {
                    crate::i18n::text("updates.noCompletionRecordFromTheYourWorkspace")
                }
                InterruptedRecovery::OtherHelperReceipt => {
                    crate::i18n::text("updates.updateRecordMismatchCloseThisYourWorkspace")
                }
            };
            shell.notifications.post(
                "updates.recovery-ready",
                notifications::Severity::Warning,
                crate::i18n::Message::Resource("updates.cannotVerifyUpdateResult"),
                message,
                None,
            );
        }
    }

    pub(super) fn present_install_result(
        &self,
        shell: &Shell,
        claimed: Option<&RecoveryTarget>,
    ) -> bool {
        let Some((attempt, result)) = self.install_result(shell) else {
            return false;
        };
        if !take_install_result(
            &shell.settings,
            &attempt,
            claimed,
            super::session_recovery::update_checkpoint_absent,
        ) {
            return false;
        }
        crate::update_deploy::retire_stage(&attempt.staging_directory, &attempt.helper);
        let uncertain = result.uncertain;
        match (result.installed, result.error, result.relaunch_error) {
            (true, _, None) => shell.notifications.post(
                "updates.installed",
                notifications::Severity::Success,
                crate::i18n::Message::Resource("updates.updateInstalled"),
                crate::i18n::Message::template(
                    "updates.current",
                    &[("version", &env!("CARGO_PKG_VERSION"))],
                ),
                None,
            ),
            (installed, failure, relaunch) => {
                let message = failure.or(relaunch).unwrap_or_else(|| {
                    crate::i18n::text("updates.windowsDidNotConfirmTheUpdate").into()
                });
                self.state.set(State::Failed(message.clone()));
                let title = if uncertain {
                    crate::i18n::text("updates.updateUnconfirmed")
                } else if installed {
                    crate::i18n::text("updates.updateInstalledAutomaticRestartFailed")
                } else {
                    crate::i18n::text("updates.updateNotInstalled")
                };
                shell.notifications.post(
                    "updates.install-result",
                    notifications::Severity::Warning,
                    title,
                    message,
                    None,
                );
            }
        }
        true
    }

    pub(super) fn present_interrupted_recovery(
        &self,
        shell: &Shell,
        claimed: &RecoveryTarget,
    ) -> bool {
        if self.distribution != Distribution::Installed {
            return false;
        }
        let Ok(family) = crate::update_deploy::installed_family() else {
            return false;
        };
        let Some(recovery) = complete_interrupted_recovery(&shell.settings, &family, Some(claimed))
        else {
            return false;
        };
        let message = match recovery {
            InterruptedRecovery::MissingReceipt => {
                crate::i18n::text("updates.noCompletionRecordRecoveryDataAndVersion")
            }
            InterruptedRecovery::OtherHelperReceipt => {
                crate::i18n::text("updates.updateRecordMismatchRecoveryDataAndVersion")
            }
        };
        shell.notifications.post(
            "updates.result-missing",
            notifications::Severity::Warning,
            crate::i18n::Message::Resource("updates.cannotVerifyUpdateResult"),
            message,
            None,
        );
        true
    }

    fn download(self: &Rc<Self>, shell: &Rc<Shell>, offer: Offer) {
        if self.distribution == Distribution::Portable
            || !matches!(self.state.get_untracked(), State::Available(ref offered) if offered == &offer)
        {
            return;
        }
        self.automatic.set(false);
        shell.owner.run(|| self.start_download(shell, offer));
    }

    fn retry_checksum(self: &Rc<Self>, shell: &Rc<Shell>, id: u64) {
        if self.request.get() == id
            && self.distribution != Distribution::Portable
            && let State::ChecksumFailed { offer, .. } = self.state.get_untracked()
        {
            self.automatic.set(false);
            shell.owner.run(|| self.start_download(shell, offer));
        }
    }

    fn start_download(self: &Rc<Self>, shell: &Rc<Shell>, offer: Offer) {
        let id = self.begin_request(shell);
        if !self.acquire() {
            return;
        }
        self.background.phase("updates.fetching");
        let received = Arc::<Progress>::default();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_download.replace(Some(cancel.clone()));
        self.state.set(State::Downloading {
            offer: offer.clone(),
            received: received.clone(),
        });
        let controller = self.clone();
        let native = self.distribution == Distribution::Native;
        let shell = Rc::downgrade(shell);
        spawn(async move {
            let result =
                blocking(move || update_msix::download(native, offer, &cancel, &received.bytes))
                    .await
                    .unwrap_or_else(|_| {
                        Err(crate::i18n::text("updates.downloadInterrupted")
                            .to_owned()
                            .into())
                    });
            controller.finish_download(shell.upgrade().as_ref(), id, result);
        });
    }

    fn notify_ready(&self, shell: &Rc<Shell>) {
        let open = Rc::downgrade(shell);
        shell.notifications.post(
            READY_NOTICE_KEY,
            notifications::Severity::Success,
            crate::i18n::Message::Resource("updates.updateReady"),
            crate::i18n::Message::Resource(if self.distribution == Distribution::Native {
                "updates.nativeVerified"
            } else {
                "updates.packageVerifiedKeepDraftsBeforeRestarting"
            }),
            Some(notifications::Action::new(
                crate::i18n::Message::Resource("updates.viewUpdate"),
                move || {
                    if let Some(shell) = open.upgrade() {
                        shell.settings_view.open_updates();
                        shell.open_settings(true);
                    }
                },
            )),
        );
    }

    fn finish_download(
        self: &Rc<Self>,
        shell: Option<&Rc<Shell>>,
        id: u64,
        result: Result<update_msix::Staged, update_msix::DownloadError>,
    ) {
        if self.request.get() != id {
            return;
        }
        if self.automatic.get() && shell.is_none_or(|s| !auto_enabled(s)) {
            self.cancel();
            return;
        }
        self.cancel_download.replace(None);
        let next = match result {
            Ok(update) => {
                if let Some(shell) = shell {
                    self.notify_ready(shell);
                }
                State::Ready(Arc::new(update))
            }
            Err(update_msix::DownloadError::Verification(
                error @ update_msix::VerifyError::Checksum,
            )) => {
                let State::Downloading { offer, .. } = self.state.get_untracked() else {
                    return;
                };
                let error = error.message();
                if let Some(shell) = shell {
                    let controller = Rc::downgrade(self);
                    let active = Rc::downgrade(shell);
                    shell.notifications.post(
                        CHECKSUM_NOTICE_KEY,
                        notifications::Severity::Error,
                        crate::i18n::Message::Resource("updates.packageVerificationFailed"),
                        crate::i18n::Message::template(
                            "updates.cancelUpgrade",
                            &[("error", &error)],
                        ),
                        Some(notifications::Action::new(
                            crate::i18n::Message::Resource("updates.retryDownload"),
                            move || {
                                if let (Some(controller), Some(shell)) =
                                    (controller.upgrade(), active.upgrade())
                                {
                                    controller.retry_checksum(&shell, id);
                                }
                            },
                        )),
                    );
                }
                State::ChecksumFailed { error, offer }
            }
            Err(error) => State::Failed(error.message()),
        };
        if matches!(next, State::Ready(_)) {
            self.background.phase("updates.updateReady");
        } else {
            self.background.release(true);
        }
        let _ = self.state.try_set(next);
    }

    pub(super) fn handle_close(self: &Rc<Self>, shell: &Rc<Shell>) -> bool {
        if self.distribution == Distribution::Native {
            return false;
        }
        let queued = self.on_exit.get_untracked();
        if let Some(update) = queued {
            self.apply(shell, update);
            true
        } else {
            false
        }
    }

    fn apply(self: &Rc<Self>, shell: &Rc<Shell>, update: Arc<update_msix::Staged>) {
        if shell.escape_blocked()
            || shell.handoff_pending.get()
            || shell.saving_explicitly.get()
            || shell.auto_saving.get().is_some()
            || shell.folder_replace.in_progress()
        {
            shell.notice.set(
                crate::i18n::text("updates.finishEditingAndFileOperationsBeforeInstalling").into(),
            );
            return;
        }
        if shell.blitz.blocks_restart() {
            shell
                .notice
                .set(crate::i18n::text("updates.resolveYourBlitzDraftAndBeforeInstalling").into());
            return;
        }
        // Busy operations can defer an exit update. Once preparation is
        // attempted, a failure should leave a manual retry and normal close.
        self.on_exit.set(None);
        let window = match super::session_recovery::update_window(shell) {
            Ok(window) => window,
            Err(error) => {
                shell.notice.set(error.to_string());
                return;
            }
        };
        let controller = self.clone();
        let owner = shell.clone();
        let retained = update.clone();
        shell.modal.set(true);
        self.state.set(State::Applying);
        spawn(async move {
            let mut reserved = false;
            let prepared = blocking(move || {
                crate::update_deploy::prepare(
                    &retained.path(),
                    retained.offer.bytes,
                    retained.offer.sha256,
                    retained.package_version,
                )
            })
            .await;
            let package_missing = matches!(&prepared, Ok(Err(PrepareError::PackageMissing)));
            let result = async {
                let helper = prepared
                    .map_err(|error| error.to_string())?
                    .map_err(PrepareError::message)?;
                if owner.blitz.blocks_restart()
                    || owner.panel_composing()
                    || owner.current().is_some_and(|doc| doc.gate.busy())
                    || owner.folder_replace.in_progress()
                    || owner.saving_explicitly.get()
                    || owner.auto_saving.get().is_some()
                {
                    return Err(crate::i18n::text(
                        "updates.editingOrFileActivityChangedUpdatePaused",
                    )
                    .into());
                }
                let family = crate::update_deploy::installed_family()?;
                // Persist the recovery pointer only after its checkpoint is durable.
                let checkpoint_written = super::session_recovery::finish_for_update(&owner)
                    .await
                    .map_err(|error| {
                    crate::i18n::format("updates.draftFailure", &[("error", &error)])
                })?;
                let mut previous = None;
                owner
                    .settings
                    .write_update_preferences(|state| {
                        let started = now();
                        if state.awaiting_result.as_ref().is_none_or(|attempt| {
                            expired_attempt_can_retire(
                                attempt,
                                &family,
                                started,
                                super::session_recovery::update_checkpoint_absent,
                            )
                        }) {
                            previous = state.awaiting_result.take();
                            state.awaiting_result = Some(UpdateAttempt {
                                staging_directory: update.stage_name().into(),
                                version: update.package_version,
                                started,
                                family,
                                window,
                                worker_pid: helper.worker_pid,
                                worker_created: helper.worker_created,
                                helper: helper.executable_name().into(),
                                checkpoint_written: Some(checkpoint_written),
                            });
                            reserved = true;
                        }
                    })
                    .map_err(|error| {
                        crate::i18n::format("updates.locationFailure", &[("error", &error)])
                    })?;
                if !reserved {
                    return Err(
                        crate::i18n::text("updates.windowsIsStillProcessingAnotherUpdate").into(),
                    );
                }
                if let Some(previous) = previous {
                    crate::update_deploy::retire_stage(
                        &previous.staging_directory,
                        &previous.helper,
                    );
                }
                crate::update_deploy::ensure_single_editor()?;
                helper.commit()
            }
            .await;
            owner.modal.set(false);
            match result {
                Ok(()) => {
                    controller.on_exit.set(None);
                    owner.close_for_good();
                }
                Err(error) => {
                    if reserved {
                        let _ = owner.settings.write_update_preferences(|state| {
                            if state.awaiting_result.as_ref().is_some_and(|attempt| {
                                attempt.staging_directory == update.stage_name()
                            }) {
                                state.awaiting_result = None;
                            }
                        });
                    }
                    let action = if package_missing {
                        owner.notifications.dismiss_source(READY_NOTICE_KEY);
                        controller.state.set(State::Available(update.offer.clone()));
                        let shell = Rc::downgrade(&owner);
                        Some(notifications::Action::new(
                            crate::i18n::Message::Resource("updates.viewUpdate"),
                            move || {
                                if let Some(shell) = shell.upgrade() {
                                    shell.settings_view.open_updates();
                                    shell.open_settings(true);
                                }
                            },
                        ))
                    } else {
                        controller.state.set(State::Ready(update));
                        None
                    };
                    owner.notice.set(error.clone());
                    owner.notifications.post(
                        "updates.restart-failed",
                        notifications::Severity::Error,
                        crate::i18n::Message::Resource("updates.updateNotInstalled"),
                        error,
                        action,
                    );
                }
            }
        });
    }

    fn apply_native(self: &Rc<Self>, shell: &Rc<Shell>, update: Arc<update_msix::Staged>) {
        if self.distribution != Distribution::Native
            || shell.modal.get()
            || !matches!(self.state.get_untracked(), State::Ready(ref current) if Arc::ptr_eq(current,&update))
        {
            return;
        }
        if let Err(message) = native_guard(shell) {
            shell.notice.set(crate::i18n::text(message).into());
            return;
        }
        let owner = shell.clone();
        let controller = self.clone();
        shell.modal.set(true);
        controller.background.phase("updates.preparing");
        self.state.set(State::Preparing(Phase::Verify));
        let started = std::time::Instant::now();
        owner.notifications.log_preparation(Phase::Verify, 0);
        shell.owner.run(move || {
            spawn(async move {
                // A second window can be closed without discarding or reopening
                // the verified package. The final installation check still runs.
                if !matches!(blocking(update_native::alone).await, Ok(true)) {
                    log::info!(
                        "update preflight blocked elapsed_ms={}",
                        started.elapsed().as_millis()
                    );
                    controller.background.phase("updates.updateReady");
                    controller.state.set(State::Ready(update));
                    owner.modal.set(false);
                    owner
                        .notice
                        .set(crate::i18n::text("updates.nativeBlocked").into());
                    return;
                }
                let result = async {
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(Phase, u64)>();
                    let stage = controller.state;
                    let history = owner.notifications.clone();
                    let monitor = owner.owner.run(|| {
                        spawn(async move {
                            while let Some((phase, elapsed)) = rx.recv().await {
                                history.log_preparation(phase, elapsed);
                                stage.set(State::Preparing(phase));
                            }
                        })
                    });
                    let prepared = blocking(move || {
                        update_native::prepare(&update.path(), &update.offer, |phase| {
                            let _ = tx.send((phase, started.elapsed().as_millis() as u64));
                        })
                    })
                    .await;
                    // Drain the two finite worker milestones before any later phase.
                    let _ = monitor.await;
                    let staged = prepared
                        .ok()
                        .and_then(Result::ok)
                        .ok_or("updates.nativeBlocked")?;
                    let advance = |phase| {
                        controller.state.set(State::Preparing(phase));
                        owner
                            .notifications
                            .log_preparation(phase, started.elapsed().as_millis() as u64);
                    };
                    advance(Phase::Protect);
                    native_guard(&owner)?;
                    super::session_recovery::finish_for_update(&owner)
                        .await
                        .map_err(|_| "updates.nativeSave")?;
                    advance(Phase::Seal);
                    let staged = blocking(move || staged.seal())
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .ok_or("updates.nativeBlocked")?;
                    // No yield after the last draft/file/activity guard. A stale
                    // offer or a late edit cannot authorize a swap on exit.
                    native_guard(&owner)?;
                    if !update_native::alone() || update_native::installation().is_none() {
                        return Err("updates.nativeBlocked");
                    }
                    advance(Phase::Restart);
                    nsh_core::restart::remember_program();
                    staged.finish().map_err(|_| "updates.nativeBlocked")?;
                    Ok(())
                }
                .await;
                owner.notifications.dismiss_source(READY_NOTICE_KEY);
                log::info!(
                    "update finish elapsed_ms={} result={:?}",
                    started.elapsed().as_millis(),
                    result
                );
                if let Err(key) = result {
                    owner
                        .notifications
                        .log_update(Severity::Error, Event::UpdateFailed);
                    controller.background.release(true);
                    owner.modal.set(false);
                    controller
                        .state
                        .set(State::Failed(crate::i18n::text(key).to_owned()));
                    owner.notice.set(crate::i18n::text(key).into());
                } else {
                    owner.modal.set(false);
                    nsh_core::element::desktop::restart();
                }
            })
        });
    }

    fn confirm(self: &Rc<Self>, shell: &Rc<Shell>, update: Arc<update_msix::Staged>) {
        if shell.escape_blocked() {
            return;
        }
        let count = unmatched_drafts(shell);
        let target = shell.clone();
        let controller = self.clone();
        super::await_shell_modal(
            &shell.owner,
            shell.modal.clone(),
            move || {
                nsh_base::alert_dialog()
                    .title(crate::i18n::text("updates.restartToUpdate"))
                    .description(crate::i18n::format("updates.unsaved", &[("count", &count)]))
                    .cancel("cancel", crate::i18n::text("draftclose.keepEditing"))
                    .action("on-exit", crate::i18n::text("updates.updateOnExit"))
                    .action(
                        "restart",
                        crate::i18n::text("updates.saveDraftsAndRestartNow"),
                    )
                    .close_on_escape(true)
                    .show()
            },
            move |result| match result.ok().and_then(|result| result.action).as_deref() {
                Some("restart") => controller.apply(&target, update.clone()),
                Some("on-exit") => {
                    controller.on_exit.set(Some(update.clone()));
                    target
                        .notice
                        .set(crate::i18n::text("updates.installWhenThisWindowCloses").into());
                }
                _ => target.restore_editor_focus(),
            },
        );
    }
}

fn install_result_for(
    attempt: &UpdateAttempt,
    family: &str,
) -> Option<crate::update_deploy::UpdateResult> {
    if !attempt.family.eq_ignore_ascii_case(family) {
        return None;
    }
    let ReceiptRead::Matched(result) = read_attempt_result(attempt) else {
        return None;
    };
    if result.installed && update_msix::Identity::current()?.version < attempt.version {
        return None;
    }
    Some(result)
}

pub(super) fn attempt_recovery_target<'a>(
    attempt: &'a UpdateAttempt,
    family: &str,
) -> Option<&'a str> {
    if !attempt.family.eq_ignore_ascii_case(family) {
        return None;
    }
    (install_result_for(attempt, family).is_some() || interrupted_checkpoint(attempt).is_some())
        .then_some(attempt.window.as_str())
}

fn read_attempt_result(attempt: &UpdateAttempt) -> ReceiptRead {
    crate::update_deploy::read_result(
        &attempt.staging_directory,
        attempt.version,
        &attempt.family,
        &attempt.helper,
    )
}

fn attempt_worker_status(attempt: &UpdateAttempt) -> WorkerStatus {
    worker_status(attempt.worker_pid, attempt.worker_created)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InterruptedRecovery {
    MissingReceipt,
    OtherHelperReceipt,
}

fn interrupted_checkpoint(attempt: &UpdateAttempt) -> Option<InterruptedRecovery> {
    if attempt.checkpoint_written == Some(false)
        || attempt_worker_status(attempt) != WorkerStatus::Exited
    {
        return None;
    }
    // The saved window belongs to the recorded attempt, independently of
    // any receipt whose helper does not match that attempt.
    match read_attempt_result(attempt) {
        ReceiptRead::Unavailable => Some(InterruptedRecovery::MissingReceipt),
        ReceiptRead::OtherHelper => Some(InterruptedRecovery::OtherHelperReceipt),
        ReceiptRead::Matched(_) => None,
    }
}

pub(super) fn expired_attempt_can_retire(
    attempt: &UpdateAttempt,
    family: &str,
    timestamp: u64,
    checkpoint_absent: impl FnOnce(&str) -> bool,
) -> bool {
    if !attempt.family.eq_ignore_ascii_case(family)
        || timestamp.saturating_sub(attempt.started) < INSTALL_RECEIPT_TIMEOUT.as_secs()
        || attempt_worker_status(attempt) != WorkerStatus::Exited
    {
        return false;
    }
    let result = read_attempt_result(attempt);
    if matches!(result, ReceiptRead::OtherHelper) {
        return false;
    }
    match attempt.checkpoint_written {
        Some(false) => matches!(result, ReceiptRead::Unavailable),
        None => matches!(result, ReceiptRead::Unavailable) && checkpoint_absent(&attempt.window),
        Some(true) => checkpoint_absent(&attempt.window),
    }
}

fn take_attempt(settings: &Settings, attempt: &UpdateAttempt) -> Option<UpdateAttempt> {
    let mut taken = None;
    settings
        .write_update_preferences(|state| {
            if state.awaiting_result.as_ref() == Some(attempt) {
                taken = state.awaiting_result.take();
            }
        })
        .ok()?;
    taken
}

pub(super) fn take_install_result(
    settings: &Settings,
    attempt: &UpdateAttempt,
    claimed: Option<&RecoveryTarget>,
    checkpoint_absent: impl FnOnce(&str) -> bool,
) -> bool {
    let may_consume = attempt.checkpoint_written == Some(false)
        || claimed.is_some_and(|target| target.matches(attempt))
        || attempt.checkpoint_written.is_none() && checkpoint_absent(&attempt.window);
    may_consume
        && !matches!(read_attempt_result(attempt), ReceiptRead::OtherHelper)
        && take_attempt(settings, attempt).is_some()
}

pub(super) fn complete_interrupted_recovery(
    settings: &Settings,
    family: &str,
    claimed: Option<&RecoveryTarget>,
) -> Option<InterruptedRecovery> {
    let attempt = settings.update_preferences().awaiting_result?;
    if !claimed.is_some_and(|target| target.matches(&attempt))
        || !attempt.family.eq_ignore_ascii_case(family)
    {
        return None;
    }
    let recovery = interrupted_checkpoint(&attempt)?;
    let taken = take_attempt(settings, &attempt)?;
    if recovery == InterruptedRecovery::MissingReceipt {
        crate::update_deploy::retire_stage(&taken.staging_directory, &taken.helper);
    }
    Some(recovery)
}

pub(super) fn native_guard(shell: &Shell) -> Result<(), &'static str> {
    if shell.blitz.blocks_restart() {
        return Err("updates.resolveYourBlitzDraftAndBeforeInstalling");
    }
    if shell.handoff_pending.get()
        || shell.saving_explicitly.get()
        || shell.auto_saving.get().is_some()
        || shell.folder_replace.in_progress()
        || shell.panel_composing()
        || shell
            .docs
            .with(|docs| docs.iter().any(|d| d.gate.busy() || d.controls.open()))
    {
        return Err("updates.finishEditingAndFileOperationsBeforeInstalling");
    }
    if unmatched_drafts(shell) > 0 {
        return Err("updates.nativeSave");
    }
    Ok(())
}

fn auto_enabled(shell: &Shell) -> bool {
    shell
        .preference(crate::settings::UPDATE_CHECK_ON_STARTUP)
        .as_bool()
        == Some(true)
}

fn unmatched_drafts(shell: &Shell) -> usize {
    shell.docs.with(|docs| {
        docs.iter()
            .filter(|doc| doc.needs_close_confirmation())
            .count()
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn quietly_deferred(shell: &Shell, version: &semver::Version) -> bool {
    let preferences = shell.settings.update_preferences();
    let version = version.to_string();
    preferences.skipped_version.as_ref() == Some(&version)
        || preferences
            .reminder
            .is_some_and(|reminder| reminder.version == version && now() < reminder.after)
}

fn last_checked(shell: &Shell) -> String {
    let Some(checked) = shell.settings.update_preferences().last_check else {
        return crate::i18n::text("updates.lastCheckedNever").into();
    };
    match now().saturating_sub(checked) {
        0..60 => crate::i18n::text("updates.lastCheckedJustNow").into(),
        seconds @ 60..3600 => {
            crate::i18n::format("updates.minutes", &[("minutes", &(seconds / 60))])
        }
        seconds @ 3600..86400 => {
            crate::i18n::format("updates.hours", &[("hours", &(seconds / 3600))])
        }
        seconds => crate::i18n::format("updates.days", &[("days", &(seconds / 86400))]),
    }
}

fn release_notes(notes: String) -> impl IntoElement {
    use nsh_base::text_view::{Image, text_view};
    view()
        .w_full()
        .min_w(px(0.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(|| color("surface-recessed"))
        .child(
            text_view()
                .markdown(notes)
                .render_image(|image: &Image| text(image.alt.clone())),
        )
}

fn action(
    label: &'static str,
    glyph: Option<&'static str>,
    press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    nsh_base::button()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .app_class(CONTROL_STATES)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .accessibility_label(label)
        .child(glyph.map(|icon| crate::origami_icons::glyph(icon, 14.0)))
        .child(text(label))
        .on_press(move |_: &()| press())
}

fn open_release(url: SharedString) {
    let _ = nsh_core::element::open_url(url.to_string());
}

fn progress(received: Arc<Progress>, total: u64) -> impl IntoElement {
    let measurement = signal((received.bytes.load(Ordering::Acquire), 0));
    let interval = set_interval(Duration::from_millis(500), move || {
        let bytes = received.bytes.load(Ordering::Acquire);
        let previous = measurement.get_untracked().0;
        measurement.set((bytes, bytes.saturating_sub(previous).saturating_mul(2)));
    });
    cleanup(move || interval.cancel());
    view()
        .gap(px(7.0))
        .child(text(move || {
            let (received, speed) = measurement.get();
            if received >= total {
                return crate::i18n::text("updates.verifyingSha256PackageIdentityAndSignature")
                    .into();
            }
            crate::i18n::format(
                "updates.downloadStats",
                &[
                    ("received", &format!("{:.1}", received as f64 / 1_048_576.0)),
                    ("total", &format!("{:.1}", total as f64 / 1_048_576.0)),
                    ("speed", &format!("{:.0}", speed as f64 / 1024.0)),
                ],
            )
        }))
        .child(
            view()
                .h(px(5.0))
                .w_full()
                .rounded_full()
                .overflow_hidden()
                .bg(|| color("surface-recessed"))
                .child(ribbon(view().h_full().w(move || {
                    relative((measurement.get().0 as f64 / total as f64).clamp(0.0, 1.0) as f32)
                }))),
        )
}

pub(super) fn card(shell: Rc<Shell>) -> impl IntoElement {
    let controller = shell.updates.clone();
    let distribution = controller.distribution;
    let checked = shell.clone();
    let history = shell.notifications.clone();
    view()
        .test_id("texzi.settings.update")
        .w_full()
        .py(px(14.0))
        .gap(px(9.0))
        .border_b(px(1.0))
        .border_color(super::quiet_divider_color)
        .child(
            text(crate::i18n::text("updates.aboutUpdates"))
                .text_size(px(13.5))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            text(format!(
                "Texzi v{} · {}",
                env!("CARGO_PKG_VERSION"),
                match distribution {
                    Distribution::Portable => crate::i18n::text("updates.portableManualUpdates"),
                    Distribution::Installed => crate::i18n::text("updates.installed"),
                    Distribution::Native => crate::i18n::text("updates.native"),
                }
            ))
            .text_size(px(12.5))
            .line_height(px(19.0))
            .text_color(|| color("ink-2")),
        )
        .child(
            (distribution==Distribution::Native).then(||text(crate::i18n::text(if update_native::public_key().is_some(){"updates.nativePolicy"}else{"updates.nativeManual"})).text_size(px(12.5)).line_height(px(19.0)).text_color(||color("ink-2"))),
        )
        .child(text(crate::i18n::text("updates.stableOnly")).text_size(px(12.5)).text_color(||color("ink-2")))
        .child(action(crate::i18n::text("updates.previewNotes"),None,||open_release("https://github.com/AiurArtanis/texzi/releases".into())))
        .child(
            text(move || last_checked(&checked))
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(|| color("ink-2")),
        )
        .child(dynamic(move || {
            let model = controller.clone();
            let check_shell = shell.clone();
            let check = action(
                crate::i18n::text("updates.checkForUpdates"),
                Some("update-download"),
                move || model.check(&check_shell, false),
            );
            match controller.state.get() {
                State::Idle if distribution==Distribution::Native && update_native::public_key().is_none()=>action(crate::i18n::text("updates.manualDownload"),Some("update-download"),|| open_release(RELEASE_PAGE.into())).into_element(),
                State::Idle => check.into_element(),
                State::Preparing(stage) => indicator::preparation(stage.key()).into_element(),
                State::Peer(stage) => text(crate::i18n::format("updates.otherWindow",&[("state",&crate::i18n::text(stage))])).into_element(),
                State::Checking => {
                    let cancel = controller.clone();
                    view()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    view()
                                        .size(px(6.0))
                                        .rounded_full()
                                        .accessible(false)
                                        .bg(|| color("iris"))
                                        .style_when(
                                            || !nsh_core::element::reduce_motion(),
                                            |style| style.animate_pulse(),
                                        ),
                                )
                                .child(text(crate::i18n::text("updates.checking"))),
                        )
                        .child(action(crate::i18n::text("common.cancel"), None, {
                            let center = shell.notifications.clone();
                            move || {
                                center.log_update(Severity::Info, Event::Cancelled);
                                cancel.cancel();
                            }
                        }))
                        .into_element()
                }
                State::Current => view()
                    .gap(px(8.0))
                    .child(
                        text(crate::i18n::text("updates.upToDate"))
                            .text_color(|| color("success-fg")),
                    )
                    .child(check)
                    .into_element(),
                State::Available(offer) => {
                    let skip = controller.clone();
                    let later = controller.clone();
                    let skip_version = offer.version.clone();
                    let later_version = offer.version.clone();
                    let skip_shell = shell.clone();
                    let later_shell = shell.clone();
                    let url: SharedString = offer.source.clone().into();
                    let download_model = controller.clone();
                    let download_shell = shell.clone();
                    let install_offer = offer.clone();
                    let copy_sha = offer.sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
                    let result_shell = Rc::downgrade(&shell);
                    let sha = offer.sha256[..8]
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>();
                    view()
                        .gap(px(8.0))
                        .child(
                            text(crate::i18n::format(
                                "updates.newVersion",
                                &[("version", &offer.version)],
                            ))
                            .text_size(px(13.5))
                            .line_height(px(20.0))
                            .font_weight(FontWeight::MEDIUM),
                        )
                        .child(
                            text(format!(
                                "{:.1} MiB · SHA-256 {sha}…",
                                offer.bytes as f64 / 1_048_576.0
                            ))
                            .text_size(px(12.5))
                            .line_height(px(19.0))
                            .text_color(|| color("ink-2")),
                        )
                        .child((!offer.notes.is_empty()).then(|| release_notes(offer.notes)))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(action(
                                    match distribution {
                                        Distribution::Portable => {
                                            crate::i18n::text("updates.downloadZip")
                                        }
                                        Distribution::Installed | Distribution::Native => {
                                            crate::i18n::text("updates.downloadUpdate")
                                        }
                                    },
                                    Some("update-download"),
                                    move || match distribution {
                                        Distribution::Portable => open_release(url.clone()),
                                        Distribution::Installed | Distribution::Native => download_model
                                            .download(&download_shell, install_offer.clone()),
                                    },
                                ))
                                .child(action(
                                    crate::i18n::text("updates.copySha"),None,move ||{
                                        let digest=copy_sha.clone();
                                        let feedback=result_shell.clone();
                                        spawn(async move{
                                            let copied=matches!(nsh_core::element::set_clipboard(digest).await,nsh_core::element::ClipboardWrite::Written);
                                            if let Some(window)=feedback.upgrade(){
                                                window.notice.set(crate::i18n::text(if copied{"updates.shaCopied"}else{"log.copyFailed"}).into());
                                            }
                                        });
                                    }
                                ))
                                .child(action(
                                    crate::i18n::text("updates.skipThisVersion"),
                                    None,
                                    move || skip.dismiss(&skip_shell, &skip_version, true),
                                ))
                                .child(action(
                                    crate::i18n::text("updates.remindMeLater"),
                                    None,
                                    move || later.dismiss(&later_shell, &later_version, false),
                                )),
                        )
                        .into_element()
                }
                State::Downloading { offer, received } => {
                    let cancel = controller.clone();
                    view()
                        .gap(px(8.0))
                        .child(text(crate::i18n::format(
                            "updates.downloading",
                            &[("version", &offer.version)],
                        )))
                        .child(progress(received, offer.bytes))
                        .child(action(
                            crate::i18n::text("common.cancel"),
                            None,
                            move || cancel.cancel(),
                        ))
                        .into_element()
                }
                State::Ready(update) if distribution==Distribution::Native=>{
                    let ready=controller.clone();
                    let restart=shell.clone();
                    let later=controller.clone();
                    let later_shell=shell.clone();
                    let version=update.offer.version.clone();
                    view().gap(px(8.0))
                        .child(text(format!("{} · v{}",crate::i18n::text("updates.updateReady"),version)).text_color(||color("success-fg")))
                        .child(text(crate::i18n::text("updates.nativeVerified")))
                        .child((!update.offer.notes.is_empty()).then(||release_notes(update.offer.notes.clone())))
                        .child(view().flex_row().flex_wrap().gap(px(6.0))
                            .child(action(crate::i18n::text("updates.nativeNow"),Some("update-restart"),move||ready.apply_native(&restart,update.clone())))
                            .child(action(crate::i18n::text("updates.remindMeLater"),None,move||{
                                if matches!(later.state.get_untracked(),State::Ready(ref active) if active.offer.version==version){
                                    later_shell.notifications.dismiss_source(READY_NOTICE_KEY);
                                    later.dismiss(&later_shell,&version,false);
                                }
                            }))
                            .child(action(crate::i18n::text("updates.releaseNotes"),None,||open_release(RELEASE_PAGE.into())))
                        ).into_element()
                }
                State::Ready(update) => {
                    let ready = controller.clone();
                    let queued = controller.clone();
                    let restart = shell.clone();
                    view()
                        .gap(px(8.0))
                        .child(
                            text(crate::i18n::format(
                                "updates.restartPending",
                                &[("version", &update.offer.version)],
                            ))
                            .text_color(|| color("success-fg")),
                        )
                        .child(action(
                            crate::i18n::text("updates.restartToUpdateLabel"),
                            Some("update-restart"),
                            move || ready.confirm(&restart, update.clone()),
                        ))
                        .child(controller.on_exit.with(Option::is_some).then(|| {
                            action(
                                crate::i18n::text("updates.cancelUpdateOnExit"),
                                None,
                                move || queued.on_exit.set(None),
                            )
                        }))
                        .into_element()
                }
                State::Applying => text(crate::i18n::text(
                    "updates.preservingYourSessionAndPreparingTheUpdate",
                ))
                .into_element(),
                state @ (State::CheckFailed(_)
                | State::Failed(_)
                | State::ChecksumFailed { .. }) => {
                    let error = match state {
                        State::CheckFailed(error) => error.message().to_owned(),
                        State::Failed(error) | State::ChecksumFailed { error, .. } => error,
                        _ => unreachable!(),
                    };
                    let model = controller.clone();
                    let retry_shell = shell.clone();
                    view()
                        .gap(px(8.0))
                        .child(text(error).text_color(|| color("error-fg")))
                        .child(text(crate::i18n::text(
                            "updates.keepUsingThisVersionWithAndSettings",
                        )))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(action(crate::i18n::text("common.retry"), None, move || {
                                    model.check(&retry_shell, false)
                                }))
                                .child(action(
                                    crate::i18n::text("updates.manualDownload"),
                                    Some("update-download"),
                                    || open_release(RELEASE_PAGE.into()),
                                )),
                        )
                        .into_element()
                }
            }
        }))
        .child(notifications::log::panel(history))
}

#[cfg(test)]
mod download_notice_tests {
    use super::*;
    use crate::app_shell::reading_column_tests::{inspect, settle_layout};
    use nsh_core::{ApproxTextEngine, Core, MountItem, NodeId, element::Root, platform::Os};
    use std::collections::HashMap;

    const TITLE: &str = "错误：更新包完整性校验失败";
    const RETRY: &str = "重试下载";

    thread_local! {
        static MOUNTED: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
        pub(super) static MOUNT_DISTRIBUTION: Cell<Option<Distribution>> = const { Cell::new(None) };
    }

    #[component]
    fn UpdateNoticeWorkbench() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_blank();
        MOUNTED.with(|mounted| mounted.replace(Some(shell.clone())));
        super::super::render_shell(shell)
    }

    fn read_notices(core: &mut Core<ApproxTextEngine>, nodes: &mut HashMap<NodeId, Arc<str>>) {
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props } => {
                if let Some(label) = props.accessibility.label {
                    nodes.insert(id, label);
                }
            }
            MountItem::Delete { id } => {
                nodes.remove(&id);
            }
            _ => {}
        });
    }

    fn with_workbench(run: impl FnOnce(&mut Core<ApproxTextEngine>, Rc<Shell>, Rc<Controller>)) {
        with_distribution(Distribution::Installed, run);
    }

    fn with_distribution(
        distribution: Distribution,
        run: impl FnOnce(&mut Core<ApproxTextEngine>, Rc<Shell>, Rc<Controller>),
    ) {
        let size = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        MOUNT_DISTRIBUTION.set(Some(distribution));
        core.mount_root(&Root::new::<UpdateNoticeWorkbench>(|| ()));
        settle_layout(&mut core, |_| {});
        let shell = MOUNTED.with(|mounted| mounted.take().unwrap());
        let controller = shell.updates.clone();
        assert_eq!(controller.distribution, distribution);
        run(&mut core, shell, controller);
    }

    fn fail_checksum(
        controller: &Rc<Controller>,
        shell: &Rc<Shell>,
        request: u64,
        patch: u64,
    ) -> Offer {
        let offer = Offer {
            version: semver::Version::new(0, 6, patch),
            notes: String::new(),
            source: "offline-test-no-uri".into(),
            bytes: 16,
            sha256: [0x42; 32],
        };
        controller.state.set(State::Downloading {
            offer: offer.clone(),
            received: Arc::default(),
        });
        controller.finish_download(
            Some(shell),
            request,
            Err(update_msix::DownloadError::Verification(
                update_msix::VerifyError::Checksum,
            )),
        );
        offer
    }

    fn button(nodes: &HashMap<NodeId, Arc<str>>, name: &str) -> Option<NodeId> {
        nodes
            .iter()
            .find_map(|(&id, label)| (label.as_ref() == name).then_some(id))
    }

    #[derive(Default)]
    struct SettingsControls {
        buttons: HashMap<NodeId, Arc<str>>,
        selected: std::collections::HashSet<NodeId>,
        text: HashMap<NodeId, String>,
    }

    impl SettingsControls {
        fn read(&mut self, core: &mut Core<ApproxTextEngine>) {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props } => {
                    if let Some(label) = props.accessibility.label {
                        self.buttons.insert(id, label);
                    } else {
                        self.buttons.remove(&id);
                    }
                    if props.accessibility.state.selected {
                        self.selected.insert(id);
                    } else {
                        self.selected.remove(&id);
                    }
                }
                MountItem::Text { id, text, .. } => {
                    self.text.insert(id, text.text.to_string());
                }
                MountItem::Delete { id } => {
                    self.buttons.remove(&id);
                    self.selected.remove(&id);
                    self.text.remove(&id);
                }
                _ => {}
            });
        }

        fn button(&self, name: &str) -> Option<NodeId> {
            button(&self.buttons, name)
        }

        fn has_text(&self, expected: &str) -> bool {
            self.text.values().any(|line| line == expected)
        }
    }

    fn open_update_settings(
        core: &mut Core<ApproxTextEngine>,
        shell: &Rc<Shell>,
        controls: &mut SettingsControls,
    ) {
        inspect(core, {
            let shell = shell.clone();
            move || shell.open_settings(true)
        });
        controls.read(core);
        let search = inspect(core, {
            let shell = shell.clone();
            move || {
                shell
                    .settings_view
                    .search
                    .node()
                    .expect("settings search input")
            }
        });
        assert!(core.component_event(
            search,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "关于与更新".into(),
                count: 1,
            },
        ));
        controls.read(core);
    }

    fn settings_offer() -> Offer {
        Offer {
            version: semver::Version::new(0, 6, 9),
            notes: "Offline fixture release notes".into(),
            source: "offline-fixture/texzi-123abc-win-x64.msix".into(),
            bytes: 4 * 1_048_576,
            sha256: [0x3a; 32],
        }
    }

    #[derive(Clone, PartialEq, Props)]
    struct StartupPolicyProps {
        path: String,
    }

    #[component]
    fn StartupPolicyWorkbench(props: StartupPolicyProps) -> impl IntoElement {
        let shell = Shell::new();
        shell.settings_view.open_updates();
        let settings = Rc::new(Settings::update_fixture(props.path.into()));
        super::super::settings_view::content(
            settings,
            shell.settings_view.clone(),
            shell.root,
            signal(false),
            Some(shell),
        )
    }

    #[test]
    fn mounted_about_update_policy_persists_true_and_false_in_user_scope() {
        use crate::settings::UPDATE_CHECK_ON_STARTUP;

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "texzi-startup-policy-{}-{stamp}.json",
            std::process::id()
        ));
        let size = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<StartupPolicyWorkbench>({
            let path = path.to_str().expect("private settings path").to_owned();
            move || StartupPolicyProps { path: path.clone() }
        }));
        let mut controls = SettingsControls::default();
        controls.read(&mut core);
        assert!(controls.has_text("启动时检查更新"));
        assert!(controls.button("检查更新").is_some());
        let on = controls
            .button("开启")
            .expect("About update policy is missing the On option");
        let off = controls
            .button("关闭")
            .expect("About update policy is missing the Off option");
        assert!(controls.selected.contains(&on));
        assert!(!controls.selected.contains(&off));
        assert!(!path.exists(), "displaying the default wrote settings");

        for (target, other, enabled) in [(off, on, false), (on, off, true)] {
            assert!(core.component_event(target, EventKind::Press, &EventPayload::None));
            controls.read(&mut core);
            assert!(controls.selected.contains(&target));
            assert!(!controls.selected.contains(&other));
            let disk: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                disk["user"][UPDATE_CHECK_ON_STARTUP].as_bool(),
                Some(enabled)
            );
            assert_eq!(disk["folders"], serde_json::json!({}));
            let reopened = inspect(&mut core, {
                let path = path.clone();
                move || Settings::update_fixture(path).effective(UPDATE_CHECK_ON_STARTUP, None)
            });
            assert_eq!(reopened, (serde_json::json!(enabled), "用户"));
        }
    }

    #[test]
    fn mounted_cancelled_download_restores_the_same_offer_after_late_replies() {
        with_workbench(|core, shell, controller| {
            let offer = settings_offer();
            let cancel = Arc::new(AtomicBool::new(false));
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            let ticket = inspect(core, {
                let (shell, controller, offer, cancel) = (
                    shell.clone(),
                    controller.clone(),
                    offer.clone(),
                    cancel.clone(),
                );
                move || {
                    let ticket = controller.begin_request(&shell);
                    controller.cancel_download.replace(Some(cancel));
                    controller.state.set(State::Downloading {
                        offer,
                        received: Arc::new(Progress {
                            bytes: AtomicU64::new(1_572_864),
                        }),
                    });
                    ticket
                }
            });
            controls.read(core);
            assert!(
                controls.has_text("安装版")
                    || controls
                        .text
                        .values()
                        .any(|line| line.ends_with(" · 安装版"))
            );
            assert!(controls.has_text("正在下载 v0.6.9"));
            assert!(controls.has_text("已下载 1.5 / 4.0 MiB · 0 KiB/s"));
            let cancel_button = controls
                .button("取消")
                .expect("settings download cancel button");
            assert!(core.component_event(cancel_button, EventKind::Press, &EventPayload::None));

            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory = std::env::temp_dir().join(format!(
                "texzi-cancelled-download-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&directory).unwrap();
            let mut late = update_msix::Staged::fixture(directory.clone());
            late.offer = offer.clone();
            std::fs::write(late.path(), b"offline delayed payload").unwrap();
            let (cancelled, after) = inspect(core, move || {
                assert_eq!(controller.request.get(), ticket + 1);
                assert!(controller.cancel_download.borrow().is_none());
                let cancelled = controller.state.get_untracked();
                controller.finish_download(Some(&shell), ticket, Ok(late));
                assert!(
                    !directory.exists(),
                    "stale success retained its staging directory"
                );
                controller.finish_download(
                    Some(&shell),
                    ticket,
                    Err(update_msix::DownloadError::Verification(
                        update_msix::VerifyError::Checksum,
                    )),
                );
                (cancelled, controller.state.get_untracked())
            });
            assert!(cancel.load(Ordering::Acquire));
            assert_eq!(
                after, cancelled,
                "late result changed the cancelled request"
            );
            controls.read(core);
            assert!(controls.button(TITLE).is_none());
            assert!(controls.button("重启更新…").is_none());
            assert_eq!(
                cancelled,
                State::Available(offer),
                "cancelled download lost its original offer"
            );
            assert!(controls.has_text("发现新版本 v0.6.9"));
            assert!(controls.has_text("4.0 MiB · SHA-256 3a3a3a3a3a3a3a3a…"));
            assert!(controls.has_text("Offline fixture release notes"));
            assert!(controls.button("立即下载更新").is_some());
            assert!(controls.button("前往下载压缩包").is_none());
            assert!(controls.button("取消").is_none());
        });
    }

    #[test]
    fn mounted_check_survives_its_button_and_times_out_without_overwriting_retry() {
        use nsh_core::time::{Clock, now};
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        with_workbench(|core, shell, controller| {
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            let request = |core: &mut Core<ApproxTextEngine>,
                           button: &str,
                           controls: &mut SettingsControls| {
                let (send, reply) = tokio::sync::oneshot::channel();
                controller.replies.borrow_mut().push_back(reply);
                let id = controls.button(button).expect("active check action");
                assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
                controls.read(core);
                assert!(controls.has_text("正在检查更新…"));
                assert!(controller.replies.borrow().is_empty());
                send
            };
            let old = request(core, "检查更新", &mut controls);
            clock.advance_to(now() + CHECK_DEADLINE + Duration::from_millis(1));
            controls.read(core);
            assert!(controls.has_text("检查更新超时，请重试。"));
            let retry = request(core, "重试", &mut controls);
            old.send(Ok(Some(settings_offer()))).unwrap();
            controls.read(core);
            assert!(controls.has_text("正在检查更新…"));
            assert!(!controls.has_text("发现新版本 v0.6.9"));
            retry.send(Ok(None)).unwrap();
            controls.read(core);
            let current = crate::i18n::text("updates.upToDate");
            assert!(controls.has_text(current));
            let log = controls.button("展开日志明细").expect("local history");
            assert!(core.component_event(log, EventKind::Press, &EventPayload::None));
            controls.read(core);
            assert!(controls.has_text("检查更新超时，请重试。"));
            assert_eq!(
                inspect(core, {
                    let center = shell.notifications.clone();
                    move || center.log_events()
                }),
                [
                    Event::Current,
                    Event::Checking,
                    Event::Timeout,
                    Event::Checking
                ]
            );
            // A watchdog from a completed request must not end a later one.
            clock.advance_to(now() + CHECK_DEADLINE + Duration::from_millis(1));
            controls.read(core);
            let failed = request(core, "检查更新", &mut controls);
            failed.send(Err(CheckError::Network)).unwrap();
            controls.read(core);
            assert!(controls.has_text(CheckError::Network.message()));
            let found = request(core, "重试", &mut controls);
            found.send(Ok(Some(settings_offer()))).unwrap();
            controls.read(core);
            assert!(controls.has_text("发现新版本 v0.6.9"));
            assert_eq!(
                inspect(core, move || shell.notifications.log_events()),
                [
                    Event::Available,
                    Event::Checking,
                    Event::Offline,
                    Event::Checking,
                    Event::Current,
                    Event::Checking,
                    Event::Timeout,
                    Event::Checking
                ]
            );
        });
    }

    #[test]
    fn mounted_history_retains_only_known_results_after_notification_dismissal() {
        with_workbench(|core, shell, _| {
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            inspect(core, {
                let center = shell.notifications.clone();
                move || {
                    center.post(
                        "new-window",
                        Severity::Success,
                        "private text",
                        "secret",
                        None,
                    );
                    center.dismiss_source("new-window");
                    center.post(
                        "untrusted",
                        Severity::Warning,
                        "document text",
                        "credential",
                        None,
                    );
                    center.dismiss_source("untrusted");
                    center.log_error(crate::i18n::text("saveoverwrite.saveFailed"));
                    assert_eq!(
                        center.log_events(),
                        [Event::Save, Event::Redacted, Event::NewWindow]
                    );
                }
            });
            controls.read(core);
            assert!(controls.button("打开本地日志位置").is_some());
            assert!(controls.button("复制摘要").is_none());
            assert!(!controls.has_text(crate::i18n::text("log.redacted")));
            let open = controls.button("展开日志明细").unwrap();
            assert!(core.component_event(open, EventKind::Press, &EventPayload::None));
            controls.read(core);
            for key in [
                "shell.openedANewTexziWindow",
                "log.redacted",
                "saveoverwrite.saveFailed",
            ] {
                assert!(controls.has_text(crate::i18n::text(key)), "{key}");
            }
            assert!(controls.button("复制摘要").is_some());
            let errors = controls.button("报错 / 超时").unwrap();
            assert!(core.component_event(errors, EventKind::Press, &EventPayload::None));
            controls.read(core);
            assert!(controls.has_text(crate::i18n::text("saveoverwrite.saveFailed")));
            assert!(!controls.has_text(crate::i18n::text("shell.openedANewTexziWindow")));
            let close = controls.button("收起应用日志").unwrap();
            assert!(core.component_event(close, EventKind::Press, &EventPayload::None));
            controls.read(core);
            assert!(controls.button("复制摘要").is_none());
            for secret in ["private text", "secret", "document text", "credential"] {
                assert!(controls.text.values().all(|text| !text.contains(secret)));
            }
        });
    }

    #[test]
    fn mounted_cancelled_check_returns_to_idle() {
        with_workbench(|core, shell, controller| {
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            let ticket = inspect(core, {
                let (shell, controller) = (shell.clone(), controller.clone());
                move || {
                    let ticket = controller.begin_request(&shell);
                    controller.state.set(State::Checking);
                    ticket
                }
            });
            controls.read(core);
            assert!(controls.has_text("正在检查更新…"));
            let cancel = controls
                .button("取消")
                .expect("settings check cancel button");
            assert!(core.component_event(cancel, EventKind::Press, &EventPayload::None));
            inspect(core, move || {
                assert_eq!(controller.state.get_untracked(), State::Idle);
                assert_eq!(controller.request.get(), ticket + 1);
                assert!(controller.cancel_download.borrow().is_none());
            });
            controls.read(core);
            assert!(controls.button("检查更新").is_some());
            assert!(controls.button("立即下载更新").is_none());
            assert!(controls.button("取消").is_none());
        });
    }

    #[test]
    fn mounted_native_rechecks_without_opening_settings_and_backs_off_after_timeout() {
        use nsh_core::time::{Clock, now};
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _scope = clock.enter();
        with_distribution(Distribution::Native, |core, shell, controller| {
            let (_first, rx1) = tokio::sync::oneshot::channel();
            let (second, rx2) = tokio::sync::oneshot::channel();
            controller.replies.borrow_mut().extend([rx1, rx2]);
            inspect(core, move || shell.updates.watch_native(&shell));
            settle_layout(core, |_| {});
            let state = controller.state;
            let mut advance = |seconds| {
                clock.advance_to(now() + Duration::from_secs(seconds));
                settle_layout(core, |_| {});
                inspect(core, move || state.get_untracked())
            };
            assert_eq!(advance(14390), State::Idle);
            assert_eq!(advance(10), State::Checking);
            assert_eq!(controller.replies.borrow().len(), 1);
            assert_eq!(advance(25), State::CheckFailed(CheckError::Timeout));
            assert_eq!(advance(290), State::CheckFailed(CheckError::Timeout));
            assert_eq!(advance(10), State::Checking);
            assert!(controller.replies.borrow().is_empty());
            second.send(Ok(None)).unwrap();
            assert_eq!(advance(1), State::Current);
        });
    }

    #[test]
    fn mounted_native_status_opens_the_same_page_and_removes_actions_during_preparation() {
        with_distribution(Distribution::Native, |core, shell, controller| {
            let mut controls = SettingsControls::default();
            let state = controller.state;
            inspect(core, move || {
                state.set(State::Downloading {
                    offer: settings_offer(),
                    received: Arc::new(Progress {
                        bytes: AtomicU64::new(1_572_864),
                    }),
                })
            });
            controls.read(core);
            let label = format!(
                "{} · {}",
                crate::i18n::text("updates.aboutUpdates"),
                crate::i18n::text("updates.fetching")
            );
            let status = controls
                .button(&label)
                .expect("visible download without settings");
            assert!(core.component_event(status, EventKind::Press, &EventPayload::None));
            controls.read(core);
            assert!(controls.has_text(crate::i18n::text("updates.stableOnly")));
            assert!(
                controls
                    .button(crate::i18n::text("updates.previewNotes"))
                    .is_some()
            );
            for phase in [
                Phase::Verify,
                Phase::Unpack,
                Phase::Stage,
                Phase::Protect,
                Phase::Seal,
                Phase::Restart,
            ] {
                inspect(core, move || state.set(State::Preparing(phase)));
                controls.read(core);
                let key = phase.key();
                assert!(controls.has_text(crate::i18n::text(key)));
                assert!(
                    controls
                        .button(crate::i18n::text("updates.nativeNow"))
                        .is_none()
                );
                assert!(
                    controls
                        .button(crate::i18n::text("updates.checkForUpdates"))
                        .is_none()
                );
            }
            inspect(core, move || {
                controller.check(&shell, false);
                assert_eq!(state.get_untracked(), State::Preparing(Phase::Restart));
                state.set(State::Current);
            });
            controls.read(core);
            assert!(controls.button(&label).is_none());
            assert!(controls.has_text(crate::i18n::text("updates.upToDate")));
        });
    }

    #[test]
    fn mounted_native_later_never_schedules_install_on_exit() {
        with_distribution(Distribution::Native, |core, shell, controller| {
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            inspect(core, {
                let model = controller.clone();
                move || {
                    let dir = std::env::temp_dir().join(format!(
                        "texzi-native-later-{}-{}",
                        std::process::id(),
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap()
                            .as_nanos()
                    ));
                    std::fs::create_dir(&dir).unwrap();
                    let update = update_msix::Staged::fixture(dir);
                    model.state.set(State::Ready(Arc::new(update)));
                }
            });
            controls.read(core);
            assert!(
                controls
                    .button(crate::i18n::text("updates.nativeNow"))
                    .is_some()
            );
            assert!(
                controls
                    .button(crate::i18n::text("updates.updateOnExit"))
                    .is_none()
            );
            let later = controls
                .button(crate::i18n::text("updates.remindMeLater"))
                .unwrap();
            assert!(core.component_event(later, EventKind::Press, &EventPayload::None));
            inspect(core, move || {
                assert!(matches!(controller.state.get_untracked(), State::Ready(_)));
                assert!(quietly_deferred(&shell, &semver::Version::new(0, 6, 1)));
                assert!(controller.on_exit.get_untracked().is_none());
                assert!(!controller.handle_close(&shell));
                assert!(matches!(controller.state.get_untracked(), State::Ready(_)));
            });
        });
    }

    #[test]
    fn mounted_native_background_cancel_ignores_late_results_and_preserves_manual_check() {
        with_distribution(Distribution::Native, |core, shell, controller| {
            inspect(core, move || {
                let cancelled = Arc::new(AtomicBool::new(false));
                let offer = settings_offer();
                let ticket = controller.begin_request(&shell);
                controller.automatic.set(true);
                controller.cancel_download.replace(Some(cancelled.clone()));
                controller.state.set(State::Downloading {
                    offer: offer.clone(),
                    received: Arc::default(),
                });
                controller.cancel_background();
                assert!(cancelled.load(Ordering::Acquire));
                controller.finish_download(
                    Some(&shell),
                    ticket,
                    Err(update_msix::DownloadError::Other("stale".into())),
                );
                assert_eq!(controller.state.get_untracked(), State::Available(offer));
                controller.state.set(State::Checking);
                controller.automatic.set(false);
                controller.cancel_background();
                assert_eq!(controller.state.get_untracked(), State::Checking);
            });
        });
    }

    #[test]
    fn mounted_portable_offer_has_only_the_manual_download() {
        with_distribution(Distribution::Portable, |core, shell, controller| {
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            inspect(core, move || {
                let mut offer = settings_offer();
                offer.source = "offline-fixture/texzi-123abc-win-x64.zip".into();
                controller.state.set(State::Available(offer.clone()));
                let request = controller.request.get();
                controller.download(&shell, offer.clone());
                assert_eq!(controller.state.get_untracked(), State::Available(offer));
                assert_eq!(controller.request.get(), request);
                assert!(controller.cancel_download.borrow().is_none());
            });
            controls.read(core);
            assert!(controls.button("前往下载压缩包").is_some());
            assert!(controls.button("复制 SHA-256").is_some());
            assert!(controls.button("立即下载更新").is_none());
            assert!(controls.button("取消").is_none());
            assert!(controls.has_text("发现新版本 v0.6.9"));
        });
    }

    #[test]
    fn mounted_checksum_failure_is_persistent_and_its_retry_is_consumed_once() {
        use nsh_core::time::{Clock, now};

        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        with_workbench(|core, shell, controller| {
            let mut nodes = HashMap::new();
            let (offer, request) = inspect(core, {
                let controller = controller.clone();
                move || {
                    let request = controller.begin_request(&shell);
                    (fail_checksum(&controller, &shell, request, 1), request)
                }
            });
            read_notices(core, &mut nodes);
            clock.advance_to(now() + Duration::from_secs(30));
            read_notices(core, &mut nodes);
            assert!(
                button(&nodes, TITLE).is_some(),
                "completed checksum failure must display its persistent workbench alert"
            );
            let retry = button(&nodes, RETRY).unwrap();
            assert!(core.component_event(retry, EventKind::Press, &EventPayload::None));
            let (state, after) = inspect(core, move || {
                let result = (controller.state.get_untracked(), controller.request.get());
                controller.cancel();
                result
            });
            assert!(matches!(state, State::Downloading { offer: next, .. } if next == offer));
            assert_eq!(after, request + 1);
            read_notices(core, &mut nodes);
            assert!(button(&nodes, TITLE).is_none());
            assert!(!core.component_event(retry, EventKind::Press, &EventPayload::None));
        });
    }

    #[test]
    fn failed_exit_update_preflight_allows_the_next_normal_close() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("texzi-queued-close-{}-{stamp}", std::process::id()));
        let original = base.with_extension("txt");
        std::fs::write(
            &original,
            b"original on disk
",
        )
        .unwrap();
        std::fs::create_dir(&base).unwrap();
        let staged = Arc::new(update_msix::Staged::fixture(base));
        std::fs::write(staged.path(), b"staged update fixture").unwrap();
        let again = Cell::new(None);
        with_workbench(|core, shell, controller| {
            let update = staged.clone();
            let path = original.canonicalize().unwrap();
            again.set(Some(inspect(core, move || {
                use crate::app_shell::ExternalSelections;
                use nsh_base::editor::{ExternalDocument, ExternalEditKind};
                let doc = shell.open_canonical_with_view(path, None).unwrap();
                let snapshot = doc.source.snapshot().unwrap();
                doc.source
                    .edit(
                        snapshot.revision,
                        snapshot.view_epoch,
                        vec![(0..0, "draft ".into())],
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(6, 6)],
                        },
                        ExternalEditKind::Other,
                    )
                    .unwrap();
                controller.state.set(State::Ready(update.clone()));
                controller.on_exit.set(Some(update.clone()));

                // The transient guard must leave the same scheduled update available.
                shell.handoff_pending.set(true);
                assert!(controller.handle_close(&shell));
                assert!(controller.on_exit.get_untracked().is_some());
                shell.handoff_pending.set(false);

                // Missing recovery identity blocks before any Windows helper is prepared.
                assert!(shell.session.borrow().is_none());
                assert!(controller.handle_close(&shell));
                assert_eq!(shell.notice.get_untracked(), "本窗口无法保留更新前的工作区");
                assert!(matches!(
                    controller.state.get_untracked(),
                    State::Ready(ref current) if Arc::ptr_eq(current, &update)
                ));
                assert_eq!(
                    std::fs::read(update.path()).unwrap(),
                    b"staged update fixture"
                );
                assert_eq!(
                    doc.source.current_body().unwrap().to_utf8(),
                    b"draft original on disk
"
                );
                assert!(doc.source.is_dirty().unwrap());
                controller.handle_close(&shell)
            })));
        });
        assert_eq!(
            std::fs::read(&original).unwrap(),
            b"original on disk
"
        );
        std::fs::remove_file(&original).unwrap();
        drop(staged);
        assert_eq!(
            again.get(),
            Some(false),
            "a failed exit update intercepted another ordinary close"
        );
    }

    fn staged_exit_preflight(keep_package: bool) -> (bool, bool, bool, bool) {
        use crate::app_shell::ExternalSelections;
        use nsh_base::editor::{ExternalDocument, ExternalEditKind};
        use sha2::{Digest, Sha256};
        use std::{fs, time::Instant};
        use windows_sys::Win32::{
            Foundation::APPMODEL_ERROR_NO_PACKAGE,
            Storage::Packaging::Appx::GetCurrentPackageFullName,
        };

        // The existing package reaches the real Windows identity check, which
        // must refuse before preparing or starting an update helper.
        let mut package_name_len = 0;
        assert_eq!(
            unsafe { GetCurrentPackageFullName(&mut package_name_len, std::ptr::null_mut()) },
            APPMODEL_ERROR_NO_PACKAGE,
            "run this fixture from an unpackaged test executable"
        );

        const ORIGINAL: &[u8] = b"original on disk\n";
        const PACKAGE: &[u8] = b"staged update fixture";
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("texzi-staged-exit-{}-{stamp}", std::process::id()));
        let stage = base.join("stage");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&stage).unwrap();
        let original = base.join("original.txt");
        fs::write(&original, ORIGINAL).unwrap();
        let mut staged = update_msix::Staged::fixture(stage.clone());
        staged.offer = settings_offer();
        staged.offer.bytes = PACKAGE.len() as u64;
        staged.offer.sha256 = Sha256::digest(PACKAGE).into();
        staged.package_version = [0, 6, 9, 0];
        let offer = staged.offer.clone();
        let package = staged.path();
        fs::write(&package, PACKAGE).unwrap();

        let mut outcome = None;
        with_workbench(|core, shell, controller| {
            let path = original.canonicalize().unwrap();
            let doc = inspect(core, {
                let shell = shell.clone();
                move || {
                    let doc = shell.open_canonical_with_view(path, None).unwrap();
                    let snapshot = doc.source.snapshot().unwrap();
                    doc.source
                        .edit(
                            snapshot.revision,
                            snapshot.view_epoch,
                            vec![(0..0, "draft ".into())],
                            ExternalSelections {
                                primary: 0,
                                ranges: vec![(6, 6)],
                            },
                            ExternalEditKind::Other,
                        )
                        .unwrap();
                    doc
                }
            });
            let mut controls = SettingsControls::default();
            open_update_settings(core, &shell, &mut controls);
            let (record, ready) = inspect(core, {
                let (base, shell, controller) = (base.clone(), shell.clone(), controller.clone());
                move || {
                    let record =
                        super::super::session_recovery::claim_update_fixture(&shell, &base)
                            .unwrap();
                    let ticket = controller.begin_request(&shell);
                    controller.finish_download(Some(&shell), ticket, Ok(staged));
                    let State::Ready(ready) = controller.state.get_untracked() else {
                        panic!("download did not become ready");
                    };
                    controller.on_exit.set(Some(ready.clone()));
                    if !keep_package {
                        fs::remove_file(ready.path()).unwrap();
                    }
                    assert!(controller.handle_close(&shell));
                    assert_eq!(controller.state.get_untracked(), State::Applying);
                    (record, ready)
                }
            });

            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                controls.read(core);
                let applying = inspect(core, {
                    let controller = controller.clone();
                    move || controller.state.get_untracked() == State::Applying
                });
                if !applying {
                    break;
                }
                assert!(Instant::now() < deadline, "update preflight never finished");
                std::thread::sleep(Duration::from_millis(2));
            }
            controls.read(core);

            let (available, retained) = inspect(core, {
                let offer = offer.clone();
                move || {
                    let state = controller.state.get_untracked();
                    assert!(controller.on_exit.get_untracked().is_none());
                    assert!(!shell.modal.get());
                    assert!(
                        !controller.handle_close(&shell),
                        "ordinary close was intercepted again"
                    );
                    assert!(
                        shell
                            .settings
                            .update_preferences()
                            .awaiting_result
                            .is_none()
                    );
                    assert_eq!(
                        doc.source.current_body().unwrap().to_utf8(),
                        b"draft original on disk\n"
                    );
                    assert!(doc.source.is_dirty().unwrap());
                    let notice = shell.notice.get_untracked();
                    if keep_package {
                        assert!(notice.contains("Windows 安装标识"), "{notice}");
                        assert_eq!(fs::read(ready.path()).unwrap(), PACKAGE);
                    } else {
                        assert!(notice.contains("更新包"), "{notice}");
                        assert!(!ready.path().exists());
                    }
                    assert_eq!(
                        fs::read_dir(ready.path().parent().unwrap())
                            .unwrap()
                            .count(),
                        usize::from(keep_package),
                        "preflight must leave no staged helper"
                    );
                    *shell.session.borrow_mut() = None;
                    controller.state.set(State::Idle);
                    (
                        state == State::Available(offer),
                        matches!(state, State::Ready(ref current) if Arc::ptr_eq(current, &ready)),
                    )
                }
            });
            assert!(
                !record.exists(),
                "preflight failure wrote a recovery checkpoint"
            );
            fs::remove_file(record.with_extension("lock")).unwrap();
            outcome = Some((
                available,
                retained,
                controls.button("立即下载更新").is_some(),
                controls.button("重启更新…").is_some(),
            ));
        });

        assert_eq!(fs::read(&original).unwrap(), ORIGINAL);
        assert!(!stage.exists(), "test stage was not retired");
        fs::remove_file(original).unwrap();
        fs::remove_dir(base).unwrap();
        outcome.unwrap()
    }

    #[test]
    fn missing_staged_exit_update_returns_to_the_same_download_offer() {
        assert_eq!(staged_exit_preflight(false), (true, false, true, false));
    }

    #[test]
    fn staged_exit_update_keeps_the_package_after_a_windows_identity_error() {
        assert_eq!(staged_exit_preflight(true), (false, true, false, true));
    }

    #[test]
    fn newer_download_replaces_only_its_own_stale_checksum_action() {
        with_workbench(|core, shell, controller| {
            let mut nodes = HashMap::new();
            inspect(core, {
                let (controller, shell) = (controller.clone(), shell.clone());
                move || {
                    shell.notifications.post(
                        "different-warning",
                        notifications::Severity::Warning,
                        "Unrelated pending warning",
                        "",
                        Some(notifications::Action::new("Handle warning", || {})),
                    );
                    let request = controller.begin_request(&shell);
                    fail_checksum(&controller, &shell, request, 1);
                }
            });
            read_notices(core, &mut nodes);
            let old = button(&nodes, RETRY).expect("request A action");
            let warning = button(&nodes, "警告：Unrelated pending warning").unwrap();
            let request = inspect(core, {
                let (controller, shell) = (controller.clone(), shell.clone());
                move || {
                    let request = controller.begin_request(&shell);
                    controller.state.set(State::Checking);
                    request
                }
            });
            read_notices(core, &mut nodes);
            let visible_while_checking = button(&nodes, RETRY).is_some();
            let (offer, request) = inspect(core, {
                let (controller, shell) = (controller.clone(), shell.clone());
                move || {
                    assert_eq!(controller.request.get(), request);
                    let request = controller.begin_request(&shell);
                    (fail_checksum(&controller, &shell, request, 2), request)
                }
            });
            read_notices(core, &mut nodes);
            let delivered_old = core.component_event(old, EventKind::Press, &EventPayload::None);
            let current = inspect(core, {
                let controller = controller.clone();
                move || {
                    let current = controller.request.get();
                    if delivered_old {
                        controller.cancel();
                    }
                    current
                }
            });
            assert!(
                !visible_while_checking && !delivered_old && current == request,
                "superseded A action stayed visible={visible_while_checking}, delivered={delivered_old}, request={current} expected={request}"
            );
            assert_eq!(
                button(&nodes, "警告：Unrelated pending warning"),
                Some(warning)
            );
            let new = button(&nodes, RETRY).expect("fresh request B action");
            assert_ne!(old, new);
            assert!(core.component_event(new, EventKind::Press, &EventPayload::None));
            let (state, current) = inspect(core, move || {
                let result = (controller.state.get_untracked(), controller.request.get());
                controller.cancel();
                result
            });
            assert_eq!(current, request + 1);
            assert!(matches!(state, State::Downloading { offer: next, .. } if next == offer));
            read_notices(core, &mut nodes);
            assert!(!core.component_event(new, EventKind::Press, &EventPayload::None));
            assert_eq!(
                button(&nodes, "警告：Unrelated pending warning"),
                Some(warning)
            );
        });
    }
}
