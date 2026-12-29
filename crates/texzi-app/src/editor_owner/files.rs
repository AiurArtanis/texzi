use super::*;
use crate::tab_transfer::Token;
use doc::files::{
    BytePreview, Encoding, FileError, Format, LoadedBytes, is_binary_sample, is_binary_text, save,
};
use save::SaveFileIdentity;
use sha2::{Digest, Sha256};
mod shared_draft;
mod shared_save;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct FileState {
    format: Format,
    disk: Option<DiskContents>,
    recovered: bool,
    shared_draft: Option<Token>,
    pub(super) keep_dirty_revision: Option<doc::Revision>,
    #[cfg(test)]
    before_publish: Option<BeforePublish>,
}

struct DiskContents {
    bytes: Arc<[u8]>,
    token: Option<doc::StateToken>,
    identity: Option<SaveFileIdentity>,
    canonical: Option<PathBuf>,
}

impl DiskContents {
    fn bind(&mut self, canonical: &Path, identity: SaveFileIdentity) -> io::Result<()> {
        if !canonical.is_absolute()
            || self.identity.is_some_and(|previous| previous != identity)
            || self
                .canonical
                .as_ref()
                .is_some_and(|previous| previous.as_os_str() != canonical.as_os_str())
        {
            return Err(io::Error::other("保存基准与文件身份不一致。已保留草稿。"));
        }
        self.identity = Some(identity);
        self.canonical = Some(canonical.to_owned());
        Ok(())
    }

    fn shared_identity(&self, canonical: &Path) -> io::Result<SaveFileIdentity> {
        if self
            .canonical
            .as_ref()
            .is_some_and(|previous| previous.as_os_str() != canonical.as_os_str())
        {
            return Err(io::Error::other(
                "共享保存目标与已打开文件不一致。已保留草稿。请另存为。",
            ));
        }
        self.identity.ok_or_else(|| {
            io::Error::other("无法核对共享文件的保存基准。已保留草稿。请另存为或重新打开。")
        })
    }
}

fn missing_disk() -> io::Error {
    io::Error::other("缺少已打开文件的保存基准。")
}

struct WrittenSnapshot {
    format: Format,
    bytes: Arc<[u8]>,
    identity: Option<SaveFileIdentity>,
    canonical: Option<PathBuf>,
    _save_lock: Option<shared_save::SaveLock>,
}

#[cfg(test)]
type BeforePublish = Box<dyn FnOnce(&doc::Snapshot) + Send>;

const UTF8: Format = Format {
    encoding: Encoding::Utf8,
    bom: false,
};

impl Default for FileState {
    fn default() -> Self {
        Self {
            format: UTF8,
            disk: None,
            recovered: false,
            shared_draft: None,
            keep_dirty_revision: None,
            #[cfg(test)]
            before_publish: None,
        }
    }
}

fn draft_profile() -> io::Result<PathBuf> {
    shared_save::profile().ok_or_else(|| io::Error::other("无法定位共享草稿配置。"))
}

impl FileState {
    fn bind_shared_draft(&mut self, id: Token) -> io::Result<()> {
        if self.disk.is_some()
            || self
                .shared_draft
                .as_ref()
                .is_some_and(|previous| previous != &id)
            || Token::parse(id.as_str()).is_none()
        {
            return Err(io::Error::other("共享草稿身份与文档不一致。"));
        }
        shared_draft::validate(&draft_profile()?, &id)?;
        self.shared_draft = Some(id);
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) enum SaveError {
    Encoding,
    Other(String),
}

enum SaveTarget {
    Compared(SaveFileIdentity, Arc<[u8]>),
    Create,
    Replace,
    OriginalAlias(Arc<save::OriginalSaveAlias>),
    ConfirmedOverwrite {
        destination: Arc<save::ExistingSaveTarget>,
        original: Option<PathBuf>,
    },
}

impl NativeView {
    pub(crate) fn has_disk_baseline(&self) -> bool {
        self.owner.files.borrow().disk.is_some()
    }

    pub(crate) fn shared_draft_id(&self) -> Option<Token> {
        self.owner.files.borrow().shared_draft.clone()
    }

    pub(crate) async fn establish_shared_draft(&self) -> io::Result<Token> {
        let profile = draft_profile()?;
        let previous = self.shared_draft_id();
        if self.has_disk_baseline() {
            return Err(io::Error::other("已命名文档不能登记为共享草稿。"));
        }
        let known = previous.clone();
        let id = blocking(move || {
            if let Some(id) = known {
                shared_draft::validate(&profile, &id)?;
                Ok::<Token, io::Error>(id)
            } else {
                let id = Token::random()?;
                shared_draft::register(&profile, &id)?;
                Ok(id)
            }
        })
        .await
        .map_err(io::Error::other)??;
        let mut files = self.owner.files.borrow_mut();
        if files.disk.is_some() || files.shared_draft != previous {
            return Err(io::Error::other("登记期间草稿身份已改变。"));
        }
        files.shared_draft = Some(id.clone());
        Ok(id)
    }

    pub(crate) fn bind_shared_draft(&self, id: Token) -> Result<(), String> {
        self.owner
            .files
            .borrow_mut()
            .bind_shared_draft(id)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn recovery_format(&self) -> (Format, Option<Arc<[u8]>>) {
        let state = self.owner.files.borrow();
        (
            state.format,
            state.disk.as_ref().map(|disk| disk.bytes.clone()),
        )
    }

    pub(crate) fn save_baseline_identity(&self) -> Option<SaveFileIdentity> {
        self.owner.files.borrow().disk.as_ref()?.identity
    }

    pub(crate) fn bind_save_baseline(
        &self,
        canonical: &Path,
        identity: SaveFileIdentity,
    ) -> io::Result<()> {
        self.owner
            .files
            .borrow_mut()
            .disk
            .as_mut()
            .ok_or_else(missing_disk)?
            .bind(canonical, identity)
    }

    pub(crate) fn shared_save_active(canonical: &Path) -> io::Result<bool> {
        shared_save::active(shared_save::profile().as_deref(), canonical)
    }

    pub(crate) fn shared_save_baseline(
        &self,
        canonical: &Path,
    ) -> io::Result<Option<SaveFileIdentity>> {
        if !Self::shared_save_active(canonical)? {
            return Ok(None);
        }
        let files = self.owner.files.borrow();
        files
            .disk
            .as_ref()
            .ok_or_else(missing_disk)?
            .shared_identity(canonical)
            .map(Some)
    }

    pub(crate) async fn activate_shared_save(&self, canonical: &Path) -> io::Result<()> {
        let (identity, original) = {
            let files = self.owner.files.borrow();
            let baseline = files.disk.as_ref().ok_or_else(missing_disk)?;
            (baseline.shared_identity(canonical)?, baseline.bytes.clone())
        };
        let path = canonical.to_owned();
        let bytes = original.clone();
        let profile = shared_save::profile();
        blocking(move || shared_save::activate(profile.as_deref(), &path, identity, &bytes))
            .await
            .map_err(io::Error::other)??;
        let mut files = self.owner.files.borrow_mut();
        let baseline = files.disk.as_mut().ok_or_else(missing_disk)?;
        if !Arc::ptr_eq(&baseline.bytes, &original) {
            return Err(io::Error::other("启用共享保存期间文件的保存基准已改变。"));
        }
        baseline.bind(canonical, identity)
    }

    pub(crate) fn recover_file(
        raw: Arc<str>,
        format: Format,
        eol: doc::Eol,
        original: Option<Arc<[u8]>>,
        legacy_wire_sha256: Option<[u8; 32]>,
    ) -> Result<Rc<Self>, String> {
        let raw = RecoveryText::new(raw)?;
        PreparedFile::from_recovery(
            raw,
            format,
            eol,
            original,
            legacy_wire_sha256,
            &AtomicBool::new(false),
        )
        .map_err(|error| error.to_string())?
        .attach()
    }

    pub(crate) fn receive_clean_file(
        text: &str,
        format: Format,
        eol: doc::Eol,
        original: Option<Arc<[u8]>>,
    ) -> Result<Rc<Self>, String> {
        let Some(bytes) = original else {
            return if text.is_empty() {
                Ok(Self::new_file(format, eol))
            } else {
                Err("交接的未命名文档缺少未保存状态".into())
            };
        };
        let loaded = LoadedBytes::decode_exact(bytes.clone(), format)
            .map_err(|error| format!("无法读取交接文档：{error:?}"))?;
        if loaded.text() != text {
            return Err("交接内容与原文件不一致".into());
        }
        let mut store = doc::Store::new(doc::HistoryBudget::default());
        let snapshot = store
            .open_loaded_with_default_eol(loaded, MAX_EDIT_LINES, Some(eol), || false)
            .map_err(err)?;
        let files = FileState {
            format,
            disk: Some(DiskContents {
                bytes,
                token: Some(snapshot.token),
                identity: None,
                canonical: None,
            }),
            ..FileState::default()
        };
        Self::from_store(store, snapshot, files)
    }

    pub(crate) fn disk_len(&self) -> u64 {
        self.owner
            .files
            .borrow()
            .disk
            .as_ref()
            .map_or(0, |file| file.bytes.len() as u64)
    }

    pub fn new_file(format: Format, default_eol: doc::Eol) -> Rc<Self> {
        let mut store = doc::Store::new(doc::HistoryBudget::default());
        let snapshot = store
            .open_decoded_with_eol("", format, default_eol)
            .expect("empty file with a supported format");
        let files = FileState {
            format,
            ..FileState::default()
        };
        Self::from_store(store, snapshot, files).expect("empty source view")
    }

    pub(crate) fn reader_placeholder() -> Rc<Self> {
        Self::new_file(UTF8, doc::Eol::CrLf)
    }

    #[cfg(test)]
    pub(crate) fn with_shared_save_profile<T>(root: &Path, run: impl FnOnce() -> T) -> T {
        struct Restore(Option<PathBuf>);
        impl Drop for Restore {
            fn drop(&mut self) {
                shared_save::TEST_PROFILE.set(self.0.take());
            }
        }
        let _restore = Restore(shared_save::TEST_PROFILE.replace(Some(root.to_owned())));
        run()
    }

    #[cfg(test)]
    pub fn open_file(path: &Path) -> Result<Rc<Self>, String> {
        PreparedFile::read(path, u64::MAX, &AtomicBool::new(false))?.attach()
    }
}

pub(crate) struct PreparedFile {
    store: doc::Store,
    snapshot: doc::Snapshot,
    files: FileState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourcePreparation {
    Reading(u64),
    Decoding,
    Building,
}

pub(crate) use texzi_document::{MAX_EDIT_BYTES, MAX_EDIT_LINES};

const MAX_RECOVERY_CRLF_BYTES: u64 = (MAX_EDIT_LINES - 1) as u64;
pub(crate) const MAX_RECOVERY_TEXT_BYTES: u64 = MAX_EDIT_BYTES + MAX_RECOVERY_CRLF_BYTES;

fn recovery_byte_limit_message() -> String {
    format!(
        "草稿超过完整编辑上限（{} MiB）",
        MAX_EDIT_BYTES / (1024 * 1024)
    )
}

fn recovery_text_fits(text: &str, byte_limit: u64, crlf_budget: u64) -> bool {
    let extra = (text.len() as u64).saturating_sub(byte_limit);
    if extra == 0 {
        return true;
    }
    // Import replaces each CRLF by one LF. A lone CR or LF takes the
    // same space in the normalized text. The importer enforces the row limit.
    extra <= crlf_budget
        && text
            .match_indices("\r\n")
            .nth((extra - 1) as usize)
            .is_some()
}

pub(crate) fn check_recovery_text_size(text: &str) -> Result<(), String> {
    if recovery_text_fits(text, MAX_EDIT_BYTES, MAX_RECOVERY_CRLF_BYTES) {
        Ok(())
    } else {
        Err(recovery_byte_limit_message())
    }
}

pub(crate) struct RecoveryText(Arc<str>);

impl RecoveryText {
    pub(crate) fn new(raw: Arc<str>) -> Result<Self, String> {
        check_recovery_text_size(&raw)?;
        Ok(Self(raw))
    }
}

pub(crate) fn line_limit_message() -> String {
    format!("文件超过完整编辑上限（{MAX_EDIT_LINES} 行），可继续只读分页查看。")
}

#[derive(Debug)]
pub(crate) enum PrepareError {
    LineLimit(Encoding),
    BytePreview(BytePreview),
    RecoveryLimit(String),
    Other(String),
}

impl From<String> for PrepareError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LineLimit(_) => f.write_str(&line_limit_message()),
            Self::BytePreview(_) => f.write_str("无法安全解码为文本，可只读查看原始字节。"),
            Self::RecoveryLimit(message) | Self::Other(message) => f.write_str(message),
        }
    }
}

