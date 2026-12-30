use super::{Document, Shell, display_path};
use crate::{
    editor_owner::{
        MAX_EDIT_BYTES, NativeView, PrepareError, PreparedFile, RecoveryText,
        check_recovery_text_size,
    },
    settings,
    tab_transfer::Token,
    workspace::{NEW_WINDOW, RecoveryChild, StartupMode},
};
use nsh_base::{
    editor::{EditorApi, ExternalDocument, ExternalSelections},
    rich_editor::view::RichEditorApi,
};
use nsh_core::{desktop::WindowPlacement, geometry::point, prelude::*};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use texzi_document::{
    Body, Eol,
    files::{Encoding, Format, paged::FileSource, save::SaveFileIdentity},
};

const INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct LocalPath(Vec<u16>);

impl LocalPath {
    fn from_path(path: &Path) -> Self {
        Self(path.as_os_str().encode_wide().collect())
    }

    fn to_path(&self) -> PathBuf {
        OsString::from_wide(&self.0).into()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct EditorView {
    pub(super) rich: bool,
    wrap: Option<bool>,
    tabs: Option<u32>,
    selection: Option<(Vec<(usize, usize)>, usize)>,
    scroll: Option<(f32, f32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zoom_percent: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reading_anchor: Option<super::workspace_motion::PortableReadingAnchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reading_place: Option<super::reading::Saved>,
}

impl EditorView {
    pub(super) fn capture(doc: &Document) -> Self {
        let displayed = doc.displayed_rich();
        let rich = doc.pending_mode.get().unwrap_or(displayed)
            && doc.source.disk_len() <= super::large_file::SOURCE_ONLY_BYTES;
        let (reading_anchor, reading_place) = if let Some((anchor, saved)) =
            doc.reading.waiting(doc).filter(|_| displayed == rich)
        {
            (Some(anchor), saved)
        } else {
            let reading_anchor = (!doc.restoring_rich.get() || displayed == rich)
                .then(|| super::workspace_motion::PortableReadingAnchor::capture_for_recovery(doc))
                .flatten();
            let place = reading_anchor
                .as_ref()
                .and_then(|a| super::reading::Saved::capture(doc, a));
            (reading_anchor, place)
        };
        Self {
            rich,
            wrap: doc.wrap.get(),
            tabs: doc.tab_size.get(),
            selection: doc.gate.recovery_selection().map(|s| (s.ranges, s.primary)),
            zoom_percent: (doc.page_zoom.percent() != 100).then(|| doc.page_zoom.percent()),
            reading_place,
            reading_anchor,
            scroll: (displayed == rich)
                .then(|| recovery_scroll_position(doc))
                .flatten()
                .or_else(|| {
                    doc.retained_scroll
                        .get()
                        .and_then(|(mode, x, y)| (mode == rich).then_some((x, y)))
                }),
        }
    }

    pub(super) fn for_pending(rich: bool, saved: Option<&Self>) -> Self {
        let mut view = saved.cloned().unwrap_or(Self {
            rich,
            wrap: None,
            tabs: None,
            selection: None,
            scroll: None,
            zoom_percent: None,
            reading_anchor: None,
            reading_place: None,
        });
        if view.rich != rich {
            view.rich = rich;
            view.scroll = None;
            view.reading_anchor = None;
            view.reading_place = None;
        }
        view
    }

    pub(super) fn restore_source(&self, source: &NativeView) {
        if let Some((ranges, primary)) = &self.selection
            && let Ok(snapshot) = source.snapshot()
        {
            let _ = source.select(
                snapshot.revision,
                snapshot.view_epoch,
                ExternalSelections {
                    ranges: ranges.clone(),
                    primary: *primary,
                },
            );
        }
    }

    pub(super) fn restore_view(&self, doc: &Document) {
        self.restore_in_mode(doc, doc.displayed_rich());
    }

    pub(super) fn can_defer_rich(&self) -> bool {
        // Preserve the ordinary restore path for records with a rich layout anchor.
        self.rich && self.reading_anchor.is_none()
    }

    pub(super) fn restore_in_mode(&self, doc: &Document, rich: bool) {
        doc.page_zoom
            .restore_percent(self.zoom_percent.unwrap_or(100));
        if rich == self.rich
            && let Some(anchor) = self.reading_anchor.clone()
        {
            doc.reading.queue(doc, anchor, self.reading_place.clone());
        }
        doc.wrap.set(self.wrap);
        doc.tab_size
            .set(self.tabs.filter(|width| (1..=8).contains(width)));
        doc.retained_scroll.set(
            self.scroll
                .filter(|_| self.rich == rich)
                .map(|(x, y)| (rich, x, y)),
        );
    }

    pub(super) fn has_scroll(&self) -> bool {
        self.scroll.is_some()
    }

    pub(super) fn restore_reading_anchor(&self, doc: &Document) {
        if self.rich == doc.displayed_rich()
            && let Some(anchor) = &self.reading_anchor
            && anchor.restore(doc)
        {
            doc.retained_scroll.set(None);
        }
    }
}

pub(super) fn scroll_position(doc: &Document) -> Option<(f32, f32)> {
    if doc.displayed_rich() {
        doc.rich_reference
            .api::<RichEditorApi>()
            .map(|editor| (0.0, editor.scroll_top()))
    } else {
        doc.reference.api::<EditorApi>().map(|editor| {
            let offset = editor.scroll_offset();
            (offset.x.0, offset.y.0)
        })
    }
}

fn recovery_scroll_position(doc: &Document) -> Option<(f32, f32)> {
    if doc.displayed_rich() {
        doc.rich_reference
            .api::<RichEditorApi>()
            .filter(|editor| !editor.initial_scroll_pending())
            .map(|editor| (0.0, editor.scroll_top_without_tail()))
    } else {
        doc.reference
            .api::<EditorApi>()
            .filter(|editor| !editor.initial_scroll_pending())
            .map(|editor| {
                let offset = editor.scroll_offset();
                (offset.x.0, offset.y.0)
            })
    }
}

pub(super) fn initial_scroll(doc: &Document, rich: bool) -> Option<Point<Points>> {
    let (mode, x, y) = doc.retained_scroll.get_untracked()?;
    (mode == rich).then_some(point(px(x), px(y)))
}

pub(super) fn keep_scroll(doc: &Document) {
    if doc.restoring_rich.get()
        && !doc.displayed_rich()
        && doc
            .retained_scroll
            .get_untracked()
            .is_some_and(|(rich, _, _)| rich)
    {
        return;
    }
    // A newly mounted editor's seeded offset is provisional until layout and
    // scroll feedback. A rapid second switch keeps the last detached position.
    if let Some((x, y)) = recovery_scroll_position(doc) {
        doc.source_anchor.set(
            doc.reference
                .api::<EditorApi>()
                .and_then(|api| api.scroll_anchor()),
        );
        doc.retained_scroll.set(Some((doc.displayed_rich(), x, y)));
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Draft {
    text: Arc<str>,
    #[serde(flatten)]
    metadata: DraftMetadata,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct DraftMetadata {
    #[serde(flatten)]
    format: FilePreference,
    disk_sha256: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_wire_sha256: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared_save_identity: Option<(u64, [u8; 16])>,
}

impl DraftMetadata {
    fn verified_baseline(
        &self,
        source: &FileSource,
        path: &Path,
        limit: u64,
        cancel: &AtomicBool,
    ) -> Option<Arc<[u8]>> {
        let expected = self.disk_sha256?;
        let bytes = source.complete_bytes(limit, cancel).ok()?;
        source.verify_path(path).ok()?;
        (digest(&bytes) == expected).then(|| Arc::from(bytes))
    }

    fn verify_save_identity(
        &self,
        source: &FileSource,
        path: &Path,
    ) -> io::Result<Option<(PathBuf, SaveFileIdentity)>> {
        let canonical = path.canonicalize()?;
        match (
            NativeView::shared_save_active(&canonical)?,
            self.shared_save_identity,
        ) {
            (false, None) => Ok(source
                .save_identity()
                .ok()
                .map(|identity| (canonical, identity))),
            (true, Some((volume, file))) => {
                source.verify_path(&canonical)?;
                let expected = SaveFileIdentity { volume, file };
                if source.save_identity()? != expected {
                    return Err(io::Error::other("共享保存的原文件已被替换"));
                }
                Ok(Some((canonical, expected)))
            }
            _ => Err(io::Error::other("无法确认共享保存的原文件身份")),
        }
    }
}

impl Draft {
    pub(super) fn prepare(
        &self,
        source: &FileSource,
        path: &Path,
        limit: u64,
        cancel: &AtomicBool,
    ) -> Result<(PreparedFile, bool), PrepareError> {
        let raw = RecoveryText::new(self.text.clone()).map_err(PrepareError::RecoveryLimit)?;
        let original = self.metadata.verified_baseline(source, path, limit, cancel);
        let identity = self.metadata.verify_save_identity(source, path);
        let mut named = original.is_some() && identity.is_ok();
        let (format, eol) = self.metadata.format.restore();
        let mut prepared = PreparedFile::from_recovery(
            raw,
            format,
            eol,
            original,
            self.metadata.legacy_wire_sha256,
            cancel,
        )?;
        if named
            && let Ok(Some((canonical, identity))) = identity
            && prepared.bind_save_baseline(&canonical, identity).is_err()
        {
            named = false;
        }
        if !named {
            // Keep the recovered text and its encoding, but never attach it
            // to a target whose saved identity or byte baseline has changed.
            prepared.detach_baseline();
        }
        Ok((prepared, named))
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct FilePreference {
    encoding: String,
    bom: bool,
    eol: String,
}

struct DraftCapture {
    body: Arc<Body>,
    format: Format,
    baseline: Option<Arc<[u8]>>,
    shared_save_identity: Option<SaveFileIdentity>,
}

impl DraftCapture {
    fn materialize(self) -> Draft {
        let (text, metadata) = self.into_parts();
        Draft {
            text: text.into(),
            metadata,
        }
    }

    fn into_parts(self) -> (String, DraftMetadata) {
        let legacy_wire_sha256 = if self.baseline.is_some() && self.body.has_legacy_spelling() {
            texzi_document::files::encode_body(&self.body, self.format)
                .ok()
                .map(|wire| digest(&wire))
        } else {
            None
        };
        (
            String::from_utf8(self.body.to_utf8()).expect("document recovery bytes are UTF-8"),
            DraftMetadata {
                format: FilePreference::capture(self.format, self.body.default_eol()),
                disk_sha256: self.baseline.as_deref().map(digest),
                legacy_wire_sha256,
                shared_save_identity: self.shared_save_identity.map(|id| (id.volume, id.file)),
            },
        )
    }
}

/// The text of a document as an unsaved draft of its own. It keeps the encoding
/// and line endings but no path, saved bytes or file identity.
pub(super) fn detached_copy(doc: &Document) -> Result<Rc<NativeView>, String> {
    let draft = DraftCapture {
        body: doc.source.current_body().ok_or("文档内容尚未载入")?,
        format: doc.source.recovery_format().0,
        baseline: None,
        shared_save_identity: None,
    }
    .materialize();
    let (format, eol) = draft.metadata.format.restore();
    NativeView::recover_file(draft.text, format, eol, None, None)
}

/// The state handed to a new editor process. Path and disk identity are checked
/// separately before the receiver mounts the text from the offer frame.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct EditorHandoff {
    pub(super) view: EditorView,
    draft: DraftMetadata,
    language: String,
    pub(super) dirty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) shared_draft_id: Option<Token>,
}

impl EditorHandoff {
    pub(super) fn bind_shared_save(&mut self, doc: &Document, path: &Path) -> io::Result<()> {
        let identity = doc
            .source
            .shared_save_baseline(path)?
            .ok_or_else(|| io::Error::other("共享保存未完成准备"))?;
        self.draft.shared_save_identity = Some((identity.volume, identity.file));
        Ok(())
    }

    pub(super) fn capture(doc: &Document) -> Result<(Self, String), String> {
        let body = doc.source.current_body().ok_or("文档内容尚未载入")?;
        PreparedFile::check_recovery_size(body.source().len_bytes())?;
        let (format, baseline) = doc.source.recovery_format();
        let shared_save_identity = doc
            .path
            .get()
            .as_deref()
            .map(|path| doc.source.shared_save_baseline(path))
            .transpose()
            .map_err(|error| error.to_string())?
            .flatten();
        let (text, metadata) = DraftCapture {
            body,
            format,
            baseline,
            shared_save_identity,
        }
        .into_parts();
        Ok((
            Self {
                view: EditorView::capture(doc),
                draft: metadata,
                language: doc.language_mode.get().id().to_owned(),
                dirty: doc.source.is_dirty()?,
                shared_draft_id: doc.source.shared_draft_id(),
            },
            text,
        ))
    }

    pub(super) fn attach(
        &self,
        shell: &Rc<Shell>,
        path: Option<PathBuf>,
        pinned: Option<FileSource>,
        text: String,
    ) -> Result<Rc<Document>, String> {
        if self.shared_draft_id.is_some() && path.is_some() {
            return Err("命名文件不能附有共享草稿身份".into());
        }
        let (original, save_identity) = match (path.as_deref(), pinned) {
            (Some(path), Some(file)) => {
                let original = self
                    .draft
                    .verified_baseline(&file, path, MAX_EDIT_BYTES, &AtomicBool::new(false))
                    .ok_or("原文件已在磁盘上更改，请保留原标签后重试")?;
                let shared = self
                    .draft
                    .verify_save_identity(&file, path)
                    .map_err(|error| error.to_string())?;
                (Some(original), shared)
            }
            (None, None)
                if self.draft.disk_sha256.is_none()
                    && self.draft.shared_save_identity.is_none() =>
            {
                (None, None)
            }
            _ => return Err("无法确认原文件身份".into()),
        };
        let (format, eol) = self.draft.format.restore();
        let source = shell.owner.run(|| {
            if self.dirty {
                NativeView::recover_file(
                    text.into(),
                    format,
                    eol,
                    original,
                    self.draft.legacy_wire_sha256,
                )
            } else {
                NativeView::receive_clean_file(&text, format, eol, original)
            }
        })?;
        if let Some((canonical, identity)) = save_identity {
            source
                .bind_save_baseline(&canonical, identity)
                .map_err(|error| error.to_string())?;
        }
        if let Some(id) = self.shared_draft_id.clone() {
            source.bind_shared_draft(id)?;
        }
        self.view.restore_source(&source);
        let language = super::source_highlight::LanguageMode::choices()
            .find(|mode| mode.id() == self.language)
            .ok_or("文档语言模式无效")?;
        let id = shell.next.get();
        shell.next.set(id + 1);
        let doc = shell.make_document(id, source, path, None, false);
        doc.language_mode.set(language);
        if self.view.rich {
            if !doc.is_markdown() {
                return Err("交接内容无法进入富文本".into());
            }
            doc.gate.to_rich();
            if !doc.displayed_rich() {
                return Err(doc.gate.status.get());
            }
        }
        self.view.restore_view(&doc);
        doc.auto_save.protect_revision(doc.source.dirty_revision());
        Ok(doc)
    }
}

impl FilePreference {
    fn capture(format: Format, eol: Eol) -> Self {
        let encoding = match format.encoding {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf16Le => "utf-16le",
            Encoding::Utf16Be => "utf-16be",
            Encoding::Gbk936 => "gbk-936",
            Encoding::GbkWebEncodingRs0844 => "gbk",
            Encoding::Windows1252 => "windows-1252",
            Encoding::Gb18030_2022 => "gb18030-2022",
            Encoding::Gb18030WebEncodingRs0844 => "gb18030",
        };
        let eol = match eol {
            Eol::Lf => "LF",
            Eol::CrLf => "CRLF",
            Eol::Cr => "CR",
        };
        Self {
            encoding: encoding.into(),
            bom: format.bom,
            eol: eol.into(),
        }
    }

    fn restore(&self) -> (Format, Eol) {
        let (mut format, mut eol) = settings::new_document_format(&self.encoding, &self.eol);
        format.bom = self.bom;
        if self.encoding == "gbk-936" {
            format.encoding = Encoding::Gbk936;
        } else if self.encoding == "gb18030-2022" {
            format.encoding = Encoding::Gb18030_2022;
        }
        if self.eol == "CR" {
            eol = Eol::Cr;
        }
        (format, eol)
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Tab {
    id: u64,
    path: Option<LocalPath>,
    view: EditorView,
    draft: Option<Draft>,
    blank: Option<FilePreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared_draft_id: Option<Token>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archived: Option<ArchivedDraft>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct ArchivedDraft {
    preview_id: u64,
    reason: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Split {
    pub(super) id: u64,
    down: bool,
    active: bool,
    view: EditorView,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct WindowRecord {
    // Recorded only on a workbench focus transition. Older records have no such evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_active_ns: Option<u64>,
    version: u32,
    folder: Option<LocalPath>,
    sidebar: bool,
    sidebar_width: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    toolbox_width: Option<f32>,
    placement: Option<WindowPlacement>,
    tabs: Vec<Tab>,
    active: u64,
    split: Option<Split>,
}

#[derive(Deserialize)]
struct ArchiveRecordIndex {
    version: u32,
    tabs: Vec<ArchiveRecordEntry>,
}

#[derive(Deserialize)]
struct ArchiveRecordEntry {
    id: u64,
    path: Option<LocalPath>,
    draft: Option<ArchiveDraftEntry>,
    archived: Option<ArchivedDraft>,
}

#[derive(Deserialize)]
struct ArchiveDraftEntry {
    #[serde(rename = "text")]
    _text: IgnoredAny,
    #[serde(rename = "encoding")]
    _encoding: String,
    #[serde(rename = "bom")]
    _bom: bool,
    #[serde(rename = "eol")]
    _eol: String,
}

struct Disk {
    path: PathBuf,
    _lease: File,
    committed: Mutex<u64>,
}

impl Disk {
    fn claim(directory: &Path, id: &str) -> io::Result<Option<Arc<Self>>> {
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(format!("{id}.lock")))?;
        match lease.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
        Ok(Some(Arc::new(Self {
            path: directory.join(format!("{id}.json")),
            _lease: lease,
            committed: Mutex::new(0),
        })))
    }

    fn read(&self) -> io::Result<WindowRecord> {
        Self::read_path(&self.path)
    }

    fn read_path(path: &Path) -> io::Result<WindowRecord> {
        // serde_json reads one byte at a time from a Read source.
        let record: WindowRecord = serde_json::from_reader(BufReader::new(File::open(path)?))?;
        if record.version != 1
            || record
                .tabs
                .iter()
                .any(|tab| tab.id == 0 || tab.id == u64::MAX)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "不支持此恢复记录版本",
            ));
        }
        Ok(record)
    }

    fn update(
        &self,
        sequence: u64,
        make_record: impl FnOnce() -> io::Result<Option<WindowRecord>>,
    ) -> io::Result<()> {
        let mut committed = self
            .committed
            .lock()
            .map_err(|_| io::Error::other("恢复写入锁不可用"))?;
        if sequence <= *committed {
            return Ok(());
        }
        let Some(record) = make_record()? else {
            *committed = sequence;
            return Ok(());
        };
        let temporary = self.path.with_extension("tmp");
        let result = (|| {
            let mut file = BufWriter::new(File::create(&temporary)?);
            serde_json::to_writer(&mut file, &record)?;
            file.write_all(b"\n")?;
            file.flush()?;
            file.get_ref().sync_all()?;
            drop(file);
            fs::rename(&temporary, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;
        *committed = sequence;
        Ok(())
    }
}

type Signature = (WindowRecord, Vec<(u64, u64)>);

#[derive(Clone, PartialEq)]
pub(super) enum ArchiveState {
    Writing,
    Unavailable,
    Written,
    Failed(String),
}

#[derive(Clone, PartialEq)]
pub(super) struct ArchiveLocation {
    id: u64,
    preview: u64,
    pub(super) reason: String,
    pub(super) original: Option<PathBuf>,
    pub(super) record: PathBuf,
    pub(super) state: ArchiveState,
}

impl ArchiveLocation {
    fn from_tab(tab: &Tab, record: &Path, state: ArchiveState) -> Option<Self> {
        let archive = tab.archived.as_ref()?;
        tab.draft.as_ref()?;
        Some(Self {
            id: tab.id,
            preview: archive.preview_id,
            reason: archive.reason.clone(),
            original: tab.path.as_ref().map(LocalPath::to_path),
            record: record.to_owned(),
            state,
        })
    }

    pub(super) fn record_file(&self) -> io::Result<&Path> {
        if !fs::symlink_metadata(&self.record)?.is_file() {
            return Err(io::Error::other("恢复记录位置不是文件"));
        }
        // Read the saved identities without materializing any draft text.
        let record: ArchiveRecordIndex =
            serde_json::from_reader(BufReader::new(File::open(&self.record)?))?;
        let matches = |tab: &ArchiveRecordEntry| {
            self.matches_original(tab.path.as_ref().map(LocalPath::to_path).as_deref())
        };
        let archive = record.tabs.iter().any(|tab| {
            tab.id == self.id
                && tab.draft.is_some()
                && tab.archived.as_ref().is_some_and(|archive| {
                    archive.preview_id == self.preview && archive.reason == self.reason
                })
                && matches(tab)
        });
        let preview = record
            .tabs
            .iter()
            .any(|tab| tab.id == self.preview && tab.archived.is_none() && matches(tab));
        if record.version != 1 || !archive || !preview {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "恢复记录与当前归档草稿不匹配",
            ));
        }
        Ok(&self.record)
    }

    pub(super) fn matches_original(&self, path: Option<&Path>) -> bool {
        match (self.original.as_deref(), path) {
            (Some(original), Some(path)) => {
                display_path(original).eq_ignore_ascii_case(&display_path(path))
            }
            (None, None) => true,
            _ => false,
        }
    }
}

pub(super) struct Session {
    last_active_ns: Cell<Option<u64>>,
    disk: Arc<Disk>,
    sequence: Cell<u64>,
    last: RefCell<Option<Signature>>,
    writing: Cell<bool>,
    closing_with_drafts: Cell<bool>,
    retained: RefCell<Vec<Tab>>,
    archives: Signal<Vec<ArchiveLocation>>,
}

impl Session {
    fn new(disk: Arc<Disk>) -> Self {
        Self {
            disk,
            last_active_ns: Cell::new(None),
            sequence: Cell::new(0),
            last: RefCell::new(None),
            writing: Cell::new(false),
            closing_with_drafts: Cell::new(false),
            retained: RefCell::new(Vec::new()),
            archives: signal(Vec::new()),
        }
    }

    fn merge_archived_drafts(&self, record: &mut WindowRecord) -> bool {
        let mut changed = false;
        for tab in self.retained.borrow().iter() {
            let Some(archive) = &tab.archived else {
                continue;
            };
            if record.tabs.iter().any(|entry| entry.id == tab.id) {
                continue;
            }
            if let Some(preview) = record
                .tabs
                .iter_mut()
                .find(|entry| entry.id == archive.preview_id)
                && preview.draft == tab.draft
            {
                preview.draft = None;
            }
            record.tabs.push(tab.clone());
            changed = true;
        }
        changed
    }

    fn archive_checkpoint(&self, record: &WindowRecord, state: ArchiveState) {
        let mut locations = self.archives.get_untracked();
        let mut changed = false;
        for tab in &record.tabs {
            let Some(location) = ArchiveLocation::from_tab(tab, &self.disk.path, state.clone())
            else {
                continue;
            };
            if let Some(existing) = locations.iter_mut().find(|entry| entry.id == location.id) {
                if *existing != location
                    && (existing.state != ArchiveState::Written || state == ArchiveState::Written)
                {
                    *existing = location;
                    changed = true;
                }
            } else {
                locations.push(location);
                changed = true;
            }
        }
        if changed {
            self.archives.set(locations);
        }
    }
}

pub(super) fn archive_location(shell: &Shell, preview: u64) -> Option<ArchiveLocation> {
    let session = shell.session.borrow().clone()?;
    session.archives.with(|locations| {
        locations
            .iter()
            .rfind(|entry| entry.preview == preview)
            .cloned()
    })
}

pub(super) fn restoring_archived_original(shell: &Shell, preview: u64, path: &Path) -> bool {
    archive_location(shell, preview).is_some_and(|entry| {
        entry.state == ArchiveState::Written && entry.matches_original(Some(path))
    })
}

/// A close or a retained draft is being written from the present tabs.
pub(super) fn recording(shell: &Shell) -> bool {
    shell
        .session
        .borrow()
        .as_ref()
        .is_some_and(|session| session.closing_with_drafts.get())
}

pub(super) fn retain_limited_draft(shell: &Rc<Shell>, doc: &Document, reason: &str) {
    let Some(session) = shell.session.borrow().clone() else {
        return;
    };
    let Some(reader) = &doc.large else { return };
    let Some(draft) = reader.restored_draft.get_untracked() else {
        return;
    };
    let id = shell.next.get();
    let Some(next) = id.checked_add(1) else {
        return;
    };
    shell.next.set(next);
    let tab = Tab {
        id,
        path: doc.path.get().as_deref().map(LocalPath::from_path),
        view: reader.recovery_view(),
        draft: Some(draft),
        blank: None,
        shared_draft_id: None,
        archived: Some(ArchivedDraft {
            preview_id: doc.id,
            reason: reason.into(),
        }),
    };
    let state = if enabled(shell) {
        ArchiveState::Writing
    } else {
        ArchiveState::Unavailable
    };
    if let Some(location) = ArchiveLocation::from_tab(&tab, &session.disk.path, state) {
        session
            .archives
            .update(|locations| locations.push(location));
    }
    session.retained.borrow_mut().push(tab);
    reader.restored_draft.set(None);
    checkpoint(shell, true);
}

pub(super) fn retained_draft_message(shell: &Shell, reason: &str) -> String {
    let path = shell
        .session
        .borrow()
        .as_ref()
        .map(|session| display_path(&session.disk.path))
        .unwrap_or_else(|| "%LOCALAPPDATA%\\texzi\\recovery".into());
    format!("{reason} · 草稿仍保存在恢复记录 {path}")
}
pub(super) fn enabled(shell: &Shell) -> bool {
    shell.settings.effective(settings::RESTORE, None).0 == true
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 68 && id.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

pub(super) fn spawn_blank_window() -> io::Result<()> {
    Command::new(std::env::current_exe()?)
        .arg(NEW_WINDOW)
        .spawn()
        .map(|_| ())
}

// Own the exact installer checkpoint through receipt consumption, even
// when that clean window is outside the visible restart set.
pub(super) struct UpdateLease {
    _owner: Arc<Disk>,
}

// Acquired before the platform creates any window. Transfer the same lock and
// immutable snapshot into the mounted session, without a second open race.
pub(crate) struct Launch {
    pub(super) mode: StartupMode,
    prepared: Mutex<Option<RecoveryStartup>>,
}

impl Launch {
    fn restart_mode(mode: StartupMode, replaced: Option<u32>) -> StartupMode {
        match (mode, replaced) {
            (StartupMode::Automatic(_), Some(_)) => StartupMode::RestoreAll,
            (mode, _) => mode,
        }
    }

    pub(crate) fn prepare(mode: StartupMode) -> io::Result<Option<Self>> {
        Self::prepare_for(mode, nsh_core::restart::wait_for_pid())
    }

    fn prepare_for(mode: StartupMode, replaced: Option<u32>) -> io::Result<Option<Self>> {
        // NSH replays the original argv before the platform waits for the
        // replaced process. A queued child request is only valid on its first
        // launch. Re-select after the wait, when the previous lease is gone.
        let mode = Self::restart_mode(mode, replaced);
        let prepared = if let StartupMode::Automatic(child) = &mode {
            if !settings::automatic_restore_enabled() {
                return Ok(None);
            }
            let Some(directory) = recovery_directory() else {
                return Ok(None);
            };
            let Some(startup) = claim_child(&directory, child)? else {
                return Ok(None);
            };
            Some(startup)
        } else {
            None
        };
        Ok(Some(Self {
            mode,
            prepared: Mutex::new(prepared),
        }))
    }
}

fn live_draft(record: &WindowRecord) -> bool {
    record
        .tabs
        .iter()
        .any(|tab| tab.archived.is_none() && tab.draft.is_some())
}

fn claim_child(directory: &Path, child: &RecoveryChild) -> io::Result<Option<RecoveryStartup>> {
    let Some((disk, record)) = claim_recovery_window(directory, child.id())? else {
        return Ok(None);
    };
    if only_archives(&record) || matches!(child, RecoveryChild::Draft(_)) && !live_draft(&record) {
        return Ok(None);
    }
    Ok(Some(RecoveryStartup {
        disk,
        record: Some(record),
        other_windows: Vec::new(),
        receipt: None,
    }))
}

pub(super) fn start(
    shell: &Rc<Shell>,
    launch: &Launch,
    update_window: Option<&str>,
) -> io::Result<Option<UpdateLease>> {
    if cfg!(test) {
        return Ok(None);
    }
    let (startup, claimed_update_window) = if matches!(launch.mode, StartupMode::Automatic(_)) {
        let child = launch.prepared.lock().unwrap().take();
        let Some(child) = child.filter(|_| enabled(shell)) else {
            return Ok(None);
        };
        (child, false)
    } else {
        let Some(directory) = recovery_directory() else {
            return Ok(None);
        };
        fs::create_dir_all(&directory)?;
        select_application_startup(&directory, &launch.mode, enabled(shell), update_window)?
    };
    let RecoveryStartup {
        disk,
        record,
        other_windows,
        receipt,
    } = startup;
    let lease = claimed_update_window.then(|| UpdateLease {
        _owner: receipt.unwrap_or_else(|| disk.clone()),
    });
    let session = Rc::new(Session::new(disk));
    session
        .last_active_ns
        .set(record.as_ref().and_then(|r| r.last_active_ns));
    *shell.session.borrow_mut() = Some(session);
    if let Some(record) = record {
        restore(shell, record);
    }
    for child in other_windows {
        let id = child.id();
        if let Err(error) = Command::new(std::env::current_exe()?)
            .arg(child.argument())
            .spawn()
        {
            log::warn!("无法恢复窗口 {id}：{error}");
        }
    }
    bind_activation(shell);
    periodic(shell);
    Ok(lease)
}

fn bind_activation(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    let was_focused = Cell::new(false);
    effect(move || {
        let Some(shell) = weak.upgrade() else { return };
        let focused = shell.window.state().is_some_and(|state| state.focused);
        if !was_focused.replace(focused) && focused {
            untracked(|| {
                record_activation(&shell, SystemTime::now());
            });
        }
    });
}

struct RecoveryStartup {
    disk: Arc<Disk>,
    record: Option<WindowRecord>,
    other_windows: Vec<RecoveryChild>,
    receipt: Option<Arc<Disk>>,
}

fn recovery_directory() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("texzi").join("recovery"))
}

pub(super) fn update_checkpoint_absent(id: &str) -> bool {
    recovery_directory().is_some_and(|directory| checkpoint_absent(&directory, id))
}

fn checkpoint_absent(directory: &Path, id: &str) -> bool {
    let not_found = |path: &Path| {
        fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    };
    if !valid_id(id) || !not_found(&directory.join(format!("{id}.json"))) {
        return false;
    }
    // An active window can publish its first checkpoint after an initial NotFound.
    Disk::claim(directory, id)
        .ok()
        .flatten()
        .is_some_and(|disk| not_found(&disk.path))
}

fn select_application_startup(
    directory: &Path,
    startup: &StartupMode,
    recovery_enabled: bool,
    update_window: Option<&str>,
) -> io::Result<(RecoveryStartup, bool)> {
    if !matches!(startup, StartupMode::RestoreAll) {
        return select_startup(directory, startup, recovery_enabled).map(|s| (s, false));
    }
    let target = update_window.filter(|id| valid_id(id));
    if !recovery_enabled {
        // An explicit installer checkpoint is independent of ordinary recovery.
        if let Some(id) = target {
            match claim_recovery_window(directory, id) {
                Ok(Some((disk, record))) if only_archives(&record) => {
                    let mut startup = select_startup(directory, startup, false)?;
                    startup.receipt = Some(disk);
                    return Ok((startup, true));
                }
                Ok(Some((disk, record))) => {
                    return Ok((
                        RecoveryStartup {
                            disk,
                            record: Some(record),
                            other_windows: Vec::new(),
                            receipt: None,
                        },
                        true,
                    ));
                }
                Err(error) => log::warn!("无法领取更新前的恢复窗口 {id}：{error}"),
                Ok(None) => {}
            }
        }
        return select_startup(directory, startup, false).map(|s| (s, false));
    }
    select_recent(directory, target)
}

fn only_archives(record: &WindowRecord) -> bool {
    record.folder.is_none() && record.tabs.iter().all(|tab| tab.archived.is_some())
}

fn valid_archive(record: &WindowRecord) -> bool {
    record.tabs.iter().any(|tab| {
        tab.draft.is_some()
            && tab
                .archived
                .as_ref()
                .is_some_and(|a| a.preview_id != 0 && a.preview_id != u64::MAX)
    })
}
fn claim_recovery_window(
    directory: &Path,
    id: &str,
) -> io::Result<Option<(Arc<Disk>, WindowRecord)>> {
    let Some(disk) = Disk::claim(directory, id)? else {
        return Ok(None);
    };
    match disk.read() {
        Ok(record)
            if record_is_recoverable(&record)
                && (!only_archives(&record) || valid_archive(&record)) =>
        {
            return Ok(Some((disk, record)));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            log::warn!("无法读取恢复记录 {id}：{error}");
        }
        _ => {}
    }
    Ok(None)
}

fn select_startup(
    directory: &Path,
    startup: &StartupMode,
    recovery_enabled: bool,
) -> io::Result<RecoveryStartup> {
    if !recovery_enabled
        || matches!(
            startup,
            StartupMode::Explicit(_) | StartupMode::TabTransfer(_) | StartupMode::TaskbarBlitz
        )
    {
        // An explicit window gets its own lease before looking at any previous window.
        return Ok(RecoveryStartup {
            disk: claim_new_window(directory)?,
            record: None,
            other_windows: Vec::new(),
            receipt: None,
        });
    }
    if let StartupMode::RestoreWindow(id) = startup {
        if valid_id(id)
            && let Some((disk, record)) = claim_recovery_window(directory, id)?
        {
            return Ok(RecoveryStartup {
                disk,
                record: Some(record),
                other_windows: Vec::new(),
                receipt: None,
            });
        }
        return Ok(RecoveryStartup {
            disk: claim_new_window(directory)?,
            record: None,
            other_windows: Vec::new(),
            receipt: None,
        });
    }
    select_recent(directory, None).map(|s| s.0)
}

fn record_activation(shell: &Rc<Shell>, now: SystemTime) {
    let Some(session) = shell.session.borrow().clone() else {
        return;
    };
    let Some(stamp) = now
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
    else {
        return;
    };
    session.last_active_ns.set(Some(stamp));
    checkpoint(shell, false);
}

fn select_recent(directory: &Path, target: Option<&str>) -> io::Result<(RecoveryStartup, bool)> {
    // Keep at most the current winner and the updater's live draft in memory.
    // Other children must acquire their own exclusive lease before restoring.
    let mut chosen = None;
    let mut winner = None;
    let mut update_draft = None;
    let mut receipt = None;
    let mut other_windows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in fs::read_dir(directory)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                log::warn!("Skipping unreadable recovery entry: {error}");
                continue;
            }
        };
        let path = entry.path();
        let Some(id) = path
            .file_stem()
            .and_then(|n| n.to_str())
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            || !seen.insert(id.to_owned())
        {
            continue;
        }
        let disk = match Disk::claim(directory, id) {
            Ok(disk) => disk,
            Err(err) => {
                log::warn!("Skipping inaccessible recovery lock {id}: {err}");
                continue;
            }
        };
        // A live owner still contributes to the global ranking. Its snapshot
        // can never supply a launch, another child or an installer lease.
        let record = match Disk::read_path(&path) {
            Ok(record) if record_is_recoverable(&record) => record,
            Ok(_) => continue,
            Err(err) => {
                log::warn!("Skipping unreadable recovery record {id}: {err}");
                continue;
            }
        };
        if only_archives(&record) {
            if Some(id) == target && valid_archive(&record) {
                receipt = disk;
            }
            continue;
        }
        // mtime is only a fallback between legacy records, never evidence of activity.
        let legacy = if record.last_active_ns.is_none() {
            entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH)
        } else {
            UNIX_EPOCH
        };
        let key = (record.last_active_ns, legacy, id.to_owned());
        let displaced = if winner.as_ref().is_none_or(|rank| key > *rank) {
            winner = Some(key);
            std::mem::replace(&mut chosen, disk.map(|disk| (id.to_owned(), disk, record)))
        } else {
            disk.map(|disk| (id.to_owned(), disk, record))
        };
        if let Some((name, disk, record)) = displaced {
            if live_draft(&record) {
                if Some(name.as_str()) == target {
                    update_draft = Some((name, disk, record));
                } else {
                    other_windows.push(RecoveryChild::Draft(name));
                }
            } else if Some(name.as_str()) == target {
                receipt = Some(disk);
            }
        }
    }
    // Only the process owning the requested session may consume its installer result.
    if let Some(update) = update_draft
        && let Some((recent, _, _)) = chosen.replace(update)
    {
        other_windows.push(RecoveryChild::Recent(recent));
    }
    other_windows.sort_unstable();
    // If the latest is already open, use this process for one eligible draft.
    while chosen.is_none()
        && let Some(child) = other_windows.pop()
    {
        match claim_child(directory, &child) {
            Ok(Some(startup)) => {
                chosen = Some((child.id().to_owned(), startup.disk, startup.record.unwrap()))
            }
            Ok(None) => {}
            Err(err) => log::warn!("Skipping unavailable draft: {err}"),
        }
    }
    let claimed = receipt.is_some()
        || chosen
            .as_ref()
            .is_some_and(|(id, _, _)| Some(id.as_str()) == target);
    let chosen = chosen.map(|(_, disk, record)| (disk, record));
    let (disk, record) = match chosen {
        Some((disk, record)) => (disk, Some(record)),
        None => (claim_new_window(directory)?, None),
    };
    Ok((
        RecoveryStartup {
            disk,
            record,
            other_windows,
            receipt,
        },
        claimed,
    ))
}

fn claim_new_window(directory: &Path) -> io::Result<Arc<Disk>> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let id = format!("{}-{now}", std::process::id());
    Disk::claim(directory, &id)?.ok_or_else(|| io::Error::other("无法锁定本窗口的恢复记录"))
}

fn record_is_recoverable(record: &WindowRecord) -> bool {
    record.folder.is_some() || !record.tabs.is_empty()
}

fn periodic(shell: &Rc<Shell>) {
    let owner = shell.owner;
    let weak = Rc::downgrade(shell);
    owner.run(|| {
        set_timeout(INTERVAL, move || {
            if let Some(shell) = weak.upgrade() {
                checkpoint(&shell, false);
                periodic(&shell);
            }
        })
    });
}

fn collect(shell: &Shell, drafts: bool) -> (Signature, Vec<(u64, DraftCapture)>) {
    let mut revisions = Vec::new();
    let mut bodies = Vec::new();
    let mut tabs: Vec<_> = shell.docs.with(|docs| {
        docs.iter()
            .filter_map(|doc| {
                let path = doc.path.get().as_deref().map(LocalPath::from_path);
                if let Some(large) = &doc.large {
                    let draft = large.restored_draft.get();
                    if !drafts && draft.is_some() {
                        return None;
                    }
                    return Some(Tab {
                        id: doc.id,
                        path,
                        view: large.recovery_view(),
                        draft,
                        blank: None,
                        shared_draft_id: None,
                        archived: None,
                    });
                }
                let revision = doc.source.dirty_revision();
                let view = EditorView::capture(doc);
                let shared_draft_id = doc.source.shared_draft_id();
                let mut blank = None;
                if drafts
                    && let Some(revision) = revision
                    && let Some(body) = doc.source.current_body()
                {
                    let (format, baseline) = doc.source.recovery_format();
                    let shared_save_identity = doc
                        .path
                        .get()
                        .as_deref()
                        .and_then(|path| doc.source.shared_save_baseline(path).ok().flatten());
                    revisions.push((doc.id, revision));
                    bodies.push((
                        doc.id,
                        DraftCapture {
                            body,
                            format,
                            baseline,
                            shared_save_identity,
                        },
                    ));
                } else if revision.is_some() {
                    return None;
                } else if path.is_none() {
                    if shared_draft_id.is_none() && view.wrap.is_none() && view.tabs.is_none() {
                        return None;
                    }
                    let (format, _) = doc.source.recovery_format();
                    let eol = doc.source.current_body()?.default_eol();
                    blank = Some(FilePreference::capture(format, eol));
                }
                Some(Tab {
                    id: doc.id,
                    path,
                    view,
                    draft: None,
                    blank,
                    shared_draft_id,
                    archived: None,
                })
            })
            .collect()
    });
    if let Some(session) = shell.session.borrow().as_ref() {
        tabs.extend(session.retained.borrow().iter().cloned());
    }
    let record = WindowRecord {
        last_active_ns: shell
            .session
            .borrow()
            .as_ref()
            .and_then(|s| s.last_active_ns.get()),
        version: 1,
        folder: shell
            .recovery_workspace_path()
            .as_deref()
            .map(LocalPath::from_path),
        sidebar: shell.sidebar.get(),
        sidebar_width: shell.sidebar_width.get(),
        toolbox_width: shell.toolbox_width.get(),
        placement: shell.window_placement_for_recovery(),
        tabs,
        active: shell.active.get(),
        split: shell
            .split
            .get()
            .map(|doc| Split {
                id: doc.id,
                down: shell.split_down.get(),
                active: shell.second_active.get(),
                view: EditorView::capture(&doc),
            })
            .or_else(|| {
                shell
                    .recovery_split
                    .borrow()
                    .as_ref()
                    .map(|(_, split)| split.clone())
            }),
    };
    ((record, revisions), bodies)
}

pub(super) fn checkpoint(shell: &Rc<Shell>, force: bool) {
    let Some(session) = shell.session.borrow().clone() else {
        return;
    };
    if !enabled(shell)
        || shell.handoff_pending.get()
        || session.closing_with_drafts.get()
        || !force && session.writing.get()
    {
        return;
    }
    let (signature, bodies) = collect(shell, true);
    if !force && session.last.borrow().as_ref() == Some(&signature) {
        return;
    }
    let record = signature.0.clone();
    session.sequence.set(session.sequence.get() + 1);
    let sequence = session.sequence.get();
    let disk = session.disk.clone();
    session.writing.set(true);
    let owner = shell.owner;
    let shell = Rc::downgrade(shell);
    owner.run(|| {
        spawn(async move {
            let result =
                blocking(move || write_snapshot(&disk, sequence, record, bodies, false)).await;
            if session.sequence.get() != sequence {
                return;
            }
            session.writing.set(false);
            // A newer activation can arrive while this snapshot is being written.
            // Collapse all such transitions into one follow-up, even on a failed
            // write. A failure alone never queues another write.
            let changed = session.last_active_ns.get() != signature.0.last_active_ns;
            match result {
                Ok(Ok(())) => {
                    session.archive_checkpoint(&signature.0, ArchiveState::Written);
                    *session.last.borrow_mut() = Some(signature);
                }
                Ok(Err(error)) => {
                    session
                        .archive_checkpoint(&signature.0, ArchiveState::Failed(error.to_string()));
                    if let Some(shell) = shell.upgrade() {
                        shell.notice.set(format!("未能写入恢复快照 · {error}"));
                    }
                }
                Err(error) => {
                    session
                        .archive_checkpoint(&signature.0, ArchiveState::Failed(error.to_string()));
                    log::warn!("恢复写入任务退出：{error}");
                }
            }
            if changed
                && let Some(shell) = shell.upgrade()
                && shell
                    .session
                    .borrow()
                    .as_ref()
                    .is_some_and(|current| Rc::ptr_eq(current, &session))
            {
                checkpoint(&shell, false);
            }
        })
    });
}

fn write_snapshot(
    disk: &Disk,
    sequence: u64,
    mut record: WindowRecord,
    bodies: Vec<(u64, DraftCapture)>,
    require_drafts: bool,
) -> io::Result<()> {
    for (id, body) in bodies {
        if let Some(tab) = record.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.draft = Some(body.materialize());
        }
    }
    if require_drafts && !record.tabs.iter().any(|tab| tab.draft.is_some()) {
        return Err(io::Error::other("当前未保存内容未能进入恢复快照"));
    }
    disk.update(sequence, || {
        Ok((record_is_recoverable(&record) || disk.path.is_file()).then_some(record))
    })
}

pub(super) fn can_keep_drafts(shell: &Shell) -> bool {
    enabled(shell) && shell.session.borrow().is_some()
}

pub(super) async fn retain_closed_tab(shell: &Shell, doc: &Rc<Document>) -> io::Result<()> {
    let session = shell
        .session
        .borrow()
        .clone()
        .filter(|_| enabled(shell))
        .ok_or_else(|| io::Error::other("本窗口无法写入恢复记录"))?;
    let (signature, mut bodies) = collect(shell, true);
    let mut record = signature.0;
    let id = doc.id;
    let matches_doc = |revision| {
        doc.source.dirty_revision() == Some(revision)
            && shell
                .docs
                .with(|docs| docs.iter().any(|current| Rc::ptr_eq(current, doc)))
    };
    let revision = signature
        .1
        .into_iter()
        .find(|(entry, _)| *entry == id)
        .map(|(_, revision)| revision)
        .filter(|revision| matches_doc(*revision))
        .ok_or_else(|| io::Error::other("此标签没有可保留的恢复草稿"))?;
    let tab_index = record
        .tabs
        .iter()
        .position(|tab| tab.id == id)
        .ok_or_else(|| io::Error::other("此标签已关闭"))?;
    let capture_index = bodies
        .iter()
        .position(|(entry, _)| *entry == id)
        .ok_or_else(|| io::Error::other("无法捕获此标签的修改"))?;
    let capture = bodies.swap_remove(capture_index).1;
    let mut retained = record.tabs.remove(tab_index);
    let original_path = doc.path.get();
    if record.active == id {
        record.active = shell.docs.with(|docs| {
            docs.iter()
                .rev()
                .find(|current| current.id != id)
                .map_or(0, |current| current.id)
        });
    }
    if record.split.as_ref().is_some_and(|split| split.id == id) {
        record.split = None;
    }
    let disk = session.disk.clone();
    let sequence = session.sequence.get() + 1;
    session.sequence.set(sequence);
    session.closing_with_drafts.set(true);
    let result = blocking(move || {
        retained.draft = Some(capture.materialize());
        record.tabs.push(retained.clone());
        write_snapshot(&disk, sequence, record, bodies, true)?;
        Ok::<_, io::Error>(retained)
    })
    .await;
    session.closing_with_drafts.set(false);
    session.writing.set(false);
    *session.last.borrow_mut() = None;
    let retained = result.map_err(io::Error::other)??;
    if !matches_doc(revision) || doc.path.get() != original_path {
        return Err(io::Error::other("草稿写入时文档已变化，请重新操作"));
    }
    session.retained.borrow_mut().push(retained);
    Ok(())
}

pub(super) async fn finish_retaining_drafts(shell: &Shell) -> io::Result<()> {
    finish_recovery(shell, true).await
}

pub(super) async fn finish_shared_handoff(shell: &Shell) -> io::Result<()> {
    finish_recovery(shell, false).await
}

async fn finish_recovery(shell: &Shell, require_dirty_draft: bool) -> io::Result<()> {
    let session = shell
        .session
        .borrow()
        .clone()
        .filter(|_| enabled(shell))
        .ok_or_else(|| io::Error::other("本窗口无法写入恢复记录"))?;
    finish_with_snapshot(shell, &session, require_dirty_draft)
        .await
        .map(|_| ())
}

pub(super) fn update_window(shell: &Shell) -> io::Result<String> {
    shell
        .session
        .borrow()
        .as_ref()
        .and_then(|session| session.disk.path.file_stem()?.to_str())
        .filter(|id| valid_id(id))
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("本窗口无法保留更新前的工作区"))
}

