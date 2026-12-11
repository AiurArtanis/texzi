use super::*;
use doc::files::{
    BytePreview, Encoding, FileError, Format, LoadedBytes, is_binary_sample, is_binary_text, save,
};
use sha2::{Digest, Sha256};
use std::{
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
    pub(super) keep_dirty_revision: Option<doc::Revision>,
    #[cfg(test)]
    before_publish: Option<BeforePublish>,
}

struct DiskContents {
    bytes: Arc<[u8]>,
    token: Option<doc::StateToken>,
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
            keep_dirty_revision: None,
            #[cfg(test)]
            before_publish: None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum SaveError {
    Encoding,
    Other(String),
}

enum SaveTarget {
    Create,
    Replace,
    OriginalAlias(Arc<save::OriginalSaveAlias>),
    ConfirmedOverwrite(Arc<save::ExistingSaveTarget>),
}

impl NativeView {
    pub(crate) fn has_disk_baseline(&self) -> bool {
        self.owner.files.borrow().disk.is_some()
    }

    pub(crate) fn recovery_format(&self) -> (Format, Option<Arc<[u8]>>) {
        let state = self.owner.files.borrow();
        (
            state.format,
            state.disk.as_ref().map(|disk| disk.bytes.clone()),
        )
    }

    pub(crate) fn recover_file(
        raw: Arc<str>,
        format: Format,
        eol: doc::Eol,
        original: Option<Arc<[u8]>>,
        legacy_wire_sha256: Option<[u8; 32]>,
    ) -> Result<Rc<Self>, String> {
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
            Err(format!(
                "草稿超过完整编辑上限（{} MiB）",
                MAX_EDIT_BYTES / (1024 * 1024)
            ))
        } else {
            Ok(())
        }
    }

    pub(crate) fn from_recovery(
        raw: Arc<str>,
        format: Format,
        eol: doc::Eol,
        original: Option<Arc<[u8]>>,
        legacy_wire_sha256: Option<[u8; 32]>,
        cancel: &AtomicBool,
    ) -> Result<Self, PrepareError> {
        Self::check_recovery_size(raw.len()).map_err(PrepareError::RecoveryLimit)?;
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
                raw,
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
        let disk = original.map(|bytes| DiskContents { bytes, token: None });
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

    pub(crate) async fn save_confirmed_overwrite(
        &self,
        path: PathBuf,
        target: Arc<save::ExistingSaveTarget>,
        use_utf8: bool,
    ) -> Result<SaveCompletion, SaveError> {
        self.save_file_to(path, SaveTarget::ConfirmedOverwrite(target), use_utf8)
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
        let (format, bytes) = self
            .write_snapshot(&snapshot, path, target, use_utf8)
            .await?;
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
            files.disk = Some(DiskContents {
                bytes,
                token: Some(snapshot.token),
            });
        }
        self.notify();
        Ok(SaveCompletion {
            revision: snapshot.revision.0,
            newer_edits: current.revision != snapshot.revision,
        })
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
        self.write_snapshot(&snapshot, path, SaveTarget::Create, use_utf8)
            .await?;
        Ok(Some(snapshot.revision.0))
    }

    async fn write_snapshot(
        &self,
        snapshot: &doc::Snapshot,
        path: PathBuf,
        target: SaveTarget,
        use_utf8: bool,
    ) -> Result<(Format, Arc<[u8]>), SaveError> {
        let replace = !matches!(target, SaveTarget::Create);
        let (format, original, unchanged) = {
            let files = self.owner.files.borrow();
            let format = if use_utf8 { UTF8 } else { files.format };
            let original = files.disk.as_ref();
            let unchanged = original
                .filter(|disk| disk.token == Some(snapshot.token) && format == files.format)
                .map(|disk| disk.bytes.clone());
            let expected = if matches!(target, SaveTarget::Replace | SaveTarget::OriginalAlias(_)) {
                Some(
                    original
                        .ok_or_else(|| SaveError::Other("缺少已打开文件的保存基准。".into()))?
                        .bytes
                        .clone(),
                )
            } else {
                None
            };
            (format, expected, unchanged)
        };
        let body = snapshot.body.clone();
        #[cfg(test)]
        let (test_snapshot, before_publish) = (
            snapshot.clone(),
            self.owner.files.borrow_mut().before_publish.take(),
        );
        let bytes = blocking(move || -> Result<Arc<[u8]>, SaveError> {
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
            #[cfg(test)]
            if let Some(hook) = before_publish {
                hook(&test_snapshot);
            }
            let write = match &target {
                SaveTarget::OriginalAlias(alias) => save::write_original_alias(
                    &path,
                    &bytes,
                    original
                        .as_deref()
                        .expect("original alias has a disk baseline"),
                    alias,
                ),
                SaveTarget::ConfirmedOverwrite(target) => target.write(&path, &bytes),
                _ => save::write(&path, &bytes, original.as_deref()),
            };
            write.map_err(|error| {
                if !replace && error.kind() == std::io::ErrorKind::AlreadyExists {
                    SaveError::Other("目标文件已存在。已有文件已保留，请改用新文件名。".into())
                } else {
                    SaveError::Other(error.to_string())
                }
            })?;
            Ok(bytes)
        })
        .await
        .map_err(|error| SaveError::Other(error.to_string()))??;
        Ok((format, bytes))
    }
}

pub(crate) struct SaveCompletion {
    pub(crate) revision: u64,
    pub(crate) newer_edits: bool,
}

fn save_state_error(error: doc::Error) -> SaveError {
    SaveError::Other(err(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
