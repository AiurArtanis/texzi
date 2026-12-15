//! A separate, bounded local history. Never serialize Notice, message arguments,
//! file paths or server responses. Only these closed event codes cross the I/O boundary.
use super::{Center, Severity};
use crate::i18n;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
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
        }
    }

    fn heading(self) -> String {
        let [y, m, d, h, min, s] = self.at;
        let kind = i18n::text(if self.update {
            "log.update"
        } else {
            "log.notice"
        });
        format!(
            "{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02} · {kind} · {}",
            self.level.label()
        )
    }
}

fn read(file: &mut File) -> io::Result<Vec<Entry>> {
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
    let mut file = File::options()
        .read(true)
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
    file.write_all(&data)?;
    file.set_len(data.len() as u64)
}

pub(super) struct History {
    entries: Signal<Vec<Entry>>,
    writer: Option<SyncSender<Entry>>,
}

impl History {
    pub(super) fn new() -> Self {
        let entries = signal(Vec::new());
        let writer = if cfg!(test) {
            None
        } else {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|base| base.is_absolute())
                .and_then(|base| Self::start(entries.clone(), base.join("texzi")))
        };
        Self { entries, writer }
    }

    fn start(entries: Signal<Vec<Entry>>, folder: PathBuf) -> Option<SyncSender<Entry>> {
        let (tx, rx) = sync_channel(LIMIT);
        let (initial, loaded) = tokio::sync::oneshot::channel();
        // Disk latency, lock contention and write failures must not block editing.
        std::thread::Builder::new()
            .name("texzi-log".into())
            .spawn(move || {
                let path = folder.join("application-log.json");
                let history = File::open(&path)
                    .and_then(|mut file| {
                        file.lock_shared()?;
                        read(&mut file)
                    })
                    .unwrap_or_default();
                let _ = initial.send(history);
                for entry in rx {
                    let _ = fs::create_dir_all(&folder).and_then(|()| append(&path, entry));
                }
            })
            .ok()?;
        spawn(async move {
            if let Ok(history) = loaded.await {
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
            let _ = writer.try_send(entry);
        }
    }
}

impl Center {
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

pub(in crate::app_shell) fn panel(center: Rc<Center>) -> impl IntoElement {
    let expanded = signal(false);
    let toggle = expanded.clone();
    let label = move || {
        i18n::text(if toggle.get() {
            "log.close"
        } else {
            "log.open"
        })
    };
    let show = expanded.clone();
    view()
        .test_id("texzi.settings.application-log")
        .w_full()
        .gap(px(8.0))
        .child(
            nsh_base::button()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .app_class(crate::origami::CONTROL_STATES)
                .accessibility_label({
                    let label = label.clone();
                    move || Some(SharedString::from(label()))
                })
                .child(text(move || label().to_owned()))
                .on_press(move |_: &()| show.update(|value| *value = !*value)),
        )
        .child(dynamic(move || {
            if !expanded.get() {
                return view().into_element();
            }
            let entries = center.history.entries.get();
            let mut rows = view()
                .w_full()
                .gap(px(10.0))
                .child(text(i18n::text("log.limit")).text_color(|| crate::origami::color("ink-2")));
            if entries.is_empty() {
                rows = rows.child(text(i18n::text("log.empty")));
            }
            for entry in entries {
                rows = rows.child(
                    view()
                        .w_full()
                        .gap(px(3.0))
                        .child(
                            text(entry.heading())
                                .text_size(px(crate::origami::font_size("meta")))
                                .text_color(move || crate::origami::color(entry.level.tone())),
                        )
                        .child(text(i18n::text(entry.event.key()))),
                );
            }
            rows.into_element()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
