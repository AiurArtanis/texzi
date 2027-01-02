use super::session_recovery::{ArchiveLocation, ArchiveState};
use super::*;
mod page_editor;
pub(super) mod pages;
use crate::editor_owner::{
    MAX_EDIT_BYTES, PrepareError, PreparedFile, SourcePreparation, line_limit_message,
};
use crate::origami::{center_action, form_input, local_glass_description, local_glass_surface};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
use texzi_document::files::{
    BYTE_PREVIEW_BYTES, BytePreview, Encoding, is_binary_text,
    paged::{Calibration, FileSource, LinePage, LinePosition, LineReadError, PagedFile, Position},
};

const MIB: u64 = 1024 * 1024;
pub(super) const LARGE_BYTES: u64 = 20 * MIB;
// Editing owns decoded text, provenance, a Rope and a save-conflict baseline.
// Only one such import runs at a time. Files above this bound stay seekable.
pub(super) const SOURCE_ONLY_BYTES: u64 = 50_000_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(125);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportState {
    Idle,
    Loading,
    Cancelling,
    Cancelled,
    LineLimit,
    BytePreview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportProgress {
    PreparingPreview,
    Queued,
    VerifyingSource,
    RestoringDraft,
    PreparingSource(SourcePreparation),
    Attaching,
}

impl ImportProgress {
    fn read_amount(self, total: u64) -> Option<u64> {
        match self {
            Self::PreparingSource(SourcePreparation::Reading(read))
                if total > 0 && read <= total =>
            {
                Some(read)
            }
            _ => None,
        }
    }

    fn read_percent(self, total: u64) -> Option<u32> {
        self.read_amount(total)
            .map(|read| (u128::from(read) * 100 / u128::from(total)) as u32)
    }

    fn label(self, total: u64) -> String {
        match self {
            Self::PreparingPreview => crate::i18n::text("large.preparingPreview").into(),
            Self::Queued => crate::i18n::text("large.waitingForFullDocument").into(),
            Self::VerifyingSource => crate::i18n::text("large.verifyingOriginalFile").into(),
            Self::RestoringDraft => crate::i18n::text("large.preparingRecoveryDraft").into(),
            Self::PreparingSource(SourcePreparation::Reading(read)) => {
                self.read_percent(total).map_or_else(
                    || crate::i18n::text("large.readingFile").into(),
                    |percent| {
                        crate::i18n::format(
                            "large.progress",
                            &[("read", &read), ("total", &total), ("percent", &percent)],
                        )
                    },
                )
            }
            Self::PreparingSource(SourcePreparation::Decoding) => {
                crate::i18n::text("large.decodingFile").into()
            }
            Self::PreparingSource(SourcePreparation::Building) => {
                crate::i18n::text("large.buildingEditorModel").into()
            }
            Self::Attaching => crate::i18n::text("large.openingEditor").into(),
        }
    }
}

pub(super) fn requires_editable(id: &str) -> bool {
    crate::rich_commands::handles(id)
        || (source_command(id).is_some()
            && !matches!(id, "texzi.edit.copy" | "texzi.edit.selectAll"))
        || matches!(
            id,
            "texzi.file.save"
                | super::line_endings::COMMAND
                | "texzi.file.saveAs"
                | "texzi.group.splitRight"
                | "texzi.group.splitDown"
                | "texzi.editor.toggleWrap"
                | "texzi.markdown.toggleSource"
                | "texzi.navigation.gotoLine"
        )
        || (id.starts_with("texzi.find.")
            && !matches!(id, "texzi.find.inFolder" | "texzi.find.close"))
}

#[derive(PartialEq)]
struct VisiblePage {
    start: u64,
    end: u64,
    rows: usize,
    has_next: bool,
    limited: bool,
    encoding: Encoding,
    first: u64,
    text: SharedString,
}

impl VisiblePage {
    fn from_lines(data: LinePage, reader: &PagedFile) -> Self {
        Self {
            start: data.data.start,
            end: data.data.end,
            rows: data.rows,
            has_next: data.has_next,
            limited: data.limited,
            encoding: reader.encoding,
            first: reader.first,
            text: SharedString::from(data.display_text()),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct PagingSettings {
    choice_bytes: u64,
    rows: usize,
}

impl PagingSettings {
    pub(super) fn for_shell(shell: &Shell) -> Self {
        Self {
            choice_bytes: (shell
                .preference(settings::HUGE_FILE_THRESHOLD)
                .as_u64()
                .unwrap()
                * MIB)
                .min(MAX_EDIT_BYTES),
            rows: shell
                .preference(settings::PAGED_PREVIEW_LINES)
                .as_u64()
                .unwrap() as usize,
        }
    }

    fn auto_import(self, size: u64, dirty_recovery: bool) -> bool {
        // Keep recovery's existing deferred verification and draft ownership, even if
        // a normal first open would now prompt at a lower (or higher) threshold.
        let threshold = if dirty_recovery {
            200 * MIB
        } else {
            self.choice_bytes
        };
        size < threshold && size <= MAX_EDIT_BYTES
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct InspectorMessage {
    text: String,
    is_error: bool,
}

impl InspectorMessage {
    fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

pub(super) struct LargeFile {
    #[cfg(windows)]
    calibration: Option<&'static nsh_platform_windows::SyntheticFirstPage>,
    editing: Signal<Option<Rc<page_editor::Session>>>,
    opening: Arc<page_editor::Opening>,
    indexing: Signal<bool>,
    writing: Signal<bool>,
    source: Arc<FileSource>,
    choice: Cell<Option<Encoding>>,
    limited_encodings: RefCell<Vec<Encoding>>,
    pending_seek: Signal<Option<(LinePosition, Position)>>,
    rows: usize,
    page_cancel: RefCell<Option<Arc<AtomicBool>>>,
    path: RefCell<PathBuf>,
    len: u64,
    initial_rich: bool,
    pub(super) restored_view: Option<session_recovery::EditorView>,
    pub(super) startup_goto: Cell<Option<(usize, usize)>>,
    pub(super) restored_draft: Signal<Option<session_recovery::Draft>>,
    reader: RefCell<Option<Arc<PagedFile>>>,
    page: Signal<Option<Rc<VisiblePage>>>,
    byte_preview: Signal<Option<Rc<BytePreview>>>,
    message: Signal<InspectorMessage>,
    reading: Signal<bool>,
    import_state: Signal<ImportState>,
    import_progress: Signal<Option<Arc<Mutex<ImportProgress>>>>,
    generation: Cell<u64>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
}

impl LargeFile {
    pub(super) fn moved_to(&self, path: PathBuf) {
        self.path.replace(path);
    }

    pub(super) fn has_visible_preview(&self) -> bool {
        self.page.with(Option::is_some) || self.byte_preview.with(Option::is_some)
    }

    pub(super) fn visible_byte_position(&self) -> Option<String> {
        if let Some(preview) = self.byte_preview.get() {
            return Some(byte_range_label(
                preview.start,
                preview.start + preview.shown,
                preview.total,
            ));
        }
        self.page.with(|page| {
            let data = page.as_ref()?;
            Some(byte_range_label(data.start, data.end, self.len))
        })
    }

    pub(super) fn size_label(&self) -> String {
        format!("{:.1} MiB", self.len as f64 / MIB as f64)
    }

    pub(super) fn encoding_label(&self) -> Option<&'static str> {
        self.page
            .with(|page| page.as_ref().map(|page| encoding_name(page.encoding)))
    }

    pub(super) fn new(
        path: PathBuf,
        source: Arc<FileSource>,
        initial_rich: bool,
        restored_view: Option<session_recovery::EditorView>,
        restored_draft: Option<session_recovery::Draft>,
        prefs: PagingSettings,
    ) -> Rc<Self> {
        let len = source.len;
        let automatic = prefs.auto_import(len, restored_draft.is_some());
        Rc::new(Self {
            #[cfg(windows)]
            calibration: if automatic
                && len == LARGE_BYTES
                && restored_view.is_none()
                && restored_draft.is_none()
            {
                nsh_platform_windows::SyntheticFirstPage::claim(&path)
            } else {
                None
            },
            editing: signal_with(None, SignalEquals::Never),
            opening: Arc::default(),
            indexing: signal(false),
            writing: signal(false),
            source,
            choice: Cell::new(None),
            limited_encodings: RefCell::new(Vec::new()),
            pending_seek: signal(None),
            rows: prefs.rows,
            page_cancel: Default::default(),
            path: RefCell::new(path),
            len,
            initial_rich,
            restored_view,
            startup_goto: Cell::new(None),
            restored_draft: signal(restored_draft),
            reader: Default::default(),
            page: signal(None),
            byte_preview: signal(None),
            message: signal(InspectorMessage::info(if automatic {
                crate::i18n::text("large.preparingFirstPage")
            } else {
                ""
            })),
            reading: signal(false),
            import_state: signal(ImportState::Idle),
            import_progress: signal_with(None, SignalEquals::Never),
            generation: Cell::new(0),
            cancel: Default::default(),
        })
    }

    pub(super) fn status(&self) -> String {
        if let Some(s) = self.editing.get() {
            return s.status();
        }
        if self.indexing.get() {
            return crate::i18n::text("paging.building").into();
        }
        if self.restored_draft.get().is_some()
            && matches!(
                self.import_state.get(),
                ImportState::Idle | ImportState::Cancelled
            )
        {
            return crate::i18n::text("large.recoveryDraftPendingReadOnlyOriginal").into();
        }
        match self.import_state.get() {
            ImportState::Loading => {
                crate::i18n::text("large.loadingFullDocumentReadOnlyPreview").into()
            }
            ImportState::Cancelling => {
                crate::i18n::text("large.cancelingFullLoadReadOnlyPreview").into()
            }
            ImportState::Cancelled => {
                crate::i18n::text("large.fullLoadCanceledReadOnlyPreview").into()
            }
            ImportState::LineLimit => {
                crate::i18n::text("large.lineLimitExceededReadOnlyPages").into()
            }
            ImportState::BytePreview => {
                crate::i18n::text("large.cannotDecodeSafelyReadOnlyBytes").into()
            }
            ImportState::Idle => crate::i18n::format("large.size", &[("size", &self.size_label())]),
        }
    }

    pub(super) fn recovery_view(&self) -> session_recovery::EditorView {
        session_recovery::EditorView::for_pending(self.initial_rich, self.restored_view.as_ref())
    }

    pub(super) fn finish_recovery_limit(&self, shell: &Rc<Shell>, doc: &Document, reason: &str) {
        session_recovery::retain_limited_draft(shell, doc, reason);
        let has_banner = session_recovery::archive_location(shell, doc.id).is_some_and(|archive| {
            doc.path
                .with(|path| archive.matches_original(path.as_deref()))
        });
        self.message.set(if has_banner {
            InspectorMessage::default()
        } else {
            InspectorMessage::error(session_recovery::retained_draft_message(
                shell,
                &crate::i18n::format("large.draftReason", &[("reason", &reason)]),
            ))
        });
    }

    fn cancel_import(&self) {
        if let Some(cancel) = self.cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.import_state.set(ImportState::Idle);
        self.import_progress.set(None);
    }

    fn show_byte_preview(&self, preview: BytePreview) {
        self.cancel_import();
        self.cancel_read();
        self.reader.borrow_mut().take();
        self.page.set(None);
        self.byte_preview.set(Some(Rc::new(preview)));
        self.message.set(InspectorMessage::default());
        self.import_state.set(ImportState::BytePreview);
    }

    fn load_byte_preview(self: &Rc<Self>, owner: Owner, start: u64) {
        if self.reading.get() || self.byte_preview.with(Option::is_none) {
            return;
        }
        let source = self.source.clone();
        let start = byte_preview_page_start(start, source.len);
        let generation = self.generation.get();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.page_cancel.borrow_mut() = Some(cancel.clone());
        self.reading.set(true);
        self.message.set(InspectorMessage::info(crate::i18n::text(
            "large.readingBytes",
        )));
        let file = self.clone();
        owner.run(|| {
            spawn(async move {
                let result = blocking(move || {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(std::io::Error::other(crate::i18n::text(
                            "large.readCanceled",
                        )));
                    }
                    source.byte_preview(start)
                })
                .await;
                if generation != file.generation.get() {
                    return;
                }
                file.reading.set(false);
                file.page_cancel.borrow_mut().take();
                match result {
                    Ok(Ok(preview)) => {
                        file.byte_preview.set(Some(Rc::new(preview)));
                        file.message.set(InspectorMessage::default());
                    }
                    Ok(Err(error)) => file.message.set(InspectorMessage::error(error.to_string())),
                    Err(error) => file.message.set(InspectorMessage::error(error.to_string())),
                }
            });
        });
    }

    fn mark_line_limit(self: &Rc<Self>, owner: Owner, encoding: Encoding) {
        if !self.limited_encodings.borrow().contains(&encoding) {
            self.limited_encodings.borrow_mut().push(encoding);
        }
        self.choice.set(Some(encoding));
        self.import_state.set(ImportState::LineLimit);
        if self
            .reader
            .borrow()
            .as_ref()
            .is_some_and(|reader| reader.encoding != encoding)
        {
            // The full decode can identify a legacy codec beyond an ASCII-only first page.
            // Invalidate an in-flight navigation before replacing the sampled reader.
            let at = self
                .page
                .with(|page| page.as_ref().map_or(0, |page| page.start));
            self.cancel_read();
            self.reader.borrow_mut().take();
            self.page.set(None);
            self.load(owner, LinePosition::At(at), None);
        }
    }

    fn cancelled(&self, token: &Arc<AtomicBool>) {
        // Closing the tab, choosing another encoding or retrying can supersede this job.
        if self
            .cancel
            .borrow()
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, token))
        {
            self.cancel_import();
            self.import_state.set(ImportState::Cancelled);
        }
    }

    fn cancel_read(&self) {
        if let Some(cancel) = self.page_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        self.pending_seek.set(None);
        self.reading.set(false);
    }

    /// Readers and views can outlive this call. Their results no longer count
    /// and their files close on a worker, so this never waits for a read.
    pub(super) fn close(&self, releases: &file_release::Releases) {
        // First the generation and the cancel flags, then the files.
        self.cancel_import();
        self.cancel_read();
        let mut sources = vec![self.source.clone()];
        if let Some(session) = self.editing.get_untracked() {
            sources.push(session.file());
        }
        for source in &sources {
            source.revoke();
        }
        let opening = self.opening.clone();
        opening.stop();
        releases.close(&self.path.borrow(), move || {
            for source in &sources {
                source.close();
            }
            opening.close();
        });
        self.editing.set(None);
        self.indexing.set(false);
        self.reader.borrow_mut().take();
        self.page.set(None);
    }

    fn calibrate(self: &Rc<Self>, owner: Owner) {
        let Some((request, pos)) = self.pending_seek.get() else {
            return;
        };
        let Some(reader) = self.reader.borrow().clone() else {
            return;
        };
        if self.reading.get() {
            return;
        }
        let view = self.clone();
        let generation = self.generation.get();
        let encoding = reader.encoding;
        let label = encoding_name(encoding);
        self.reading.set(true);
        owner.run(|| {
            spawn(async move {
                if view.generation.get() != generation {
                    return;
                }
                let mut from = reader.scan_start(pos);
                let mut sampled_at = Instant::now();
                view.message.set(InspectorMessage::info(crate::i18n::format(
                    "large.calibrationFrom",
                    &[("label", &label), ("from", &from)],
                )));
                loop {
                    let scan = reader.clone();
                    let step = blocking(move || scan.calibrate_step(pos, from)).await;
                    if view.generation.get() != generation {
                        return;
                    }
                    match step {
                        Ok(Ok(Calibration::More(at))) => {
                            from = at;
                            if sampled_at.elapsed() >= PROGRESS_INTERVAL {
                                sampled_at = Instant::now();
                                view.message.set(InspectorMessage::info(crate::i18n::format(
                                    "large.calibrationAt",
                                    &[("label", &label), ("at", &at)],
                                )));
                            }
                            // Yield between bounded reads, with a visible and cancellable operation.
                            let _ = next_frame().await;
                            if view.generation.get() != generation {
                                return;
                            }
                        }
                        Ok(Ok(Calibration::Ready(_))) => {
                            view.reading.set(false);
                            view.load(owner, request, None);
                            return;
                        }
                        Ok(Err(e)) => {
                            view.message
                                .set(InspectorMessage::error(crate::i18n::format(
                                    "large.calibrationFailed",
                                    &[("e", &e)],
                                )));
                            break;
                        }
                        Err(e) => {
                            view.message
                                .set(InspectorMessage::error(crate::i18n::format(
                                    "large.calibrationInterrupted",
                                    &[("e", &e)],
                                )));
                            break;
                        }
                    }
                }
                view.reading.set(false);
            })
        });
    }

    fn load(self: &Rc<Self>, owner: Owner, pos: LinePosition, encoding: Option<Encoding>) {
        let from_byte_preview = self.import_state.get() == ImportState::BytePreview;
        if self.indexing.get()
            || self.editing.get().is_some()
            || self.reading.get()
            || (from_byte_preview && encoding.is_none())
        {
            return;
        }
        let current = self.reader.borrow().clone();
        if let Some(selected) = encoding {
            if current
                .as_ref()
                .is_some_and(|reader| reader.first != 0 && reader.encoding != selected)
            {
                self.message.set(InspectorMessage::error(crate::i18n::text(
                    "large.encodingDoesNotMatchThePageUnchanged",
                )));
                return;
            }
            if !from_byte_preview {
                self.cancel_import();
            }
            if self.limited_encodings.borrow().contains(&selected) {
                self.import_state.set(ImportState::LineLimit);
            }
        }
        self.pending_seek.set(None);
        let source = self.source.clone();
        let choice = encoding.or(self.choice.get());
        let generation = self.generation.get();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.page_cancel.borrow_mut() = Some(cancel.clone());
        let rows = self.rows;
        let ordinary_source = self.restored_draft.get_untracked().is_none();
        let first_page = self.page.with(Option::is_none) && pos == LinePosition::First;
        #[cfg(windows)]
        let calibration = self
            .calibration
            .filter(|_| first_page && ordinary_source && current.is_none() && encoding.is_none());
        self.reading.set(true);
        self.message.set(InspectorMessage::info(crate::i18n::text(
            "large.readingRequestedPage",
        )));
        let view = self.clone();
        owner.run(|| {
            spawn(async move {
                let result = blocking(move || {
                    #[cfg(windows)]
                    if let Some(probe) = calibration {
                        probe.before_read(&cancel, |path| source.verify_path(path).is_ok());
                    }
                    let reader = match (current, encoding) {
                        (Some(file), None) => file,
                        _ if ordinary_source => {
                            match PagedFile::for_text_preview(source.clone(), choice)? {
                                Ok(text) => Arc::new(text),
                                Err(preview) => return Ok(ReadPage::Bytes(preview)),
                            }
                        }
                        _ => Arc::new(PagedFile::from_source(source.clone(), choice)?),
                    };
                    let page = reader
                        .read_lines(pos, rows, &cancel)
                        .and_then(|page| {
                            if ordinary_source && is_binary_text(&page.data.text) {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    crate::i18n::text("large.nullCharactersDetectedInThisEncoding"),
                                ).into());
                            }
                            Ok(VisiblePage::from_lines(page, &reader))
                        });
                    let preview = if ordinary_source
                        && !from_byte_preview
                        && first_page
                        && matches!(&page, Err(LineReadError::File(error)) if error.kind() == std::io::ErrorKind::InvalidData)
                    {
                        // The full import may still identify a different valid codec.
                        Some(source.byte_preview(0)?)
                    } else {
                        None
                    };
                    Ok::<_, std::io::Error>(ReadPage::Text(reader, page, preview))
                })
                .await;
                if generation != view.generation.get() {
                    return;
                }
                // A first codec selection may precede the first page and its BOM detection.
                if encoding.is_some()
                    && let Ok(Ok(ReadPage::Text(reader, page, _))) = &result
                    && (!from_byte_preview || page.is_ok())
                {
                    view.choice.set(Some(reader.encoding));
                    if view.limited_encodings.borrow().contains(&reader.encoding) {
                        view.cancel_import();
                        view.import_state.set(ImportState::LineLimit);
                    }
                }
                view.reading.set(false);
                view.page_cancel.borrow_mut().take();
                match result {
                    Ok(Ok(ReadPage::Bytes(_))) if from_byte_preview => {
                        view.message.set(InspectorMessage::error(crate::i18n::text("large.cannotReadFileSafelyWithViewRetained")));
                    }
                    Ok(Ok(ReadPage::Bytes(preview))) => view.show_byte_preview(preview),
                    Ok(Ok(ReadPage::Text(reader, Err(LineReadError::Calibrate(target)), _))) => {
                        view.pending_seek.set(Some((pos, target)));
                        view.message.set(InspectorMessage::info(
                            crate::i18n::text("large.characterBoundaryUncertainCalibrateBeforeNavigating"),
                        ));
                        *view.reader.borrow_mut() = Some(reader);
                    }
                    Ok(Ok(ReadPage::Text(reader, Err(LineReadError::File(error)), preview))) => {
                        let message = if let Some(preview) = preview {
                            view.byte_preview.set(Some(Rc::new(preview)));
                            crate::i18n::format("large.bytePreview", &[("error", &error)])
                        } else {
                            error.to_string()
                        };
                        view.message.set(InspectorMessage::error(message));
                        *view.reader.borrow_mut() = Some(reader);
                    }
                    Ok(Ok(ReadPage::Text(reader, Ok(page), _))) => {
                        *view.reader.borrow_mut() = Some(reader);
                        view.byte_preview.set(None);
                        view.page.set(Some(Rc::new(page)));
                        #[cfg(windows)]
                        if let Some(probe) = calibration {
                            probe.installed();
                        }
                        if from_byte_preview {
                            view.import_state.set(ImportState::Idle);
                        }
                        view.message.set(InspectorMessage::default());
                    }
                    Ok(Err(e)) => view
                        .message
                        .set(InspectorMessage::error(crate::i18n::format("large.readFailed", &[("e", &e)]))),
                    Err(e) => view
                        .message
                        .set(InspectorMessage::error(crate::i18n::format("large.readIncomplete", &[("e", &e)]))),
                }
            })
        });
    }
}

enum ReadPage {
    Text(
        Arc<PagedFile>,
        Result<VisiblePage, LineReadError>,
        Option<BytePreview>,
    ),
    Bytes(BytePreview),
}

fn byte_preview_page_start(offset: u64, len: u64) -> u64 {
    let limit = BYTE_PREVIEW_BYTES as u64;
    offset.min(len.saturating_sub(1)) / limit * limit
}

fn encoding_name(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf8 => "UTF-8",
        Encoding::Utf16Le => "UTF-16 LE",
        Encoding::Utf16Be => "UTF-16 BE",
        Encoding::GbkWebEncodingRs0844 => "GBK",
        _ => "GB18030",
    }
}