impl PreparedFile {
    pub(crate) fn check_recovery_size(bytes: usize) -> Result<(), String> {
        if bytes as u64 > MAX_EDIT_BYTES {
            Err(recovery_byte_limit_message())
        } else {
            Ok(())
        }
    }

    pub(crate) fn from_recovery(
        raw: RecoveryText,
        format: Format,
        eol: doc::Eol,
        original: Option<Arc<[u8]>>,
        legacy_wire_sha256: Option<[u8; 32]>,
        cancel: &AtomicBool,
    ) -> Result<Self, PrepareError> {
        let mut store = doc::Store::new(doc::HistoryBudget::default());
        let cancelled = || cancel.load(Ordering::Relaxed);
        let legacy_baseline =
            original
                .as_ref()
                .zip(legacy_wire_sha256)
                .and_then(|(bytes, expected)| {
                    let loaded = LoadedBytes::decode_cancellable(
                        bytes.clone(),
                        Some(format.encoding),
                        cancelled,
                    )
                    .ok()?;
                    let verify = move |body: &doc::Body| {
                        doc::files::encode_body(body, format)
                            .is_ok_and(|wire| <[u8; 32]>::from(Sha256::digest(wire)) == expected)
                    };
                    Some((loaded, verify))
                });
        let snapshot = store
            .open_recovered_with_baseline(
                raw.0,
                format,
                eol,
                MAX_EDIT_LINES,
                legacy_baseline,
                cancelled,
            )
            .map_err(|error| match error {
                doc::Error::LineLimit => PrepareError::RecoveryLimit(format!(
                    "草稿超过完整编辑上限（{MAX_EDIT_LINES} 行）"
                )),
                error => PrepareError::Other(err(error)),
            })?;
        let disk = original.map(|bytes| DiskContents {
            bytes,
            token: None,
            identity: None,
            canonical: None,
        });
        Ok(Self {
            store,
            snapshot,
            files: FileState {
                format,
                disk,
                recovered: true,
                ..FileState::default()
            },
        })
    }

    pub(crate) fn bind_save_baseline(
        &mut self,
        canonical: &Path,
        identity: SaveFileIdentity,
    ) -> io::Result<()> {
        self.files
            .disk
            .as_mut()
            .ok_or_else(missing_disk)?
            .bind(canonical, identity)
    }

    pub(crate) fn detach_baseline(&mut self) {
        self.files.disk = None;
    }
    #[cfg(test)]
    pub(crate) fn read(path: &Path, limit: u64, cancel: &AtomicBool) -> Result<Self, String> {
        let source = doc::files::paged::FileSource::open(path).map_err(|e| e.to_string())?;
        Self::from_source(&source, limit, cancel, None).map_err(|e| e.to_string())
    }

    pub(crate) fn from_source(
        source: &doc::files::paged::FileSource,
        limit: u64,
        cancel: &AtomicBool,
        encoding: Option<Encoding>,
    ) -> Result<Self, PrepareError> {
        Self::from_source_with_progress(source, limit, cancel, encoding, |_| {})
    }

    pub(crate) fn from_source_with_progress(
        source: &doc::files::paged::FileSource,
        limit: u64,
        cancel: &AtomicBool,
        encoding: Option<Encoding>,
        mut on_stage: impl FnMut(SourcePreparation),
    ) -> Result<Self, PrepareError> {
        let stopped = || {
            if cancel.load(Ordering::Relaxed) {
                Err("已取消加载".to_owned())
            } else {
                Ok(())
            }
        };
        stopped()?;
        on_stage(SourcePreparation::Reading(0));
        let raw = source
            .complete_bytes_with_progress(limit, cancel, |read| {
                on_stage(SourcePreparation::Reading(read));
            })
            .map_err(|e| e.to_string())?;
        stopped()?;
        on_stage(SourcePreparation::Decoding);
        let bytes: Arc<[u8]> = raw.into();
        let byte_preview =
            || PrepareError::BytePreview(BytePreview::from_prefix(&bytes, source.len));
        if is_binary_sample(&bytes, encoding) {
            return Err(byte_preview());
        }
        let cancelled = || cancel.load(Ordering::Relaxed);
        let decode = |codec| LoadedBytes::decode_cancellable(bytes.clone(), codec, cancelled);
        let loaded = match decode(encoding) {
            Err(FileError::EncodingChoiceRequired) => {
                match decode(Some(Encoding::GbkWebEncodingRs0844)) {
                    Err(FileError::InvalidBytes) => {
                        decode(Some(Encoding::Gb18030WebEncodingRs0844))
                    }
                    result => result,
                }
            }
            result => result,
        }
        .map_err(|error| match error {
            FileError::UnsupportedBom => byte_preview(),
            FileError::InvalidBytes | FileError::EncodingChoiceRequired if encoding.is_none() => {
                byte_preview()
            }
            _ => PrepareError::Other(format!("{error:?}")),
        })?;
        stopped()?;
        if is_binary_text(loaded.text()) {
            return Err(byte_preview());
        }
        let format = loaded.format();
        on_stage(SourcePreparation::Building);
        let mut store = doc::Store::new(doc::HistoryBudget::default());
        let snapshot = store
            .open_loaded_with_line_limit(loaded, MAX_EDIT_LINES, cancelled)
            .map_err(|e| match e {
                doc::Error::LineLimit => PrepareError::LineLimit(format.encoding),
                e => PrepareError::Other(err(e)),
            })?;
        let files = FileState {
            format,
            disk: Some(DiskContents {
                bytes,
                token: Some(snapshot.token),
                identity: source.save_identity().ok(),
                canonical: None,
            }),
            ..FileState::default()
        };
        stopped()?;
        Ok(Self {
            store,
            snapshot,
            files,
        })
    }

    pub(crate) fn for_page(
        raw: &str,
        format: doc::files::Format,
        eol: doc::Eol,
    ) -> Result<Self, String> {
        let mut store = doc::Store::new(doc::HistoryBudget {
            document: 8 * 1024 * 1024,
            ..Default::default()
        });
        let snapshot = store.open_decoded_with_eol(raw, format, eol).map_err(err)?;
        Ok(Self {
            store,
            snapshot,
            files: FileState::default(),
        })
    }

    pub(crate) fn attach(self) -> Result<Rc<NativeView>, String> {
        NativeView::from_store(self.store, self.snapshot, self.files)
    }
}

