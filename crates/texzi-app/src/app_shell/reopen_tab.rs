//! Reopen the last closed tab.
//!
//! A closed tab holds no file, so its path may name another file by now. The
//! check runs on a worker and returns the very handle it checked. Only then is
//! the tab published, already bound and pinned. Without that proof the text
//! comes back as an untitled draft: a tab that kept the old path would let the
//! regular disk check replace its text with a stranger's.
use super::*;
use file_location::{ClosedLocation, FileLocation};
use std::time::Duration;
use texzi_document::files::{paged::FileSource, save::SaveFileIdentity};

const CHECK_LIMIT: Duration = Duration::from_secs(5);

/// What a named tab is recognized by. Collected on the UI thread.
struct Known {
    path: PathBuf,
    location: Option<ClosedLocation>,
    identity: Option<SaveFileIdentity>,
    saved: Option<Arc<[u8]>>,
}

struct Binding {
    path: PathBuf,
    // None on a volume that reports no usable identity.
    pin: Option<FileLocation>,
    file: FileSource,
}

struct Checked {
    canonical: Result<PathBuf, String>,
    // Whatever has the old name now, to respect a running replacement.
    occupant: Option<FileSource>,
    binding: Option<Binding>,
}

impl Known {
    fn bind(&self) -> Option<Binding> {
        if let Some(location) = &self.location {
            let (path, pin) = location.reopen()?;
            let file = pin.source().ok()?;
            return Some(Binding {
                path,
                pin: Some(pin),
                file,
            });
        }
        let file =
            file_location::unchanged_since_read(&self.path, self.identity, self.saved.as_deref()?)?;
        let pin = FileLocation::pin(&self.path).ok();
        // The pin is a second open. It must have reached the same object.
        if let Some(pin) = &pin
            && !pin.source().is_ok_and(|pinned| pinned.is_same_file(&file))
        {
            return None;
        }
        Some(Binding {
            path: self.path.clone(),
            pin,
            file,
        })
    }

    fn check(&self, releases: &file_release::Releases) -> Checked {
        // The link count that permits following a rename comes from the release.
        releases.wait(&self.path, file_release::LIMIT);
        Checked {
            canonical: self.path.canonicalize().map_err(|error| error.to_string()),
            occupant: FileSource::open(&self.path).ok(),
            binding: self.bind(),
        }
    }
}