struct Import {
    doc: Rc<Document>,
    large: Rc<LargeFile>,
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<ImportProgress>>,
}

/// The file that a finished import belongs to, found on a worker.
struct Bound {
    path: PathBuf,
    // An error if the path no longer leads to the version that was read. No pin
    // if the volume cannot identify its files.
    pin: std::io::Result<Option<file_location::FileLocation>>,
    held: file_release::Held,
}

impl Bound {
    /// Close the file on a worker. Nobody is going to show it.
    fn let_go(self, releases: &file_release::Releases) {
        let Self { pin, held, .. } = self;
        releases.finish(held, move || drop(pin));
    }
}

#[derive(Default)]
pub(super) struct ImportQueue {
    jobs: RefCell<VecDeque<Import>>,
    active: RefCell<Option<Arc<AtomicBool>>>,
}

fn available_page(shell: &Shell) -> Option<Rc<LargeFile>> {
    if shell.settings_active() {
        return None;
    }
    shell.current()?.large.clone().filter(|file| {
        !file.reading.get()
            && !file.editing_pages()
            && !file.indexing.get()
            && file.import_state.get() != ImportState::BytePreview
            && file.page.with(Option::is_none)
    })
}

pub(super) fn current_page_available(shell: &Shell) -> bool {
    available_page(shell).is_some()
}

