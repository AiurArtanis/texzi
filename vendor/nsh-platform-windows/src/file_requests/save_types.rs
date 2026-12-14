use std::{
    cell::{Cell, RefCell},
    path::Path,
};

use nsh_core::file_dialog::{FileFilter, SaveDialog};
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FDE_OVERWRITE_RESPONSE, FDE_SHAREVIOLATION_RESPONSE, FDEOR_DEFAULT, FDESVR_DEFAULT,
            IFileDialog, IFileDialogEvents, IFileDialogEvents_Impl, IShellItem,
        },
    },
    core::{HSTRING, Ref, Result, implement, w},
};

fn document_filters() -> [FileFilter; 3] {
    [
        FileFilter::new("Markdown", ["md", "markdown"]),
        FileFilter::new("纯文本", ["txt"]),
        // The pinned filter normalizer keeps the final `*` of `*.*`.
        FileFilter::new("所有文件", ["*.*"]),
    ]
}

/// Applies the document types shared by Texzi's three native save pickers.
pub fn with_document_save_types(mut dialog: SaveDialog) -> SaveDialog {
    dialog.filters = document_filters().into();
    dialog
}

fn english_document_filters() -> [FileFilter; 3] {
    let mut filters = document_filters();
    filters[1].name = "Plain Text".into();
    filters[2].name = "All Files".into();
    filters
}

/// The translated picker keeps exactly the same type order and extensions.
pub fn with_english_document_save_types(mut dialog: SaveDialog) -> SaveDialog {
    dialog.filters = english_document_filters().into();
    dialog
}

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveType {
    Markdown = 1,
    PlainText = 2,
    AllFiles = 3,
}

impl SaveType {
    fn from_index(index: u32) -> Option<Self> {
        match index {
            1 => Some(Self::Markdown),
            2 => Some(Self::PlainText),
            3 => Some(Self::AllFiles),
            _ => None,
        }
    }
}

pub(super) fn initial_type(request: &SaveDialog) -> Option<SaveType> {
    let filters = document_filters();
    if request.filters != filters && request.filters != english_document_filters() {
        return None;
    }
    Some(match request.file_name.as_deref() {
        None | Some("") => SaveType::PlainText,
        Some(name) if filters[0].matches(Path::new(name)) => SaveType::Markdown,
        Some(name) if filters[1].matches(Path::new(name)) => SaveType::PlainText,
        Some(_) => SaveType::AllFiles,
    })
}

pub(super) fn configure_initial(
    dialog: &IFileDialog,
    initial: SaveType,
    suggestion: Option<&str>,
) -> Result<()> {
    // SAFETY: the caller owns this COM dialog on the current STA. All string
    // buffers live through these calls and the dialog copies them.
    unsafe {
        dialog.SetFileTypeIndex(initial as u32)?;
        // An empty default still enables Shell tracking for concrete types
        // and gives *.* an empty original value to restore on every switch.
        dialog.SetDefaultExtension(w!(""))?;
        if let Some(suggestion) = suggestion {
            dialog.SetFileName(&HSTRING::from(suggestion))?;
        }
    }
    Ok(())
}

pub(super) fn advise(
    dialog: &IFileDialog,
    initial: SaveType,
    suggestion: Option<String>,
) -> Result<u32> {
    let events: IFileDialogEvents = SaveTypeEvents {
        selected: Cell::new(initial),
        suggestion: RefCell::new(suggestion),
    }
    .into();
    // SAFETY: the dialog retains the interface until the caller unadvises on this STA.
    unsafe { dialog.Advise(&events) }
}

fn replacement_suggestion(previous: &str, to: SaveType) -> Option<String> {
    let (stem, extension) = previous.rsplit_once('.')?;
    // An unchanged suggestion can cross All Files before switching to
    // another concrete type. Its actual suffix still identifies the format.
    let markdown =
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown");
    let plain_text = extension.eq_ignore_ascii_case("txt");
    let to_extension = match (to, markdown, plain_text) {
        (SaveType::Markdown, false, true) => "md",
        (SaveType::PlainText, true, false) => "txt",
        _ => return None,
    };
    Some(format!("{stem}.{to_extension}"))
}

fn current_filename(dialog: &IFileDialog) -> Option<String> {
    // SAFETY: this is the callback's dialog on its own STA, and COM owns the
    // returned string until CoTaskMemFree after the copy.
    unsafe {
        let name = dialog.GetFileName().ok()?;
        let copied = (!name.is_null()).then(|| name.to_string().ok()).flatten();
        CoTaskMemFree(Some(name.0.cast()));
        copied
    }
}

#[implement(IFileDialogEvents)]
struct SaveTypeEvents {
    selected: Cell<SaveType>,
    suggestion: RefCell<Option<String>>,
}

impl IFileDialogEvents_Impl for SaveTypeEvents_Impl {
    fn OnTypeChange(&self, dialog: Ref<IFileDialog>) -> Result<()> {
        let dialog = dialog.ok()?;
        // SAFETY: the Shell supplies the live dialog on this STA.
        let Some(selected) = SaveType::from_index(unsafe { dialog.GetFileTypeIndex()? }) else {
            return Ok(());
        };
        let previous_type = self.selected.replace(selected);
        if previous_type == selected {
            return Ok(());
        }
        // Leave the Shell's extension tracking active for the shown dialog.
        if let Some(previous) = self.suggestion.take() {
            let current = current_filename(dialog);
            if let Some(next) = replacement_suggestion(&previous, selected) {
                if current.as_deref() == Some(previous.as_str()) {
                    // Only update the app's own still-visible suggestion. The
                    // Shell may already have updated it when changing types.
                    unsafe { dialog.SetFileName(&HSTRING::from(next.as_str()))? };
                    self.suggestion.replace(Some(next));
                } else if current.as_deref() == Some(next.as_str()) {
                    self.suggestion.replace(Some(next));
                }
            } else if current.as_deref() == Some(previous.as_str()) {
                self.suggestion.replace(Some(previous));
            }
        }
        Ok(())
    }

