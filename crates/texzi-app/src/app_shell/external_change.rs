//! Only an unchanged owner can accept a disk read. Conflict publication checks
//! the displayed bytes and file ID again under the ordinary save lock.
use super::*;
use crate::editor_owner::{MAX_EDIT_BYTES, PreparedFile};
use std::sync::{Mutex, atomic::AtomicBool as Stop};
use texzi_document::files::{paged::FileSource, save::SaveFileIdentity};

#[derive(Clone)]
pub(super) struct Check {
    place: PathBuf,
    file: Arc<FileSource>,
    baseline: Arc<[u8]>,
}
impl Check {
    pub(super) fn release(self, releases: &file_release::Releases) {
        // A check in progress may be reading this file at the same moment.
        self.file.revoke();
        let file = self.file;
        releases.close(&self.place, move || file.close());
    }
}

/// Lets a test act on the worker, right before a comparison asks the disk and
/// right after it has opened the file.
#[cfg(test)]
pub(super) type Probe = Arc<dyn Fn(&Path, reopen_tab::Stage) + Send + Sync>;

/// One background comparison of an open tab with its file, while it runs. The
/// folder counts as in use until the worker is done with it and whatever it has
/// opened is closed or belongs to the tab. Closing the tab revokes it.
#[derive(Default)]
pub(super) struct Reading {
    place: PathBuf,
    stop: Stop,
    // Only what this comparison has opened itself. The file of an earlier one
    // stays with its `Check`, which alone may revoke it.
    file: Mutex<Option<Arc<FileSource>>>,
    // Dropped after the file. None under a save, which no folder move overlaps.
    held: Option<file_release::Held>,
    #[cfg(test)]
    probe: Option<Probe>,
}
impl Reading {
    #[cfg(test)]
    fn probe(&self, path: &Path, stage: reopen_tab::Stage) {
        if let Some(probe) = &self.probe {
            probe(path, stage);
        }
    }

    fn open(&self, path: &Path) -> Option<Arc<FileSource>> {
        let mut slot = self.file.lock().ok()?;
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        let file = Arc::new(match &self.held {
            Some(held) => file_location::open_covered(path, held)?,
            None => FileSource::open(path).ok()?,
        });
        *slot = Some(file.clone());
        Some(file)
    }