#[cfg(test)]
pub(super) fn claim_update_fixture(shell: &Shell, directory: &Path) -> io::Result<PathBuf> {
    let disk = claim_new_window(directory)?;
    let record = disk.path.clone();
    *shell.session.borrow_mut() = Some(Rc::new(Session::new(disk)));
    Ok(record)
}

#[cfg(test)]
pub(super) fn checkpoint_idle_fixture(shell: &Shell) -> bool {
    let session = shell.session.borrow();
    let active = session.as_ref().unwrap();
    !active.writing.get() && !active.closing_with_drafts.get()
}

// Test startup skips system directories. Reclaim the actual, isolated window record instead.
#[cfg(test)]
pub(super) fn resume_window_fixture(shell: &Rc<Shell>, path: &Path) {
    let id = path.file_stem().unwrap().to_str().unwrap();
    let startup = select_startup(
        path.parent().unwrap(),
        &StartupMode::RestoreWindow(id.to_owned()),
        enabled(shell),
    )
    .unwrap();
    assert_eq!(startup.disk.path, path);
    shell
        .session
        .replace(Some(Rc::new(Session::new(startup.disk))));
    restore(shell, startup.record.expect("persisted draft"));
}

pub(super) async fn finish_for_update(shell: &Shell) -> io::Result<bool> {
    if shell.docs.with(|docs| {
        docs.iter()
            .any(|doc| doc.large.as_ref().is_some_and(|file| file.page_dirty()))
    }) {
        return Err(io::Error::other(crate::i18n::text("paging.updateDraft")));
    }
    let session = shell
        .session
        .borrow()
        .clone()
        .ok_or_else(|| io::Error::other("本窗口无法保留更新前的工作区"))?;
    finish_with_snapshot(shell, &session, false).await
}

