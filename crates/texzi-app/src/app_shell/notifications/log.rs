//! A separate, bounded local history. Never serialize Notice, message arguments,
//! file paths or server responses. Only these closed event codes cross the I/O boundary.
use super::{Center, Severity};
use crate::{
    i18n,
    origami::{CONTROL_STATES, center_action, color},
};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::{SyncSender, sync_channel},
};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

const LIMIT: usize = 100;
const MAX_BYTES: u64 = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app_shell) enum Event {
    Checking,
    Current,
    Available,
    Cancelled,
    Timeout,
    Offline,
    InvalidRelease,
    WrongPackage,
    InvalidChecksum,
    Ready,
    Verification,
    Installed,
    Unconfirmed,
    ResultReady,
    UpdateFailed,
    Layout,
    Split,
    Theme,
    ScanLimit,
    FolderClosed,
    Launch,
    NewWindow,
    Transfer,
    Save,
    Open,
    Read,
    OpenFolder,
    DropFiles,
    OpenDialog,
    Recovery,
    Reopen,
    CannotSplit,
    Unavailable,
    CannotOpenWindow,
    Create,
    Redacted,
}

impl Event {
    fn key(self) -> &'static str {
        match self {
            Self::Checking => "updates.checking",
            Self::Current => "updates.upToDate",
            Self::Available => "log.available",
            Self::Cancelled => "log.cancelled",
            Self::Timeout => "updates.timeout",
            Self::Offline => "release.couldNotConnectToTheTryAgain",
            Self::InvalidRelease => "release.invalidReleaseVersionOrSource",
            Self::WrongPackage => "release.noWindowsX64UpdateIsInstallationType",
            Self::InvalidChecksum => "release.theReleasePackageDoesNot256Manifest",
            Self::Ready => "updates.updateReady",
            Self::Verification => "updates.packageVerificationFailed",
            Self::Installed => "updates.updateInstalled",
            Self::Unconfirmed => "updates.cannotVerifyUpdateResult",
            Self::ResultReady => "updates.updateResultReady",
            Self::UpdateFailed => "updates.updateNotInstalled",
            Self::Layout => "shell.layoutNotSaved",
            Self::Split => "shell.splitDirectionNotSaved",
            Self::Theme => "shell.themeNotSaved",
            Self::ScanLimit => "shell.folderScanLimitReached",
            Self::FolderClosed => "shell.folderClosed",
            Self::Launch => "shell.someLaunchTargetsCouldNotOrLocated",
            Self::NewWindow => "shell.openedANewTexziWindow",
            Self::Transfer => "transfer.cannotMoveTabToNewWindow",
            Self::Save => "saveoverwrite.saveFailed",
            Self::Open => "shell.cannotOpenFile",
            Self::Read => "shell.readFailed",
            Self::OpenFolder => "shell.cannotOpenFolder",
            Self::DropFiles => "shell.someDroppedItemsCouldNotBeOpened",
            Self::OpenDialog => "shell.nativeOpenRequestFailed",
            Self::Recovery => "shell.cannotUpdateRecoveryRecord",
            Self::Reopen => "shell.cannotReopenFile",
            Self::CannotSplit => "shell.cannotSplit",
            Self::Unavailable => "shell.actionUnavailable",
            Self::CannotOpenWindow => "shell.cannotOpenANewWindow",
            Self::Create => "library.cannotCreateFile",
            Self::Redacted => "log.redacted",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    at: [u16; 6],
    update: bool,
    level: Severity,
    event: Event,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preparation: Option<(super::super::updates::Phase, u64)>,
}

impl Entry {
    fn new(update: bool, level: Severity, event: Event) -> Self {
        let mut time = SYSTEMTIME::default();
        // SAFETY: GetLocalTime fills the caller-provided SYSTEMTIME.
        unsafe { GetLocalTime(&mut time) };
        Self {
            at: [
                time.wYear,
                time.wMonth,
                time.wDay,
                time.wHour,
                time.wMinute,
                time.wSecond,
            ],
            update,
            level,
            event,
            preparation: None,
        }
    }

    fn timestamp(self) -> String {
        let [y, m, d, h, min, s] = self.at;
        format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}")
    }

