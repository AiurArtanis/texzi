//! Reopen the last closed tab.
//!
//! A closed tab holds no file, so its path may name another file by now. The
//! check runs on a worker and hands over the very objects it checked. Only then
//! is the tab published, already bound and pinned. Without that proof the text
//! comes back as an untitled draft: a tab that kept the old path would let the
//! regular disk check replace its text with a stranger's.
//!
//! The check holds a release ticket from before its first handle until the last
//! one is closed or belongs to an open tab. Given up on, it opens nothing more,
//! cannot answer any more, and still counts as holding the folder.
use super::*;
use file_location::{ClosedLocation, FileLocation, Refused, Target, approach};
use opening::Opened;
use std::time::Duration;
use texzi_document::files::{
    paged::{FileSource, FileVersion},
    save::SaveFileIdentity,
};

const CHECK_LIMIT: Duration = Duration::from_secs(5);
/// How often a waiting request looks whether the window is free again.
const RETRY: Duration = Duration::from_millis(50);

/// Lets a test act on the worker, right before and right after it opens files.
#[cfg(test)]
pub(super) type Probe = Box<dyn Fn(Stage) + Send>;
#[cfg(test)]
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Stage {
    Before,
    After,
}

/// What a named tab is recognized by. Collected on the UI thread.
struct Known {
    path: PathBuf,
    /// None for a tab that kept only its path.
    text: Option<Text>,
}

struct Text {
    location: Option<ClosedLocation>,
    /// The file the text was read from or last saved to.
    identity: Option<SaveFileIdentity>,
    /// The version that Texzi itself has put in that file's place since. Only
    /// for a tab without changes of its own.
    successor: Option<FileVersion>,
}

enum Found {
    /// The same file, maybe under a new path.
    Same {
        path: PathBuf,
        pin: Option<FileLocation>,
        file: FileSource,
    },
    /// The file to show instead of the closed tab: Texzi's own later version,
    /// or whatever a tab without text names now.
    Opened(Opened),
    Picture(PathBuf),
    /// It leads into a folder that is being moved. Look again afterwards.
    Occupied,
    Unproven,
    Failed(String),
}

struct Checked {
    // Dropped in this order: the handles, then the report that they are gone.
    found: Found,
    held: file_release::Held,
}

/// Ends the check when its answer is no longer wanted: after the time limit, or
/// when the window and with it the waiting task goes away.
pub(super) struct Wanted(pub(super) Arc<AtomicBool>);

impl Drop for Wanted {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

enum Halt {
    Refused(Refused),
    Failed(String),
}

impl From<Refused> for Halt {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl From<std::io::Error> for Halt {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

impl Text {
    /// Whether `file` is the one the text came from or went to. A location is
    /// taken by name after each save, so it can belong to a stranger that got
    /// the name in between. Only the identity saved with the bytes decides.
    fn belongs_to(&self, file: &FileSource) -> bool {
        self.identity
            .is_some_and(|saved| file.save_identity().is_ok_and(|now| now == saved))
    }
}

impl Known {
    /// What the ticket of a check is for, comparable with any folder.
    fn place(&self) -> &Path {
        self.text
            .as_ref()
            .and_then(|text| text.location.as_ref())
            .map_or(&self.path, |location| &location.place)
    }

    fn check(&self, held: file_release::Held, stop: &AtomicBool) -> Checked {
        let found = self.find(&held, stop).unwrap_or_else(|halt| {
            let error = match halt {
                Halt::Refused(Refused::Occupied) => return Found::Occupied,
                Halt::Refused(Refused::Stopped) => self.late(),
                // Not Occupied: that would be tried again without end.
                Halt::Refused(Refused::Unresolved(error)) => error.to_string(),
                Halt::Failed(error) => error,
            };
            match self.text {
                Some(_) => Found::Unproven,
                None => Found::Failed(error),
            }
        });
        Checked { found, held }
    }

    fn late(&self) -> String {
        crate::i18n::format("release.late", &[("path", &display_path(&self.path))])
    }