impl Shell {
    pub(super) fn reopen_closed_tab(self: &Rc<Self>) {
        // Repeated presses restore as many tabs, in order.
        if let Some(waiting) = self.reopening.get() {
            self.reopening.set(Some(waiting + 1));
            return;
        }
        let Some(closed) = self.closed.borrow_mut().pop() else {
            self.notice
                .set(crate::i18n::text("shell.noClosedTabs").into());
            return;
        };
        let known = match &closed {
            ClosedTab::Document(doc) => {
                let Some(path) = doc.path.get_untracked() else {
                    self.publish_reopened(doc);
                    return;
                };
                Known {
                    path,
                    location: self.closed_file_locations.borrow_mut().remove(&doc.id),
                    identity: doc.source.save_baseline_identity(),
                    saved: doc.source.recovery_format().1,
                }
            }
            ClosedTab::File(path) => Known {
                path: path.clone(),
                location: None,
                identity: None,
                saved: None,
            },
        };
        let known = Arc::new(known);
        self.reopening.set(Some(0));
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let (subject, releases) = (known.clone(), shell.releases.clone());
                let checked =
                    file_release::bounded(CHECK_LIMIT, move || subject.check(&releases)).await;
                shell.finish_reopening(closed, known, checked);
                let waiting = shell.reopening.take().unwrap_or(0);
                for _ in 0..waiting {
                    shell.reopen_closed_tab();
                }
            });
        });
    }

    /// Back on the UI thread. Tabs and replacements may have changed meanwhile.
    fn finish_reopening(
        self: &Rc<Self>,
        closed: ClosedTab,
        known: Arc<Known>,
        checked: Option<Checked>,
    ) {
        let (canonical, occupant, binding) = match checked {
            Some(checked) => (checked.canonical, checked.occupant, checked.binding),
            None => (
                Err(crate::i18n::text("shell.reopenTimedOut").into()),
                None,
                None,
            ),
        };
        let reserved = self.handoff_pending.get()
            || self.folder_replace.reserves(&known.path, occupant.as_ref())
            || binding
                .as_ref()
                .is_some_and(|found| self.folder_replace.reserves(&found.path, Some(&found.file)));
        if reserved {
            self.keep_closed(closed, known);
            self.notice
                .set(crate::i18n::text("shell.waitForCrossFileReplacementThisFileLabel").into());
            return;
        }
        let doc = match &closed {
            ClosedTab::Document(doc) => doc.clone(),
            ClosedTab::File(_) => {
                if let Err(error) = canonical.and_then(|path| self.open_canonical_file(path)) {
                    self.keep_closed(closed, known);
                    self.explain(crate::i18n::text("shell.cannotReopenFile"), &error);
                }
                return;
            }
        };
        // Texzi itself wrote this path since. The clean tab shows that result.
        if !doc.needs_close_confirmation()
            && self
                .folder_replace
                .was_written(&known.path, canonical.as_deref().ok())
        {
            let view = session_recovery::EditorView::capture(&doc);
            if let Err(error) =
                canonical.and_then(|path| self.open_canonical_with_view(path, Some(view)))
            {
                self.keep_closed(closed, known);
                self.explain(crate::i18n::text("shell.cannotReopenFile"), &error);
            }
            return;
        }
        let Some(Binding { path, pin, file }) = binding else {
            self.reopen_detached(closed, &doc, known);
            return;
        };
        drop(file);
        let already_open = save_status::opened_document(self, &path).is_some()
            || pin.as_ref().is_some_and(|pin| {
                let tracked = self.tracked_file_locations.borrow();
                self.docs.with_untracked(|docs| {
                    docs.iter().any(|open| {
                        tracked
                            .get(&open.id)
                            .is_some_and(|entry| entry.pinned.same_directory_entry(pin))
                    })
                })
            });
        if already_open {
            // One file, one tab. Text that was never saved still comes back.
            if doc.needs_close_confirmation() {
                self.reopen_detached(closed, &doc, known);
            } else if let Err(error) = self.open_canonical_file(path) {
                self.keep_closed(closed, known);
                self.explain(crate::i18n::text("shell.cannotReopenFile"), &error);
            }
            return;
        }
        // Path and pin first: the document is never listed with a stale path.
        let moved = path != known.path;
        if moved {
            bookmarks::moved(self, &known.path, &path);
            doc.path.set(Some(path.clone()));
        }
        if let Some(pinned) = pin {
            self.tracked_file_locations.borrow_mut().insert(
                doc.id,
                TrackedFileLocation {
                    path: path.clone(),
                    pinned: Arc::new(pinned),
                },
            );
        }
        self.publish_reopened(&doc);
        if moved {
            self.bind_saved_path(&doc, &path);
        }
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
    fn reopen_detached(self: &Rc<Self>, closed: ClosedTab, doc: &Rc<Document>, known: Arc<Known>) {
        let source = match self.owner.run(|| session_recovery::detached_copy(doc)) {
            Ok(source) => source,
            Err(error) => {
                self.keep_closed(closed, known);
                self.explain(crate::i18n::text("shell.cannotReopenFile"), &error);
                return;
            }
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

    fn keep_closed(&self, closed: ClosedTab, known: Arc<Known>) {
        if let ClosedTab::Document(doc) = &closed
            && let Some(location) = &known.location
        {
            self.closed_file_locations
                .borrow_mut()
                .insert(doc.id, location.clone());
        }
        self.closed.borrow_mut().push(closed);
    }
}