async fn finish_with_snapshot(
    shell: &Shell,
    session: &Session,
    closing_dirty: bool,
) -> io::Result<bool> {
    let (signature, bodies) = collect(shell, true);
    if shell.docs.with(|docs| {
        docs.iter().any(|doc| {
            doc.needs_close_confirmation()
                && !bodies.iter().any(|(id, _)| *id == doc.id)
                && !signature
                    .0
                    .tabs
                    .iter()
                    .any(|tab| tab.id == doc.id && tab.draft.is_some())
        })
    }) {
        return Err(io::Error::other("有未保存的文档尚未进入恢复快照"));
    }
    let record = signature.0.clone();
    let recoverable = record_is_recoverable(&record);
    let disk = session.disk.clone();
    let sequence = session.sequence.get() + 1;
    let require_drafts = closing_dirty
        || shell
            .docs
            .with(|docs| docs.iter().any(|doc| doc.needs_close_confirmation()));
    session.sequence.set(sequence);
    session.closing_with_drafts.set(true);
    let result =
        blocking(move || write_snapshot(&disk, sequence, record, bodies, require_drafts)).await;
    session.closing_with_drafts.set(false);
    session.writing.set(false);
    let result = result.map_err(io::Error::other)?;
    result?;
    let (current, _) = collect(shell, true);
    let changed_drafts = current.1 != signature.1
        || !current
            .0
            .tabs
            .iter()
            .filter(|tab| tab.draft.is_some())
            .eq(signature.0.tabs.iter().filter(|tab| tab.draft.is_some()));
    if changed_drafts || !closing_dirty && current != signature {
        return Err(io::Error::other("快照写入期间窗口内容发生变化，请重试"));
    }
    session.archive_checkpoint(&signature.0, ArchiveState::Written);
    *session.last.borrow_mut() = Some(signature);
    Ok(recoverable)
}