pub(super) fn show_current_page(shell: &Shell) {
    if let Some(file) = available_page(shell) {
        file.load(shell.owner, LinePosition::First, None);
    }
}

impl Shell {
    pub(super) fn show_byte_preview(
        self: &Rc<Self>,
        path: PathBuf,
        source: Arc<FileSource>,
        pin: Option<file_location::FileLocation>,
        preview: BytePreview,
    ) -> Rc<Document> {
        self.remember(&path);
        let id = self.next.get();
        self.next.set(id + 1);
        let doc = self.owner.run(|| {
            let file = LargeFile::new(
                path.clone(),
                source,
                false,
                None,
                None,
                PagingSettings::for_shell(self),
            );
            file.show_byte_preview(preview);
            self.make_pinned_document(
                id,
                NativeView::reader_placeholder(),
                Some(path),
                Some(file),
                false,
                pin,
            )
        });
        self.show_new(doc.clone());
        doc
    }

    pub(super) fn open_large(
        self: &Rc<Self>,
        path: PathBuf,
        source: Arc<FileSource>,
        limited_encoding: Option<Encoding>,
        restored_view: Option<session_recovery::EditorView>,
        restored_draft: Option<session_recovery::Draft>,
    ) -> Rc<Document> {
        // The path is opened again here, so it can lead to another file by now.
        let pin = file_location::FileLocation::pin_source(&source, &path)
            .ok()
            .flatten();
        let pages = pages::has_record(&path);
        self.show_large(
            path,
            source,
            pin,
            pages,
            limited_encoding,
            restored_view,
            restored_draft,
        )
    }