    fn heading(self) -> String {
        let timestamp = self.timestamp();
        let kind = i18n::text(if self.update {
            "log.update"
        } else {
            "log.notice"
        });
        let mut title = format!("{timestamp} · {kind} · {}", self.level.label());
        if let Some((_, ms)) = self.preparation {
            title.push_str(&format!(" · +{ms} ms"));
        }
        title
    }
}

// Do not follow a substituted leaf or allow deletion/renaming while the
// worker holds its handle. Separate Texzi processes still share the lock.
fn log_options() -> OpenOptions {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let mut options = File::options();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options
}

fn require_private_file(file: &File) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file owns this handle and info is a valid output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !file.metadata()?.is_file()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsafe log target",
        ));
    }
    super::super::file_location::FileIdentity::of(file)?;
    Ok(())
}

fn read(file: &mut File) -> io::Result<Vec<Entry>> {
    require_private_file(file)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES as usize {
        return Ok(Vec::new());
    }
    let mut entries: Vec<Entry> = serde_json::from_slice(&bytes).unwrap_or_default();
    entries.truncate(LIMIT);
    Ok(entries)
}

fn append(path: &Path, entry: Entry) -> io::Result<()> {
    let mut file = log_options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    // Serialize the bounded read/modify/write across workbench processes.
    file.lock()?;
    let mut entries = read(&mut file)?;
    entries.insert(0, entry);
    entries.truncate(LIMIT);
    let data = serde_json::to_vec(&entries)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("log limit exceeded"));
    }
    file.rewind()?;
    require_private_file(&file)?;
    file.write_all(&data)?;
    file.set_len(data.len() as u64)
}

// The worker serializes refresh and clear with previously queued notices.
// A slow or unavailable disk must never delay the UI.
enum Request {
    Append(Entry),
    Refresh(tokio::sync::oneshot::Sender<io::Result<Vec<Entry>>>),
    Clear(tokio::sync::oneshot::Sender<io::Result<()>>),
    Locate(tokio::sync::oneshot::Sender<io::Result<PathBuf>>),
}

fn load(path: &Path) -> io::Result<Vec<Entry>> {
    let mut file = log_options().open(path)?;
    file.lock_shared()?;
    read(&mut file)
}