    fn take(&self) -> Option<Arc<FileSource>> {
        self.file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    /// Stop the comparison and return. The worker below waits for the slot, so
    /// it also closes a file whose slow open had not finished yet.
    pub(super) fn release(self: Arc<Self>, releases: &file_release::Releases) {
        self.stop.store(true, Ordering::Release);
        if let Ok(slot) = self.file.try_lock() {
            match slot.as_ref() {
                Some(file) => file.revoke(),
                // Nothing is open and nothing will be. The worker may still be
                // looking at the name, which its own ticket covers.
                None => {
                    if let Some(held) = &self.held {
                        held.closing();
                    }
                    return;
                }
            }
        }
        let place = self.place.clone();
        releases.close(&place, move || {
            if let Some(file) = self.take() {
                file.close();
            }
        });
    }
}

/// A comparison that waits for its turn. Another tab can keep it waiting for
/// any time, so it holds no file, no ticket and not even the tab.
struct Turn {
    doc: std::rc::Weak<Document>,
    path: PathBuf,
    revision: u64,
    baseline: Arc<[u8]>,
}

pub(super) struct Change {
    source: Rc<NativeView>,
    revision: u64,
    file: Arc<FileSource>,
    identity: SaveFileIdentity,
    bytes: Arc<[u8]>,
}

pub(super) enum Choice {
    Cancel,
    Reloaded,
    Overwrite(SaveFileIdentity, Arc<[u8]>),
}

fn read(
    path: &Path,
    baseline: &[u8],
    original: Option<SaveFileIdentity>,
    previous: Option<Arc<FileSource>>,
    reading: &Reading,
) -> Option<(Arc<FileSource>, Option<PreparedFile>)> {
    #[cfg(test)]
    reading.probe(path, reopen_tab::Stage::Before);
    if let Some(old) = previous
        && old.verify_path(path).is_ok()
    {
        return Some((old, None));
    }
    let file = reading.open(path)?;
    #[cfg(test)]
    reading.probe(path, reopen_tab::Stage::After);
    if file.len > MAX_EDIT_BYTES {
        return None;
    }
    let same = Some(file.save_identity().ok()?) == original
        && file.len == baseline.len() as u64
        && file
            .complete_bytes(MAX_EDIT_BYTES, &reading.stop)
            .ok()?
            .as_slice()
            == baseline;
    let prepared = if same {
        None
    } else {
        Some(PreparedFile::from_source(&file, MAX_EDIT_BYTES, &reading.stop, None).ok()?)
    };
    file.verify_path(path).ok()?;
    Some((file, prepared))
}

pub(super) async fn comparison(doc: &Document, path: &Path) -> Option<Change> {
    let revision = doc.source.snapshot().ok()?.revision;
    let original = doc.source.save_baseline_identity();
    let baseline = doc.source.recovery_format().1?;
    let target = path.to_owned();
    let (file, Some(prepared)) =
        blocking(move || read(&target, &baseline, original, None, &Reading::default()))
            .await
            .ok()??
    else {
        return None;
    };
    let source = prepared.attach().ok()?;
    let bytes = source.recovery_format().1?;
    let identity = source.save_baseline_identity()?;
    Some(Change {
        source,
        revision,
        file,
        identity,
        bytes,
    })
}

// Line-aligned, bounded excerpts. Keep only byte ranges for the unequal
// pieces, including every later change on a long line and a final newline.
struct Difference {
    line: usize,
    local: std::ops::Range<usize>,
    remote: std::ops::Range<usize>,
}

fn differences(draft: &str, disk: &str) -> Vec<Difference> {
    fn chunk(value: &str, offset: &mut usize) -> std::ops::Range<usize> {
        let start = *offset;
        for c in value[start..].chars().take(56) {
            *offset += c.len_utf8();
            if c == '\n' {
                break;
            }
        }
        start..*offset
    }
    let (mut a, mut b, mut line) = (0, 0, 1);
    let mut pages = Vec::new();
    while a < draft.len() || b < disk.len() {
        let (mut left, mut right) = (true, true);
        while left || right {
            let local = if left { chunk(draft, &mut a) } else { a..a };
            let remote = if right { chunk(disk, &mut b) } else { b..b };
            let x = &draft[local.clone()];
            let y = &disk[remote.clone()];
            left = left && a < draft.len() && !x.ends_with('\n');
            right = right && b < disk.len() && !y.ends_with('\n');
            if x != y {
                pages.push(Difference {
                    line,
                    local,
                    remote,
                })
            }
        }
        line += 1;
    }
    pages
}

fn excerpt(text: &str) -> String {
    if text.is_empty() {
        return crate::i18n::text("external.end").into();
    }
    text.chars()
        .map(|c| match c {
            '\n' => '↵',
            '\t' => '⇥',
            ' ' => '·',
            _ if c.is_control() => '�',
            _ => c,
        })
        .collect()
}

fn ready(doc: &Document) -> bool {
    doc.large.is_none()
        && !doc.gate.busy()
        && doc.pending_mode.get().is_none()
        && !doc.controls.open()
}

impl Shell {
    fn can_refresh(&self) -> bool {
        !self.handoff_pending.get()
            && !self.saving_explicitly.get()
            && self.auto_saving.get().is_none()
            && !self.folder_replace.in_progress()
            && !self.modal.get()
    }

    pub(super) fn poll_external_changes(self: &Rc<Self>) {
        if self.polling_contents.get() || !self.can_refresh() {
            return;
        }
        let docs = self.docs.get();
        self.disk_checks
            .borrow_mut()
            .retain(|id, _| docs.iter().any(|d| d.id == *id));
        let mut pending = Vec::new();
        for doc in docs {
            if !ready(&doc) || doc.needs_close_confirmation() {
                continue;
            }
            let Some(path) = doc.path.get() else { continue };
            let Some(bytes) = doc.source.recovery_format().1 else {
                continue;
            };
            let Ok(snapshot) = doc.source.snapshot() else {
                continue;
            };
            pending.push(Turn {
                doc: Rc::downgrade(&doc),
                path,
                revision: snapshot.revision,
                baseline: bytes,
            });
        }
        if pending.is_empty() {
            return;
        }
        self.polling_contents.set(true);
        let weak = Rc::downgrade(self);
        let releases = self.releases.clone();
        self.owner.run(|| {
            spawn(async move {
                for turn in pending {
                    let Some(shell) = weak.upgrade() else { return };
                    let doc = turn.doc.upgrade();
                    let Some(doc) = doc.filter(|doc| shell.still_compares(doc, &turn)) else {
                        continue;
                    };
                    let Some(reading) = shell.start_reading(&doc, &turn) else {
                        continue;
                    };
                    let found = {
                        let prior = shell
                            .disk_checks
                            .borrow()
                            .get(&doc.id)
                            .filter(|check| Arc::ptr_eq(&check.baseline, &turn.baseline))
                            .map(|check| check.file.clone());
                        let identity = doc.source.save_baseline_identity();
                        let (path, baseline) = (turn.path.clone(), turn.baseline.clone());
                        let reading = reading.clone();
                        drop(shell);
                        blocking(move || read(&path, &baseline, identity, prior, &reading)).await
                    };
                    // Whatever the answer is, this comparison ends here and not
                    // with the last one of the batch.
                    let Some(shell) = weak.upgrade() else {
                        reading.release(&releases);
                        return;
                    };
                    let wanted = shell.end_reading(doc.id, &reading);
                    if let Ok(Some((file, change))) = found
                        && wanted
                    {
                        shell.publish_reading(&doc, &turn, &reading, file, change);
                    }
                    // Closes what the tab did not take over, on a worker.
                    reading.release(&releases);
                }
                if let Some(shell) = weak.upgrade() {
                    shell.polling_contents.set(false);
                }
            })
        });
    }