pub(super) fn saved(shell: &Rc<Shell>, doc: &Document) {
    if enabled(shell) {
        checkpoint(shell, true);
        return;
    }
    if doc.source.is_dirty().unwrap_or(true) {
        return;
    }
    let Some(session) = shell.session.borrow().clone() else {
        return;
    };
    session.sequence.set(session.sequence.get() + 1);
    let path = doc.path.get().as_deref().map(LocalPath::from_path);
    let result = session.disk.update(session.sequence.get(), || {
        let mut record = match session.disk.read() {
            Ok(record) => record,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        session.merge_archived_drafts(&mut record);
        if let Some(tab) = record.tabs.iter_mut().find(|tab| tab.id == doc.id) {
            tab.draft = None;
            tab.path = path;
            tab.shared_draft_id = doc.source.shared_draft_id();
        }
        Ok(Some(record))
    });
    session.writing.set(false);
    *session.last.borrow_mut() = None;
    if let Err(error) = result {
        log::warn!("保存后未能更新恢复记录：{error}");
    }
}

pub(super) fn remove_closed_tab(shell: &Shell, id: u64) -> io::Result<()> {
    let Some(session) = shell.session.borrow().clone() else {
        return Ok(());
    };
    session.sequence.set(session.sequence.get() + 1);
    session.writing.set(false);
    *session.last.borrow_mut() = None;
    session.disk.update(session.sequence.get(), || {
        let mut record = match session.disk.read() {
            Ok(record) => record,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        session.merge_archived_drafts(&mut record);
        record.tabs.retain(|tab| tab.id != id);
        Ok(Some(record))
    })
}

pub(super) fn finish(shell: &Shell, discard_dirty: bool) -> io::Result<()> {
    let Some(session) = shell.session.borrow().clone() else {
        return Ok(());
    };
    session.sequence.set(session.sequence.get() + 1);
    session.writing.set(false);
    *session.last.borrow_mut() = None;
    if enabled(shell) {
        let record = collect(shell, false).0.0;
        return session.disk.update(session.sequence.get(), || {
            Ok((record_is_recoverable(&record) || session.disk.path.is_file()).then_some(record))
        });
    }
    let has_archived = session
        .retained
        .borrow()
        .iter()
        .any(|tab| tab.archived.is_some());
    if discard_dirty || has_archived {
        let discarded: Vec<_> = shell.docs.with(|docs| {
            docs.iter()
                .filter(|doc| discard_dirty && doc.needs_close_confirmation())
                .map(|doc| doc.id)
                .collect()
        });
        session.disk.update(session.sequence.get(), || {
            let mut record = match session.disk.read() {
                Ok(record) => record,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            let archived = session.merge_archived_drafts(&mut record);
            let before = record.tabs.len();
            record.tabs.retain(|tab| !discarded.contains(&tab.id));
            Ok((archived || before != record.tabs.len()).then_some(record))
        })?;
    }
    Ok(())
}

fn restore(shell: &Rc<Shell>, record: WindowRecord) {
    if let Some(session) = shell.session.borrow().as_ref() {
        session.archive_checkpoint(&record, ArchiveState::Written);
    }
    shell.docs.set(Vec::new());
    shell.split.set(None);
    shell.second_active.set(false);
    shell.recovery_split.borrow_mut().take();
    shell.restore_workspace(record.folder.as_ref().map(LocalPath::to_path));
    shell
        .sidebar
        .set(record.sidebar || shell.failed_root.with(Option::is_some));
    shell
        .sidebar_width
        .set(record.sidebar_width.clamp(120.0, 520.0));
    shell.toolbox_width.set(
        record
            .toolbox_width
            .filter(|width| width.is_finite())
            .map(|width| {
                width.clamp(
                    super::window_metrics::MIN_TOOLBOX_WIDTH,
                    super::window_metrics::MAX_SIDEBAR_WIDTH,
                )
            }),
    );
    if let Some(placement) = record.placement {
        shell.window.set_placement(placement);
    }
    let mut unavailable = 0;
    let mut retained = Vec::new();
    let mut first_error = None;
    let max_id = record.tabs.iter().map(|tab| tab.id).max().unwrap_or(0);
    let split_id = record.split.as_ref().map(|split| split.id);
    for tab in record.tabs {
        if tab.archived.is_some() {
            retained.push(tab);
            continue;
        }
        let defer_rich = tab.id != record.active && Some(tab.id) != split_id;
        match restore_tab(shell, &tab, defer_rich) {
            Ok(true) => {}
            Ok(false) => unavailable += 1,
            Err(error) => {
                first_error.get_or_insert(error);
                retained.push(tab);
            }
        }
    }
    shell.next.set(max_id.saturating_add(1));
    // Legacy records store creation IDs but list tabs in strip order. Assign
    // display numbers before mounting, without counting the startup placeholder.
    let mut untitled = shell.docs.with(|docs| {
        docs.iter()
            .filter(|doc| doc.untitled_number.get().is_some())
            .cloned()
            .collect::<Vec<_>>()
    });
    untitled.sort_by_key(|doc| doc.id);
    for (index, doc) in untitled.iter().enumerate() {
        doc.untitled_number.set(Some(index as u64 + 1));
    }
    shell.next_untitled.set(untitled.len() as u64 + 1);
    if shell.docs.with(|docs| docs.is_empty()) {
        shell.add_blank();
    }
    if shell
        .docs
        .with(|docs| docs.iter().any(|doc| doc.id == record.active))
    {
        shell.active.set(record.active);
    }
    if let Some(doc) = shell.primary().filter(|doc| doc.restoring_rich.get()) {
        // If the saved active tab could not reopen, keep its fallback eager too.
        shell.owner.run(|| doc.gate.to_rich());
        finish_rich_restore(&doc);
    }
    if let Some(split) = record.split
        && let Some(primary) = shell
            .docs
            .with(|docs| docs.iter().find(|doc| doc.id == split.id).cloned())
    {
        if primary.editable_body_ready() {
            restore_split(shell, &primary, record.active, split);
        } else {
            *shell.recovery_split.borrow_mut() = Some((record.active, split));
        }
    }
    let retained_count = retained.len();
    let first_error = first_error.or_else(|| {
        retained.iter().find_map(|tab| {
            let archive = tab.archived.as_ref()?;
            let has_preview = archive_location(shell, archive.preview_id).is_some_and(|location| {
                shell.docs.with(|docs| {
                    docs.iter().any(|doc| {
                        doc.id == archive.preview_id
                            && doc.large.is_some()
                            && doc
                                .path
                                .with(|path| location.matches_original(path.as_deref()))
                    })
                })
            });
            (!has_preview).then(|| archive.reason.clone())
        })
    });
    if let Some(session) = shell.session.borrow().as_ref() {
        *session.retained.borrow_mut() = retained;
    }
    if let Some(error) = first_error {
        shell.notice.set(retained_draft_message(
            shell,
            &format!("有 {retained_count} 份草稿未能载入（{error}）"),
        ));
    } else if unavailable > 0 {
        shell.notice.set(format!(
            "会话已恢复 · {unavailable} 个文件无法重新关联，未覆盖现有文件"
        ));
    }
    queue_restored_rich(shell);
}

fn finish_rich_restore(doc: &Document) {
    if !doc.displayed_rich() {
        doc.retained_scroll.set(None);
    }
    doc.restoring_rich.set(false);
    doc.pending_mode.set(None);
}

fn queue_restored_rich(shell: &Rc<Shell>) {
    let pending = shell.docs.with(|docs| {
        docs.iter()
            .filter(|doc| doc.restoring_rich.get())
            .filter_map(|doc| {
                let Some((path, snapshot)) =
                    doc.path.get_untracked().zip(doc.source.body_snapshot())
                else {
                    finish_rich_restore(doc);
                    return None;
                };
                Some((Rc::downgrade(doc), path, snapshot.revision))
            })
            .collect::<Vec<_>>()
    });
    if pending.is_empty() {
        return;
    }
    let first_body = shell.current().map(|doc| doc.body);
    shell.owner.run(|| {
        let shell = Rc::clone(shell);
        spawn(async move {
            if let Some(body) = first_body {
                super::wait_for_editor_frame(body).await;
            }
            for (doc, path, revision) in pending {
                if !shell.owner.is_live() {
                    return;
                }
                let Some(doc) = doc.upgrade() else {
                    continue;
                };
                let still_current = || {
                    shell.owner.is_live()
                        && shell.contains_view(&doc)
                        && doc.is_markdown()
                        && doc.path.with(|current| current.as_ref() == Some(&path))
                        && doc.restoring_rich.get()
                        && doc
                            .source
                            .body_snapshot()
                            .is_some_and(|snapshot| snapshot.revision == revision)
                };
                let is_active = || {
                    shell
                        .current()
                        .is_some_and(|active| Rc::ptr_eq(&active, &doc))
                        && !shell.modal.get()
                        && shell.panel.get().is_empty()
                };
                let focus_epoch = Cell::new(None);
                doc.gate
                    .to_rich_in_background(|| {
                        let valid = still_current();
                        focus_epoch.set(
                            (valid && is_active() && doc.editing_focus.get() == Some(false))
                                .then(|| shell.goto_line.focus_epoch()),
                        );
                        valid
                    })
                    .await;
                if let Some(epoch) = focus_epoch.get()
                    && doc.displayed_rich()
                {
                    super::wait_for_editor_frame(doc.body).await;
                    if still_current()
                        && is_active()
                        && shell.goto_line.focus_epoch() == epoch
                        && let Some(editor) = doc.rich_reference.api::<RichEditorApi>()
                    {
                        editor.focus();
                    }
                }
                if shell.owner.is_live() && shell.contains_view(&doc) {
                    finish_rich_restore(&doc);
                }
            }
        });
    });
}

fn restore_split(shell: &Rc<Shell>, primary: &Rc<Document>, expected_active: u64, split: Split) {
    if let Some(second) = shell.mount_split(primary, split.down) {
        split.view.restore_source(&second.source);
        let rich = shell.initial_markdown_rich(
            second.path.get().as_deref(),
            second.source.disk_len(),
            Some(split.view.rich),
        );
        split.view.restore_in_mode(&second, rich);
        if rich {
            shell.request_mode_with_position(second, true, split.view.has_scroll());
        }
        if split.active && shell.active.get() == expected_active && !shell.settings_active() {
            shell.second_active.set(true);
        }
    }
}

pub(super) fn restore_waiting_split(shell: &Rc<Shell>, doc: &Rc<Document>) {
    let pending = {
        let mut pending = shell.recovery_split.borrow_mut();
        if !pending
            .as_ref()
            .is_some_and(|(_, split)| split.id == doc.id)
        {
            return;
        }
        pending.take()
    };
    if let Some((expected_active, split)) = pending {
        restore_split(shell, doc, expected_active, split);
    }
}

fn restore_tab(shell: &Rc<Shell>, tab: &Tab, defer_rich: bool) -> Result<bool, String> {
    if tab.shared_draft_id.is_some()
        && (tab.path.is_some()
            || tab.draft.as_ref().is_some_and(|draft| {
                draft.metadata.disk_sha256.is_some()
                    || draft.metadata.shared_save_identity.is_some()
            })
            || tab.draft.is_none() && tab.blank.is_none())
    {
        return Err("恢复记录中的共享草稿身份与文件状态不一致".into());
    }
    let mut path = tab.path.as_ref().map(LocalPath::to_path);
    if let Some(path) = &mut path {
        if let Ok(canonical) = path.canonicalize() {
            *path = canonical;
        }
    }
    let named = path.is_some();
    shell.next.set(tab.id);
    if let Some(draft) = &tab.draft {
        let pinned = path.as_deref().and_then(|path| FileSource::open(path).ok());
        let (source, restored_named) = match (path.as_ref(), pinned) {
            (Some(path), Some(file))
                if (super::large_file::LARGE_BYTES..=MAX_EDIT_BYTES).contains(&file.len)
                    && draft.metadata.disk_sha256.is_some() =>
            {
                check_recovery_text_size(&draft.text)?;
                shell.open_large(
                    path.clone(),
                    Arc::new(file),
                    None,
                    Some(tab.view.clone()),
                    Some(draft.clone()),
                );
                return Ok(true);
            }
            (Some(path), Some(file)) => {
                let (prepared, matched) = draft
                    .prepare(
                        &file,
                        path,
                        super::large_file::LARGE_BYTES - 1,
                        &AtomicBool::new(false),
                    )
                    .map_err(|error| error.to_string())?;
                (prepared.attach()?, matched)
            }
            _ => {
                let (format, eol) = draft.metadata.format.restore();
                let source = NativeView::recover_file(
                    draft.text.clone(),
                    format,
                    eol,
                    None,
                    draft.metadata.legacy_wire_sha256,
                )?;
                (source, false)
            }
        };
        if !restored_named {
            path = None;
        }
        if let Some(id) = tab.shared_draft_id.clone() {
            source.bind_shared_draft(id)?;
        }
        tab.view.restore_source(&source);
        let detached = named && path.is_none();
        shell.add_with_mode(source, path, Some(tab.view.rich && !detached));
        if let Some(doc) = shell.primary() {
            tab.view.restore_view(&doc);
            doc.auto_save.protect_revision(doc.source.dirty_revision());
        }
        Ok(!detached)
    } else if let Some(path) = path {
        Ok(shell
            .open_canonical(path, Some(tab.view.clone()), defer_rich)
            .is_ok())
    } else if let Some(blank) = &tab.blank {
        let (format, eol) = blank.restore();
        let source = shell.owner.run(|| NativeView::new_file(format, eol));
        if let Some(id) = tab.shared_draft_id.clone() {
            source.bind_shared_draft(id)?;
        }
        tab.view.restore_source(&source);
        shell.add_with_mode(source, None, Some(false));
        if let Some(doc) = shell.primary() {
            tab.view.restore_view(&doc);
        }
        Ok(true)
    } else {
        Ok(true)
    }
}

pub(super) fn apply_scroll(doc: &Document, rich: bool) {
    let Some((mode, x, y)) = doc.retained_scroll.get() else {
        return;
    };
    if mode != rich {
        return;
    }
    if rich {
        if let Some(editor) = doc.rich_reference.api::<RichEditorApi>() {
            editor.set_scroll_top(y);
            doc.retained_scroll.set(None);
        }
    } else if let Some(editor) = doc.reference.api::<EditorApi>() {
        editor.set_scroll_offset(point(px(x), px(y)));
        doc.retained_scroll.set(None);
    }
}

#[cfg(test)]
#[path = "session_recovery/closed_tab_tests.rs"]
mod closed_tab_tests;

#[cfg(test)]
#[path = "recovery_save_copy_tests.rs"]
mod save_copy_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{ApproxTextEngine, Core, Size, element::Root};

    thread_local! {
        static RECOVERY_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        static STARTUP_ROOT_DONE: Cell<bool> = const { Cell::new(false) };
        static UNTITLED_SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    }

    #[test]
    fn persisted_draft_metadata_keeps_the_previous_json_shape() {
        let utf8 = serde_json::json!({
            "text": "甲\r\n乙\n",
            "encoding": "utf-8",
            "bom": true,
            "eol": "CRLF",
            "disk_sha256": null
        });
        let legacy_wire_sha256 = digest(b"\x80\r\n");
        let legacy = serde_json::json!({
            "text": "\u{20ac}\r\n",
            "encoding": "gb18030",
            "bom": false,
            "eol": "CRLF",
            "disk_sha256": digest(b"\xa2\xe3\r\n"),
            "legacy_wire_sha256": legacy_wire_sha256,
            "shared_save_identity": (7u64, [12u8; 16])
        });
        for (old, spelling) in [(utf8, None), (legacy, Some(legacy_wire_sha256))] {
            let draft: Draft = serde_json::from_value(old.clone()).unwrap();
            assert_eq!(draft.text.as_ref(), old["text"].as_str().unwrap());
            assert_eq!(draft.metadata.legacy_wire_sha256, spelling);
            assert_eq!(serde_json::to_value(draft).unwrap(), old);
        }
    }

    fn queued_draft(dir: &Path, id: &str) -> Option<RecoveryStartup> {
        claim_child(dir, &RecoveryChild::Draft(id.to_owned())).unwrap()
    }

    #[test]
    fn native_replacement_defers_automatic_children_until_the_platform_wait() {
        use crate::workspace::parse_gui_args;
        for child in [
            RecoveryChild::Draft("301".into()),
            RecoveryChild::Recent("302".into()),
        ] {
            let parsed = parse_gui_args([child.argument().into()]).unwrap();
            assert_eq!(
                Launch::restart_mode(parsed.clone(), None),
                StartupMode::Automatic(child)
            );
            let launch = Launch::prepare_for(parsed, Some(123))
                .unwrap()
                .expect("must reach platform wait");
            assert_eq!(launch.mode, StartupMode::RestoreAll);
            assert!(launch.prepared.lock().unwrap().is_none());
        }
        for args in [
            vec!["--texzi-restore-window=301"],
            vec!["--texzi-restore-window=draft:301", "notes.md"],
            vec![NEW_WINDOW],
            vec!["--workspace", "folder"],
        ] {
            let parsed = parse_gui_args(args.into_iter().map(OsString::from)).unwrap();
            let launch = Launch::prepare_for(parsed.clone(), Some(123))
                .unwrap()
                .unwrap();
            assert_eq!(launch.mode, parsed);
            assert!(launch.prepared.lock().unwrap().is_none());
        }
    }

    #[test]
    fn queued_draft_rechecks_the_current_record_without_releasing_its_lock() {
        let dir = std::env::temp_dir().join(format!(
            "texzi-auto-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("301.json");
        let mut rec = record(recovery_tab(&dir.join("a.txt"), b"saved"));
        fs::write(&path, serde_json::to_vec(&rec).unwrap()).unwrap();
        let live = queued_draft(&dir, "301").unwrap();
        assert!(live.record.as_ref().unwrap().tabs[0].draft.is_some());
        assert!(Disk::claim(&dir, "301").unwrap().is_none());
        assert!(
            queued_draft(&dir, "301").is_none(),
            "locked draft started another window"
        );
        drop(live);
        rec.tabs[0].archived = Some(ArchivedDraft {
            preview_id: 11,
            reason: "closed".into(),
        });
        fs::write(&path, serde_json::to_vec(&rec).unwrap()).unwrap();
        assert!(queued_draft(&dir, "301").is_none());
        rec.tabs[0].archived = None;
        rec.tabs[0].draft = None;
        fs::write(&path, serde_json::to_vec(&rec).unwrap()).unwrap();
        assert!(queued_draft(&dir, "301").is_none());
        assert!(
            select_startup(&dir, &StartupMode::RestoreWindow("301".into()), true)
                .unwrap()
                .record
                .is_some()
        );
        fs::remove_file(path).unwrap();
        assert!(queued_draft(&dir, "301").is_none());
        fs::remove_file(dir.join("301.lock")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn inaccessible_sibling_does_not_abort_recovery_or_the_update_lease() {
        let dir = std::env::temp_dir().join(format!(
            "texzi-sibling-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        for id in 1..=5 {
            let mut rec = record(recovery_tab(&dir.join("a.txt"), b"saved"));
            if id <= 2 {
                rec.tabs[0].draft = None;
            }
            rec.last_active_ns = Some(10 - id);
            fs::write(
                dir.join(format!("{id}.json")),
                serde_json::to_vec(&rec).unwrap(),
            )
            .unwrap();
        }
        fs::create_dir(dir.join("5.lock")).unwrap();
        let (selected, claimed) = select_recent(&dir, Some("2")).unwrap();
        assert!(claimed && selected.disk.path.ends_with("1.json"));
        assert_eq!(
            selected
                .other_windows
                .iter()
                .map(RecoveryChild::id)
                .collect::<Vec<_>>(),
            ["3", "4"]
        );
        assert!(Disk::claim(&dir, "2").unwrap().is_none());
        drop(selected);
        fs::remove_dir(dir.join("5.lock")).unwrap();
        fs::remove_file(dir.join("5.json")).unwrap();
        let _owner = Disk::claim(&dir, "1").unwrap().unwrap();
        let (selected, claimed) = select_recent(&dir, Some("3")).unwrap();
        assert!(claimed && selected.disk.path.ends_with("3.json"));
        assert_eq!(
            selected.other_windows,
            [RecoveryChild::Draft("4".into())],
            "a clean runner-up must not reopen"
        );
        drop((_owner, selected));
        for id in 1..=4 {
            for suffix in ["lock", "json"] {
                fs::remove_file(dir.join(format!("{id}.{suffix}"))).unwrap();
            }
        }
        fs::remove_dir(&dir).unwrap();
        assert!(select_recent(&dir, None).is_err());
    }

    #[test]
    fn latest_activation_and_live_drafts_survive_restart_without_reopening_history() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("texzi-activity-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        // Clean A was active last. B's checkpoint is newer. C and D have live drafts.
        let mut original = Vec::new();
        for (id, active) in [
            ("101", 50),
            ("102", 20),
            ("103", 30),
            ("104", 40),
            ("105", 10),
            ("106", 70),
            ("107", 80),
        ] {
            let mut tab = recovery_tab(&dir.join(id), b"saved");
            match id {
                "101" | "102" => tab.draft = None,
                "104" => tab.path = None,
                "105" | "106" | "107" => {
                    if id == "107" {
                        tab.draft = None;
                    }
                    tab.archived = Some(ArchivedDraft {
                        preview_id: 10,
                        reason: "closed".into(),
                    })
                }
                _ => {}
            }
            let mut rec = record(tab);
            if id == "105" || id == "104" {
                let mut extra = recovery_tab(&dir.join("extra"), b"saved");
                extra.id = rec.tabs[0].id + 1;
                if id == "105" {
                    extra.draft = None;
                } else {
                    extra.archived = Some(ArchivedDraft {
                        preview_id: 11,
                        reason: "closed".into(),
                    });
                }
                rec.tabs.push(extra);
            }
            let mut data = serde_json::to_value(rec).unwrap();
            data["last_active_ns"] = active.into();
            let path = dir.join(format!("{id}.json"));
            let bytes = serde_json::to_vec(&data).unwrap();
            fs::write(&path, &bytes).unwrap();
            original.push((path, bytes));
        }
        for update in [
            None,
            Some("101"),
            Some("102"),
            Some("103"),
            Some("105"),
            Some("106"),
            Some("107"),
            Some("999"),
        ] {
            let (result, claimed) =
                select_application_startup(&dir, &StartupMode::RestoreAll, true, update).unwrap();
            let first = result.disk.path.file_stem().unwrap().to_str().unwrap();
            let mut ids = vec![first];
            ids.extend(result.other_windows.iter().map(RecoveryChild::id));
            ids.sort_unstable();
            assert_eq!(ids, ["101", "103", "104"], "update={update:?}");
            assert_eq!(
                claimed,
                matches!(update, Some("101" | "102" | "103" | "105" | "106"))
            );
            assert_eq!(first, if update == Some("103") { "103" } else { "101" });
            if let Some(id @ ("102" | "105" | "106")) = update {
                assert!(Disk::claim(&dir, id).unwrap().is_none());
            }
            for queued in result.other_windows {
                let id = queued.id();
                assert_eq!(matches!(queued, RecoveryChild::Recent(_)), id == "101");
                let child = claim_child(&dir, &queued).unwrap().unwrap();
                assert!(child.other_windows.is_empty());
                let restored = child.record.unwrap();
                if id != "101" {
                    assert_eq!(
                        restored.tabs[0].draft.as_ref().unwrap().text.as_ref(),
                        "private draft\r\nsecond\n"
                    );
                }
                assert!(claim_recovery_window(&dir, &id).unwrap().is_none());
            }
        }
        let (blank, claimed) =
            select_application_startup(&dir, &StartupMode::RestoreAll, false, Some("106")).unwrap();
        assert!(claimed && blank.record.is_none() && blank.other_windows.is_empty());
        assert!(Disk::claim(&dir, "106").unwrap().is_none());
        let blank_lock = blank.disk.path.with_extension("lock");
        drop(blank);
        fs::remove_file(blank_lock).unwrap();
        let held = Disk::claim(&dir, "103").unwrap().unwrap();
        let (result, claimed) =
            select_application_startup(&dir, &StartupMode::RestoreAll, true, Some("103")).unwrap();
        assert!(!claimed);
        assert_eq!(result.other_windows, [RecoveryChild::Draft("104".into())]);
        drop((held, result));
        for (path, bytes) in original {
            assert_eq!(fs::read(&path).unwrap(), bytes);
            fs::remove_file(path.with_extension("lock")).unwrap();
            fs::remove_file(path).unwrap();
        }
        let _ = fs::remove_file(dir.join("999.lock"));
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn an_explicit_window_owns_its_recovery_and_never_claims_old_drafts() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("texzi-startup-{nonce}"));
        fs::create_dir(&directory).unwrap();

        let old_id = "401";
        let old_path = directory.join("401.json");
        let mut old = record(recovery_tab(&directory.join("A").join("old.txt"), b"A"));
        old.folder = Some(LocalPath::from_path(&directory.join("A")));
        let old_bytes = serde_json::to_vec(&old).unwrap();
        fs::write(&old_path, &old_bytes).unwrap();

        let taskbar = select_startup(&directory, &StartupMode::TaskbarBlitz, true).unwrap();
        assert!(taskbar.record.is_none());
        assert!(taskbar.other_windows.is_empty());
        assert_ne!(&taskbar.disk.path, &old_path);
        assert!(!directory.join("401.lock").exists());
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
        let blitz_lock = taskbar.disk.path.with_extension("lock");
        drop(taskbar);
        fs::remove_file(blitz_lock).unwrap();

        let startup = StartupMode::Explicit(crate::workspace::StartupLaunchRequest {
            workspace: Some(directory.join("B")),
            ..Default::default()
        });
        let current = select_startup(&directory, &startup, true).unwrap();
        assert!(current.record.is_none());
        assert!(current.other_windows.is_empty());
        assert_ne!(&current.disk.path, &old_path);
        assert!(!directory.join("401.lock").exists());
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);

        let new_id = current
            .disk
            .path
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let mut new = record(recovery_tab(&directory.join("B").join("new.txt"), b"B"));
        new.folder = Some(LocalPath::from_path(&directory.join("B")));
        new.tabs[0].draft.as_mut().unwrap().text = "draft of B".into();
        current.disk.update(1, || Ok(Some(new.clone()))).unwrap();
        drop(current);

        let restarted = select_startup(&directory, &StartupMode::RestoreAll, true).unwrap();
        let first_id = restarted.disk.path.file_stem().unwrap().to_str().unwrap();
        let mut expected_ids = vec![old_id, &new_id];
        let mut actual_ids = vec![first_id];
        actual_ids.extend(restarted.other_windows.iter().map(RecoveryChild::id));
        expected_ids.sort_unstable();
        actual_ids.sort_unstable();
        assert_eq!(actual_ids, expected_ids);
        let first = restarted.record.as_ref().unwrap();
        assert!(first == if first_id == old_id { &old } else { &new });
        drop(restarted);

        for (id, expected) in [(old_id, old), (&new_id, new)] {
            let targeted =
                select_startup(&directory, &StartupMode::RestoreWindow(id.to_owned()), true)
                    .unwrap();
            assert!(targeted.record.as_ref().is_some_and(|got| got == &expected));
            assert!(targeted.other_windows.is_empty());
            drop(targeted);
            fs::remove_file(directory.join(format!("{id}.json"))).unwrap();
            fs::remove_file(directory.join(format!("{id}.lock"))).unwrap();
        }
        fs::remove_dir(directory).unwrap();
    }

    #[derive(Clone, PartialEq, Props)]
    struct StartupRootProps {
        base: String,
    }

    #[component]
    fn StartupRootFixture(props: StartupRootProps) -> impl IntoElement {
        let base = PathBuf::from(props.base);
        let root = base.join("中文 工程");
        let source = root.join("坐标.txt");
        let shell = Shell::new();
        shell.open_launch_request(&crate::workspace::StartupLaunchRequest {
            workspace: Some(root.clone()),
            goto: Some(crate::workspace::GotoRequest {
                path: source.clone(),
                line: 1,
                column: 3,
            }),
            ..Default::default()
        });
        let canonical_root = root.canonicalize().unwrap();
        assert_eq!(shell.root.get().as_ref(), Some(&canonical_root));
        assert_eq!(shell.docs.with(Vec::len), 1);
        let doc = shell.current().unwrap();
        assert_eq!(
            doc.source.snapshot().unwrap().selections.ranges,
            vec![(4, 4)]
        );
        assert!(!doc.displayed_rich());
        assert_eq!(fs::read_to_string(&source).unwrap(), "a\u{2028}b\n尾");

        let unavailable = base.join("移走的根");
        let mut saved = record(recovery_tab(&source, "a\u{2028}b\n尾".as_bytes()));
        saved.folder = Some(LocalPath::from_path(&unavailable));
        restore(&shell, saved);
        assert!(shell.root.get().is_none());
        let failure = shell.failed_root.get().unwrap();
        assert_eq!(failure.path, unavailable);
        assert!(failure.recovered);
        assert_eq!(shell.recovery_workspace_path().as_ref(), Some(&unavailable));
        let ((persisted, _), _) = collect(&shell, true);
        assert_eq!(
            persisted.folder.as_ref().map(LocalPath::to_path),
            Some(unavailable.clone())
        );
        assert!(shell.current().unwrap().needs_close_confirmation());

        fs::create_dir(&unavailable).unwrap();
        shell.load_window_workspace(&unavailable, true);
        assert!(shell.failed_root.get().is_none());
        let canonical_recovered = unavailable.canonicalize().unwrap();
        assert_eq!(shell.root.get().as_ref(), Some(&canonical_recovered));
        assert!(shell.current().unwrap().needs_close_confirmation());

        let expanded = canonical_recovered.join("保持展开");
        shell.expanded.set(vec![expanded.clone()]);
        shell.open_folder(&source);
        assert_eq!(shell.root.get().as_ref(), Some(&canonical_recovered));
        assert_eq!(shell.expanded.get(), vec![expanded]);
        assert!(shell.current().unwrap().needs_close_confirmation());
        STARTUP_ROOT_DONE.set(true);
        view()
    }

    #[test]
    fn launch_goto_and_unavailable_recovery_preserve_document_and_workspace_ownership() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("texzi-root-{nonce}"));
        let root = base.join("中文 工程");
        fs::create_dir_all(&root).unwrap();
        let source = root.join("坐标.txt");
        fs::write(&source, "a\u{2028}b\n尾").unwrap();
        let props = StartupRootProps {
            base: base.to_str().unwrap().to_owned(),
        };
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        let mut environment = Environment::default();
        environment.os = nsh_core::platform::Os::Windows;
        environment.window = Size {
            width: px(800.0),
            height: px(600.0),
        };
        core.set_environment(environment);
        core.mount_root(&Root::new::<StartupRootFixture>(move || props.clone()));
        core.run_component_tasks();
        let _ = core.commit();
        assert!(STARTUP_ROOT_DONE.get());
        drop(core);
        fs::remove_file(source).unwrap();
        fs::remove_dir(root).unwrap();
        fs::remove_dir(base.join("移走的根")).unwrap();
        fs::remove_dir(base).unwrap();
    }

    pub(super) fn recovery_tab(path: &Path, bytes: &[u8]) -> Tab {
        Tab {
            id: 4,
            path: Some(LocalPath::from_path(path)),
            view: EditorView {
                rich: false,
                wrap: Some(true),
                tabs: Some(8),
                selection: Some((vec![(2, 6)], 0)),
                scroll: Some((0.0, 20.0)),
                zoom_percent: None,
                reading_anchor: None,
                reading_place: None,
            },
            draft: Some(Draft {
                text: "private draft\r\nsecond\n".into(),
                metadata: DraftMetadata {
                    format: FilePreference {
                        encoding: "utf-8".into(),
                        bom: false,
                        eol: "LF".into(),
                    },
                    disk_sha256: Some(digest(bytes)),
                    legacy_wire_sha256: None,
                    shared_save_identity: None,
                },
            }),
            blank: None,
            shared_draft_id: None,
            archived: None,
        }
    }

    pub(super) fn record(tab: Tab) -> WindowRecord {
        WindowRecord {
            last_active_ns: None,
            version: 1,
            folder: None,
            sidebar: true,
            sidebar_width: 240.0,
            toolbox_width: None,
            placement: None,
            active: tab.id,
            tabs: vec![tab],
            split: None,
        }
    }

    #[derive(Clone, PartialEq, Props)]
    struct UntitledRecoveryProps {
        layout: String,
        named_path: String,
        mixed: bool,
    }

    #[component]
    fn UntitledRecoveryFixture(props: UntitledRecoveryProps) -> impl IntoElement {
        let shell = Shell::new();
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some(props.layout.into()))
        );
        let mut named = recovery_tab(Path::new(&props.named_path), b"named text");
        named.draft = None;
        let mut saved = record(named.clone());
        if props.mixed {
            let blank = |id| Tab {
                id,
                path: None,
                blank: Some(FilePreference::capture(
                    Format {
                        encoding: Encoding::Utf8,
                        bom: false,
                    },
                    Eol::Lf,
                )),
                view: EditorView {
                    selection: None,
                    ..named.view.clone()
                },
                ..named.clone()
            };
            // The tab strip was reordered independently of creation.
            saved.tabs = vec![blank(9), named.clone(), blank(2)];
            saved.active = 2;
        } else {
            saved.tabs.clear();
            saved.active = 0;
        }
        restore(&shell, saved);
        UNTITLED_SHELL.set(Some(shell.clone()));
        super::super::render_shell(shell)
    }

    #[test]
    fn restored_untitled_names_share_the_creation_order_in_both_layouts() {
        use super::super::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{AccessibilityRole, MountItem, element::Environment};
        use std::collections::BTreeMap;

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("texzi-untitled-recovery-{nonce}"));
        fs::create_dir(&directory).unwrap();
        let named = directory.join("named.txt");
        fs::write(&named, b"named text").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        for layout in ["modern", "bookshelf"] {
            for mixed in [false, true] {
                let size = Size::new(px(960.0), px(640.0));
                let mut core = Core::new(ApproxTextEngine, size);
                core.set_task_runtime(runtime.handle().clone());
                core.set_environment(Environment {
                    os: nsh_core::platform::Os::Windows,
                    window: size,
                    ..Default::default()
                });
                let props = UntitledRecoveryProps {
                    layout: layout.into(),
                    named_path: named.to_str().unwrap().into(),
                    mixed,
                };
                core.mount_root(&Root::new::<UntitledRecoveryFixture>(move || props.clone()));
                let mut labels = BTreeMap::new();
                settle_layout(&mut core, |item| match item {
                    MountItem::ViewProps { id, props } => {
                        labels.insert(id, (props.accessibility.role, props.accessibility.label));
                    }
                    MountItem::AccessibilityLabel { id, label } => {
                        if let Some((_, current)) = labels.get_mut(&id) {
                            *current = label;
                        }
                    }
                    MountItem::Delete { id } => {
                        labels.remove(&id);
                    }
                    _ => {}
                });
                let mut expected = vec![(AccessibilityRole::Text, "未命名-1")];
                if layout == "modern" {
                    expected.push((AccessibilityRole::Button, "未命名-1（未落盘）"));
                }
                for (role, label) in expected {
                    assert!(
                        labels.iter().any(|(&id, (found_role, found_label))| {
                            *found_role == role
                                && found_label.as_deref() == Some(label)
                                && core.measure(id).is_some()
                        }),
                        "{layout} {mixed}: missing mounted {label}"
                    );
                }
                let shell = UNTITLED_SHELL.take().unwrap();
                inspect(&mut core, move || {
                    let current = shell.primary().unwrap();
                    assert_eq!(current.id, if mixed { 2 } else { 1 });
                    assert!(current.path.get().is_none());
                    assert_eq!(current.name(), "未命名-1");
                    assert!(
                        super::super::save_status::window_title(&shell).starts_with("未命名-1")
                    );
                    if mixed {
                        assert_eq!(
                            shell.docs.with(|docs| docs
                                .iter()
                                .map(|doc| (doc.id, doc.name()))
                                .collect::<Vec<_>>()),
                            [
                                (9, "未命名-2".to_owned()),
                                (4, "named.txt".to_owned()),
                                (2, "未命名-1".to_owned())
                            ]
                        );
                    }
                    shell.add_blank();
                    let new = shell.primary().unwrap();
                    assert_eq!(new.id, if mixed { 10 } else { 2 });
                    assert_eq!(new.name(), if mixed { "未命名-3" } else { "未命名-2" });
                });
            }
        }
        assert_eq!(fs::read(&named).unwrap().as_slice(), b"named text");
        fs::remove_file(named).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[component]
    fn CleanRichRecoveryFixture() -> impl IntoElement {
        let dir = RECOVERY_PATH.with(|slot| slot.take().unwrap());
        let bytes = b"# Heading\n\nrestored paragraph\n";
        let clean = |id, name: &str, anchor| {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            let mut tab = recovery_tab(&path, bytes);
            tab.id = id;
            tab.draft = None;
            tab.view.rich = true;
            tab.view.selection = Some((vec![(12, 12)], 0));
            tab.view.scroll = Some((0.0, 20.0));
            tab.view.zoom_percent = Some(125);
            tab.view.reading_anchor = anchor;
            tab
        };
        let active = clean(4, "active.md", None);
        let anchored = clean(
            5,
            "anchor.md",
            Some(
                super::super::workspace_motion::PortableReadingAnchor::Rich {
                    position: 1,
                    downstream: None,
                    offset: 3.0,
                },
            ),
        );
        let background = clean(6, "background.md", None);
        let mut saved = record(active.clone());
        saved.tabs.extend([anchored, background.clone()]);

        let shell = Shell::new();
        restore(&shell, saved.clone());
        let docs = shell.docs.get();
        assert_eq!(docs.iter().map(|doc| doc.id).collect::<Vec<_>>(), [4, 5, 6]);
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &docs[0]));
        assert!(docs[..2].iter().all(|doc| doc.displayed_rich()));
        let queued = &docs[2];
        assert!(!queued.displayed_rich());
        assert!(queued.restoring_rich.get());
        assert_eq!(queued.pending_mode.get(), Some(true));
        assert_eq!(
            queued.source.current_body().unwrap().to_utf8().as_slice(),
            bytes
        );
        assert!(!queued.needs_close_confirmation());
        let checkpoint = EditorView::capture(queued);
        assert!(checkpoint == background.view);
        shell.activate_primary(queued.id);
        shell.activate_primary(active.id);
        assert!(EditorView::capture(queued) == background.view);
        queued.path.set(None);
        queue_restored_rich(&shell);
        assert!(!queued.restoring_rich.get());
        assert_eq!(queued.pending_mode.get(), None);

        // The missing original active tab leaves the last open tab selected,
        // so that actual first editor still restores rich mode synchronously.
        saved.tabs[0].path = Some(LocalPath::from_path(&dir.join("missing.md")));
        let fallback = Shell::new();
        restore(&fallback, saved);
        let actual = fallback.current().unwrap();
        assert_eq!(actual.id, 6);
        assert!(actual.displayed_rich());
        assert!(!actual.restoring_rich.get());
        assert_eq!(actual.pending_mode.get(), None);
        assert_eq!(actual.retained_scroll.get(), Some((true, 0.0, 20.0)));
        assert_eq!(
            actual.gate.recovery_selection().unwrap().ranges,
            vec![(12, 12)]
        );
        assert_eq!(
            actual.source.current_body().unwrap().to_utf8().as_slice(),
            bytes
        );
        STARTUP_ROOT_DONE.set(true);
        text("")
    }

    #[test]
    fn recovery_defers_only_background_rich_and_preserves_the_actual_first_editor() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("texzi-recovery-rich-{nonce}"));
        fs::create_dir(&directory).unwrap();
        RECOVERY_PATH.with(|slot| slot.replace(Some(directory.clone())));
        STARTUP_ROOT_DONE.set(false);
        let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
        core.mount_root(&Root::new::<CleanRichRecoveryFixture>(|| ()));
        let _ = core.commit();
        assert!(STARTUP_ROOT_DONE.get());
        drop(core);
        fs::remove_dir_all(directory).unwrap();
    }

    #[component]
    fn SharedUntitledRecoveryFixture() -> impl IntoElement {
        let directory = RECOVERY_PATH.with(|slot| slot.take().unwrap());
        let worker = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        NativeView::with_shared_save_profile(&directory, || {
            let before = Shell::new();
            let format = Format {
                encoding: Encoding::Utf8,
                bom: true,
            };
            let dirty = before.add_with_mode(
                NativeView::recover_file(
                    "共享草稿\r\n未提交\n".into(),
                    format,
                    Eol::Lf,
                    None,
                    None,
                )
                .unwrap(),
                None,
                Some(false),
            );
            dirty.source.go_to_line_column(2, 2).unwrap();
            let dirty_id = worker
                .block_on(dirty.source.establish_shared_draft())
                .unwrap();
            let clean =
                before.add_with_mode(NativeView::new_file(format, Eol::CrLf), None, Some(false));
            let clean_id = worker
                .block_on(clean.source.establish_shared_draft())
                .unwrap();
            let ((snapshot, _), bodies) = collect(&before, true);
            let disk = Disk::claim(&directory, "51").unwrap().unwrap();
            write_snapshot(&disk, 1, snapshot, bodies, true).unwrap();
            let snapshot = disk.read().unwrap();
            let dirty_tab = snapshot.tabs.iter().find(|tab| tab.id == dirty.id).unwrap();
            assert_eq!(dirty_tab.shared_draft_id.as_ref(), Some(&dirty_id));
            assert_eq!(
                dirty_tab.draft.as_ref().map(|draft| draft.text.as_ref()),
                Some("共享草稿\r\n未提交\n")
            );
            let clean_tab = snapshot.tabs.iter().find(|tab| tab.id == clean.id).unwrap();
            assert_eq!(clean_tab.shared_draft_id.as_ref(), Some(&clean_id));
            assert!(clean_tab.draft.is_none() && clean_tab.blank.is_some());

            let after = Shell::new();
            restore(&after, snapshot.clone());
            let restored = after.docs.get();
            let restored_dirty = restored.iter().find(|doc| doc.id == dirty.id).unwrap();
            assert_eq!(
                restored_dirty.source.shared_draft_id().as_ref(),
                Some(&dirty_id)
            );
            assert!(
                restored_dirty.path.get().is_none() && restored_dirty.needs_close_confirmation()
            );
            assert_eq!(restored_dirty.source.recovery_format().0, format);
            assert_eq!(
                restored_dirty.source.current_body().unwrap().to_utf8(),
                dirty.source.current_body().unwrap().to_utf8()
            );
            assert_eq!(
                restored_dirty.gate.recovery_selection(),
                dirty.gate.recovery_selection()
            );
            let restored_clean = restored.iter().find(|doc| doc.id == clean.id).unwrap();
            assert_eq!(
                restored_clean.source.shared_draft_id().as_ref(),
                Some(&clean_id)
            );
            assert!(
                restored_clean.path.get().is_none() && !restored_clean.needs_close_confirmation()
            );
            assert_eq!(
                restored_clean.source.current_body().unwrap().default_eol(),
                Eol::CrLf
            );

            let unavailable = Shell::new();
            let session = Rc::new(Session::new(disk.clone()));
            *unavailable.session.borrow_mut() = Some(session.clone());
            let mut unregistered = dirty_tab.clone();
            unregistered.shared_draft_id = Token::parse(&"0".repeat(64));
            restore(&unavailable, record(unregistered.clone()));
            assert!(
                unavailable
                    .docs
                    .with(|docs| docs.iter().all(|doc| !doc.needs_close_confirmation()))
            );
            assert!(*session.retained.borrow() == vec![unregistered]);
            assert_eq!(disk.read().unwrap().tabs.len(), 2);
        });
        STARTUP_ROOT_DONE.set(true);
        text("")
    }

    #[test]
    fn recovery_preserves_dirty_and_clean_shared_untitled_identities() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("texzi-shared-untitled-recovery-{nonce}"));
        fs::create_dir(&directory).unwrap();
        RECOVERY_PATH.with(|slot| slot.replace(Some(directory.clone())));
        STARTUP_ROOT_DONE.set(false);
        let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
        core.mount_root(&Root::new::<SharedUntitledRecoveryFixture>(|| ()));
        let _ = core.commit();
        assert!(STARTUP_ROOT_DONE.get());
        drop(core);
        fs::remove_dir_all(directory).unwrap();
    }

    #[component]
    fn RecoveryFixture() -> impl IntoElement {
        let directory = RECOVERY_PATH.with(|slot| slot.borrow_mut().take()).unwrap();
        let path = directory.join("named.txt");
        let disk = Disk::claim(&directory, "410").unwrap().unwrap();
        let initial = recovery_tab(&path, b"published");
        disk.update(1, || Ok(Some(record(initial.clone()))))
            .unwrap();
        let restored = Shell::new();
        restore(&restored, disk.read().unwrap());
        let tab = restored.current().unwrap();
        assert_eq!(tab.id, 4);
        assert_eq!(
            tab.path.get().as_deref(),
            Some(path.canonicalize().unwrap().as_path())
        );
        assert_eq!(
            tab.source.snapshot().unwrap().selections.ranges,
            vec![(2, 6)]
        );
        assert_eq!(restored.tab_size(&tab), 8);
        assert!(tab.source.is_dirty().unwrap());
        assert_eq!(
            tab.source.current_body().unwrap().to_utf8(),
            b"private draft\r\nsecond\n"
        );
        assert_eq!(fs::read(&path).unwrap(), b"published");

        let blank_format = Format {
            encoding: Encoding::Utf16Be,
            bom: true,
        };
        restored.add(NativeView::new_file(blank_format, Eol::Lf), None);
        let blank = restored.current().unwrap();
        blank.tab_size.set(Some(8));
        let ((metadata, _), _) = collect(&restored, false);
        let blank_record = metadata
            .tabs
            .into_iter()
            .find(|entry| entry.id == blank.id)
            .unwrap();
        assert!(blank_record.draft.is_none() && blank_record.blank.is_some());
        let mut with_blank = disk.read().unwrap();
        with_blank.active = blank.id;
        with_blank.tabs.push(blank_record);
        restore(&restored, with_blank);
        let blank = restored.current().unwrap();
        assert!(blank.path.get().is_none() && !blank.source.is_dirty().unwrap());
        assert_eq!(restored.tab_size(&blank), 8);
        assert_eq!(blank.source.recovery_format().0, blank_format);
        assert_eq!(blank.source.current_body().unwrap().default_eol(), Eol::Lf);

        fs::write(&path, b"changed elsewhere").unwrap();
        restore(&restored, disk.read().unwrap());
        let tab = restored.current().unwrap();
        assert!(tab.path.get().is_none());
        assert!(tab.source.is_dirty().unwrap());
        assert_eq!(tab.source.text().unwrap(), "private draft\nsecond\n");
        assert_eq!(fs::read(&path).unwrap(), b"changed elsewhere");

        tab.source.set_composing(true);
        restored.add_blank();
        let independent = restored.current().unwrap();
        let snapshot = independent.source.snapshot().unwrap();
        independent
            .source
            .edit(
                snapshot.revision,
                snapshot.view_epoch,
                vec![(0..0, "other tab".into())],
                ExternalSelections {
                    ranges: vec![(9, 9)],
                    primary: 0,
                },
                nsh_base::editor::ExternalEditKind::Typing,
            )
            .unwrap();
        let (_, captured) = collect(&restored, true);
        assert_eq!(captured.len(), 2);
        assert!(
            captured.iter().any(
                |(id, capture)| *id == independent.id && capture.body.to_utf8() == b"other tab"
            )
        );
        assert!(
            captured.iter().any(|(id, capture)| *id == tab.id
                && capture.body.to_utf8() == b"private draft\r\nsecond\n")
        );
        tab.source.set_composing(false);

        let session = Rc::new(Session::new(disk.clone()));
        session.sequence.set(1);
        *restored.session.borrow_mut() = Some(session);
        assert!(
            restored
                .settings
                .apply(settings::RESTORE, None, Some(false.into()))
        );
        finish(&restored, false).unwrap();
        assert_eq!(disk.read().unwrap().tabs.len(), 1);
        let recovery = restored.session.borrow().clone().unwrap();
        recovery.writing.set(true);
        let obstructed = disk.path.with_extension("tmp");
        fs::create_dir(&obstructed).unwrap();
        assert!(remove_closed_tab(&restored, 4).is_err());
        assert!(!recovery.writing.get());
        assert!(tab.source.is_dirty().unwrap());
        assert_eq!(disk.read().unwrap().tabs.len(), 1);
        fs::remove_dir(&obstructed).unwrap();
        remove_closed_tab(&restored, 4).unwrap();
        assert!(disk.read().unwrap().tabs.is_empty());
        disk.update(1, || Ok(Some(record(initial)))).unwrap();
        assert!(
            disk.read().unwrap().tabs.is_empty(),
            "a stale checkpoint must not restore a discarded tab"
        );

        *restored.session.borrow_mut() = None;
        drop(recovery);
        drop(disk);
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("410.json")).unwrap();
        fs::remove_file(directory.join("410.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
        text("")
    }

    #[test]
    fn recovery_restores_a_dirty_draft_and_never_overwrites_an_external_edit() {
        let directory =
            std::env::temp_dir().join(format!("texzi-recovery-test-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("named.txt"), b"published").unwrap();
        RECOVERY_PATH.with(|slot| *slot.borrow_mut() = Some(directory));
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        core.mount_root(&Root::new::<RecoveryFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
    }

    #[test]
    fn shared_recovery_requires_the_same_file_even_when_replacement_bytes_match() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("texzi-shared-recovery-{nonce}"));
        fs::create_dir(&root).unwrap();
        RECOVERY_PATH.with(|slot| *slot.borrow_mut() = Some(root.clone()));
        let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
        core.mount_root(&Root::new::<SharedRecoveryFixture>(|| ()));
        let _ = core.commit();
        drop(core);
        fs::remove_dir_all(root).unwrap();
    }

    #[component]
    fn SharedRecoveryFixture() -> impl IntoElement {
        let root = RECOVERY_PATH.with(|slot| slot.borrow_mut().take()).unwrap();
        let worker = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let original = b"same on disk\r\n";
        let path = root.join("published.md");
        fs::write(&path, original).unwrap();
        let path = path.canonicalize().unwrap();
        NativeView::with_shared_save_profile(&root, || {
            let mut tab = recovery_tab(&path, original);
            let draft = tab.draft.as_mut().unwrap();
            let expected = draft.text.clone();
            let (prepared, named) = draft
                .prepare(
                    &FileSource::open(&path).unwrap(),
                    &path,
                    MAX_EDIT_BYTES,
                    &AtomicBool::new(false),
                )
                .unwrap();
            assert!(named, "the ordinary saved draft is still a named document");
            let original_view = prepared.attach().unwrap();
            worker
                .block_on(original_view.activate_shared_save(&path))
                .unwrap();
            let guard = original_view.shared_save_baseline(&path).unwrap().unwrap();
            draft.metadata.shared_save_identity = Some((guard.volume, guard.file));
            let tab: Tab = serde_json::from_slice(&serde_json::to_vec(&tab).unwrap()).unwrap();
            drop(original_view);

            let displaced = root.join("displaced.md");
            fs::rename(&path, &displaced).unwrap();
            fs::write(&path, original).unwrap();
            assert_ne!(
                FileSource::open(&path).unwrap().save_identity().unwrap(),
                guard
            );
            let detached = Shell::new();
            assert!(!restore_tab(&detached, &tab, false).unwrap());
            let restored = detached.primary().unwrap();
            assert!(restored.path.get().is_none());
            assert!(restored.source.is_dirty().unwrap());
            assert!(!restored.source.has_disk_baseline());
            assert_eq!(
                restored.source.current_body().unwrap().to_utf8(),
                expected.as_bytes()
            );
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::read(&displaced).unwrap(), original);

            fs::remove_file(&path).unwrap();
            fs::rename(&displaced, &path).unwrap();
            let named = Shell::new();
            assert!(restore_tab(&named, &tab, false).unwrap());
            let restored = named.primary().unwrap();
            assert_eq!(restored.path.get().as_deref(), Some(path.as_path()));
            assert_eq!(
                restored.source.snapshot().unwrap().selections.ranges,
                [(2, 6)]
            );
            assert!(restored.source.is_dirty().unwrap());
            assert_eq!(
                restored.source.shared_save_baseline(&path).unwrap(),
                Some(guard)
            );
            worker
                .block_on(restored.source.save_file(path.clone(), true, false))
                .unwrap();
            assert!(!restored.source.is_dirty().unwrap());
            assert_eq!(fs::read(&path).unwrap(), expected.as_bytes());
            let published = FileSource::open(&path).unwrap().save_identity().unwrap();
            assert_ne!(published, guard);
            assert_eq!(
                restored.source.shared_save_baseline(&path).unwrap(),
                Some(published)
            );
        });
        text("")
    }

    #[component]
    fn RetainedDraftFixture() -> impl IntoElement {
        let directory = RECOVERY_PATH.with(|slot| slot.borrow_mut().take()).unwrap();
        let path = directory.join("named.txt");
        let disk = Disk::claim(&directory, "411").unwrap().unwrap();
        let mut original_tab = recovery_tab(&path, b"previous disk");
        // 2,000,000 LF boundaries add an empty final line.
        original_tab.draft.as_mut().unwrap().text = "a\n".repeat(2_000_000).into();
        disk.update(1, || Ok(Some(record(original_tab.clone()))))
            .unwrap();
        let restored = Shell::new();
        let session = Rc::new(Session::new(disk.clone()));
        session.sequence.set(1);
        *restored.session.borrow_mut() = Some(session.clone());
        restore(&restored, disk.read().unwrap());

        assert!(
            !restored
                .docs
                .with(|docs| docs.iter().any(|doc| doc.id == original_tab.id))
        );
        assert!(restored.notice.get().contains("2000000 行"));
        assert!(restored.notice.get().contains("411.json"));
        assert_eq!(fs::read(&path).unwrap(), b"published");
        assert!(PreparedFile::check_recovery_size(MAX_EDIT_BYTES as usize + 1).is_err());

        let doc = restored.current().unwrap();
        doc.pending_mode.set(Some(true));
        assert!(!doc.displayed_rich());
        assert!(EditorView::capture(&doc).rich);
        assert!(EditorView::for_pending(true, None).rich);
        assert!(!EditorView::for_pending(false, Some(&EditorView::capture(&doc))).rich);

        let ((checkpoint_record, _), bodies) = collect(&restored, true);
        assert!(bodies.is_empty());
        assert!(checkpoint_record.tabs == vec![original_tab.clone()]);
        disk.update(2, || Ok(Some(checkpoint_record))).unwrap();
        session.sequence.set(2);
        finish(&restored, false).unwrap();
        assert!(disk.read().unwrap().tabs == vec![original_tab]);
        assert_eq!(fs::read(&path).unwrap(), b"published");

        *restored.session.borrow_mut() = None;
        drop(session);
        drop(disk);
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("411.json")).unwrap();
        fs::remove_file(directory.join("411.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
        text("")
    }

    #[test]
    fn an_over_limit_draft_is_kept_by_checkpoint_and_graceful_close() {
        let directory =
            std::env::temp_dir().join(format!("texzi-recovery-over-limit-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("named.txt"), b"published").unwrap();
        RECOVERY_PATH.with(|slot| *slot.borrow_mut() = Some(directory));
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        core.mount_root(&Root::new::<RetainedDraftFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
    }

    #[component]
    fn AsyncArchiveFixture() -> impl IntoElement {
        let dir = RECOVERY_PATH.with(|slot| slot.borrow_mut().take()).unwrap();
        let path = dir.join("named.txt");
        let disk = Disk::claim(&dir, "412").unwrap().unwrap();
        let mut original = recovery_tab(&path, b"published");
        original.draft.as_mut().unwrap().text = "a\n".repeat(2_000_000).into();
        disk.update(1, || Ok(Some(record(original.clone()))))
            .unwrap();
        let shell = Shell::new();
        let session = Rc::new(Session::new(disk.clone()));
        session.sequence.set(1);
        *shell.session.borrow_mut() = Some(session.clone());
        shell.next.set(original.id + 1);

        let file = Arc::new(FileSource::open(&path).unwrap());
        let draft = original.draft.clone().unwrap();
        let Err(PrepareError::RecoveryLimit(reason)) =
            draft.prepare(&file, &path, MAX_EDIT_BYTES, &AtomicBool::new(false))
        else {
            panic!("the async worker must report a typed recovery limit");
        };
        let reader = super::super::large_file::LargeFile::new(
            path.clone(),
            file,
            false,
            Some(original.view.clone()),
            Some(draft.clone()),
            super::super::large_file::PagingSettings::for_shell(&shell),
        );
        let preview = shell.make_document(
            original.id,
            NativeView::reader_placeholder(),
            Some(path.clone()),
            Some(reader.clone()),
            false,
        );
        shell.show_new(preview.clone());
        assert!(preview.needs_close_confirmation());
        assert!(
            shell
                .settings
                .apply(settings::RESTORE, None, Some(false.into()))
        );
        reader.finish_recovery_limit(&shell, &preview, &reason);
        reader.finish_recovery_limit(&shell, &preview, &reason);
        assert!(!preview.needs_close_confirmation());
        assert!(!preview.editable_body_ready());
        assert!(reader.restored_draft.get().is_none());
        assert_eq!(session.retained.borrow().len(), 1);
        assert!(
            archive_location(&shell, original.id)
                .is_some_and(|entry| entry.state == ArchiveState::Unavailable)
        );
        let ((checkpoint_record, _), bodies) = collect(&shell, false);
        assert!(bodies.is_empty());
        assert_eq!(checkpoint_record.tabs.len(), 2);
        assert!(
            checkpoint_record
                .tabs
                .iter()
                .any(|tab| tab.archived.is_some() && tab.draft.as_ref() == Some(&draft))
        );

        finish(&shell, false).unwrap();
        let saved = disk.read().unwrap();
        assert_eq!(saved.tabs.len(), 2);
        assert!(
            saved
                .tabs
                .iter()
                .any(|tab| tab.id == original.id && tab.draft.is_none())
        );
        let archive = saved
            .tabs
            .iter()
            .find(|tab| tab.archived.is_some())
            .unwrap();
        assert_ne!(archive.id, original.id);
        assert!(archive.draft.as_ref() == Some(&draft));

        restore(&shell, saved);
        assert_eq!(shell.docs.with(Vec::len), 1);
        assert_eq!(shell.current().unwrap().id, original.id);
        assert!(
            archive_location(&shell, original.id)
                .is_some_and(|entry| entry.state == ArchiveState::Written)
        );
        assert_eq!(session.retained.borrow().len(), 1);
        assert_eq!(fs::read(&path).unwrap(), b"published");
        remove_closed_tab(&shell, original.id).unwrap();
        let remaining = disk.read().unwrap().tabs;
        assert_eq!(remaining.len(), 1);
        assert!(remaining[0].draft.as_ref() == Some(&draft));

        *shell.session.borrow_mut() = None;
        drop(session);
        drop(preview);
        drop(reader);
        drop(disk);
        fs::remove_file(path).unwrap();
        fs::remove_file(dir.join("412.json")).unwrap();
        fs::remove_file(dir.join("412.lock")).unwrap();
        fs::remove_dir(dir).unwrap();
        text("")
    }

    #[component]
    fn SavedArchiveLinksFixture() -> impl IntoElement {
        let directory = RECOVERY_PATH.with(|slot| slot.borrow_mut().take()).unwrap();
        let paths =
            ["first", "second", "unrelated"].map(|part| directory.join(part).join("同名.txt"));
        let disk = Disk::claim(&directory, "413").unwrap().unwrap();
        let mut tabs = Vec::new();
        for (index, path) in paths.iter().enumerate() {
            let mut preview = recovery_tab(path, b"unchanged");
            preview.id = index as u64 + 4;
            if index < 2 {
                let mut archive = preview.clone();
                archive.id = 20 + index as u64;
                archive.archived = Some(ArchivedDraft {
                    preview_id: preview.id,
                    reason: format!("草稿 {index} 超限"),
                });
                tabs.push(archive);
            }
            preview.draft = None;
            tabs.push(preview);
        }
        let mut persisted = record(tabs[0].clone());
        persisted.tabs = tabs;
        persisted.active = 4;
        disk.update(1, || Ok(Some(persisted))).unwrap();
        let shell = Shell::new();
        let session = Rc::new(Session::new(disk.clone()));
        *shell.session.borrow_mut() = Some(session);
        restore(&shell, disk.read().unwrap());

        let (first, second, unrelated) = shell.docs.with(|docs| {
            let by_id = |id| docs.iter().find(|doc| doc.id == id).cloned().unwrap();
            (by_id(4), by_id(5), by_id(6))
        });
        assert!(first.large.is_some() && second.large.is_some());
        assert!(unrelated.editable_body_ready());
        assert!(archive_location(&shell, 6).is_none());
        assert!(!restoring_archived_original(&shell, 4, &paths[2]));
        let first = archive_location(&shell, 4).unwrap();
        let second = archive_location(&shell, 5).unwrap();
        assert!(first.matches_original(Some(&paths[0])));
        assert!(second.matches_original(Some(&paths[1])));
        assert_ne!(first.original, second.original);
        assert_eq!(first.record_file().unwrap(), disk.path);
        assert_eq!(second.record_file().unwrap(), disk.path);
        let saved = disk.read().unwrap();
        let moved = directory.join("moved record.json");
        fs::rename(&disk.path, &moved).unwrap();
        assert_eq!(
            first.record_file().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let mut other_window = saved.clone();
        other_window.tabs.retain(|tab| [4, 20].contains(&tab.id));
        for tab in &mut other_window.tabs {
            tab.path = Some(LocalPath::from_path(&paths[2]));
        }
        serde_json::to_writer(File::create(&disk.path).unwrap(), &other_window).unwrap();
        assert_eq!(
            first.record_file().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(&disk.path, b"unrelated text at this filename").unwrap();
        assert_eq!(
            first.record_file().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_file(&disk.path).unwrap();
        fs::rename(&moved, &disk.path).unwrap();
        assert!(second.record_file().is_ok());
        assert!(first.record_file().is_ok());
        assert_eq!(
            saved
                .tabs
                .iter()
                .filter(|tab| tab.archived.is_some() && tab.draft.is_some())
                .count(),
            2
        );
        assert!(
            paths
                .iter()
                .all(|path| fs::read(path).unwrap() == b"unchanged")
        );
        text("")
    }

    #[test]
    fn archive_links_follow_both_saved_previews_and_reject_moved_or_replaced_records() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("texzi-archive-links-{nonce}"));
        fs::create_dir(&directory).unwrap();
        for name in ["first", "second", "unrelated"] {
            let parent = directory.join(name);
            fs::create_dir(&parent).unwrap();
            fs::write(parent.join("同名.txt"), b"unchanged").unwrap();
        }
        RECOVERY_PATH.with(|slot| *slot.borrow_mut() = Some(directory.clone()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<SavedArchiveLinksFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
        drop(core);
        drop(runtime);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn async_recovery_limit_archives_draft_without_marking_the_reader_dirty() {
        let dir = std::env::temp_dir().join(format!(
            "texzi-recovery-async-archive-{}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("named.txt"), b"published").unwrap();
        RECOVERY_PATH.with(|slot| *slot.borrow_mut() = Some(dir));
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        core.mount_root(&Root::new::<AsyncArchiveFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
    }
}