fn initialize(folder: &Path) -> io::Result<PathBuf> {
    let logs = folder.join("logs");
    let path = logs.join("app.log");
    // Reject existing reparse points before creating this profile’s directory.
    for item in [folder, logs.as_path(), path.as_path()] {
        use std::os::windows::fs::MetadataExt;
        match fs::symlink_metadata(item) {
            Ok(metadata) if metadata.file_attributes() & 0x400 != 0 => {
                return Err(io::Error::other("unexpected log redirect"));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    if !path.try_exists()? {
        fs::create_dir_all(&logs)?;
        let old = folder.join("application-log.json");
        if fs::symlink_metadata(&old).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(io::Error::other("unexpected legacy log redirect"));
        }
        let previous = match load(&old) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        // Only re-encode the allowlisted fields. Keep the legacy file untouched.
        match log_options().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.lock()?;
                if file.metadata()?.len() == 0 {
                    let data = serde_json::to_vec(&previous)?;
                    if data.len() as u64 <= MAX_BYTES {
                        require_private_file(&file)?;
                        file.write_all(&data)?;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(path)
}

fn clear(path: &Path) -> io::Result<()> {
    let mut file = log_options().write(true).open(path)?;
    file.lock()?;
    require_private_file(&file)?;
    file.write_all(b"[]")?;
    file.set_len(2)
}

pub(super) struct History {
    entries: Signal<Vec<Entry>>,
    generation: Signal<u64>,
    writer: Option<SyncSender<Request>>,
    dropped: Signal<bool>,
}

impl History {
    pub(super) fn new() -> Self {
        let entries = signal(Vec::new());
        let generation = signal(0);
        let writer = if cfg!(test) {
            None
        } else {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|base| base.is_absolute())
                .and_then(|base| Self::start(entries, generation, base.join("Texzi")))
        };
        Self {
            entries,
            generation,
            writer,
            dropped: signal(false),
        }
    }

    fn start(
        entries: Signal<Vec<Entry>>,
        generation: Signal<u64>,
        folder: PathBuf,
    ) -> Option<SyncSender<Request>> {
        let (tx, rx) = sync_channel(LIMIT);
        let (initial, loaded) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("texzi-log".into())
            .spawn(move || {
                let history = initialize(&folder)
                    .and_then(|path| load(&path))
                    .unwrap_or_default();
                let _ = initial.send(history);
                let mut memory_only = false;
                for request in rx {
                    let path = initialize(&folder);
                    match request {
                        Request::Append(entry) => {
                            memory_only |= path.and_then(|p| append(&p, entry)).is_err();
                        }
                        Request::Refresh(reply) => {
                            let _ = reply.send(if memory_only {
                                Err(io::Error::other("unsaved events"))
                            } else {
                                path.and_then(|p| load(&p))
                            });
                        }
                        Request::Locate(reply) => {
                            let _ = reply.send(path.and_then(|p| load(&p).map(|_| p)));
                        }
                        Request::Clear(reply) => {
                            let answer = path.and_then(|p| clear(&p));
                            memory_only = answer.is_err();
                            let _ = reply.send(answer);
                        }
                    }
                }
            })
            .ok()?;
        spawn(async move {
            if let Ok(history) = loaded.await
                && generation.get_untracked() == 0
            {
                entries.update(|current| {
                    current.extend(history);
                    current.truncate(LIMIT);
                });
            }
        });
        Some(tx)
    }

    fn record(&self, entry: Entry) {
        self.entries.update(|entries| {
            entries.insert(0, entry);
            entries.truncate(LIMIT);
        });
        if let Some(writer) = &self.writer {
            if writer.try_send(Request::Append(entry)).is_err() {
                self.dropped.set(true);
            }
        }
    }
}

impl Center {
    pub(in crate::app_shell) fn log_preparation(
        &self,
        phase: super::super::updates::Phase,
        elapsed_ms: u64,
    ) {
        let mut entry = Entry::new(true, Severity::Info, Event::Checking);
        entry.preparation = Some((phase, elapsed_ms));
        self.history.record(entry);
    }

    pub(in crate::app_shell) fn log_update(&self, level: Severity, event: Event) {
        self.history.record(Entry::new(true, level, event));
    }

    pub(in crate::app_shell) fn log_error(&self, title: &str) {
        // explain() also shows Help/About. Admit only known error titles.
        if let Some(event) = [
            Event::Save,
            Event::Open,
            Event::Read,
            Event::OpenFolder,
            Event::DropFiles,
            Event::OpenDialog,
            Event::Recovery,
            Event::Reopen,
            Event::CannotSplit,
            Event::Unavailable,
            Event::CannotOpenWindow,
            Event::Create,
        ]
        .into_iter()
        .find(|event| i18n::text(event.key()) == title)
        {
            self.history
                .record(Entry::new(false, Severity::Error, event));
        }
    }

    pub(super) fn log_notice(&self, source: &str, level: Severity) {
        let event = match source {
            // The check itself logs exactly one result even when no banner is shown.
            "updates.available" | "updates.check-failed" => return,
            "updates.ready" => Event::Ready,
            "updates.checksum-failed" => Event::Verification,
            "updates.installed" => Event::Installed,
            "updates.recovery-ready" if level == Severity::Info => Event::ResultReady,
            "updates.result-missing" | "updates.recovery-ready" | "updates.install-result" => {
                Event::Unconfirmed
            }
            "updates.restart-failed" => Event::UpdateFailed,
            "workbench-layout" => Event::Layout,
            "split-axis" => Event::Split,
            "theme" => Event::Theme,
            "quick-scan-limit" => Event::ScanLimit,
            "workspace-close" => Event::FolderClosed,
            "startup-targets" => Event::Launch,
            "new-window" => Event::NewWindow,
            "tab-handoff-failed" => Event::Transfer,
            _ => Event::Redacted,
        };
        self.history
            .record(Entry::new(source.starts_with("updates."), level, event));
    }

    #[cfg(test)]
    pub(in crate::app_shell) fn log_events(&self) -> Vec<Event> {
        self.history
            .entries
            .get_untracked()
            .iter()
            .map(|entry| entry.event)
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Errors,
    Updates,
    Notices,
}

impl Filter {
    const ALL: [Self; 4] = [Self::All, Self::Errors, Self::Updates, Self::Notices];

    fn label(self) -> &'static str {
        i18n::text(match self {
            Self::All => "log.all",
            Self::Errors => "log.errors",
            Self::Updates => "log.checks",
            Self::Notices => "log.notices",
        })
    }

    fn matches(self, entry: &Entry) -> bool {
        let error = entry.level == Severity::Error || entry.event == Event::Timeout;
        match self {
            Self::All => true,
            Self::Errors => error,
            Self::Updates => !error && entry.update,
            Self::Notices => !error && !entry.update,
        }
    }
}

fn summary(entries: &[Entry]) -> String {
    let Some(latest) = entries.first() else {
        return i18n::text("log.empty").into();
    };
    let [total, errors, updates, notices] =
        Filter::ALL.map(|filter| entries.iter().filter(|entry| filter.matches(entry)).count());
    i18n::format(
        "log.summary",
        &[
            ("count", &total),
            ("errors", &errors),
            ("updates", &updates),
            ("notices", &notices),
            ("latest", &latest.timestamp()),
        ],
    )
}

type Feedback = Signal<Option<&'static str>>;

fn action(label: &'static str, run: impl Fn() + 'static) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .min_h(px(30.0))
        .max_w(relative(1.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(label)
        .bg(|| color("paper-subtle"))
        .text_color(|| color("ink-1"))
        .child(text(label).text_size(px(12.5)).line_height(px(19.0)))
        .on_press(move |_: &()| run())
}

fn controls() -> View {
    view().flex_row().flex_wrap().items_center().gap(px(6.0))
}

fn locate(center: Rc<Center>, feedback: Feedback) -> impl IntoElement {
    action(i18n::text("log.locate"), move || {
        let (reply, answer) = tokio::sync::oneshot::channel();
        if !center
            .history
            .writer
            .as_ref()
            .is_some_and(|w| w.try_send(Request::Locate(reply)).is_ok())
        {
            feedback.set(Some("log.memory"));
            return;
        }
        spawn(async move {
            let Ok(Ok(path)) = answer.await else {
                feedback.try_set(Some("log.memory"));
                return;
            };
            if feedback.try_get().is_some() {
                let result = nsh_core::element::reveal_path(path).await;
                feedback.try_set(Some(if result.is_ok() {
                    "log.located"
                } else {
                    "log.cannotLocate"
                }));
            }
        });
    })
    .bg(|| color("iris"))
    .text_color(|| color("on-primary"))
    .font_weight(FontWeight::MEDIUM)
}

fn refresh(center: Rc<Center>, feedback: Feedback) -> impl IntoElement {
    action(i18n::text("log.refresh"), move || {
        let history = &center.history;
        let (reply, answer) = tokio::sync::oneshot::channel();
        if history.dropped.get_untracked()
            || !history
                .writer
                .as_ref()
                .is_some_and(|w| w.try_send(Request::Refresh(reply)).is_ok())
        {
            feedback.set(Some("log.memory"));
            return;
        }
        let entries = history.entries;
        let before = entries.get_untracked();
        let generation = history.generation;
        let current = generation.get_untracked();
        spawn(async move {
            match answer.await {
                Ok(Ok(list))
                    if generation.try_get() == Some(current)
                        && entries.try_get().as_ref() == Some(&before) =>
                {
                    generation.try_set(current + 1);
                    entries.try_set(list);
                    feedback.try_set(Some("log.refreshed"));
                }
                Ok(Ok(_)) => {
                    feedback.try_set(Some("log.changed"));
                }
                _ => {
                    feedback.try_set(Some("log.memory"));
                }
            }
        });
    })
}

fn clear_button(center: Rc<Center>, feedback: Feedback) -> impl IntoElement {
    action(i18n::text("log.clear"), move || {
        let history = &center.history;
        let (reply, answer) = tokio::sync::oneshot::channel();
        if let Some(writer) = &history.writer {
            if writer.try_send(Request::Clear(reply)).is_err() {
                feedback.set(Some("log.memory"));
                return;
            }
            spawn(async move {
                feedback.try_set(Some(if matches!(answer.await, Ok(Ok(()))) {
                    "log.cleared"
                } else {
                    "log.clearFailed"
                }));
            });
        } else {
            feedback.set(Some("log.clearFailed"));
        }
        history.generation.update(|n| *n += 1);
        history.entries.set(Vec::new());
        history.dropped.set(false);
    })
}

fn copy(entries: Signal<Vec<Entry>>, feedback: Feedback) -> impl IntoElement {
    action(i18n::text("log.copy"), move || {
        let summary = summary(&entries.get_untracked());
        spawn(async move {
            let result = nsh_core::element::set_clipboard(summary).await;
            feedback.try_set(Some(
                if matches!(result, nsh_core::element::ClipboardWrite::Written) {
                    "log.copied"
                } else {
                    "log.copyFailed"
                },
            ));
        });
    })
}

pub(in crate::app_shell) fn panel(center: Rc<Center>) -> impl IntoElement {
    let expanded = signal(false);
    let filter = signal(Filter::All);
    let feedback: Feedback = signal(None);
    let entries = center.history.entries;
    let label = move || {
        i18n::text(if expanded.get() {
            "log.close"
        } else {
            "log.expand"
        })
    };
    view()
        .test_id("texzi.settings.application-log")
        .w_full()
        .py(px(14.0))
        .gap(px(8.0))
        .child(
            text(move || summary(&entries.get()))
                .tabular_nums()
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .line_height(px(20.0)),
        )
        .child(
            controls().child(locate(center.clone(), feedback)).child(
                center_action(nsh_base::button())
                    .min_h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .app_class(CONTROL_STATES)
                    .accessibility_label(move || Some(SharedString::from(label())))
                    .selected(expanded)
                    .child(
                        text(label)
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .on_press(move |_: &()| expanded.update(|v| *v = !*v)),
            ),
        )
        .child(dynamic(move || {
            feedback.get().map(|key| text(i18n::text(key)))
        }))
        .child(when(expanded, move || {
            // Reserve the final layout immediately, so scrolling and focus do
            // not chase a moving height. Only the newly mounted drawer moves.
            let shown = signal(nsh_core::element::reduce_motion());
            if !shown.get_untracked() {
                spawn(async move {
                    let _ = next_frame().await;
                    shown.try_set(true);
                });
            }
            let settled = move || shown.get() || nsh_core::element::reduce_motion();
            view()
                .w_full()
                .gap(px(8.0))
                .opacity(move || if settled() { 1.0_f32 } else { 0.0 })
                .translate_y(move || DefiniteLength::from(px(if settled() { 0.0 } else { -6.0 })))
                .transition()
                .duration(|| {
                    if nsh_core::element::reduce_motion() {
                        0.0_f32
                    } else {
                        150.0
                    }
                })
                .ease_bezier(0.2, 0.0, 0.0, 1.0)
                .child(
                    text(i18n::text("log.limit"))
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(|| color("ink-2")),
                )
                .child(
                    controls()
                        .children(Filter::ALL.map(|kind| {
                            let button = action(kind.label(), move || filter.set(kind));
                            // The update settings page has a real Check for updates
                            // button. Keep its accessible command unambiguous.
                            let button = if kind == Filter::Updates {
                                button.accessibility_label(format!(
                                    "{} · {}",
                                    i18n::text("log.open"),
                                    kind.label()
                                ))
                            } else {
                                button
                            };
                            button
                                .selected(move || filter.get() == kind)
                                .bg(move || {
                                    color(if filter.get() == kind {
                                        "selected-bg"
                                    } else {
                                        "paper-subtle"
                                    })
                                })
                                .text_color(move || {
                                    color(if filter.get() == kind {
                                        "selected-text"
                                    } else {
                                        "ink-1"
                                    })
                                })
                        }))
                        .child(refresh(center.clone(), feedback))
                        .child(copy(entries, feedback))
                        .child(clear_button(center.clone(), feedback)),
                )
                .child(
                    nsh_core::element::scroll()
                        .w_full()
                        .h(px(256.0))
                        .child(dynamic(move || {
                            let kind = filter.get();
                            let entries = entries.get();
                            let mut rows = view().w_full().gap(px(10.0));
                            if !entries.iter().any(|e| kind.matches(e)) {
                                rows = rows.child(text(i18n::text("log.empty")));
                            }
                            for entry in entries.iter().filter(|entry| kind.matches(entry)).copied()
                            {
                                rows = rows.child(
                                    view()
                                        .w_full()
                                        .gap(px(3.0))
                                        .child(
                                            text(entry.heading())
                                                .tabular_nums()
                                                .text_size(px(12.5))
                                                .line_height(px(19.0))
                                                .text_color(move || color(entry.level.tone())),
                                        )
                                        .child(text(i18n::text(entry.preparation.map_or_else(
                                            || entry.event.key(),
                                            |(phase, _)| phase.key(),
                                        )))),
                                );
                            }
                            rows
                        })),
                )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_rejects_hard_linked_documents_for_read_append_and_clear() {
        let folder = std::env::temp_dir().join(format!(
            "texzi-log-links-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&folder).unwrap();
        let document = folder.join("notes.md");
        let log = folder.join("app.log");
        let original = b"# Authored document\r\n";
        fs::write(&document, original).unwrap();
        fs::hard_link(&document, &log).unwrap();
        let unchanged = || {
            for path in [&document, &log] {
                assert_eq!(fs::read(path).unwrap(), original);
            }
        };
        let event = Entry::new(false, Severity::Info, Event::NewWindow);
        assert!(load(&log).is_err());
        assert!(append(&log, event).is_err());
        unchanged();
        assert!(clear(&log).is_err());
        unchanged();
        fs::remove_file(&log).unwrap();
        append(&log, event).unwrap();
        assert!(load(&log).unwrap() == [event]);
        clear(&log).unwrap();
        assert_eq!(fs::read(&log).unwrap(), b"[]");
        assert_eq!(fs::read(&document).unwrap(), original);
        fs::remove_file(log).unwrap();
        fs::remove_file(document).unwrap();
        fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn legacy_events_migrate_once_and_clear_does_not_replay_old_records() {
        let folder = std::env::temp_dir().join(format!(
            "texzi-log-migration-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&folder).unwrap();
        let legacy = folder.join("application-log.json");
        let timeout = Entry::new(true, Severity::Warning, Event::Timeout);
        let mut data = serde_json::to_value([timeout]).unwrap();
        data[0]["private"] = "credential".into();
        fs::write(&legacy, serde_json::to_vec(&data).unwrap()).unwrap();
        let path = initialize(&folder).unwrap();
        assert_eq!(path, folder.join("logs").join("app.log"));
        assert!(!fs::read_to_string(&path).unwrap().contains("credential"));
        append(
            &path,
            Entry::new(false, Severity::Info, Event::FolderClosed),
        )
        .unwrap();
        append(&path, Entry::new(true, Severity::Success, Event::Current)).unwrap();
        let list = load(&path).unwrap();
        assert_eq!(list[0].event, Event::Current);
        assert_eq!(
            Filter::ALL.map(|f| list.iter().filter(|e| f.matches(e)).count()),
            [3, 1, 1, 1]
        );
        assert!(summary(&list).contains(&list[0].timestamp()));
        clear(&path).unwrap();
        assert!(load(&initialize(&folder).unwrap()).unwrap().is_empty());
        assert!(legacy.is_file());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn disk_history_is_bounded_and_never_replays_untrusted_strings() {
        let folder = std::env::temp_dir().join(format!(
            "texzi-log-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&folder).unwrap();
        let path = folder.join("history.json");
        assert!(append(&folder, Entry::new(false, Severity::Error, Event::Save)).is_err());
        fs::write(&path, br#"[{"event":"private path with credential"}]"#).unwrap();
        for _ in 0..LIMIT {
            append(&path, Entry::new(false, Severity::Info, Event::NewWindow)).unwrap();
        }
        let mut last = Entry::new(true, Severity::Error, Event::Timeout);
        last.at = [2026, 12, 16, 1, 2, 3];
        append(&path, last).unwrap();
        assert!(fs::metadata(&path).unwrap().len() <= MAX_BYTES);
        assert!(!fs::read_to_string(&path).unwrap().contains("credential"));
        let history = read(&mut File::open(&path).unwrap()).unwrap();
        assert_eq!(history.len(), LIMIT);
        assert!(history[0] == last);
        assert!(history[0].heading().starts_with("2026-12-16 01:02:03"));
        assert_eq!(history[1].event, Event::NewWindow);
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