impl NativeView {
    pub(crate) fn is_recovered_draft(&self) -> bool {
        self.owner.files.borrow().recovered
    }

    pub(crate) fn file_status(&self) -> Option<(&'static str, Option<doc::Eol>)> {
        self.track();
        let encoding = match self.owner.files.borrow().format {
            Format {
                encoding: Encoding::Utf8,
                bom: true,
            } => "UTF-8 BOM",
            Format {
                encoding: Encoding::Utf8,
                ..
            } => "UTF-8",
            Format {
                encoding: Encoding::Utf16Le,
                ..
            } => "UTF-16 LE",
            Format {
                encoding: Encoding::Utf16Be,
                ..
            } => "UTF-16 BE",
            Format {
                encoding: Encoding::Gbk936 | Encoding::GbkWebEncodingRs0844,
                ..
            } => "GBK",
            Format {
                encoding: Encoding::Gb18030_2022 | Encoding::Gb18030WebEncodingRs0844,
                ..
            } => "GB18030",
            Format {
                encoding: Encoding::Windows1252,
                ..
            } => "Windows-1252",
        };
        Some((encoding, self.current_body()?.uniform_eol()))
    }

    pub(crate) fn convert_line_endings(&self, ending: doc::Eol) -> Result<bool, String> {
        let receipt = {
            let mut store = self.owner.store.borrow_mut();
            let id = store.view(self.view).map_err(err)?.doc;
            let snapshot = store.snapshot(id).map_err(err)?;
            if snapshot.body.uniform_eol() == Some(ending) {
                return Ok(false);
            }
            let mut profile = snapshot.body.profile;
            profile.default_eol = ending;
            let receipt = store
                .set_serialization(id, snapshot.revision, profile, Some(ending))
                .map_err(err)?;
            self.carry_serialized_spaces(&store, snapshot.token, &receipt);
            self.carry_serialized_break(&store, snapshot.token, &receipt);
            receipt
        };
        if receipt.changed {
            self.advance_search_scopes(&receipt);
            self.notify();
        }
        Ok(receipt.changed)
    }

    #[cfg(test)]
    pub(crate) fn before_next_publication(&self, hook: BeforePublish) {
        self.owner.files.borrow_mut().before_publish = Some(hook);
    }

    pub(crate) async fn save_file(
        &self,
        path: PathBuf,
        replace: bool,
        use_utf8: bool,
    ) -> Result<SaveCompletion, SaveError> {
        let target = if replace {
            SaveTarget::Replace
        } else {
            SaveTarget::Create
        };
        self.save_file_to(path, target, use_utf8).await
    }

    pub(crate) async fn save_original_alias(
        &self,
        path: PathBuf,
        alias: Arc<save::OriginalSaveAlias>,
        use_utf8: bool,
    ) -> Result<SaveCompletion, SaveError> {
        self.save_file_to(path, SaveTarget::OriginalAlias(alias), use_utf8)
            .await
    }

    pub(crate) async fn save_compared(
        &self,
        path: PathBuf,
        identity: SaveFileIdentity,
        bytes: Arc<[u8]>,
        use_utf8: bool,
    ) -> Result<SaveCompletion, SaveError> {
        self.save_file_to(path, SaveTarget::Compared(identity, bytes), use_utf8)
            .await
    }

    pub(crate) async fn save_confirmed_overwrite(
        &self,
        path: PathBuf,
        target: Arc<save::ExistingSaveTarget>,
        original: Option<PathBuf>,
        use_utf8: bool,
    ) -> Result<SaveCompletion, SaveError> {
        self.save_file_to(
            path,
            SaveTarget::ConfirmedOverwrite {
                destination: target,
                original,
            },
            use_utf8,
        )
        .await
    }

    async fn save_file_to(
        &self,
        path: PathBuf,
        target: SaveTarget,
        use_utf8: bool,
    ) -> Result<SaveCompletion, SaveError> {
        let snapshot = {
            let mut store = self.owner.store.borrow_mut();
            let id = store.view(self.view).map_err(save_state_error)?.doc;
            store
                .fence(id, doc::FenceReason::Save)
                .map_err(save_state_error)?;
            store.snapshot(id).map_err(save_state_error)?
        };
        let shared_draft = self.shared_draft_id();
        let was_shared_draft = shared_draft.is_some();
        let WrittenSnapshot {
            format,
            bytes,
            identity,
            canonical,
            _save_lock,
        } = self
            .write_snapshot(&snapshot, path, target, use_utf8, shared_draft)
            .await?;
        let shared_destination = was_shared_draft.then(|| canonical.clone()).flatten();
        let current = {
            let mut store = self.owner.store.borrow_mut();
            let current = store.snapshot(snapshot.doc).map_err(save_state_error)?;
            store
                .record_disk_save(&snapshot)
                .map_err(save_state_error)?;
            current
        };
        {
            let mut files = self.owner.files.borrow_mut();
            files.format = format;
            if current.revision == snapshot.revision {
                files.recovered = false;
            }
            // Keep the dirty marker if an edit and undo arrived during this write.
            files.keep_dirty_revision =
                (current.revision != snapshot.revision).then_some(current.revision);
            files.shared_draft = None;
            files.disk = Some(DiskContents {
                bytes,
                token: Some(snapshot.token),
                identity,
                canonical,
            });
        }
        self.notify();
        Ok(SaveCompletion {
            revision: snapshot.revision.0,
            newer_edits: current.revision != snapshot.revision,
            shared_destination,
        })
    }

    pub(crate) async fn protected_copy_target(
        original: Option<PathBuf>,
        selected: PathBuf,
    ) -> io::Result<(PathBuf, std::fs::File)> {
        blocking(move || shared_draft::protected_copy_target(original.as_deref(), &selected))
            .await
            .map_err(io::Error::other)?
    }

    pub(crate) async fn write_draft_copy(
        &self,
        path: PathBuf,
        revision: u64,
        use_utf8: bool,
    ) -> Result<Option<u64>, SaveError> {
        let snapshot = {
            let store = self.owner.store.borrow();
            let id = store.view(self.view).map_err(save_state_error)?.doc;
            store.snapshot(id).map_err(save_state_error)?
        };
        if snapshot.revision.0 != revision {
            return Ok(None);
        }
        // A detached copy must leave the draft's live save token and original binding
        // intact until its recovery record can be updated and the tab can close.
        self.write_snapshot(&snapshot, path, SaveTarget::Create, use_utf8, None)
            .await?;
        Ok(Some(snapshot.revision.0))
    }