    /// `pin` and `pages` were read together with `source`, so the UI thread
    /// needs nothing more from the disk.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_large(
        self: &Rc<Self>,
        path: PathBuf,
        source: Arc<FileSource>,
        pin: Option<file_location::FileLocation>,
        pages: bool,
        limited_encoding: Option<Encoding>,
        restored_view: Option<session_recovery::EditorView>,
        restored_draft: Option<session_recovery::Draft>,
    ) -> Rc<Document> {
        let size = source.len;
        let prefs = PagingSettings::for_shell(self);
        let recover_pages = restored_draft.is_none() && pages;
        let automatic = !recover_pages && prefs.auto_import(size, restored_draft.is_some());
        self.remember(&path);
        let id = self.next.get();
        self.next.set(id + 1);
        let restored_archive = restored_view.is_some()
            && restored_draft.is_none()
            && session_recovery::restoring_archived_original(self, id, &path);
        let initial_rich = self.initial_markdown_rich(
            Some(&path),
            size,
            restored_view.as_ref().map(|view| view.rich),
        );
        let (doc, large) = self.owner.run(|| {
            let large = LargeFile::new(
                path.clone(),
                source,
                initial_rich,
                restored_view,
                restored_draft,
                prefs,
            );
            if let Some(encoding) = limited_encoding {
                large.mark_line_limit(self.owner, encoding);
            }
            let doc = self.make_pinned_document(
                id,
                NativeView::reader_placeholder(),
                Some(path),
                Some(large.clone()),
                false,
                pin,
            );
            (doc, large)
        });
        self.show_new(doc.clone());
        if recover_pages {
            large
                .message
                .set(InspectorMessage::info(crate::i18n::text("paging.reopen")));
        } else if automatic || restored_archive || limited_encoding.is_some() {
            large.load(self.owner, LinePosition::First, None);
        }
        if automatic && !restored_archive {
            self.queue_import(doc.clone(), large);
        }
        doc
    }

    fn queue_import(self: &Rc<Self>, doc: Rc<Document>, large: Rc<LargeFile>) {
        if large.indexing.get() || large.editing.get().is_some() {
            return;
        }
        if large.len > MAX_EDIT_BYTES {
            large
                .message
                .set(InspectorMessage::error(byte_limit_message()));
            return;
        }
        if matches!(
            large.import_state.get(),
            ImportState::Loading
                | ImportState::Cancelling
                | ImportState::LineLimit
                | ImportState::BytePreview
        ) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(ImportProgress::PreparingPreview));
        *large.cancel.borrow_mut() = Some(cancel.clone());
        large.import_progress.set(Some(progress.clone()));
        large.import_state.set(ImportState::Loading);
        if large.page.with(Option::is_none) && !large.reading.get() {
            large.load(self.owner, LinePosition::First, None);
        }
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                while large.reading.get() && !cancel.load(Ordering::Relaxed) {
                    let _ = next_frame().await;
                }
                if !cancel.load(Ordering::Relaxed)
                    && large.page.with(Option::is_some)
                    && shell
                        .current()
                        .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                {
                    wait_for_editor_frame(doc.body).await;
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                *progress.lock().unwrap() = ImportProgress::Queued;
                shell.imports.jobs.borrow_mut().push_back(Import {
                    doc,
                    large,
                    cancel,
                    progress,
                });
                shell.next_import();
            })
        });
    }

    /// Start the import of a tab right away. Without a window no frame shows its
    /// preview, which the regular path waits for.
    #[cfg(test)]
    pub(super) fn import_without_a_frame(self: &Rc<Self>, doc: &Rc<Document>) {
        let large = doc.large.clone().unwrap();
        large.cancel_import();
        let cancel = Arc::new(AtomicBool::new(false));
        *large.cancel.borrow_mut() = Some(cancel.clone());
        large.import_state.set(ImportState::Loading);
        self.imports.jobs.borrow_mut().push_back(Import {
            doc: doc.clone(),
            large,
            cancel,
            progress: Arc::new(Mutex::new(ImportProgress::Queued)),
        });
        self.next_import();
    }

    fn cancel_full_import(&self, file: &LargeFile) {
        let Some(token) = file.cancel.borrow().clone() else {
            return;
        };
        token.store(true, Ordering::Relaxed);
        if self
            .imports
            .active
            .borrow()
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &token))
        {
            file.import_state.set(ImportState::Cancelling);
            file.import_progress.set(None);
        } else {
            // Neither a preview still preparing nor a queued import owns a full model.
            self.imports
                .jobs
                .borrow_mut()
                .retain(|job| !Arc::ptr_eq(&token, &job.cancel));
            file.cancelled(&token);
        }
    }

    /// Check on a worker that the imported file is still at its path, and pin
    /// it with the same handle. The tab may learn of a rename meanwhile, and a
    /// folder on the way may be moving: then the answer is asked for again.
    /// None once the import is not wanted any more.
    async fn bind_import(&self, job: &Import) -> Option<Bound> {
        #[cfg(test)]
        let probe = self
            .disk_probe
            .take()
            .map(|probe| Arc::new(Mutex::new(probe)));
        loop {
            if job.cancel.load(Ordering::Relaxed)
                || !self
                    .docs
                    .with(|docs| docs.iter().any(|doc| Rc::ptr_eq(&job.doc, doc)))
            {
                return None;
            }
            let path = job.large.path.borrow().clone();
            let Some(held) = self.releases.check(&path) else {
                nsh_core::element::timer(Duration::from_millis(50)).await;
                continue;
            };
            let (source, target) = (job.large.source.clone(), path.clone());
            #[cfg(test)]
            let probe = probe.clone();
            let work = blocking(move || {
                let pin = file_location::FileLocation::pin_source(&source, &target);
                #[cfg(test)]
                if let Some(probe) = probe {
                    probe.lock().unwrap()(reopen_tab::Stage::After);
                }
                (pin, held)
            });
            let (pin, held) = work.await.ok()?;
            let bound = Bound { path, pin, held };
            if bound.path == *job.large.path.borrow() {
                return Some(bound);
            }
            bound.let_go(&self.releases);
        }
    }

    fn next_import(self: &Rc<Self>) {
        if self.imports.active.borrow().is_some() {
            return;
        }
        let job = loop {
            let Some(job) = self.imports.jobs.borrow_mut().pop_front() else {
                return;
            };
            if !job.cancel.load(Ordering::Relaxed) {
                break job;
            }
        };
        *self.imports.active.borrow_mut() = Some(job.cancel.clone());
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let path = job.large.path.borrow().clone();
                let cancel = job.cancel.clone();
                let source = job.large.source.clone();
                let encoding = job.large.choice.get();
                let draft = job.large.restored_draft.get_untracked();
                let progress = job.progress.clone();
                let result = blocking(move || {
                    let report = |stage| *progress.lock().unwrap() = stage;
                    let prepared = if let Some(draft) = draft {
                        report(ImportProgress::RestoringDraft);
                        draft.prepare(&source, &path, MAX_EDIT_BYTES, &cancel)
                    } else {
                        report(ImportProgress::VerifyingSource);
                        source.verify_path(&path).map_err(|e| e.to_string())?;
                        PreparedFile::from_source_with_progress(
                            &source,
                            MAX_EDIT_BYTES,
                            &cancel,
                            encoding,
                            |stage| report(ImportProgress::PreparingSource(stage)),
                        )
                        .map(|prepared| (prepared, true))
                    }?;
                    report(ImportProgress::Attaching);
                    Ok(prepared)
                })
                .await
                .map_err(|e| PrepareError::Other(e.to_string()))
                .and_then(|r| r);
                let mut bound = if matches!(&result, Ok((_, true))) {
                    shell.bind_import(&job).await
                } else {
                    None
                };
                if job.cancel.load(Ordering::Relaxed) {
                    // A complete model may already be in transit. Release it away from the UI
                    // before acknowledging cancellation or starting another full import.
                    let _ = blocking(move || drop(result)).await;
                    job.large.cancelled(&job.cancel);
                } else if shell
                    .docs
                    .with(|docs| docs.iter().any(|d| Rc::ptr_eq(&job.doc, d)))
                {
                    job.large.cancel_import();
                    // Only what the worker found counts. Asking the path again
                    // here could wait for the device, and get another file.
                    let found = bound.take().map(|Bound { path, pin, held }| {
                        let file = pin.map(|pin| (path, pin));
                        (file, held)
                    });
                    let (file, _held) = found.unzip();
                    match result
                        .and_then(|(mut data, named)| match file {
                            Some(Ok(file)) => Ok((data, Some(file))),
                            Some(Err(error))
                                if job.large.restored_draft.get_untracked().is_none() =>
                            {
                                Err(PrepareError::Other(error.to_string()))
                            }
                            None if named => Err(PrepareError::Other(
                                crate::i18n::text("files.changed").to_owned(),
                            )),
                            _ => {
                                data.detach_baseline();
                                Ok((data, None))
                            }
                        })
                        .and_then(|(data, file)| {
                            shell
                                .owner
                                .run(|| data.attach())
                                .map(|source| (source, file))
                                .map_err(PrepareError::Other)
                        }) {
                        Ok((source, file)) => {
                            let named = file.is_some();
                            let (path, pin) = file.unzip();
                            let startup_goto = job.large.startup_goto.take();
                            let start_rich =
                                named && job.large.initial_rich && startup_goto.is_none();
                            let restored = job.large.restored_view.as_ref();
                            if let Some(view) = restored {
                                view.restore_source(&source);
                            }
                            let doc = shell.make_pinned_document(
                                job.doc.id,
                                source,
                                path,
                                None,
                                false,
                                pin.flatten(),
                            );
                            doc.import_complete.set(named);
                            if let Some(view) = restored {
                                view.restore_in_mode(&doc, start_rich);
                            }
                            if job.large.restored_draft.get_untracked().is_some() {
                                doc.auto_save.protect_revision(doc.source.dirty_revision());
                            }
                            job.large.close(&shell.releases);
                            shell.docs.update(|docs| {
                                if let Some(slot) =
                                    docs.iter_mut().find(|d| Rc::ptr_eq(d, &job.doc))
                                {
                                    *slot = doc.clone();
                                    #[cfg(windows)]
                                    if named && let Some(probe) = job.large.calibration {
                                        probe.imported();
                                    }
                                }
                            });
                            session_recovery::restore_waiting_split(&shell, &doc);
                            if let Some((line, column)) = startup_goto
                                && let Err(error) =
                                    shell.position_launched_document(doc.clone(), line, column)
                                && shell
                                    .current()
                                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                            {
                                shell.notice.set(error);
                            }
                            if start_rich {
                                shell.request_mode_with_position(
                                    doc.clone(),
                                    true,
                                    restored.is_some_and(|view| view.rich && view.has_scroll()),
                                );
                            }
                            if !named
                                && shell
                                    .current()
                                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                            {
                                shell.notice.set(
                                    crate::i18n::text(
                                        "large.originalFileUnavailableDraftRestoredAsUntitled",
                                    )
                                    .into(),
                                );
                            }
                        }
                        Err(PrepareError::LineLimit(encoding)) => {
                            job.large.mark_line_limit(shell.owner, encoding)
                        }
                        Err(PrepareError::BytePreview(preview)) => {
                            job.large.show_byte_preview(preview)
                        }
                        Err(PrepareError::RecoveryLimit(reason)) => {
                            // A confirmation already showing for this draft must settle
                            // before it stops belonging to the visible reader.
                            while shell.modal.get() {
                                let _ = next_frame().await;
                            }
                            if shell
                                .docs
                                .with(|docs| docs.iter().any(|doc| Rc::ptr_eq(doc, &job.doc)))
                            {
                                job.large.finish_recovery_limit(&shell, &job.doc, &reason);
                            }
                        }
                        Err(error) => {
                            let message = if job.large.restored_draft.get_untracked().is_some() {
                                session_recovery::retained_draft_message(
                                    &shell,
                                    &crate::i18n::format("large.draftError", &[("error", &error)]),
                                )
                            } else {
                                crate::i18n::format("large.loadFailed", &[("error", &error)])
                            };
                            job.large.message.set(InspectorMessage::error(message));
                        }
                    }
                }
                if let Some(bound) = bound {
                    bound.let_go(&shell.releases);
                }
                shell.imports.active.borrow_mut().take();
                shell.next_import();
            })
        });
    }
}