    /// Every step may wait for the device, so each asks first whether anyone
    /// still wants to know. `held` knows each folder before it is entered.
    fn find(&self, held: &file_release::Held, stop: &AtomicBool) -> Result<Found, Halt> {
        let go = || !stop.load(Ordering::Acquire);
        let next = || if go() { Ok(()) } else { Err(Refused::Stopped) };
        let open = |path: &Path| -> Result<Target, Halt> {
            let at = approach(path, held, &go)?;
            next()?;
            let target = Target::open_as(&at, path)?;
            if !target.settle(held) {
                return Err(Refused::Occupied.into());
            }
            Ok(target)
        };
        // The link count that permits following a rename comes from the release.
        // An earlier check of this file that is still stuck ends this one too.
        if !held.alone(self.place(), file_release::LIMIT) {
            return Err(Halt::Failed(self.late()));
        }
        next()?;
        let Some(text) = &self.text else {
            let at = approach(&self.path, held, &go)?;
            next()?;
            let path = at.canonicalize()?;
            if viewer::supports(&path) {
                return Ok(Found::Picture(path));
            }
            let target = open(&path)?;
            next()?;
            return Opened::read(path, target, None, false, stop)
                .map(Found::Opened)
                .map_err(Halt::Failed);
        };
        if let Some(location) = &text.location {
            if let Some((path, pin)) = location.reopen(held, &go)? {
                let file = pin.source()?;
                if text.belongs_to(&file) {
                    return Ok(Found::Same {
                        path,
                        pin: Some(pin),
                        file,
                    });
                }
            }
        } else if text.identity.is_some() {
            let target = open(&self.path)?;
            if text.belongs_to(&target.file) {
                return Ok(Found::Same {
                    path: self.path.clone(),
                    pin: target.pin,
                    file: target.file,
                });
            }
        }
        let Some(successor) = text.successor else {
            return Ok(Found::Unproven);
        };
        next()?;
        let target = open(&self.path)?;
        if !target.file.version().is_ok_and(|now| now == successor) {
            return Ok(Found::Unproven);
        }
        next()?;
        let opened =
            Opened::read(self.path.clone(), target, None, false, stop).map_err(Halt::Failed)?;
        next()?;
        // The name must still lead to the version whose text was just read.
        Ok(match opened.file.verify_path(&self.path) {
            Ok(()) if go() => Found::Opened(opened),
            _ => Found::Unproven,
        })
    }
}

impl Shell {
    pub(super) fn reopen_closed_tab(self: &Rc<Self>) {
        // Repeated presses restore as many tabs, in order.
        if let Some(waiting) = self.reopening.get() {
            self.reopening.set(Some(waiting + 1));
            return;
        }
        let untitled = matches!(
            self.closed.borrow().last(),
            Some(ClosedTab::Document(doc)) if doc.path.get_untracked().is_none()
        );
        if untitled && !self.reopening_must_wait() {
            if let Some(ClosedTab::Document(doc)) = self.closed.borrow_mut().pop() {
                self.publish_reopened(&doc);
            }
            return;
        }
        if self.closed.borrow().is_empty() {
            self.notice
                .set(crate::i18n::text("shell.noClosedTabs").into());
            return;
        }
        self.reopening.set(Some(0));
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                loop {
                    while shell.reopening_must_wait() && !shell.leaving.get() {
                        nsh_core::element::timer(RETRY).await;
                    }
                    if shell.leaving.get() {
                        break;
                    }
                    if !shell.reopen_next().await {
                        continue;
                    }
                    match shell.reopening.get() {
                        Some(waiting) if waiting > 0 => shell.reopening.set(Some(waiting - 1)),
                        _ => break,
                    }
                }
                shell.reopening.set(None);
            });
        });
    }

    /// A question is open, or the present tabs are being saved, handed over or
    /// recorded. A tab that appeared now would change what the user is asked
    /// about, or be missing from what is written.
    fn reopening_must_wait(&self) -> bool {
        self.modal.get()
            || self.handoff_pending.get_untracked()
            || self.saving_explicitly.get()
            || session_recovery::recording(self)
            || self.current().is_some_and(|doc| doc.gate.busy())
    }

    /// Reopen one tab. False means that it went back, to be checked again when
    /// the window is free: an answer is never kept, as it would hold the file.
    async fn reopen_next(self: &Rc<Self>) -> bool {
        let Some(closed) = self.closed.borrow_mut().pop() else {
            self.reopening.set(Some(0));
            self.notice
                .set(crate::i18n::text("shell.noClosedTabs").into());
            return true;
        };
        let known = match &closed {
            ClosedTab::Document(doc) => {
                let Some(path) = doc.path.get_untracked() else {
                    self.publish_reopened(doc);
                    return true;
                };
                let location = self.closed_file_locations.borrow_mut().remove(&doc.id);
                let identity = doc.source.save_baseline_identity();
                Known {
                    path,
                    text: Some(Text {
                        successor: self.successor(doc, location.as_ref()),
                        location,
                        identity,
                    }),
                }
            }
            ClosedTab::File(path) => Known {
                path: path.clone(),
                text: None,
            },
        };
        let known = Arc::new(known);
        // The ticket comes before the thread, so no folder move slips between.
        let Some(held) = self.releases.check(known.place()) else {
            self.keep_closed(closed, &known);
            nsh_core::element::timer(RETRY).await;
            return false;
        };
        let wanted = Wanted(Arc::default());
        let checked = {
            let (known, stop) = (known.clone(), wanted.0.clone());
            #[cfg(test)]
            let probe = self.disk_probe.take();
            file_release::bounded(CHECK_LIMIT, wanted.0.clone(), move || {
                #[cfg(test)]
                if let Some(probe) = &probe {
                    probe(Stage::Before);
                }
                let checked = known.check(held, &stop);
                #[cfg(test)]
                if let Some(probe) = &probe {
                    probe(Stage::After);
                }
                checked
            })
            .await
        };
        drop(wanted);
        if self.leaving.get() || self.reopening_must_wait() {
            self.keep_closed(closed, &known);
            self.let_go(checked);
            return false;
        }
        if matches!(&checked, Some(checked) if matches!(checked.found, Found::Occupied)) {
            self.keep_closed(closed, &known);
            self.let_go(checked);
            nsh_core::element::timer(RETRY).await;
            return false;
        }
        self.finish_reopening(closed, &known, checked)
    }

    /// Texzi's own later version of the file a clean closed tab showed.
    fn successor(&self, doc: &Document, location: Option<&ClosedLocation>) -> Option<FileVersion> {
        if doc.needs_close_confirmation() {
            return None;
        }
        self.folder_replace
            .successor(doc.source.save_baseline_identity()?, location?.generation)
    }

    /// Close what the check opened, on a worker, and report it.
    fn let_go(&self, checked: Option<Checked>) {
        if let Some(Checked { found, held }) = checked {
            self.releases.finish(held, move || drop(found));
        }
    }

    /// Back on the UI thread. Tabs and replacements may have changed meanwhile.
    /// This only compares and publishes what the worker has opened.
    fn finish_reopening(
        self: &Rc<Self>,
        closed: ClosedTab,
        known: &Known,
        checked: Option<Checked>,
    ) -> bool {
        let file = match checked.as_ref().map(|checked| &checked.found) {
            Some(Found::Same { file, .. }) => Some(file),
            Some(Found::Opened(opened)) => Some(&*opened.file),
            _ => None,
        };
        let path = match checked.as_ref().map(|checked| &checked.found) {
            Some(Found::Same { path, .. } | Found::Picture(path)) => path,
            Some(Found::Opened(opened)) => &opened.path,
            _ => &known.path,
        };
        if self.folder_replace.reserves(&known.path, None)
            || self.folder_replace.reserves(path, file)
        {
            self.keep_closed(closed, known);
            self.let_go(checked);
            self.notice
                .set(crate::i18n::text("shell.waitForCrossFileReplacementThisFileLabel").into());
            return true;
        }
        let Some(Checked { found, held }) = checked else {
            // The late answer closes its own handles and never gets here.
            match &closed {
                ClosedTab::Document(doc) => self.reopen_detached(&doc.clone(), closed, known),
                ClosedTab::File(_) => {
                    self.reopen_failed(closed, known, crate::i18n::text("shell.reopenTimedOut"))
                }
            }
            return true;
        };
        match (&closed, found) {
            (ClosedTab::Document(doc), Found::Same { path, pin, file }) => {
                let doc = doc.clone();
                let shown = save_status::opened_document(self, &path)
                    .or_else(|| self.document_of(pin.as_ref()?));
                if let Some(shown) = shown {
                    // One file, one tab. Text never saved still comes back.
                    if doc.needs_close_confirmation() {
                        self.reopen_detached(&doc, closed, known);
                    } else {
                        self.show_instead(&shown, &path);
                    }
                    self.releases.finish(held, move || drop((pin, file)));
                    return true;
                }
                // Path and pin first: the tab is never listed with a stale path.
                let moved = path != known.path;
                if moved {
                    let identity = pin.as_ref().map(FileLocation::identity);
                    bookmarks::moved(self, &known.path, &path, |_| identity);
                    doc.path.set(Some(path.clone()));
                }
                self.track_file_location(doc.id, &path, pin);
                self.publish_reopened(&doc);
                if moved {
                    self.bind_saved_path(&doc, &path);
                }
                self.releases.finish(held, move || drop(file));
            }
            (_, Found::Opened(opened)) => {
                let shown = save_status::opened_document(self, &opened.path)
                    .or_else(|| self.document_of(opened.pin.as_ref()?));
                if let Some(shown) = shown {
                    self.show_instead(&shown, &opened.path);
                    self.releases.finish(held, move || drop(opened));
                    return true;
                }
                let view = match &closed {
                    ClosedTab::Document(doc) => Some(session_recovery::EditorView::capture(doc)),
                    ClosedTab::File(_) => None,
                };
                let file = opened.file.clone();
                if let Err(error) = self.show_opened(opened, view, false) {
                    self.reopen_failed(closed, known, &error);
                }
                self.releases.finish(held, move || drop(file));
            }
            (ClosedTab::Document(doc), _) => {
                // A replacement or undo finished during the check. Look again.
                let successor = self.successor(doc, known.location());
                if successor != known.text.as_ref().and_then(|text| text.successor) {
                    self.keep_closed(closed, known);
                    return false;
                }
                self.reopen_detached(&doc.clone(), closed, known);
            }
            (ClosedTab::File(_), Found::Picture(path)) => viewer::open(self, path),
            (ClosedTab::File(_), Found::Failed(error)) => {
                self.reopen_failed(closed, known, &error);
            }
            (ClosedTab::File(_), Found::Same { .. } | Found::Unproven | Found::Occupied) => {
                unreachable!("only text is compared, and an occupied folder is waited for")
            }
        }
        true
    }

    fn show_instead(self: &Rc<Self>, shown: &Document, path: &Path) {
        self.remember(path);
        self.focus_open_document(shown.id);
    }

    fn reopen_failed(self: &Rc<Self>, closed: ClosedTab, known: &Known, error: &str) {
        self.keep_closed(closed, known);
        self.explain(crate::i18n::text("shell.cannotReopenFile"), error);
    }

    pub(super) fn publish_reopened(self: &Rc<Self>, doc: &Rc<Document>) {
        // Save As can bind a plain-text path just before the tab closes.
        // The retained editor can reconcile its selection before mounting.
        doc.language_mode
            .set(source_highlight::LanguageMode::Automatic);
        if !doc.is_markdown() && doc.displayed_rich() {
            doc.gate.to_source();
        }
        self.docs.update(|docs| docs.push(doc.clone()));
        self.activate_primary(doc.id);
        self.restore_editor_focus();
    }

    /// Keep the text without its file. The draft has no path, saved bytes or
    /// identity left, so neither the disk check nor Save can reach the old name.
    fn reopen_detached(self: &Rc<Self>, doc: &Rc<Document>, closed: ClosedTab, known: &Known) {
        let source = match self.owner.run(|| session_recovery::detached_copy(doc)) {
            Ok(source) => source,
            Err(error) => return self.reopen_failed(closed, known, &error),
        };
        let view = session_recovery::EditorView::capture(doc);
        view.restore_source(&source);
        let draft = self.make_document(doc.id, source, None, None, false);
        view.restore_view(&draft);
        draft
            .auto_save
            .protect_revision(draft.source.dirty_revision());
        self.publish_reopened(&draft);
        session_recovery::checkpoint(self, true);
        self.explain(
            crate::i18n::text("shell.reopenedDetachedTitle"),
            &crate::i18n::format(
                "shell.reopenedDetached",
                &[("path", &display_path(&known.path))],
            ),
        );
    }

    fn keep_closed(&self, closed: ClosedTab, known: &Known) {
        if let ClosedTab::Document(doc) = &closed
            && let Some(location) = known.location()
        {
            self.closed_file_locations
                .borrow_mut()
                .insert(doc.id, location.clone());
        }
        self.closed.borrow_mut().push(closed);
    }
}

impl Known {
    fn location(&self) -> Option<&ClosedLocation> {
        self.text.as_ref()?.location.as_ref()
    }
}