    fn OnFileOk(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }

    fn OnFolderChanging(&self, _: Ref<IFileDialog>, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }

    fn OnFolderChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }

    fn OnSelectionChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }

    fn OnShareViolation(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> Result<FDE_SHAREVIOLATION_RESPONSE> {
        Ok(FDESVR_DEFAULT)
    }

    fn OnOverwrite(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> Result<FDE_OVERWRITE_RESPONSE> {
        Ok(FDEOR_DEFAULT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog};

    #[test]
    fn ui_language_keeps_native_picker_order_and_user_extensions() {
        for name in [
            None,
            Some("guide.MARKDOWN"),
            Some("文件.txt"),
            Some("draft.log"),
            Some("LICENSE"),
        ] {
            let mut dialog = SaveDialog::new();
            dialog.file_name = name.map(str::to_owned);
            let en = with_english_document_save_types(dialog);
            let expected = with_document_save_types(SaveDialog::new());
            let mut original = expected;
            original.file_name = name.map(str::to_owned);
            assert_eq!(en.file_name, original.file_name);
            assert!(initial_type(&en).is_some() && initial_type(&en) == initial_type(&original));
            let mut reordered = en;
            reordered.filters.swap(0, 1);
            assert!(initial_type(&reordered).is_none());
        }
    }

    #[test]
    fn document_picker_initial_type_is_selected_on_the_native_dialog() {
        let cases = [
            (None, SaveType::PlainText),
            (Some("guide-副本.MARKDOWN"), SaveType::Markdown),
            (Some("note-副本.txt"), SaveType::PlainText),
            (Some("note-副本.log"), SaveType::AllFiles),
            (Some("LICENSE-副本"), SaveType::AllFiles),
        ];
        let result = std::thread::spawn(move || {
            crate::file_requests::with_com(|| unsafe {
                for (name, expected) in cases {
                    let mut request = with_document_save_types(SaveDialog::new());
                    request.file_name = name.map(str::to_owned);
                    let initial = initial_type(&request).expect("document picker recognized");
                    let dialog: IFileSaveDialog = super::super::CoCreateInstance(
                        &FileSaveDialog,
                        None,
                        super::super::CLSCTX_INPROC_SERVER,
                    )?;
                    super::super::configure(&dialog, None, None, None, &request.filters, None)?;
                    configure_initial(&dialog, initial, name)?;
                    assert_eq!(dialog.GetFileTypeIndex()?, expected as u32);
                    assert!(dialog.GetOptions()?.contains(FOS_OVERWRITEPROMPT));
                    if let Some(name) = name {
                        assert_eq!(current_filename(&dialog).as_deref(), Some(name));
                    }
                }
                Ok::<(), windows::core::Error>(())
            })
        });
        result.join().unwrap().unwrap().unwrap();
    }

    #[test]
    fn document_picker_type_event_only_retargets_its_own_suggestion() {
        let result = std::thread::spawn(|| {
            crate::file_requests::with_com(|| unsafe {
                let request = with_document_save_types(SaveDialog::new());
                let dialog: IFileSaveDialog = super::super::CoCreateInstance(
                    &FileSaveDialog,
                    None,
                    super::super::CLSCTX_INPROC_SERVER,
                )?;
                super::super::configure(&dialog, None, None, None, &request.filters, None)?;
                let suggestion = "note-副本.markdown";
                configure_initial(&dialog, SaveType::Markdown, Some(suggestion))?;
                let events: IFileDialogEvents = SaveTypeEvents {
                    selected: Cell::new(SaveType::Markdown),
                    suggestion: RefCell::new(Some(suggestion.into())),
                }
                .into();
                let cookie = dialog.Advise(&events)?;
                dialog.SetFileTypeIndex(SaveType::AllFiles as u32)?;
                events.OnTypeChange(&*dialog)?;
                assert_eq!(current_filename(&dialog).as_deref(), Some(suggestion));
                dialog.SetFileTypeIndex(SaveType::PlainText as u32)?;
                events.OnTypeChange(&*dialog)?;
                assert_eq!(current_filename(&dialog).as_deref(), Some("note-副本.txt"));
                dialog.SetFileTypeIndex(SaveType::AllFiles as u32)?;
                events.OnTypeChange(&*dialog)?;
                assert_eq!(current_filename(&dialog).as_deref(), Some("note-副本.txt"));
                dialog.SetFileTypeIndex(SaveType::Markdown as u32)?;
                events.OnTypeChange(&*dialog)?;
                assert_eq!(current_filename(&dialog).as_deref(), Some("note-副本.md"));
                dialog.SetFileName(w!("我的自订文件名.log"))?;
                dialog.SetFileTypeIndex(SaveType::AllFiles as u32)?;
                events.OnTypeChange(&*dialog)?;
                assert_eq!(
                    current_filename(&dialog).as_deref(),
                    Some("我的自订文件名.log")
                );
                dialog.Unadvise(cookie)
            })
        });
        result.join().unwrap().unwrap().unwrap();
    }
}