fn byte_range_label(start: u64, end: u64, total: u64) -> String {
    crate::i18n::format(
        "large.range",
        &[("start", &start), ("end", &end), ("total", &total)],
    )
}

fn grouped_bytes(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + (digits.len() - 1) / 3);
    for (index, digit) in digits.bytes().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(char::from(digit));
    }
    grouped
}

fn page_position(page: &VisiblePage) -> String {
    if page.limited {
        return crate::i18n::format("large.segment", &[("rows", &page.rows)]);
    }
    let caption = if page.start == page.first {
        crate::i18n::text("large.firstPage")
    } else if !page.has_next {
        crate::i18n::text("large.lastPage")
    } else {
        crate::i18n::text("large.currentPage")
    };
    crate::i18n::format("large.rows", &[("caption", &caption), ("rows", &page.rows)])
}

fn byte_limit_message() -> String {
    crate::i18n::format("large.byteLimit", &[("limit", &(MAX_EDIT_BYTES / MIB))])
}

fn action(label: &'static str, click: impl Fn() + 'static) -> nsh_base::ButtonElement {
    action_caption(label, label, click)
}

fn action_caption(
    label: &'static str,
    caption: &'static str,
    click: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(23.0))
        .min_w(px(23.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .border(border_width)
        .border_color(|| color("chrome-edge"))
        .bg(|| color("paper"))
        .text_color(|| color("ink-1"))
        .text_size(px(font_size("meta")))
        .app_class(CONTROL_STATES)
        .accessibility_label(label)
        .child(
            matches!(caption, "‹" | "›" | "×")
                .then(|| hints::bubble(hints::Group::Paging, "", label, "")),
        )
        .child(text(caption))
        .on_press(move |_: &()| click())
}

#[derive(Clone, Copy)]
enum ArchiveAction {
    Copy,
    OpenDirectory,
}

fn act_on_archive(
    shell: &Shell,
    preview: u64,
    original: Option<&Path>,
    action: ArchiveAction,
    missing: Signal<bool>,
    feedback: Signal<Option<InspectorMessage>>,
) {
    let Some(location) = session_recovery::archive_location(shell, preview).filter(|archive| {
        archive.state == ArchiveState::Written && archive.matches_original(original)
    }) else {
        feedback.set(Some(InspectorMessage::error(crate::i18n::text(
            "large.recoveryLocationUnavailable",
        ))));
        return;
    };
    shell.owner.run(|| {
        spawn(async move {
            let path = match blocking(move || location.record_file().map(Path::to_owned)).await {
                Ok(Ok(path)) => path,
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.try_set(true);
                    feedback.try_set(Some(InspectorMessage::error(crate::i18n::text(
                        "large.recoveryFileNotFound",
                    ))));
                    return;
                }
                Ok(Err(error)) => {
                    feedback.try_set(Some(InspectorMessage::error(crate::i18n::format(
                        "large.recordMissing",
                        &[("error", &error)],
                    ))));
                    return;
                }
                Err(error) => {
                    feedback.try_set(Some(InspectorMessage::error(crate::i18n::format(
                        "large.recordVerify",
                        &[("error", &error)],
                    ))));
                    return;
                }
            };
            let outcome = match action {
                ArchiveAction::Copy => {
                    match nsh_core::element::set_clipboard(display_path(&path)).await {
                        nsh_core::element::ClipboardWrite::Written => {
                            InspectorMessage::info(crate::i18n::text("large.recoveryPathCopied"))
                        }
                        _ => InspectorMessage::error(crate::i18n::text(
                            "large.clipboardDidNotConfirmTheCopy",
                        )),
                    }
                }
                ArchiveAction::OpenDirectory => {
                    let Some(parent) = path.parent() else {
                        feedback.try_set(Some(InspectorMessage::error(crate::i18n::text(
                            "large.cannotOpenRecoveryFolderNoParentFolder",
                        ))));
                        return;
                    };
                    match nsh_core::element::open_path(parent.to_owned()).await {
                        Ok(()) => {
                            InspectorMessage::info(crate::i18n::text("large.recoveryFolderOpened"))
                        }
                        Err(error) => InspectorMessage::error(crate::i18n::format(
                            "large.recordFolder",
                            &[("error", &error)],
                        )),
                    }
                }
            };
            missing.try_set(false);
            feedback.try_set(Some(outcome));
        });
    });
}

fn archive_banner(
    shell: Rc<Shell>,
    preview: u64,
    original: Signal<Option<PathBuf>>,
) -> impl IntoElement {
    let full_paths = signal(false);
    let missing = signal(false);
    let feedback = signal(None::<InspectorMessage>);
    let side_by_side = signal(false);
    dynamic(move || {
        let archive = session_recovery::archive_location(&shell, preview)
            .filter(|archive| original.with(|path| archive.matches_original(path.as_deref())))?;
        let written = archive.state == ArchiveState::Written;
        let copy = shell.clone();
        let location = shell.clone();
        let status = match &archive.state {
            ArchiveState::Writing => crate::i18n::text("large.writingRecoveryRecord").into(),
            ArchiveState::Unavailable => {
                crate::i18n::text("large.recoveryLocationUnavailable").into()
            }
            ArchiveState::Written => {
                crate::i18n::text("large.draftSavedInRecoveryOriginalReadOnly").into()
            }
            ArchiveState::Failed(error) => {
                crate::i18n::format("large.recordWrite", &[("error", &error)])
            }
        };
        let failed = matches!(archive.state, ArchiveState::Failed(_));
        let wide_paths = archive.clone();
        let narrow_paths = archive.clone();
        let actions = when(written, move || {
            let copy = copy.clone();
            let location = location.clone();
            view()
                .flex_row()
                .flex_shrink_0()
                .flex_wrap()
                .gap(px(6.0))
                .child(
                    action_caption(
                        crate::i18n::text("large.copyRecoveryPath"),
                        crate::i18n::text("large.copyRecoveryPathLabel"),
                        move || {
                            let original = original.get_untracked();
                            act_on_archive(
                                &copy,
                                preview,
                                original.as_deref(),
                                ArchiveAction::Copy,
                                missing,
                                feedback,
                            );
                        },
                    )
                    .h(px(27.0)),
                )
                .child(
                    action(crate::i18n::text("large.openFolder"), move || {
                        let original = original.get_untracked();
                        act_on_archive(
                            &location,
                            preview,
                            original.as_deref(),
                            ArchiveAction::OpenDirectory,
                            missing,
                            feedback,
                        );
                    })
                    .h(px(27.0)),
                )
        });
        Some(
            view()
                .min_w(px(0.0))
                .w_full()
                .on_layout(move |bounds: &Bounds<Points>| {
                    let wide = bounds.size.width.0 >= 640.0;
                    if side_by_side.get_untracked() != wide {
                        side_by_side.set(wide);
                    }
                })
                .gap(px(7.0))
                .px(px(11.0))
                .py(px(7.0))
                .rounded(px(11.0))
                .border(border_width)
                .border_color(|| color("apricot-border"))
                .bg(|| color("apricot-soft"))
                .role(AccessibilityRole::Group)
                .label(crate::i18n::text("large.draftArchive"))
                .style_when(
                    move || side_by_side.get(),
                    |style| style.flex_row().items_center().justify_between(),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            text(archive.reason.clone())
                                .min_w(px(0.0))
                                .text_size(px(font_size("meta")))
                                .font_weight(FontWeight::BOLD)
                                .text_color(|| color("warning-fg")),
                        )
                        .child(
                            view()
                                .min_w(px(0.0))
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    text(move || {
                                        if missing.get() {
                                            crate::i18n::text("large.recoveryFileNotFound")
                                                .to_owned()
                                        } else {
                                            status.clone()
                                        }
                                    })
                                    .min_w(px(0.0))
                                    .max_w(relative(1.0))
                                    .text_size(px(font_size("meta")))
                                    .text_color(move || {
                                        color(if failed || missing.get() {
                                            "error-fg"
                                        } else {
                                            "muted-readable"
                                        })
                                    }),
                                )
                                .child(when(side_by_side, move || {
                                    archive_paths(&wide_paths, written, full_paths)
                                })),
                        )
                        .child(when(
                            move || !missing.get() && feedback.with(Option::is_some),
                            move || {
                                text(move || {
                                    feedback.with(|result| {
                                        result
                                            .as_ref()
                                            .map(|result| result.text.clone())
                                            .unwrap_or_default()
                                    })
                                })
                                .text_size(px(font_size("meta")))
                                .text_color(move || {
                                    color(
                                        if feedback.with(|result| {
                                            result.as_ref().is_some_and(|r| r.is_error)
                                        }) {
                                            "error-fg"
                                        } else {
                                            "success-fg"
                                        },
                                    )
                                })
                            },
                        )),
                )
                .child(actions)
                .child(when(
                    move || !side_by_side.get(),
                    move || archive_paths(&narrow_paths, written, full_paths),
                )),
        )
    })
}