    async fn write_snapshot(
        &self,
        snapshot: &doc::Snapshot,
        path: PathBuf,
        target: SaveTarget,
        use_utf8: bool,
        draft: Option<Token>,
    ) -> Result<WrittenSnapshot, SaveError> {
        let replace = !matches!(target, SaveTarget::Create);
        let (format, baseline, unchanged) = {
            let files = self.owner.files.borrow();
            let format = if use_utf8 { UTF8 } else { files.format };
            let original = files.disk.as_ref();
            let unchanged = original
                .filter(|disk| disk.token == Some(snapshot.token) && format == files.format)
                .map(|disk| disk.bytes.clone());
            if matches!(target, SaveTarget::Replace | SaveTarget::OriginalAlias(_))
                && original.is_none()
            {
                return Err(SaveError::Other(missing_disk().to_string()));
            }
            let baseline = original.map(|disk| DiskContents {
                bytes: disk.bytes.clone(),
                token: disk.token,
                identity: disk.identity,
                canonical: disk.canonical.clone(),
            });
            (format, baseline, unchanged)
        };
        let body = snapshot.body.clone();
        #[cfg(test)]
        let (test_snapshot, before_publish) = (
            snapshot.clone(),
            self.owner.files.borrow_mut().before_publish.take(),
        );
        let profile = shared_save::profile();
        blocking(move || -> Result<WrittenSnapshot, SaveError> {
            let bytes = match unchanged {
                Some(bytes) => bytes,
                None => {
                    let bytes =
                        doc::files::encode_body(&body, format).map_err(|error| match error {
                            FileError::Unrepresentable => SaveError::Encoding,
                            other => SaveError::Other(format!("{other:?}")),
                        })?;
                    Arc::from(bytes)
                }
            };
            let canonical = if replace {
                Some(shared_save::canonical_target(&path).map_err(write_error)?)
            } else if draft.is_some() {
                let (parent, name) = path
                    .parent()
                    .zip(path.file_name())
                    .ok_or_else(|| SaveError::Other("缺少草稿保存文件名。".into()))?;
                Some(parent.canonicalize().map_err(write_error)?.join(name))
            } else {
                None
            };
            let lock = match (profile.as_deref(), canonical.as_deref()) {
                (Some(profile), Some(canonical)) if replace => {
                    let previous = baseline
                        .as_ref()
                        .and_then(|disk| disk.canonical.as_deref())
                        .unwrap_or(&path);
                    if matches!(
                        target,
                        SaveTarget::Replace
                            | SaveTarget::OriginalAlias(_)
                            | SaveTarget::Compared(..)
                    ) && previous.is_absolute()
                        && previous.as_os_str() != canonical.as_os_str()
                        && shared_save::active(Some(profile), previous).map_err(write_error)?
                    {
                        // A replaced ancestor can redirect a completely regular leaf.
                        return Err(SaveError::Other(
                            "原共享文件已移到其他规范位置。已保留草稿。请另存为。".into(),
                        ));
                    }

                    // A reparse point replacing the activated path must not
                    // make the original marker disappear by resolving elsewhere.
                    let entry = path.symlink_metadata().map_err(write_error)?;
                    if !shared_save::ordinary(&entry) {
                        let literal = path
                            .parent()
                            .zip(path.file_name())
                            .ok_or_else(|| SaveError::Other("无法核对共享文件位置。".into()))?;
                        let literal = literal
                            .0
                            .canonicalize()
                            .map_err(write_error)?
                            .join(literal.1);
                        if literal.as_os_str() != canonical.as_os_str()
                            && shared_save::active(Some(profile), &literal).map_err(write_error)?
                        {
                            return Err(SaveError::Other(
                                "共享文件原位置已被重定向。已保留草稿。请另存为。".into(),
                            ));
                        }
                    }
                    let lock =
                        shared_save::lock_for_save(profile, canonical).map_err(write_error)?;
                    if shared_save::canonical_target(&path)
                        .map_err(write_error)?
                        .as_os_str()
                        != canonical.as_os_str()
                    {
                        return Err(SaveError::Other(
                            "等候保存期间目标已改变。已保留草稿。".into(),
                        ));
                    }
                    Some(lock)
                }
                (Some(profile), Some(canonical)) => {
                    Some(shared_save::lock_for_save(profile, canonical).map_err(write_error)?)
                }
                _ => None,
            };
            let claim = draft
                .as_ref()
                .map(|id| {
                    let profile = profile
                        .as_deref()
                        .ok_or_else(|| io::Error::other("无法定位共享草稿配置。编辑内容仍在。"))?;
                    shared_draft::SaveClaim::acquire(profile, id, &path)
                })
                .transpose()
                .map_err(write_error)?;
            if claim
                .as_ref()
                .is_some_and(|claim| canonical.as_deref() != Some(claim.identified_path()))
            {
                if let Some(claim) = claim {
                    let _ = claim.abort();
                }
                return Err(SaveError::Other("共享草稿的保存目标已改变。".into()));
            }
            #[cfg(test)]
            if let Some(hook) = before_publish {
                hook(&test_snapshot);
            }
            // A picker can supply a path through an alias. Write through the
            // verified parent held by the claim, even if that alias is redirected.
            let write_path = claim
                .as_ref()
                .map_or(path.as_path(), |claim| claim.identified_path());
            // A comparison authorizes exactly the file observed, including its
            // bytes. Use the same checked publication under the shared save lock.
            let written = if let SaveTarget::Compared(identity, expected) = &target {
                save::ExistingSaveTarget::pin(write_path)
                    .and_then(|target| target.ok_or_else(missing_disk))
                    .and_then(|target| {
                        target.write_expected(write_path, &bytes, *identity, expected)
                    })
                    .map(Some)
            } else if replace
                && let Some(canonical) = canonical.as_deref()
                && lock.as_ref().is_some_and(shared_save::SaveLock::active)
            {
                let identity = if let SaveTarget::ConfirmedOverwrite {
                    destination,
                    original,
                } = &target
                    && match (&baseline, original) {
                        (None, None) => true,
                        (Some(disk), Some(original)) if disk.identity.is_some() => disk
                            .canonical
                            .as_ref()
                            .cloned()
                            .or_else(|| shared_save::canonical_target(original).ok())
                            .is_some_and(|original| original.as_os_str() != canonical.as_os_str()),
                        _ => false,
                    } {
                    let original = baseline.as_ref().and_then(|disk| disk.identity);
                    destination.write_distinct_with_identity(write_path, &bytes, original)
                } else {
                    let baseline = baseline
                        .as_ref()
                        .ok_or_else(|| write_error(missing_disk()))?;
                    let expected = baseline.shared_identity(canonical).map_err(write_error)?;
                    let target = save::ExistingSaveTarget::pin(canonical)
                        .map_err(write_error)?
                        .ok_or_else(|| {
                            SaveError::Other("共享文件已移除，已保留草稿。请另存为。".into())
                        })?;
                    target.write_expected(write_path, &bytes, expected, &baseline.bytes)
                };
                identity.map(Some)
            } else {
                let original = baseline.as_ref().map(|disk| disk.bytes.as_ref());
                match &target {
                    SaveTarget::OriginalAlias(alias) => save::write_original_alias_with_identity(
                        write_path,
                        &bytes,
                        original.expect("original alias has a disk baseline"),
                        alias,
                    ),
                    SaveTarget::ConfirmedOverwrite { destination, .. } => {
                        destination.write_with_identity(write_path, &bytes)
                    }
                    SaveTarget::Replace => save::write_with_identity(write_path, &bytes, original),
                    SaveTarget::Compared(..) => unreachable!(),
                    SaveTarget::Create => save::write_with_identity(write_path, &bytes, None),
                }
            };
            let identity = match written {
                Ok(identity) => identity,
                Err(error) => {
                    if let Some(claim) = claim
                        && !error
                            .get_ref()
                            .is_some_and(|error| error.is::<save::PostReplaceConflict>())
                        && let Err(abort_error) = claim.abort()
                    {
                        log::warn!("无法撤销共享草稿保存预留：{abort_error}");
                    }
                    if !replace && error.kind() == io::ErrorKind::AlreadyExists {
                        return Err(SaveError::Other(
                            "目标文件已存在。已有文件已保留，请改用新文件名。".into(),
                        ));
                    }
                    return Err(write_error(error));
                }
            };
            if let Some(claim) = claim {
                let first = claim.first();
                if let Some(published) = identity {
                    claim
                        .finish(published, &bytes)
                        .map_err(shared_draft_publish_error)?;
                } else if first {
                    return Err(shared_draft_publish_error("没有取得新文件身份"));
                }
                if first {
                    lock.as_ref()
                        .ok_or_else(|| shared_draft_publish_error("没有取得共享文件锁"))?
                        .publish()
                        .map_err(shared_draft_publish_error)?;
                }
            }
            Ok(WrittenSnapshot {
                format,
                bytes,
                identity,
                canonical,
                _save_lock: lock,
            })
        })
        .await
        .map_err(|error| SaveError::Other(error.to_string()))?
    }
}

pub(crate) struct SaveCompletion {
    pub(crate) revision: u64,
    pub(crate) newer_edits: bool,
    pub(crate) shared_destination: Option<PathBuf>,
}

fn shared_draft_publish_error(error: impl std::fmt::Display) -> SaveError {
    SaveError::Other(format!(
        "文件已写入，未能确认共享草稿的保存记录：{error}。编辑内容仍在。"
    ))
}

fn write_error(error: io::Error) -> SaveError {
    SaveError::Other(error.to_string())
}