    /// Whether the tab still shows what `turn` is about, and may be changed.
    fn still_compares(&self, doc: &Rc<Document>, turn: &Turn) -> bool {
        self.can_refresh()
            && self.current_version(doc, &turn.path, turn.revision)
            && !doc.needs_close_confirmation()
            && doc
                .source
                .recovery_format()
                .1
                .is_some_and(|bytes| Arc::ptr_eq(&bytes, &turn.baseline))
    }

    /// None while this window moves the folder. The next regular check asks
    /// again, and files elsewhere get their turn.
    fn start_reading(&self, doc: &Document, turn: &Turn) -> Option<Arc<Reading>> {
        let place = self.place_of(doc.id, &turn.path);
        let held = self.releases.compare(&place)?;
        let reading = Arc::new(Reading {
            place,
            held: Some(held),
            #[cfg(test)]
            probe: self.read_probe.borrow().clone(),
            ..Reading::default()
        });
        self.disk_reads.borrow_mut().insert(doc.id, reading.clone());
        Some(reading)
    }

    /// False if the tab was closed meanwhile. That has revoked the file, even if
    /// the same tab is open again by now.
    fn end_reading(&self, id: u64, reading: &Arc<Reading>) -> bool {
        let mut reads = self.disk_reads.borrow_mut();
        let current = reads.get(&id).is_some_and(|now| Arc::ptr_eq(now, reading));
        if current {
            reads.remove(&id);
        }
        current
    }

    /// Show the version on disk, or keep the unchanged file for the next check.
    /// Anything that stays with `reading` is closed by the caller.
    fn publish_reading(
        self: &Rc<Self>,
        doc: &Rc<Document>,
        turn: &Turn,
        reading: &Reading,
        file: Arc<FileSource>,
        change: Option<PreparedFile>,
    ) {
        if !self.still_compares(doc, turn) {
            return;
        }
        if let Some(prepared) = change {
            if file.verify_path(&turn.path).is_err() {
                return;
            }
            if let Ok(source) = self.owner.run(|| prepared.attach()) {
                let _ = self.replace_from_disk(doc, &turn.path, source);
            }
            return;
        }
        // It belongs to the tab from now on, like the pin.
        reading.take();
        let check = Check {
            place: self.place_of(doc.id, &turn.path),
            file: file.clone(),
            baseline: turn.baseline.clone(),
        };
        let before = self.disk_checks.borrow_mut().insert(doc.id, check);
        if let Some(before) = before
            && !Arc::ptr_eq(&before.file, &file)
        {
            before.release(&self.releases);
        }
    }

    fn current_version(&self, doc: &Rc<Document>, path: &Path, revision: u64) -> bool {
        self.contains_view(doc)
            && ready(doc)
            && doc.path.get().as_deref() == Some(path)
            && doc.source.snapshot().is_ok_and(|s| s.revision == revision)
            && !self.handoff_pending.get()
            && !self.folder_replace.in_progress()
            && self
                .docs
                .with(|docs| docs.iter().filter(|d| d.id == doc.id).all(|d| ready(d)))
            && self.split.get().is_none_or(|d| d.id != doc.id || ready(&d))
    }

    fn replace_from_disk(
        self: &Rc<Self>,
        doc: &Rc<Document>,
        path: &Path,
        source: Rc<NativeView>,
    ) -> Result<(), String> {
        let old = self
            .docs
            .with(|docs| docs.iter().find(|d| d.id == doc.id).cloned())
            .ok_or_else(|| crate::i18n::text("external.stale").to_owned())?;
        let second = self.split.get().filter(|d| d.id == doc.id);
        let focused = self
            .current()
            .is_some_and(|d| d.id == doc.id && d.editing_focus.get().is_some());
        let view = session_recovery::EditorView::capture(&old);
        view.restore_source(&source);
        let rich = view.rich && source.disk_len() <= large_file::SOURCE_ONLY_BYTES;
        let next = self.make_document(doc.id, source, Some(path.to_owned()), None, rich);
        next.language_mode.set(old.language_mode.get());
        view.restore_view(&next);
        let sibling = if let Some(second) = second {
            let saved = session_recovery::EditorView::capture(&second);
            let sibling = self.owner.run(|| self.secondary_document_view(&next))?;
            saved.restore_source(&sibling.source);
            if saved.rich && sibling.source.disk_len() <= large_file::SOURCE_ONLY_BYTES {
                self.owner.run(|| sibling.gate.to_rich());
            }
            saved.restore_view(&sibling);
            Some(sibling)
        } else {
            None
        };
        self.docs.update(|docs| {
            if let Some(slot) = docs.iter_mut().find(|d| Rc::ptr_eq(d, &old)) {
                *slot = next;
            }
        });
        if let Some(sibling) = sibling {
            self.split.set(Some(sibling));
        }
        if focused && self.panel.with(String::is_empty) && !self.settings_active() {
            self.restore_editor_focus();
        }
        session_recovery::checkpoint(self, true);
        Ok(())
    }