fn archive_paths(
    archive: &ArchiveLocation,
    written: bool,
    full: Signal<bool>,
) -> impl IntoElement + use<> {
    let original = archive
        .original
        .as_deref()
        .map(display_path)
        .unwrap_or_else(|| crate::i18n::text("large.noOriginalPath").into());
    let record = if written {
        display_path(&archive.record)
    } else {
        crate::i18n::text("large.recoveryLocationUnavailable").into()
    };
    let record_tail = if written {
        // Keep the recognizable recovery-directory suffix while retaining the full path in UIA.
        let mut suffix: Vec<_> = archive
            .record
            .components()
            .rev()
            .filter_map(|component| match component {
                std::path::Component::Normal(name) => Some(name.to_string_lossy()),
                _ => None,
            })
            .take(4)
            .collect();
        suffix.reverse();
        format!("…\\{}", suffix.join("\\"))
    } else {
        record.clone()
    };
    let record_label = crate::i18n::format("large.record", &[("record", &record)]);
    let original_label = crate::i18n::format("large.original", &[("original", &original)]);
    view()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(4.0))
                .child(
                    text(record_tail)
                        .label(record_label.clone())
                        .min_w(px(0.0))
                        .max_w(relative(1.0))
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .border(border_width)
                        .border_color(|| color("chrome-edge"))
                        .bg(|| color("paper"))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Middle)
                        .text_size(px(font_size("meta")))
                        .text_color(|| color("muted-readable")),
                )
                .child(
                    center_action(nsh_base::button())
                        .h(px(23.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .text_size(px(font_size("meta")))
                        .text_color(|| color("ink-1"))
                        .app_class(CONTROL_STATES)
                        .on_press(move |_: &()| full.update(|full| *full = !*full))
                        .child(text(move || {
                            if full.get() {
                                crate::i18n::text("large.hidePaths")
                            } else {
                                crate::i18n::text("large.showFullPaths")
                            }
                        })),
                ),
        )
        .child(when(
            move || full.get(),
            move || {
                view().min_w(px(0.0)).gap(px(4.0)).children(
                    [original_label.clone(), record_label.clone()]
                        .into_iter()
                        .map(|line| {
                            text(line)
                                .min_w(px(0.0))
                                .max_w(relative(1.0))
                                .text_size(px(font_size("meta")))
                                .text_color(|| color("muted-readable"))
                        }),
                )
            },
        ))
}

fn track_import_progress(
    source: Signal<Option<Arc<Mutex<ImportProgress>>>>,
) -> Signal<ImportProgress> {
    let progress = signal(ImportProgress::PreparingPreview);
    effect(move || {
        if source.with(Option::is_some) {
            let sample = move || {
                let Some(stage) = source
                    .with_untracked(|source| source.as_ref()?.try_lock().ok().map(|stage| *stage))
                else {
                    return;
                };
                if progress.get_untracked() != stage {
                    progress.set(stage);
                }
            };
            sample();
            let timer = set_interval(PROGRESS_INTERVAL, sample);
            cleanup(move || timer.cancel());
        }
    });
    progress
}

fn import_progress_track(progress: Signal<ImportProgress>, total: u64) -> impl IntoElement {
    let step = signal(0u8);
    effect(move || {
        if progress.get().read_amount(total).is_none() && !reduce_motion() {
            let timer = set_interval(Duration::from_millis(80), move || {
                step.update(|step| *step = (*step + 1) % 24);
            });
            cleanup(move || timer.cancel());
        }
    });
    nsh_base::progress()
        .w_full()
        .accessibility_label(move || {
            let stage = progress.get();
            let label = stage.read_amount(total).map_or_else(
                || crate::i18n::format("large.stage", &[("stage", &stage.label(total))]),
                |read| {
                    crate::i18n::format("large.readBytes", &[("read", &read), ("total", &total)])
                },
            );
            Some(SharedString::from(label))
        })
        .value(move || progress.get().read_percent(total).unwrap_or(0) as f32)
        .indeterminate(move || progress.get().read_percent(total).is_none())
        .track_style(|s| {
            s.h(px(4.0))
                .rounded_full()
                .overflow_hidden()
                .bg(|| color("seam-strong"))
        })
        .indicator_style(move |s| {
            let s = crate::origami::ribbon(s.h_full().rounded_full());
            if progress.get().read_amount(total).is_some() {
                return s;
            }
            let position = if reduce_motion() {
                0.5
            } else {
                let step = step.get();
                f32::from(step.min(24 - step)) / 12.0
            };
            s.w(relative(0.30)).ml(relative(position * 0.70))
        })
}

pub(super) fn viewer(shell: Rc<Shell>, doc: Rc<Document>, file: Rc<LargeFile>) -> impl IntoElement {
    let state = file.import_state;
    let terminal = computed(move || state.get() == ImportState::BytePreview);
    dynamic(move || {
        Some(if let Some(session) = file.editing.get() {
            page_editor::render(shell.clone(), doc.clone(), file.clone(), session).into_element()
        } else if terminal.get() {
            byte_preview_view(
                file.clone(),
                shell.owner,
                doc.body,
                doc.reference,
                shell.second_active,
                true,
            )
            .into_element()
        } else {
            paged_viewer(shell.clone(), doc.clone(), file.clone()).into_element()
        })
    })
}

fn byte_preview_view(
    file: Rc<LargeFile>,
    owner: Owner,
    body: ElementRef,
    reference: ComponentRef<Editor>,
    second_active: Signal<bool>,
    show_encodings: bool,
) -> impl IntoElement {
    let bytes = file.byte_preview;
    let reading = file.reading;
    let message = file.message;
    let offset = signal(String::new());
    let go = {
        let file = file.clone();
        move || match offset.with(|value| value.trim().parse::<u64>()) {
            Ok(at) if at < file.len => file.load_byte_preview(owner, at),
            _ => message.set(InspectorMessage::error(crate::i18n::text(
                "large.enterADecimalByteOffsetTheFile",
            ))),
        }
    };
    let submit = go.clone();
    let jump_input = form_input()
        .label(crate::i18n::text("large.readOnlyByteOffset"))
        .w(px(125.0))
        .placeholder(crate::i18n::text("large.byteOffset"))
        .value(move || offset.get())
        .on_change(move |value: &str| offset.set(value.into()))
        .on_submit(move |_: &str| submit());
    let navigate = |caption, forward, at: fn(&BytePreview) -> u64| {
        let file = file.clone();
        action(caption, move || {
            if let Some(target) = bytes.with(|bytes| bytes.as_deref().map(at)) {
                file.load_byte_preview(owner, target);
            }
        })
        .disabled(move || {
            reading.get()
                || bytes.with(|bytes| {
                    bytes.as_deref().is_none_or(|page| {
                        if forward {
                            page.start + page.shown >= page.total
                        } else {
                            page.start == 0
                        }
                    })
                })
        })
    };
    let codec = |caption, encoding| {
        let file = file.clone();
        action(caption, move || {
            file.load(owner, LinePosition::First, Some(encoding))
        })
        .disabled(move || reading.get())
    };
    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(px(metric("paperRadius")))
        .bg(|| color("paper"))
        .overflow_hidden()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .p(px(10.0))
                .child(
                    text(crate::i18n::text("large.cannotDecodeSafelyReadOnlyBytes"))
                        .label(crate::i18n::text("large.cannotDecodeSafelyReadOnlyBytes")),
                )
                .child(text(move || {
                    bytes.with(|bytes| {
                        bytes.as_deref().map_or_else(String::new, |page| {
                            crate::i18n::format(
                                "large.range",
                                &[
                                    ("start", &page.start),
                                    ("end", &(page.start + page.shown)),
                                    ("total", &page.total),
                                ],
                            )
                        })
                    })
                })),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .px(px(10.0))
                .child(navigate(crate::i18n::text("large.firstPage"), false, |_| 0))
                .child(navigate(
                    crate::i18n::text("large.previousPage"),
                    false,
                    |page| page.start.saturating_sub(BYTE_PREVIEW_BYTES as u64),
                ))
                .child(navigate(
                    crate::i18n::text("large.nextPage"),
                    true,
                    |page| page.start + page.shown,
                ))
                .child(navigate(
                    crate::i18n::text("large.lastPage"),
                    true,
                    |page| page.total.saturating_sub(1),
                ))
                .child(jump_input)
                .child(action(crate::i18n::text("large.go"), go).disabled(move || reading.get())),
        )
        .child(show_encodings.then(|| {
            view()
                .role(AccessibilityRole::Group)
                .label(crate::i18n::text("large.readOriginalWithEncoding"))
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .p(px(10.0))
                .child(codec("GB18030", Encoding::Gb18030WebEncodingRs0844))
                .child(codec("UTF-8", Encoding::Utf8))
                .child(codec("UTF-16 LE", Encoding::Utf16Le))
                .child(codec("UTF-16 BE", Encoding::Utf16Be))
                .child(text(move || message.get().text))
        }))
        .child(dynamic(move || {
            bytes.get().map(|preview| {
                nsh_base::editor::editor()
                    .element_ref(&body)
                    .component_ref(&reference)
                    .default_value(Some(preview.text.clone().into()))
                    .read_only(true)
                    .accessibility_label(crate::i18n::text(
                        "large.readOnlyHexAndPrintableCharacters",
                    ))
                    .soft_wrap(false)
                    .on_focus(move |_: &()| second_active.set(false))
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .into_element()
            })
        }))
}

