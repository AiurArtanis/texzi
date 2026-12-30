//! Opening a file in two steps: read it, on any thread, then show it.
//!
//! Every handle and every byte belongs to one object, opened once. The second
//! step runs on the UI thread and never asks the disk for that file again.
use super::*;
use crate::editor_owner::{PrepareError, PreparedFile};
use file_location::{FileLocation, Target};
use texzi_document::files::{BytePreview, Encoding, paged::FileSource};

enum Content {
    Text(PreparedFile),
    /// Too large to edit as a whole, or past the line limit in this encoding.
    Paged(Option<Encoding>),
    Bytes(BytePreview),
}

pub(super) struct Opened {
    pub(super) path: PathBuf,
    pub(super) file: Arc<FileSource>,
    pub(super) pin: Option<FileLocation>,
    // Pages edited earlier wait for this file in the recovery folder.
    pages: bool,
    content: Content,
}

impl Opened {
    /// `paged` skips reading the whole text. `cancel` ends a long read early.
    pub(super) fn read(
        path: PathBuf,
        target: Target,
        encoding: Option<Encoding>,
        paged: bool,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let Target { file, pin } = target;
        let pages = large_file::pages::has_record(&path);
        let content = if file.len >= LARGE_BYTES || pages || paged {
            Content::Paged(None)
        } else {
            match PreparedFile::from_source(&file, LARGE_BYTES - 1, cancel, encoding) {
                Ok(prepared) => Content::Text(prepared),
                Err(PrepareError::LineLimit(encoding)) => Content::Paged(Some(encoding)),
                Err(PrepareError::BytePreview(preview)) => Content::Bytes(preview),
                Err(error) => return Err(error.to_string()),
            }
        };
        Ok(Self {
            path,
            file: Arc::new(file),
            pin,
            pages,
            content,
        })
    }
}

impl Shell {
    pub(super) fn show_opened(
        self: &Rc<Self>,
        opened: Opened,
        restored_view: Option<session_recovery::EditorView>,
        defer_restored_rich: bool,
    ) -> Result<Rc<Document>, String> {
        let Opened {
            path,
            file,
            pin,
            pages,
            content,
        } = opened;
        let prepared = match content {
            Content::Text(prepared) => prepared,
            Content::Paged(encoding) => {
                return Ok(self.show_large(path, file, pin, pages, encoding, restored_view, None));
            }
            Content::Bytes(preview) => {
                return Ok(self.show_byte_preview(path, file, pin, preview));
            }
        };
        let source = self.owner.run(|| prepared.attach())?;
        if let Some(view) = &restored_view {
            view.restore_source(&source);
        }
        let defer_rich = defer_restored_rich
            && restored_view
                .as_ref()
                .is_some_and(session_recovery::EditorView::can_defer_rich)
            && self.initial_markdown_rich(Some(&path), source.disk_len(), Some(true));
        self.remember(&path);
        let id = self.next.get();
        self.next.set(id + 1);
        let mode = restored_view.as_ref().map(|view| view.rich && !defer_rich);
        let rich = self.initial_markdown_rich(Some(&path), source.disk_len(), mode);
        let doc = self.make_pinned_document(id, source, Some(path), None, rich, pin);
        self.show_new(doc.clone());
        if let Some(view) = restored_view {
            if defer_rich {
                view.restore_in_mode(&doc, true);
                doc.restoring_rich.set(true);
                doc.pending_mode.set(Some(true));
            } else {
                view.restore_view(&doc);
            }
        }
        Ok(doc)
    }
}