    pub(super) async fn resolve_external(
        self: &Rc<Self>,
        doc: &Rc<Document>,
        path: &Path,
        change: Change,
        action: &str,
    ) -> Result<Choice, String> {
        let stale = || crate::i18n::text("external.stale").to_owned();
        if !self.current_version(doc, path, change.revision) {
            return Err(stale());
        }
        let reload = match action {
            "reload" => true,
            "overwrite" => false,
            "compare" => {
                let draft = doc.source.text()?;
                let disk = change.source.text()?;
                let (draft, disk, pages) = blocking(move || {
                    let pages = differences(&draft, &disk);
                    (draft, disk, pages)
                })
                .await
                .map_err(|_| stale())?;
                let mut index = 0usize;
                loop {
                    if !self.current_version(doc, path, change.revision) {
                        return Err(stale());
                    }
                    let description = if let Some(page) = pages.get(index) {
                        crate::i18n::format(
                            "external.diff",
                            &[
                                ("page", &(index + 1)),
                                ("total", &pages.len()),
                                ("line", &page.line),
                                ("draft", &excerpt(&draft[page.local.clone()])),
                                ("disk", &excerpt(&disk[page.remote.clone()])),
                            ],
                        )
                    } else {
                        crate::i18n::text("external.format").to_owned()
                    };
                    let result = self
                        .save_dialog(|| {
                            let mut dialog = nsh_base::alert_dialog()
                                .title(format!(
                                    "{} · {}",
                                    crate::i18n::text("external.compare"),
                                    tab_actions::short_title(self, doc).0
                                ))
                                .description(description)
                                .cancel("cancel", crate::i18n::text("common.cancel"));
                            if index > 0 {
                                dialog = dialog
                                    .action("previous", crate::i18n::text("external.previous"));
                            }
                            if index + 1 < pages.len() {
                                dialog = dialog.action("next", crate::i18n::text("external.next"));
                            }
                            dialog
                                .action("reload", crate::i18n::text("external.reload"))
                                .action("overwrite", crate::i18n::text("external.overwrite"))
                                .close_on_escape(true)
                                .show()
                        })
                        .await?;
                    match result.action.as_deref() {
                        Some("next") if index + 1 < pages.len() => index += 1,
                        Some("previous") if index > 0 => index -= 1,
                        Some("reload") => break true,
                        Some("overwrite") => break false,
                        _ => return Ok(Choice::Cancel),
                    }
                }
            }
            _ => return Ok(Choice::Cancel),
        };
        let answer = self
            .save_dialog(|| {
                nsh_base::alert_dialog()
                    .title(crate::i18n::text(if reload {
                        "external.reloadConfirm"
                    } else {
                        "external.overwriteConfirm"
                    }))
                    .cancel("cancel", crate::i18n::text("common.cancel"))
                    .destructive(
                        "confirm",
                        crate::i18n::text(if reload {
                            "external.reload"
                        } else {
                            "external.overwrite"
                        }),
                    )
                    .close_on_escape(true)
                    .show()
            })
            .await?;
        if answer.action.as_deref() != Some("confirm") {
            return Ok(Choice::Cancel);
        }
        if !self.current_version(doc, path, change.revision) {
            return Err(stale());
        }
        if reload {
            let file = change.file;
            let target = path.to_owned();
            let expected = change.bytes;
            if !blocking(move || {
                file.complete_bytes(MAX_EDIT_BYTES, &Stop::new(false))
                    .is_ok_and(|b| b.as_slice() == expected.as_ref())
                    && file.verify_path(&target).is_ok()
            })
            .await
            .unwrap_or(false)
                || !self.current_version(doc, path, change.revision)
            {
                return Err(stale());
            }
            self.replace_from_disk(doc, path, change.source)?;
            Ok(Choice::Reloaded)
        } else {
            Ok(Choice::Overwrite(change.identity, change.bytes))
        }
    }
}