fn paged_viewer(shell: Rc<Shell>, doc: Rc<Document>, file: Rc<LargeFile>) -> impl IntoElement {
    let stops = computed({
        let shell = shell.clone();
        move || Some(shell.tab_display_width())
    });
    let owner = shell.owner;
    let id = doc.id;
    let reference = doc.reference;
    let body = doc.body;
    let focus = shell.second_active;
    let input = signal(String::new());
    let page = file.page;
    let raw = file.byte_preview;
    let has_raw = computed(move || raw.with(Option::is_some));
    let message = file.message;
    let import_state = file.import_state;
    let progress = track_import_progress(file.import_progress);
    let bytes = file.len;
    let size = file.size_label();
    let name = doc.name();
    let original = doc.path;
    let inspector_label = crate::i18n::format("large.inspector", &[("name", &name)]);
    let open = file.clone();
    let edit = file.clone();
    let start = shell.clone();
    let import = file.clone();
    let cancel = file.clone();
    let cancel_shell = shell.clone();
    let close = shell.clone();
    let archive = shell.clone();
    let description = local_glass_description("muted-readable");

    let page_details = when(
        move || page.with(Option::is_some),
        move || {
            let range = move || page.with(|page| page.as_ref().map(|p| (p.start, p.end)));
            view()
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(5.0))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .border(border_width)
                .border_color(|| color("chrome-edge"))
                .bg(|| color("paper-subtle"))
                .child(
                    text(move || {
                        page.with(|page| page.as_ref().map_or("", |p| encoding_name(p.encoding)))
                    })
                    .label(move || {
                        page.with(|page| {
                            page.as_ref().map_or_else(String::new, |p| {
                                crate::i18n::format(
                                    "large.currentEncoding",
                                    &[("encoding", &encoding_name(p.encoding))],
                                )
                            })
                        })
                    })
                    .text_size(px(font_size("meta")))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(|| color("ink-1")),
                )
                .child(
                    text(move || {
                        range().map_or_else(String::new, |(start, end)| {
                            crate::i18n::format(
                                "large.range",
                                &[
                                    ("start", &grouped_bytes(start)),
                                    ("end", &grouped_bytes(end)),
                                    ("total", &grouped_bytes(bytes)),
                                ],
                            )
                        })
                    })
                    .label(move || {
                        range().map_or_else(String::new, |(start, end)| {
                            crate::i18n::format(
                                "large.rangeLabel",
                                &[("start", &start), ("end", &end), ("bytes", &bytes)],
                            )
                        })
                    })
                    .min_w(px(0.0))
                    .max_w(relative(1.0))
                    .tabular_nums()
                    .text_size(px(font_size("meta")))
                    .text_color(description),
                )
        },
    );

    let heading = view()
        .flex_row()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .max_w(relative(1.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(name)
                        .min_w(px(0.0))
                        .max_w(relative(1.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .font_weight(FontWeight::BOLD)
                        .text_color(|| color("ink-1")),
                )
                .child(
                    text(size)
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .border(border_width)
                        .border_color(|| color("celadon-border"))
                        .bg(|| color("celadon-soft"))
                        .tabular_nums()
                        .text_size(px(font_size("meta")))
                        .font_weight(FontWeight::BOLD)
                        .text_color(|| color("success-fg")),
                )
                .child(page_details)
                .child(when(
                    move || {
                        matches!(
                            import_state.get(),
                            ImportState::Cancelling | ImportState::Cancelled
                        )
                    },
                    move || {
                        text(move || {
                            if import_state.get() == ImportState::Cancelling {
                                crate::i18n::text("large.cancelingFullLoad")
                            } else {
                                crate::i18n::text("large.fullLoadCanceled")
                            }
                        })
                        .text_size(px(font_size("meta")))
                        .text_color(description)
                    },
                )),
        )
        .child(
            view()
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(when(
                    move || page.with(Option::is_some),
                    || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .border(border_width)
                            .border_color(|| color("chrome-edge"))
                            .bg(|| color("paper-subtle"))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(font_size("meta")))
                            .text_color(|| color("ink-1"))
                            .child(crate::origami_icons::glyph("lock-readonly", 14.0))
                            .child(text(crate::i18n::text("search.readOnlyPages")))
                    },
                ))
                .child(when(
                    move || import_state.get() == ImportState::Loading,
                    move || {
                        text(move || progress.get().label(bytes))
                            .min_w(px(0.0))
                            .max_w(relative(1.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(|| color("paper-subtle"))
                            .tabular_nums()
                            .text_size(px(font_size("meta")))
                            .text_color(description)
                    },
                ))
                .child(page_editor::entry(edit, owner))
                .child(when(
                    move || page.with(Option::is_none),
                    move || {
                        let open = open.clone();
                        action(crate::i18n::text("large.viewReadOnlyPages"), move || {
                            open.load(owner, LinePosition::First, None);
                        })
                        .h(px(26.0))
                    },
                ))
                .child(when(
                    move || {
                        bytes <= MAX_EDIT_BYTES
                            && matches!(
                                import_state.get(),
                                ImportState::Idle | ImportState::Cancelled
                            )
                    },
                    move || {
                        let start = start.clone();
                        let doc = doc.clone();
                        let import = import.clone();
                        action(crate::i18n::text("large.tryFullEditing"), move || {
                            start.queue_import(doc.clone(), import.clone());
                        })
                        .h(px(26.0))
                    },
                ))
                .child(when(
                    move || {
                        matches!(
                            import_state.get(),
                            ImportState::Loading | ImportState::Cancelling
                        )
                    },
                    move || {
                        let cancel = cancel.clone();
                        let shell = cancel_shell.clone();
                        action(crate::i18n::text("large.cancelFullLoad"), move || {
                            shell.cancel_full_import(&cancel)
                        })
                        .h(px(26.0))
                        .disabled(move || import_state.get() == ImportState::Cancelling)
                        .border_color(|| color("error-fg"))
                        .text_color(|| color("error-fg"))
                    },
                ))
                .child(
                    action_caption(crate::i18n::text("large.closeFile"), "×", move || {
                        close.close_tab(id)
                    })
                    .h(px(26.0)),
                ),
        );

    let navigator = file.clone();
    let navigate = move |label, toward_end, get: fn(&VisiblePage) -> LinePosition| {
        let file = navigator.clone();
        action(label, move || {
            if let Some(page) = file.page.get() {
                file.load(owner, get(&page), None);
            }
        })
        .disabled(move || {
            page.with(|page| {
                page.as_ref().is_none_or(|p| {
                    if toward_end {
                        !p.has_next
                    } else {
                        p.start <= p.first
                    }
                })
            })
        })
    };
    let jump = {
        let file = file.clone();
        move || match input.get().trim().parse::<u64>() {
            Ok(at) if at < bytes => file.load(owner, LinePosition::At(at), None),
            _ => file
                .message
                .set(InspectorMessage::error(crate::i18n::format(
                    "large.requestByteOffset",
                    &[("last", &bytes.saturating_sub(1))],
                ))),
        }
    };
    let codec_file = file.clone();
    let codec = move |label, encoding| {
        let file = codec_file.clone();
        let current = move || page.with(|p| p.as_ref().is_some_and(|p| p.encoding == encoding));
        action(label, move || {
            let start = file.page.with(|p| p.as_ref().map_or(0, |p| p.start));
            file.load(owner, LinePosition::At(start), Some(encoding));
        })
        .selected(current)
        .selected_style(|s| {
            s.bg(|| color("selected-bg"))
                .text_color(|| color("selected-text"))
        })
    };
    let calibration = file.clone();
    let page_reader = file.clone();
    let page_reading = file.reading;
    let pending_seek = file.pending_seek;
    let controls = view()
        .flex_row()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap(px(4.0))
        .child(when(
            move || page.with(Option::is_some),
            move || {
                let jump_submit = jump.clone();
                let jump_button = jump.clone();
                view()
                    .max_w(relative(1.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(navigate(
                        crate::i18n::text("large.firstPage"),
                        false,
                        |_| LinePosition::First,
                    ))
                    .child(navigate(
                        crate::i18n::text("large.previousPage"),
                        false,
                        |p| LinePosition::Previous(p.start),
                    ))
                    .child(
                        text(move || {
                            page.with(|page| {
                                page.as_ref().map_or_else(String::new, |p| page_position(p))
                            })
                        })
                        .min_w(px(100.0))
                        .text_center()
                        .tabular_nums()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(font_size("meta")))
                        .text_color(|| color("ink-1")),
                    )
                    .child(navigate(crate::i18n::text("large.nextPage"), true, |p| {
                        LinePosition::Next(p.end)
                    }))
                    .child(navigate(crate::i18n::text("large.lastPage"), true, |_| {
                        LinePosition::Last
                    }))
                    .child(
                        form_input()
                            .label(crate::i18n::text("large.bytePosition"))
                            .h(px(23.0))
                            .w(px(132.0))
                            .max_w(relative(1.0))
                            .tabular_nums()
                            .rounded(px(6.0))
                            .text_color(|| color("ink-1"))
                            .placeholder(crate::i18n::text("large.byteOffset"))
                            .value(move || input.get())
                            .on_change(move |s: &str| input.set(s.into()))
                            .on_submit(move |_: &str| jump_submit()),
                    )
                    .child(
                        action(crate::i18n::text("large.go"), jump_button)
                            .bg(|| color("selected-bg"))
                            .text_color(|| color("selected-text"))
                            .accessibility_hint(crate::i18n::text("large.goToBytePosition")),
                    )
            },
        ))
        .child(
            view()
                .max_w(relative(1.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .role(AccessibilityRole::Group)
                .label(crate::i18n::text("large.pageEncoding"))
                .child(
                    text(crate::i18n::text("large.encoding"))
                        .text_size(px(font_size("meta")))
                        .text_color(description),
                )
                .child(codec("GB18030", Encoding::Gb18030WebEncodingRs0844))
                .child(codec("UTF-8", Encoding::Utf8))
                .child(codec("UTF-16 LE", Encoding::Utf16Le))
                .child(codec("UTF-16 BE", Encoding::Utf16Be)),
        );
    let calibration_actions = when(move || calibration.pending_seek.get().is_some(), {
        let file = file.clone();
        move || {
            let begin = file.clone();
            let cancel = file.clone();
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .child(action(
                    crate::i18n::text("large.calibrateAndGo"),
                    move || begin.calibrate(owner),
                ))
                .child(action(
                    crate::i18n::text("large.cancelNavigation"),
                    move || {
                        cancel.cancel_read();
                        cancel.message.set(InspectorMessage::info(crate::i18n::text(
                            "large.navigationCanceledCurrentPageRetained",
                        )));
                    },
                ))
        }
    });

    let preview = view();
    #[cfg(windows)]
    let preview = if file.calibration.is_some() {
        preview.test_id("texzi.calibration.preview")
    } else {
        preview
    };
    preview
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(px(metric("paperRadius")))
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(relative(0.60))
                .min_h(px(0.0))
                .child(
                    view()
                        .min_w(px(0.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .gap(px(7.0))
                        .child(
                            // An explicit group keeps the inspector text and its controls separately readable.
                            view()
                                .relative()
                                .min_w(px(0.0))
                                .role(AccessibilityRole::Group)
                                .label(inspector_label)
                                .rounded(px(12.0))
                                .px(|| px(13.0 + border_width().0))
                                .py(|| px(13.0 + border_width().0))
                                .gap(px(10.0))
                                .child(local_glass_surface(px(12.0)))
                                .child(heading)
                                .child(when(
                                    move || import_state.get() == ImportState::Loading,
                                    move || import_progress_track(progress, bytes),
                                ))
                                .child(controls)
                                .child(when(
                                    move || {
                                        page_reading.get()
                                            && pending_seek.get().is_none()
                                            && import_state.get() != ImportState::Loading
                                    },
                                    move || {
                                        let file = page_reader.clone();
                                        action(crate::i18n::text("large.cancelRead"), move || {
                                            file.cancel_read();
                                            file.message.set(InspectorMessage::info(
                                                crate::i18n::text("large.readCanceledLabel"),
                                            ));
                                        })
                                    },
                                ))
                                .child(when(
                                    move || page.with(|p| p.as_ref().is_some_and(|p| p.limited)),
                                    move || {
                                        text(crate::i18n::text("large.safePreviewLongLineOrOrNext"))
                                            .text_size(px(font_size("meta")))
                                            .text_color(description)
                                    },
                                ))
                                .child(when(bytes > MAX_EDIT_BYTES, || {
                                    text(byte_limit_message())
                                        .text_size(px(font_size("meta")))
                                        .text_color(|| color("error-fg"))
                                }))
                                .child(when(
                                    move || import_state.get() == ImportState::LineLimit,
                                    || {
                                        text(line_limit_message())
                                            .text_size(px(font_size("meta")))
                                            .text_color(|| color("error-fg"))
                                    },
                                ))
                                .child(when(
                                    move || message.with(|message| !message.text.is_empty()),
                                    move || {
                                        text(move || message.with(|message| message.text.clone()))
                                            .text_size(px(font_size("meta")))
                                            .text_color(move || {
                                                if message.with(|message| message.is_error) {
                                                    color("error-fg")
                                                } else {
                                                    description()
                                                }
                                            })
                                    },
                                ))
                                .child(calibration_actions),
                        )
                        .child(archive_banner(archive, id, original)),
                ),
        )
        .child(dynamic(move || {
            let Some(page) = file.page.get() else {
                return has_raw.get().then(|| {
                    byte_preview_view(file.clone(), owner, body, reference, focus, false)
                        .into_element()
                });
            };
            let mut classes = nsh_base::editor::EditorClasses::default();
            classes.gutter = Some("pl-[1px] pr-0".into());
            classes.line_number = Some("text-(--muted-readable)".into());
            classes.active_line_number = Some("text-(--iris) font-semibold".into());
            classes.active_line = Some("bg-(--iris) opacity-10".into());
            Some(
                nsh_base::editor::editor()
                    .element_ref(&body)
                    .component_ref(&reference)
                    .default_value(Some(page.text.clone()))
                    .read_only(true)
                    // Byte seeks do not resolve a global line number.
                    .line_numbers(true)
                    .line_number_padding(4u32)
                    .tab_display_width(move || stops.get())
                    .fold_marker_width(Some(px(12.0)))
                    .font_size(px(14.0))
                    .line_height(px(24.0))
                    .classes(classes)
                    .accessibility_label(crate::i18n::text("large.readOnlyPageLineNumbersThisPage"))
                    .soft_wrap(false)
                    .on_focus(move |_: &()| focus.set(false))
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .into_element(),
            )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, element::Root,
        platform::Os,
    };

    #[component]
    fn BytePreviewDropFixture() -> impl IntoElement {
        let shell = Shell::new();
        view()
            .test_id("test.drop-byte-preview")
            .on_file_drop(move |event: &FileDropEvent| {
                shell.open_dropped(&event.uris);
                let doc = shell.current().unwrap();
                assert!(doc.name().contains("# %"));
                assert!(!doc.editable_body_ready());
                assert!(!doc.needs_close_confirmation());
                let file = doc.large.as_ref().unwrap();
                let preview = file.byte_preview.get().unwrap();
                assert!(preview.text.starts_with("00000000  41 00 FF "));
                assert!(shell.blocked("texzi.file.save").is_some());
                assert!(shell.blocked("texzi.file.saveAs").is_some());
                shell.save(false, false);
                shell.save(false, true);
                shell.save(true, false);

                // Manual open must reuse the same existing file identity.
                let path = doc.path.get().unwrap();
                shell.open(&path);
                assert_eq!(shell.current().unwrap().id, doc.id);
            })
    }

    #[test]
    fn dropped_local_uri_uses_the_same_read_only_document_and_preserves_bytes() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("texzi-byte-drop-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("样本 # %");
        let bytes = b"A\x00\xff";
        std::fs::write(&path, bytes).unwrap();
        let uri = url::Url::from_file_path(&path).unwrap().to_string();
        assert!(uri.contains("%23%20%25"));
        let size = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(nsh_core::element::Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<BytePreviewDropFixture>(|| ()));
        let mut target: Option<NodeId> = None;
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::ViewProps { id, props } = item
                        && props.test_id.as_deref() == Some("test.drop-byte-preview")
                    {
                        target = Some(id);
                    }
                }
            }
        }
        assert!(core.component_event(
            target.unwrap(),
            EventKind::FileDrop,
            &EventPayload::FileDrop(vec![uri]),
        ));
        core.run_component_tasks();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        drop(core);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn normal_open_honors_the_threshold_but_dirty_recovery_keeps_its_import_path() {
        for mib in [50, 200, 256] {
            let settings = PagingSettings {
                choice_bytes: mib * MIB,
                rows: 1000,
            };
            assert!(settings.auto_import(mib * MIB - 1, false));
            assert!(!settings.auto_import(mib * MIB, false));
            assert!(!settings.auto_import(mib * MIB + 1, false));
            assert!(settings.auto_import(200 * MIB - 1, true));
            assert!(!settings.auto_import(200 * MIB, true));
            assert!(!settings.auto_import(MAX_EDIT_BYTES + 1, true));
        }
    }

    #[test]
    fn page_caption_reports_real_rows_and_safe_fragments_at_unknown_offsets() {
        let mut page = VisiblePage {
            text: SharedString::from(""),
            start: 3,
            end: 10003,
            rows: 1000,
            has_next: true,
            limited: false,
            encoding: Encoding::Utf8,
            first: 3,
        };
        assert_eq!(page_position(&page), "首页 · 1000 行");
        page.start = 10003;
        assert_eq!(page_position(&page), "当前页 · 1000 行");
        page.has_next = false;
        assert_eq!(page_position(&page), "末页 · 1000 行");
        page.limited = true;
        assert_eq!(page_position(&page), "安全分段 · 涉及 1000 行");
    }

    #[test]
    fn determinate_progress_describes_only_a_valid_read_for_this_source() {
        let reading = ImportProgress::PreparingSource(SourcePreparation::Reading(38));
        assert_eq!(reading.read_amount(100), Some(38));
        assert_eq!(reading.read_percent(100), Some(38));
        assert_eq!(reading.label(100), "正在读取 · 38 / 100 B · 38%");
        assert_eq!(reading.read_percent(38), Some(100));
        assert_eq!(reading.read_percent(37), None);
        assert_eq!(reading.read_percent(0), None);
        let decoding = ImportProgress::PreparingSource(SourcePreparation::Decoding);
        assert_eq!(decoding.read_percent(100), None);
        assert_eq!(decoding.label(100), "正在解码文件…");
    }
}