fn save_state_error(error: doc::Error) -> SaveError {
    SaveError::Other(err(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};

    fn with_file(name: &str, run: impl FnOnce(&Path, &tokio::runtime::Runtime)) {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("texzi-{name}-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let worker = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        run(&dir, &worker);
        assert!(fs::read_dir(&dir).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".texzi-")
        }));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shared_untitled_first_save_keeps_the_other_buffers_and_protects_the_saved_file() {
        with_file("shared-untitled", |root, worker| {
            NativeView::with_shared_save_profile(root, || {
                let first = NativeView::fixture("原草稿\n");
                let second = NativeView::fixture("原草稿\n");
                let id = worker.block_on(first.establish_shared_draft()).unwrap();
                second.bind_shared_draft(id.clone()).unwrap();
                append(&first, " A");
                append(&second, " B");

                let occupied = root.join("keep.md");
                fs::write(&occupied, b"unrelated").unwrap();
                assert!(
                    worker
                        .block_on(second.save_file(occupied.clone(), false, false))
                        .is_err()
                );
                assert_eq!(fs::read(occupied).unwrap(), b"unrelated");

                let recovery_copy = root.join("recovery-copy.md");
                let revision = second.dirty_revision().unwrap();
                assert_eq!(
                    worker
                        .block_on(second.write_draft_copy(recovery_copy, revision, false))
                        .unwrap(),
                    Some(revision)
                );
                assert_eq!(second.shared_draft_id(), Some(id.clone()));

                let path = root.join("published.md");
                let saved = worker
                    .block_on(first.save_file(path.clone(), false, false))
                    .unwrap();
                let canonical = path.canonicalize().unwrap();
                assert_eq!(
                    saved.shared_destination.as_deref(),
                    Some(canonical.as_path())
                );
                assert_eq!(first.shared_draft_id(), None);
                assert!(NativeView::shared_save_active(&canonical).unwrap());
                assert_eq!(fs::read(&canonical).unwrap(), "原草稿\n A".as_bytes());

                append(&first, " updated");
                worker
                    .block_on(first.save_file(canonical.clone(), true, false))
                    .unwrap();
                let other_spelling = root.join("PUBLISHED.MD");
                let picked = Arc::new(
                    save::ExistingSaveTarget::pin(&other_spelling)
                        .unwrap()
                        .unwrap(),
                );
                assert!(
                    worker
                        .block_on(second.save_confirmed_overwrite(
                            other_spelling,
                            picked,
                            None,
                            false
                        ))
                        .is_err()
                );
                assert_eq!(
                    fs::read(&canonical).unwrap(),
                    "原草稿\n A updated".as_bytes()
                );
                assert_eq!(second.shared_draft_id(), Some(id));
                assert!(second.is_dirty().unwrap());
                assert_eq!(
                    second.current_body().unwrap().to_utf8(),
                    "原草稿\n B".as_bytes()
                );

                let new_path = root.join("explicit-save-as.md");
                worker
                    .block_on(second.save_file(new_path.clone(), false, false))
                    .unwrap();
                assert_eq!(second.shared_draft_id(), None);
                assert_eq!(fs::read(new_path).unwrap(), "原草稿\n B".as_bytes());
                assert_eq!(
                    fs::read(canonical).unwrap(),
                    "原草稿\n A updated".as_bytes()
                );
            });
        });
    }

    #[test]
    fn original_save_reopens_through_the_existing_profile_spelling() {
        with_file("profile-spelling", |root, worker| {
            let mut failures = Vec::new();
            for (index, folder) in [
                None,
                Some("texzi"),
                Some("Texzi"),
                Some("TEXZI"),
                Some("TeXzi"),
            ]
            .into_iter()
            .enumerate()
            {
                let profile = root.join(format!("profile-{index}"));
                fs::create_dir(&profile).unwrap();
                if let Some(name) = folder {
                    fs::create_dir(profile.join(name)).unwrap();
                }
                let original = profile.join("draft.md");
                fs::write(&original, b"A").unwrap();
                NativeView::with_shared_save_profile(&profile, || {
                    let doc = NativeView::open_file(&original).unwrap();
                    append(&doc, "x");
                    assert!(doc.is_dirty().unwrap());
                    if let Err(error) =
                        worker.block_on(doc.save_file(original.clone(), true, false))
                    {
                        assert!(doc.is_dirty().unwrap());
                        assert_eq!(doc.current_body().unwrap().to_utf8(), b"Ax");
                        assert_eq!(fs::read(&original).unwrap(), b"A");
                        failures.push((folder, error));
                        return;
                    }
                    assert!(!doc.is_dirty().unwrap());
                    drop(doc);
                    assert_eq!(fs::read(&original).unwrap(), b"Ax");
                    let reopened = NativeView::open_file(&original).unwrap();
                    assert!(!reopened.is_dirty().unwrap());
                    assert_eq!(reopened.current_body().unwrap().to_utf8(), b"Ax");
                    let lock_dir = profile.join("texzi/shared-saves-v1");
                    assert_eq!(fs::read_dir(lock_dir).unwrap().count(), 1);
                });
            }
            assert!(failures.is_empty(), "{failures:?}");
        });
    }

    #[test]
    fn original_save_rejects_redirected_profile_and_outside_child() {
        with_file("redirected-profile", |root, worker| {
            let profile = root.join("profile");
            let outside = root.join("outside");
            fs::create_dir(&profile).unwrap();
            fs::create_dir(&outside).unwrap();
            let canonical = profile.canonicalize().unwrap();
            assert!(shared_save::profile_directory(&canonical, r"..\outside\texzi", true).is_err());
            assert!(!outside.join("texzi").exists());

            // Fixed relative junction in this test's private scratch tree.
            use std::os::windows::process::CommandExt;
            let link = std::process::Command::new("cmd.exe")
                .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .args(["/D", "/C", "mklink", "/J", "texzi", r"..\outside"])
                .current_dir(&profile)
                .output()
                .unwrap();
            assert!(
                link.status.success(),
                "{}",
                String::from_utf8_lossy(&link.stderr)
            );
            let child = profile.join("texzi");
            assert!(!shared_save::ordinary(
                &fs::symlink_metadata(&child).unwrap()
            ));
            assert_eq!(
                child.canonicalize().unwrap(),
                outside.canonicalize().unwrap()
            );
            let file = root.join("draft.md");
            fs::write(&file, b"A").unwrap();
            NativeView::with_shared_save_profile(&profile, || {
                let doc = NativeView::open_file(&file).unwrap();
                append(&doc, "x");
                assert!(
                    worker
                        .block_on(doc.save_file(file.clone(), true, false))
                        .is_err()
                );
                assert!(doc.is_dirty().unwrap());
                assert_eq!(doc.current_body().unwrap().to_utf8(), b"Ax");
                assert_eq!(fs::read(&file).unwrap(), b"A");
                assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
            });
            fs::remove_dir(&child).unwrap();
        });
    }

    #[test]
    fn original_save_refuses_a_profile_file_and_keeps_the_draft() {
        with_file("invalid-profile", |root, worker| {
            let occupied = root.join("texzi");
            fs::write(&occupied, b"not a directory").unwrap();
            let file = root.join("draft.md");
            fs::write(&file, b"A").unwrap();
            NativeView::with_shared_save_profile(root, || {
                let doc = NativeView::open_file(&file).unwrap();
                append(&doc, "x");
                assert!(
                    worker
                        .block_on(doc.save_file(file.clone(), true, false))
                        .is_err()
                );
                assert!(doc.is_dirty().unwrap());
                assert_eq!(doc.current_body().unwrap().to_utf8(), b"Ax");
                assert_eq!(fs::read(file).unwrap(), b"A");
                assert_eq!(fs::read(occupied).unwrap(), b"not a directory");
            });
        });
    }

    #[test]
    fn shared_saves_keep_the_stale_draft_and_seed_a_fresh_open_from_the_real_publish() {
        with_file("shared-save", |root, worker| {
            let file = root.join("draft.md");
            fs::write(&file, b"# Original\n").unwrap();
            let canonical = file.canonicalize().unwrap();
            NativeView::with_shared_save_profile(root, || {
                let first = NativeView::open_file(&canonical).unwrap();
                append(&first, "first");
                worker
                    .block_on(first.save_file(canonical.clone(), true, false))
                    .unwrap();
                assert!(
                    !NativeView::shared_save_active(&canonical).unwrap(),
                    "ordinary save only creates its stable lock"
                );
                let lock_folder = root.join("texzi/shared-saves-v1");
                let entries: Vec<_> = fs::read_dir(lock_folder)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .collect();
                assert_eq!(entries.len(), 1);
                assert!(entries[0].extension().is_some_and(|ext| ext == "lock"));
                let second = NativeView::open_file(&canonical).unwrap();
                let before = fs::read(&canonical).unwrap();

                worker
                    .block_on(first.activate_shared_save(&canonical))
                    .unwrap();
                let initial = SaveFileIdentity::of(&File::open(&canonical).unwrap()).unwrap();
                assert_eq!(
                    second.shared_save_baseline(&canonical).unwrap(),
                    Some(initial)
                );
                append(&first, " A");
                append(&second, " B");
                let held = shared_save::lock_for_save(root, &canonical).unwrap();
                assert!(matches!(
                    worker.block_on(first.save_file(canonical.clone(), true, false)),
                    Err(SaveError::Other(message)) if message.contains("另一窗口正在保存同一文件")
                ));
                assert_eq!(fs::read(&canonical).unwrap(), before);
                assert!(first.is_dirty().unwrap());
                drop(held);
                worker
                    .block_on(first.save_file(canonical.clone(), true, false))
                    .unwrap();
                let winner = fs::read(&canonical).unwrap();
                let published = SaveFileIdentity::of(&File::open(&canonical).unwrap()).unwrap();
                assert_ne!(initial, published);
                assert_eq!(winner, b"# Original\nfirst A");
                assert_eq!(
                    first.shared_save_baseline(&canonical).unwrap(),
                    Some(published)
                );
                assert!(
                    worker
                        .block_on(second.save_file(canonical.clone(), true, false))
                        .is_err()
                );
                assert_eq!(second.recovery_format().1.unwrap().as_ref(), before);
                assert!(second.is_dirty().unwrap());
                assert_eq!(
                    second.current_body().unwrap().to_utf8(),
                    b"# Original\nfirst B"
                );
                assert_eq!(fs::read(&canonical).unwrap(), winner);

                // Pick the same protected destination through each Save As
                // branch. A fresh picker proof cannot authorize stale bytes.
                let alias = Arc::new(save::OriginalSaveAlias::pin(&canonical, &file).unwrap());
                assert!(
                    worker
                        .block_on(second.save_original_alias(file.clone(), alias, false))
                        .is_err()
                );
                let picked = Arc::new(save::ExistingSaveTarget::pin(&file).unwrap().unwrap());
                assert!(
                    worker
                        .block_on(second.save_confirmed_overwrite(
                            file.clone(),
                            picked,
                            Some(file.clone()),
                            false,
                        ))
                        .is_err()
                );
                assert!(second.is_dirty().unwrap());
                assert_eq!(fs::read(&canonical).unwrap(), winner);

                let different = root.join("different.md");
                fs::write(&different, b"unrelated old file").unwrap();
                let picked = Arc::new(save::ExistingSaveTarget::pin(&different).unwrap().unwrap());
                worker
                    .block_on(second.save_confirmed_overwrite(
                        different.clone(),
                        picked,
                        Some(file.clone()),
                        false,
                    ))
                    .unwrap();
                assert_eq!(fs::read(&different).unwrap(), b"# Original\nfirst B");
                assert!(
                    !NativeView::shared_save_active(&different.canonicalize().unwrap()).unwrap()
                );

                let copy = root.join("save-as.md");
                worker
                    .block_on(second.save_file(copy.clone(), false, false))
                    .unwrap();
                assert_eq!(fs::read(&copy).unwrap(), b"# Original\nfirst B");
                assert!(!NativeView::shared_save_active(&copy.canonicalize().unwrap()).unwrap());
                drop((first, second));
                assert!(NativeView::shared_save_active(&canonical).unwrap());

                let reopened = NativeView::open_file(&canonical).unwrap();
                assert_eq!(
                    reopened.shared_save_baseline(&canonical).unwrap(),
                    Some(published)
                );
                append(&reopened, " new");
                worker
                    .block_on(reopened.save_file(canonical.clone(), true, false))
                    .unwrap();
                assert_eq!(fs::read(&canonical).unwrap(), b"# Original\nfirst A new");
            });
        });
    }

    #[test]
    fn ordinary_replace_holds_the_path_lock_before_first_shared_activation() {
        with_file("shared-save-first-activation", |root, worker| {
            let file = root.join("draft.md");
            fs::write(&file, b"# Original\n").unwrap();
            let canonical = file.canonicalize().unwrap();
            NativeView::with_shared_save_profile(root, || {
                let writer = NativeView::open_file(&canonical).unwrap();
                let sharing = NativeView::open_file(&canonical).unwrap();
                append(&writer, "ordinary");
                assert!(!NativeView::shared_save_active(&canonical).unwrap());

                let (locked, ready) = tokio::sync::oneshot::channel();
                let (resume, release) = std::sync::mpsc::channel();
                writer.before_next_publication(Box::new(move |_| {
                    locked.send(()).unwrap();
                    release
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                }));

                let (saved, (activation, active_while_locked)) = worker.block_on(async {
                    tokio::join!(writer.save_file(canonical.clone(), true, false), async {
                        ready.await.unwrap();
                        let activation = sharing.activate_shared_save(&canonical).await;
                        let active = NativeView::shared_save_active(&canonical);
                        resume.send(()).unwrap();
                        (activation, active)
                    })
                });
                assert_eq!(activation.unwrap_err().kind(), io::ErrorKind::WouldBlock);
                assert!(!active_while_locked.unwrap());
                saved.unwrap();
                assert_eq!(fs::read(&canonical).unwrap(), b"# Original\nordinary");

                // The held ordinary publish became the new disk baseline.
                // An old owner cannot activate against the pre-publish version.
                assert!(
                    worker
                        .block_on(sharing.activate_shared_save(&canonical))
                        .is_err()
                );
                assert!(!NativeView::shared_save_active(&canonical).unwrap());
                let reopened = NativeView::open_file(&canonical).unwrap();
                worker
                    .block_on(reopened.activate_shared_save(&canonical))
                    .unwrap();
                assert!(NativeView::shared_save_active(&canonical).unwrap());
            });
        });
    }

    #[test]
    fn shared_original_save_rejects_a_different_canonical_destination_even_with_equal_bytes() {
        with_file("shared-save-location", |root, worker| {
            let original = root.join("expected.md");
            let redirected = root.join("different.md");
            let disk = b"# Original\n";
            fs::write(&original, disk).unwrap();
            fs::write(&redirected, disk).unwrap();
            let canonical = original.canonicalize().unwrap();
            NativeView::with_shared_save_profile(root, || {
                let source = NativeView::open_file(&canonical).unwrap();
                worker
                    .block_on(source.activate_shared_save(&canonical))
                    .unwrap();
                append(&source, "dirty");

                // Inject the other resolved destination into the same original
                // save entry; neither directory needs a junction for this guard.
                assert!(matches!(
                    worker.block_on(source.save_file(redirected.clone(), true, false)),
                    Err(SaveError::Other(message)) if message.contains("其他规范位置")
                ));
                assert!(source.is_dirty().unwrap());
                assert_eq!(
                    source.current_body().unwrap().to_utf8(),
                    b"# Original\ndirty"
                );
                assert_eq!(fs::read(&original).unwrap(), disk);
                assert_eq!(fs::read(&redirected).unwrap(), disk);
                assert!(NativeView::shared_save_active(&canonical).unwrap());
                assert!(
                    !NativeView::shared_save_active(&redirected.canonicalize().unwrap()).unwrap()
                );
            });
        });
    }

    #[test]
    fn shared_save_as_honors_only_a_current_confirmation_for_a_different_file() {
        with_file("shared-save-as", |root, worker| {
            let original = root.join("source.md");
            let other = root.join("other.md");
            fs::write(&original, b"source\n").unwrap();
            fs::write(&other, b"other\n").unwrap();
            let original = original.canonicalize().unwrap();
            let other = other.canonicalize().unwrap();
            NativeView::with_shared_save_profile(root, || {
                let source = NativeView::open_file(&original).unwrap();
                let owner = NativeView::open_file(&other).unwrap();
                worker.block_on(owner.activate_shared_save(&other)).unwrap();
                let stale = Arc::new(save::ExistingSaveTarget::pin(&other).unwrap().unwrap());
                append(&source, "separate draft");
                append(&owner, "first writer");
                worker
                    .block_on(owner.save_file(other.clone(), true, false))
                    .unwrap();
                assert!(
                    worker
                        .block_on(source.save_confirmed_overwrite(
                            other.clone(),
                            stale,
                            Some(original.clone()),
                            false,
                        ))
                        .is_err()
                );
                assert!(source.is_dirty().unwrap());
                assert_eq!(fs::read(&other).unwrap(), b"other\nfirst writer");

                let confirmed = Arc::new(save::ExistingSaveTarget::pin(&other).unwrap().unwrap());
                worker
                    .block_on(source.save_confirmed_overwrite(
                        other.clone(),
                        confirmed,
                        Some(original.clone()),
                        false,
                    ))
                    .unwrap();
                assert_eq!(fs::read(&other).unwrap(), b"source\nseparate draft");
                assert_eq!(fs::read(&original).unwrap(), b"source\n");
                assert_eq!(
                    source.shared_save_baseline(&other).unwrap(),
                    NativeView::open_file(&other)
                        .unwrap()
                        .save_baseline_identity()
                );
                append(&owner, "stale second write");
                assert!(
                    worker
                        .block_on(owner.save_file(other.clone(), true, false))
                        .is_err()
                );
                assert!(owner.is_dirty().unwrap());
                assert_eq!(fs::read(&other).unwrap(), b"source\nseparate draft");
            });
        });
    }

    #[test]
    fn shared_saves_reject_missing_baseline_and_invalid_marker_without_publishing() {
        with_file("shared-save-reject", |root, worker| {
            let file = root.join("draft.md");
            let original: Arc<[u8]> = Arc::from(b"# Original\n".as_slice());
            fs::write(&file, &original).unwrap();
            let canonical = file.canonicalize().unwrap();
            NativeView::with_shared_save_profile(root, || {
                let opened = NativeView::open_file(&canonical).unwrap();
                worker
                    .block_on(opened.activate_shared_save(&canonical))
                    .unwrap();
                let stale = NativeView::receive_clean_file(
                    "# Original\n",
                    UTF8,
                    doc::Eol::Lf,
                    Some(original.clone()),
                )
                .unwrap();
                append(&stale, "unknown identity");
                assert!(
                    worker
                        .block_on(stale.save_file(canonical.clone(), true, false))
                        .is_err()
                );
                assert!(stale.is_dirty().unwrap());
                assert_eq!(fs::read(&canonical).unwrap(), original.as_ref());

                let profile = root.join("texzi/shared-saves-v1");
                let marker = fs::read_dir(profile)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| path.extension().is_some_and(|ext| ext == "active"))
                    .unwrap();
                fs::write(marker, b"invalid marker").unwrap();
                append(&opened, "known identity");
                assert!(
                    worker
                        .block_on(opened.save_file(canonical.clone(), true, false))
                        .is_err()
                );
                assert!(opened.is_dirty().unwrap());
                assert_eq!(fs::read(&canonical).unwrap(), original.as_ref());
            });
        });
    }

    fn append(doc: &NativeView, text: &str) {
        let before = doc.snapshot().unwrap();
        let end = before.rope.len_bytes();
        let caret = end + text.len();
        doc.edit(
            before.revision,
            before.view_epoch,
            vec![(end..end, text.into())],
            ExternalSelections {
                primary: 0,
                ranges: vec![(caret, caret)],
            },
            ExternalEditKind::Typing,
        )
        .unwrap();
    }

    #[test]
    fn new_file_uses_selected_encoding_and_eol_without_changing_existing_formats() {
        with_file("new-file-format", |dir, worker| {
            let format = Format {
                encoding: Encoding::Utf16Le,
                bom: true,
            };
            let target = dir.join("new.txt");
            let doc = NativeView::new_file(format, doc::Eol::Lf);
            append(&doc, "A\nB");
            worker
                .block_on(doc.save_file(target.clone(), false, false))
                .unwrap();
            assert_eq!(fs::read(target).unwrap(), b"\xff\xfeA\x00\n\x00B\x00");

            let existing = dir.join("existing.txt");
            let original = b"a\r\nb\n";
            fs::write(&existing, original).unwrap();
            let doc = NativeView::open_file(&existing).unwrap();
            worker
                .block_on(doc.save_file(existing.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(existing).unwrap(), original);
        });
    }

    #[test]
    fn complete_import_reports_reading_before_decode_and_model_build() {
        with_file("import-progress", |dir, _| {
            let path = dir.join("exact.txt");
            let chunk = 64 * 1024;
            let bytes = b"a".repeat(chunk + 7);
            fs::write(&path, &bytes).unwrap();
            let source = doc::files::paged::FileSource::open(&path).unwrap();
            let cancel = AtomicBool::new(false);
            let mut stages = Vec::new();
            let prepared = PreparedFile::from_source_with_progress(
                &source,
                source.len,
                &cancel,
                None,
                |stage| stages.push(stage),
            )
            .unwrap();
            assert_eq!(
                stages,
                [
                    SourcePreparation::Reading(0),
                    SourcePreparation::Reading(chunk as u64),
                    SourcePreparation::Reading(source.len),
                    SourcePreparation::Decoding,
                    SourcePreparation::Building,
                ]
            );
            assert_eq!(prepared.attach().unwrap().text().unwrap().as_bytes(), bytes);

            stages.clear();
            let stopped = PreparedFile::from_source_with_progress(
                &source,
                source.len,
                &cancel,
                None,
                |stage| {
                    stages.push(stage);
                    if stage == SourcePreparation::Reading(chunk as u64) {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
            );
            assert!(stopped.is_err());
            assert_eq!(
                stages,
                [
                    SourcePreparation::Reading(0),
                    SourcePreparation::Reading(chunk as u64)
                ],
            );
        });
    }

    #[test]
    fn arbitrary_extensions_keep_strict_editing_for_supported_encodings() {
        with_file("arbitrary-extension", |dir, worker| {
            let cases: &[(&str, &[u8], Encoding, &str)] = &[
                (
                    "无后缀 # %",
                    "甲\r\n乙".as_bytes(),
                    Encoding::Utf8,
                    "甲\n乙",
                ),
                (
                    "data.dat",
                    b"\xff\xfeA\x00\r\x00\n\x00",
                    Encoding::Utf16Le,
                    "A\n",
                ),
                (
                    "other.any",
                    b"\xc4\xe3\xba\xc3",
                    Encoding::GbkWebEncodingRs0844,
                    "你好",
                ),
                (
                    "compressed.zip",
                    b"\x90\x30\x81\x30",
                    Encoding::Gb18030WebEncodingRs0844,
                    "\u{10000}",
                ),
                (
                    "gif-notes",
                    b"GIF89a is a format identifier\n",
                    Encoding::Utf8,
                    "GIF89a is a format identifier\n",
                ),
                (
                    "pdf-recipe",
                    b"%PDF-1.7 example\n1 0 obj\n",
                    Encoding::Utf8,
                    "%PDF-1.7 example\n1 0 obj\n",
                ),
                (
                    "ansi.log",
                    b"\x1b[32mOK\x1b[0m\x08\x0b\n",
                    Encoding::Utf8,
                    "\x1b[32mOK\x1b[0m\x08\x0b\n",
                ),
            ];
            for &(name, bytes, codec, expected) in cases {
                let path = dir.join(name);
                fs::write(&path, bytes).unwrap();
                let source = doc::files::paged::FileSource::open(&path).unwrap();
                let prepared =
                    PreparedFile::from_source(&source, source.len, &AtomicBool::new(false), None)
                        .unwrap();
                assert_eq!(prepared.files.format.encoding, codec);
                let view = prepared.attach().unwrap();
                assert_eq!(view.snapshot().unwrap().rope.to_string(), expected);
                worker
                    .block_on(view.save_file(path.clone(), true, false))
                    .unwrap();
                assert_eq!(fs::read(path).unwrap(), bytes);
            }
        });
    }

    #[test]
    fn unsupported_malformed_and_binary_bytes_do_not_prepare_an_editable_store() {
        with_file("unsafe-bytes", |dir, _| {
            let mut late_nul = vec![b'a'; doc::files::BYTE_PREVIEW_BYTES + 1];
            late_nul.push(0);
            for bytes in [
                b"\xff\xfe\x00\x00A\x00\x00\x00".as_slice(),
                b"\xef\xbb\xbf\xff",
                b"A\0B",
                b"\x89PNG\r\n\x1a\n",
                b"GIF89a\x01\0\x01\0\x80\0\0",
                b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF",
                &late_nul,
            ] {
                let path = dir.join("input.txt");
                fs::write(&path, bytes).unwrap();
                let source = doc::files::paged::FileSource::open(&path).unwrap();
                let result =
                    PreparedFile::from_source(&source, source.len, &AtomicBool::new(false), None);
                let Err(PrepareError::BytePreview(preview)) = result else {
                    panic!("unsafe bytes would reach the editor");
                };
                assert_eq!(preview.total, bytes.len() as u64);
                assert_eq!(
                    preview.shown as usize,
                    bytes.len().min(doc::files::BYTE_PREVIEW_BYTES)
                );
                assert!(preview.text.starts_with("00000000  "));
                assert!(!preview.text.contains('\0'));
                assert_eq!(fs::read(&path).unwrap(), bytes);
            }
        });
    }

    #[test]
    fn recovery_byte_limit_counts_only_the_extra_bytes_of_crlf() {
        let fits = |text| recovery_text_fits(text, 8, 2);
        assert!(fits("abcdefgh"));
        assert!(fits("abc\r\nde\r\nf"));
        assert!(fits("中\r\n🙂"));
        assert!(!fits("abc\r\nde\r\nfg"));
        assert!(!fits("abcd\r\nefgh"));
        assert!(!fits("abc\rde\nfX"));
        assert!(!fits("中\r🙂x"));

        assert!(!recovery_text_fits("abc\r\nde\r\nf", 8, 1));
    }

    #[test]
    fn dense_file_stays_out_of_the_editor_with_its_detected_encoding() {
        with_file("many-lines", |dir, _| {
            let path = dir.join("dense.txt");
            let mut bytes = Vec::with_capacity(2 + 2 * MAX_EDIT_LINES);
            bytes.extend_from_slice(b"\xff\xfe");
            for _ in 0..MAX_EDIT_LINES {
                bytes.extend_from_slice(b"\n\0");
            }
            fs::write(&path, bytes).unwrap();
            let file = doc::files::paged::FileSource::open(&path).unwrap();
            let prepared =
                PreparedFile::from_source(&file, u64::MAX, &AtomicBool::new(false), None);
            assert!(matches!(
                prepared,
                Err(PrepareError::LineLimit(Encoding::Utf16Le))
            ));
        });
    }

    #[test]
    fn saving_without_edits_preserves_encoding_bom_and_newlines() {
        with_file("roundtrip", |dir, worker| {
            let cases: &[&[u8]] = &[
                b"line\nnext\r\n",
                b"\xef\xbb\xbfline\r\n",
                b"\xff\xfeA\x00\r\x00\n\x00",
                b"\xfe\xff\x00A\x00\n",
                b"\xd6\xd0\xce\xc4\r\n",
                b"\x94\x39\xfc\x36\n",
            ];
            for (index, bytes) in cases.iter().enumerate() {
                let path = dir.join(format!("{index}.txt"));
                fs::write(&path, bytes).unwrap();
                let doc = NativeView::open_file(&path).unwrap();
                worker
                    .block_on(doc.save_file(path.clone(), true, false))
                    .unwrap();
                assert_eq!(&fs::read(path).unwrap(), bytes);
                assert!(!doc.is_dirty().unwrap());
            }
        });
    }

    #[test]
    fn line_endings_save_as_preserves_utf16_bom_then_reopens_and_undoes() {
        with_file("line-ending-save-as", |dir, worker| {
            let original = dir.join("mixed.txt");
            let copy = dir.join("lf.txt");
            let format = Format {
                encoding: Encoding::Utf16Le,
                bom: true,
            };
            let before = doc::files::encode("甲\r\n乙\n😀\r", format).unwrap();
            fs::write(&original, &before).unwrap();
            let document = NativeView::open_file(&original).unwrap();
            let untouched = document.snapshot().unwrap();
            let frozen = document.freeze_search_scope(&[(0, 3)]).unwrap();
            assert_eq!(document.current_body().unwrap().uniform_eol(), None);

            assert!(document.convert_line_endings(doc::Eol::Lf).unwrap());
            assert!(!document.convert_line_endings(doc::Eol::Lf).unwrap());
            assert!(document.is_dirty().unwrap());
            assert_eq!(fs::read(&original).unwrap(), before);
            let changed = document.snapshot().unwrap();
            assert_eq!(changed.selections, untouched.selections);
            assert!(changed.rope.is_instance(&untouched.rope));
            let (snapshot, _) = document.search_snapshot().unwrap();
            assert_eq!(frozen.borrow().ranges(snapshot.revision).unwrap(), [0..3]);
            worker
                .block_on(document.save_file(copy.clone(), false, false))
                .unwrap();
            assert_eq!(
                fs::read(&copy).unwrap(),
                doc::files::encode("甲\n乙\n😀\n", format).unwrap()
            );
            assert_eq!(fs::read(&original).unwrap(), before);
            let reopened = NativeView::open_file(&copy).unwrap();
            assert_eq!(reopened.recovery_format().0, format);
            assert_eq!(
                reopened.current_body().unwrap().uniform_eol(),
                Some(doc::Eol::Lf)
            );
            assert!(!document.is_dirty().unwrap());

            document.undo_redo(true).unwrap();
            assert_eq!(document.current_body().unwrap().uniform_eol(), None);
            worker
                .block_on(document.save_file(copy.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(copy).unwrap(), before);
        });
    }

    #[test]
    fn line_endings_recovery_preserves_legacy_spelling_and_an_empty_documents_default() {
        with_file("line-ending-recovery", |dir, worker| {
            let bytes: Arc<[u8]> = Arc::from([0x80, b'\r', b'\n', 0xa2, 0xe3, b'\n']);
            let path = dir.join("source.txt");
            fs::write(&path, &bytes).unwrap();
            let format = Format {
                encoding: Encoding::Gb18030WebEncodingRs0844,
                bom: false,
            };
            let source = doc::files::paged::FileSource::open(&path).unwrap();
            let native = PreparedFile::from_source(
                &source,
                4096,
                &AtomicBool::new(false),
                Some(format.encoding),
            )
            .unwrap()
            .attach()
            .unwrap();
            assert!(native.convert_line_endings(doc::Eol::CrLf).unwrap());
            let body = native.current_body().unwrap();
            let expected = [0x80, b'\r', b'\n', 0xa2, 0xe3, b'\r', b'\n'];
            assert_eq!(doc::files::encode_body(&body, format).unwrap(), expected);
            let raw = Arc::from(String::from_utf8(body.to_utf8()).unwrap());
            let recovered = NativeView::recover_file(
                raw,
                format,
                body.default_eol(),
                Some(bytes.clone()),
                Some(Sha256::digest(expected).into()),
            )
            .unwrap();
            assert!(recovered.is_dirty().unwrap());
            assert_eq!(fs::read(&path).unwrap(), bytes.as_ref());
            worker
                .block_on(recovered.save_file(path.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(path).unwrap(), expected);

            // Retyping the same character removes its original byte spelling.
            for (range, inserted, caret) in [(0..3, "", 0), (0..0, "€", 3)] {
                let before = native.snapshot().unwrap();
                native
                    .edit(
                        before.revision,
                        before.view_epoch,
                        vec![(range, inserted.into())],
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(caret, caret)],
                        },
                        ExternalEditKind::Other,
                    )
                    .unwrap();
            }
            let retyped = native.current_body().unwrap();
            let wire = doc::files::encode_body(&retyped, format).unwrap();
            assert_eq!(wire, [0xa2, 0xe3, b'\r', b'\n', 0xa2, 0xe3, b'\r', b'\n']);
            let restored = NativeView::recover_file(
                Arc::from(String::from_utf8(retyped.to_utf8()).unwrap()),
                format,
                retyped.default_eol(),
                Some(bytes),
                Some(Sha256::digest(&wire).into()),
            )
            .unwrap();
            assert_eq!(
                doc::files::encode_body(&restored.current_body().unwrap(), format).unwrap(),
                wire
            );

            let empty = NativeView::new_file(UTF8, doc::Eol::CrLf);
            assert!(empty.convert_line_endings(doc::Eol::Lf).unwrap());
            assert!(empty.is_dirty().unwrap());
            let blank = NativeView::recover_file(
                Arc::from(""),
                UTF8,
                empty.current_body().unwrap().default_eol(),
                None,
                None,
            )
            .unwrap();
            append(&blank, "a\n");
            assert_eq!(blank.current_body().unwrap().to_utf8(), b"a\n");
            empty.undo_redo(true).unwrap();
            assert_eq!(
                empty.current_body().unwrap().uniform_eol(),
                Some(doc::Eol::CrLf)
            );
            assert!(!empty.is_dirty().unwrap());
        });
    }

    #[test]
    fn compared_overwrite_rechecks_content_and_file_identity() {
        with_file("compared-overwrite", |dir, worker| {
            let path = dir.join("race.txt");
            fs::write(&path, b"base").unwrap();
            let document = NativeView::open_file(&path).unwrap();
            append(&document, "X");
            fs::write(&path, b"disk").unwrap();
            assert!(
                worker
                    .block_on(document.save_file(path.clone(), true, false))
                    .is_err()
            );
            let observed = doc::files::paged::FileSource::open(&path).unwrap();
            let identity = observed.save_identity().unwrap();
            let expected: Arc<[u8]> = Arc::from(b"disk".as_slice());
            fs::write(&path, b"next").unwrap();
            assert!(
                worker
                    .block_on(document.save_compared(
                        path.clone(),
                        identity,
                        expected.clone(),
                        false
                    ))
                    .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), b"next");
            let temp = dir.join("temp.txt");
            fs::write(&temp, b"disk").unwrap();
            fs::rename(temp, &path).unwrap();
            assert!(
                worker
                    .block_on(document.save_compared(
                        path.clone(),
                        identity,
                        expected.clone(),
                        false
                    ))
                    .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), b"disk");
            assert!(document.is_dirty().unwrap());
            let fresh = doc::files::paged::FileSource::open(&path)
                .unwrap()
                .save_identity()
                .unwrap();
            worker
                .block_on(document.save_compared(path.clone(), fresh, expected, false))
                .unwrap();
            assert_eq!(fs::read(path).unwrap(), b"baseX");
            assert!(!document.is_dirty().unwrap());
        });
    }

    #[test]
    fn late_save_completion_keeps_a_newer_line_ending_conversion_dirty() {
        with_file("line-ending-save-race", |dir, worker| {
            let path = dir.join("race.txt");
            fs::write(&path, b"one\r\ntwo\nthree").unwrap();
            let document = NativeView::open_file(&path).unwrap();
            document.convert_line_endings(doc::Eol::Lf).unwrap();
            let (started, ready) = tokio::sync::oneshot::channel();
            let (resume, blocked) = std::sync::mpsc::channel();
            document.before_next_publication(Box::new(move |_| {
                started.send(()).unwrap();
                blocked
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            }));
            worker.block_on(async {
                let convert = async {
                    ready.await.unwrap();
                    document.convert_line_endings(doc::Eol::CrLf).unwrap();
                    resume.send(()).unwrap();
                };
                let (save, ()) =
                    tokio::join!(document.save_file(path.clone(), true, false), convert);
                save.unwrap();
            });
            assert_eq!(fs::read(&path).unwrap(), b"one\ntwo\nthree");
            assert!(document.is_dirty().unwrap());
            worker
                .block_on(document.save_file(path.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(path).unwrap(), b"one\r\ntwo\r\nthree");
            assert!(!document.is_dirty().unwrap());
        });
    }

    #[test]
    fn read_only_and_unrepresentable_saves_keep_original_and_dirty() {
        with_file("retry-save", |dir, worker| {
            let original = dir.join("original.txt");
            let copy = dir.join("copy.txt");
            let bytes = b"\xd6\xd0\r\n";
            fs::write(&original, bytes).unwrap();
            let doc = NativeView::open_file(&original).unwrap();
            append(&doc, "😀");
            assert!(matches!(
                worker.block_on(doc.save_file(original.clone(), true, false)),
                Err(SaveError::Encoding)
            ));
            let mut permissions = fs::metadata(&original).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&original, permissions.clone()).unwrap();
            assert!(matches!(
                worker.block_on(doc.save_file(original.clone(), true, true)),
                Err(SaveError::Other(_))
            ));
            permissions.set_readonly(false);
            fs::set_permissions(&original, permissions).unwrap();
            assert_eq!(fs::read(&original).unwrap(), bytes);
            assert!(doc.is_dirty().unwrap());
            worker
                .block_on(doc.save_file(copy.clone(), false, true))
                .unwrap();
            assert_eq!(fs::read_to_string(&copy).unwrap(), "中\r\n😀");
            let copy_doc = NativeView::open_file(&copy).unwrap();
            assert_eq!(copy_doc.text().unwrap(), "中\n😀");
            assert!(!doc.is_dirty().unwrap());

            append(&doc, "!");
            worker
                .block_on(doc.save_file(copy.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read_to_string(&copy).unwrap(), "中\r\n😀!");
            assert!(!doc.is_dirty().unwrap());

            append(&doc, "?");
            fs::write(&copy, b"outside").unwrap();
            assert!(matches!(
                worker.block_on(doc.save_file(copy.clone(), true, false)),
                Err(SaveError::Other(_))
            ));
            assert_eq!(fs::read(copy).unwrap(), b"outside");
            assert!(doc.is_dirty().unwrap());
        });
    }

    #[test]
    fn occupied_copy_preserves_file_and_draft_for_both_save_routes() {
        with_file("occupied-copy", |dir, worker| {
            let original = dir.join("original.md");
            let occupied = dir.join("taken.txt");
            fs::write(&original, b"original\r\n").unwrap();
            fs::write(&occupied, b"outside\n").unwrap();
            let document = NativeView::open_file(&original).unwrap();
            append(&document, "draft");
            let revision = document.body_snapshot().unwrap().revision.0;
            for result in [
                worker
                    .block_on(document.save_file(occupied.clone(), false, false))
                    .map(|_| ()),
                worker
                    .block_on(document.write_draft_copy(occupied.clone(), revision, false))
                    .map(|_| ()),
            ] {
                assert!(
                    matches!(result, Err(SaveError::Other(message)) if message.starts_with("目标文件已存在"))
                );
                assert!(document.is_dirty().unwrap());
                assert_eq!(document.body_snapshot().unwrap().revision.0, revision);
                assert_eq!(fs::read(&original).unwrap(), b"original\r\n");
                assert_eq!(fs::read(&occupied).unwrap(), b"outside\n");
                assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
            }
        });
    }

    #[test]
    fn save_as_original_spelling_refuses_equal_byte_impostor_at_publication() {
        with_file("alias-save-identity", |dir, worker| {
            let path = dir.join("original.md");
            let saved_original = dir.join("renamed-original.md");
            let original = b"original\r\n";
            fs::write(&path, original).unwrap();
            let canonical = path.canonicalize().unwrap();
            assert_ne!(path, canonical);
            let document = NativeView::open_file(&canonical).unwrap();
            append(&document, "draft");
            let alias = Arc::new(save::OriginalSaveAlias::pin(&canonical, &path).unwrap());

            let hook_path = path.clone();
            let hook_original = saved_original.clone();
            document.before_next_publication(Box::new(move |_| {
                fs::rename(&hook_path, &hook_original).unwrap();
                fs::write(&hook_path, original).unwrap();
            }));
            let result =
                worker.block_on(document.save_original_alias(path.clone(), alias.clone(), false));
            assert_eq!(fs::read(&saved_original).unwrap(), original);
            assert_eq!(
                fs::read(&path).unwrap(),
                original,
                "the impostor must not be overwritten"
            );
            assert!(result.is_err());
            assert!(
                worker
                    .block_on(document.save_original_alias(path.clone(), alias, false))
                    .is_err()
            );
            assert_eq!(
                fs::read(&path).unwrap(),
                original,
                "retry cannot renew the alias proof"
            );
            assert!(document.is_dirty().unwrap());
        });
    }
}
