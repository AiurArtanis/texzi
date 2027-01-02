use super::*;
use file_location::FileIdentity;
use std::{
    fs::File,
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const ROW: &str = "bookshelf-directory-row";

pub(super) fn directory_row(
    shell: Rc<Shell>,
    root: PathBuf,
    folder: PathBuf,
    disclosure: nsh_base::ButtonElement,
) -> View {
    let label = crate::i18n::format(
        "shelf.newIn",
        &[(
            "folder",
            &folder.file_name().unwrap_or_default().to_string_lossy(),
        )],
    );
    let trigger = element_ref();
    let disabled = shell.clone();
    view()
        .group_named(ROW)
        .flex_row()
        .items_center()
        .min_w(px(0.0))
        .pr(px(4.0))
        .child(disclosure.w(auto()).flex_1().min_w(px(0.0)))
        .child(
            icon_button_base(22.0)
                .accessibility_label(label)
                .element_ref(&trigger)
                .disabled(move || blocked(&disabled))
                .opacity(0.0)
                .group_hover_named(ROW, |style| style.opacity(1.0))
                .group_focus_within_named(ROW, |style| style.opacity(1.0))
                .child(shell_glyph(ADD_ICON, 14.0))
                .on_press(move |_: &()| {
                    if shell.is_bookshelf() {
                        start(&shell, root.clone(), folder.clone(), trigger)
                    } else {
                        file_actions::new_file(&shell, &root, &folder)
                    }
                }),
        )
}

fn blocked(shell: &Shell) -> bool {
    tab_actions::workbench_blocked(shell)
        || shell.settings_active()
        || shell.saving_explicitly.get()
        || shell.auto_saving.get().is_some()
        || shell.folder_replace.in_progress()
}

fn current_workspace(shell: &Shell, root: &Path) -> bool {
    shell.is_bookshelf() && shell.root.get_untracked().as_deref() == Some(root)
}

fn start(shell: &Rc<Shell>, root: PathBuf, folder: PathBuf, trigger: ElementRef) {
    if shell.modal.get() || blocked(shell) || !current_workspace(shell, &root) {
        return;
    }
    shell.saving_explicitly.set(true);
    let shell = shell.clone();
    shell.owner.clone().run(move || {
        spawn(async move {
            let result = create_file(&shell, root.clone(), folder).await;
            shell.saving_explicitly.set(false);
            match result {
                Ok(true) => shell.restore_editor_focus(),
                Ok(false) if current_workspace(&shell, &root) && trigger.node().is_some() => {
                    trigger.focus();
                }
                Ok(false) => shell.restore_editor_focus(),
                Err(error) => shell.explain(crate::i18n::text("library.cannotCreateFile"), &error),
            }
        });
    });
}

async fn create_file(shell: &Rc<Shell>, root: PathBuf, folder: PathBuf) -> Result<bool, String> {
    let workspace = root.clone();
    let destination = blocking(move || Destination::capture(&workspace, &folder))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    if !current_workspace(shell, &root) {
        return Err(crate::i18n::text("library.workspaceChangedSelectAFolderAgain").into());
    }
    let dialog = save_path_dialog(None, false)
        .title(crate::i18n::text("library.createFileInLibraryFolder"))
        .directory(destination.folder.path.clone())
        .button_label(crate::i18n::text("library.create"));
    let Some(chosen) = shell
        .save_dialog(|| save_overwrite::pick(&shell.draft_dialog_host, dialog))
        .await?
    else {
        return Ok(false);
    };
    if !current_workspace(shell, &root) {
        return Err(crate::i18n::text("library.workspaceChangedSelectAFolderAgain").into());
    }
    save_new(shell, root, destination, chosen).await
}

pub(super) async fn inline(
    shell: &Rc<Shell>,
    root: PathBuf,
    folder: PathBuf,
    name: String,
) -> Result<bool, String> {
    let chosen = folder.join(name);
    let workspace = root.clone();
    let destination = blocking(move || Destination::capture(&workspace, &folder))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    save_new(shell, root, destination, chosen).await
}

async fn save_new(
    shell: &Rc<Shell>,
    root: PathBuf,
    destination: Destination,
    chosen: PathBuf,
) -> Result<bool, String> {
    let (path, _directories) = blocking(move || destination.approve(&chosen))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    if shell.root.get_untracked().as_ref() != Some(&root)
        || shell.folder_replace.reserves(&path, None)
        || save_status::opened_document(shell, &path).is_some()
    {
        return Err(crate::i18n::text("library.workspaceOrTargetChangedSelectFolderAgain").into());
    }

    let encoding = shell.preference(settings::DEFAULT_ENCODING);
    let eol = shell.preference(settings::DEFAULT_EOL);
    let (format, eol) =
        settings::new_document_format(encoding.as_str().unwrap(), eol.as_str().unwrap());
    let source = shell.owner.run(|| NativeView::new_file(format, eol));
    let saved =
        source
            .save_file(path.clone(), false, false)
            .await
            .map_err(|error| match error {
                SaveError::Encoding => {
                    crate::i18n::text("library.cannotCreateFileWithThisEncoding").into()
                }
                SaveError::Other(error) => error,
            })?;
    let doc = shell.add_with_mode(source, Some(path.clone()), None);
    shell.remember(&path);
    shell.record_save(&doc, &path, Some(saved.revision), saved.newer_edits);
    session_recovery::saved(shell, &doc);
    if let Some(parent) = path.parent() {
        shell.expanded.update(|expanded| {
            if !expanded.iter().any(|entry| entry == parent) {
                expanded.push(parent.to_owned());
            }
        });
    }
    Ok(true)
}

struct Directory {
    path: PathBuf,
    identity: FileIdentity,
}

impl Directory {
    fn capture(path: &Path) -> io::Result<Self> {
        let directory = open_directory(path, true)?;
        Ok(Self {
            path: path.canonicalize()?,
            identity: FileIdentity::of(&directory)?,
        })
    }

    fn hold(&self) -> io::Result<File> {
        let directory = open_directory(&self.path, false)?;
        if FileIdentity::of(&directory)? != self.identity || self.path.canonicalize()? != self.path
        {
            return Err(io::Error::other(crate::i18n::text(
                "library.libraryFolderMovedOrReplaced",
            )));
        }
        Ok(directory)
    }
}

fn open_directory(path: &Path, allow_rename: bool) -> io::Result<File> {
    let mut sharing = FILE_SHARE_READ | FILE_SHARE_WRITE;
    if allow_rename {
        sharing |= FILE_SHARE_DELETE;
    }
    let directory = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(sharing)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(crate::i18n::text(
            "library.selectARegularFolderInTheLibrary",
        )));
    }
    Ok(directory)
}

struct Destination {
    workspace: Directory,
    folder: Directory,
}

impl Destination {
    fn capture(workspace: &Path, folder: &Path) -> io::Result<Self> {
        let workspace = Directory::capture(workspace)?;
        let selected = Directory::capture(folder)?;
        if selected.path != folder || !selected.path.starts_with(&workspace.path) {
            return Err(io::Error::other(crate::i18n::text(
                "library.folderChangedOrOutsideThisLibrary",
            )));
        }
        Ok(Self {
            workspace,
            folder: selected,
        })
    }

    fn approve(self, selected: &Path) -> io::Result<(PathBuf, (File, File))> {
        let file = selected
            .file_name()
            .filter(|leaf| {
                !leaf
                    .as_encoded_bytes()
                    .iter()
                    .any(|&byte| matches!(byte, 0 | b':'))
            })
            .ok_or_else(|| io::Error::other(crate::i18n::text("library.enterAValidFileName")))?;
        let parent = selected
            .parent()
            .filter(|_| selected.is_absolute())
            .ok_or_else(|| {
                io::Error::other(crate::i18n::text("library.chooseALocationInTheLibrary"))
            })?;
        let workspace = self.workspace.hold()?;
        let folder = self.folder.hold()?;
        if parent.canonicalize()? != self.folder.path {
            return Err(io::Error::other(crate::i18n::text(
                "library.createThisFileInTheLibraryFolder",
            )));
        }
        Ok((self.folder.path.join(file), (workspace, folder)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    use texzi_document::files::save;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let path = std::env::temp_dir().join(format!(
                "texzi-bookshelf-create-{}-{}",
                std::process::id(),
                time.as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn bookshelf_create_accepts_only_the_chosen_parent_and_keeps_existing_files() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("写作");
        let other = scratch.0.join("阅读");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&other).unwrap();
        let intent = || Destination::capture(&scratch.0, &folder).unwrap();
        let path = folder.join("新稿.md");
        assert!(!path.exists());
        assert!(intent().approve(&other.join("新稿.md")).is_err());
        assert!(intent().approve(&folder.join("新稿.md:stream")).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);

        let (created, guard) = intent().approve(&path).unwrap();
        assert_eq!(created, path);
        assert!(!path.exists());
        save::write(&created, b"first", None).unwrap();
        drop(guard);
        let (existing, _guard) = intent().approve(&path).unwrap();
        assert!(save::write(&existing, b"must not replace", None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn bookshelf_create_rejects_a_folder_replaced_while_the_picker_is_open() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("写作");
        let moved = scratch.0.join("旧写作");
        fs::create_dir(&folder).unwrap();
        let destination = Destination::capture(&scratch.0, &folder).unwrap();
        fs::rename(&folder, &moved).unwrap();
        fs::create_dir(&folder).unwrap();
        assert!(destination.approve(&folder.join("新稿.md")).is_err());
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
        assert_eq!(fs::read_dir(moved).unwrap().count(), 0);
    }

    #[test]
    fn bookshelf_create_rejects_a_replaced_workspace_even_with_the_same_folder() {
        let scratch = Scratch::new();
        let workspace = scratch.0.join("书库");
        let moved = scratch.0.join("旧书库");
        let folder = workspace.join("写作");
        fs::create_dir_all(&folder).unwrap();
        let destination = Destination::capture(&workspace, &folder).unwrap();
        fs::rename(&workspace, &moved).unwrap();
        fs::create_dir(&workspace).unwrap();
        fs::rename(moved.join("写作"), &folder).unwrap();
        assert_eq!(
            Directory::capture(&folder).unwrap().identity,
            destination.folder.identity
        );
        assert!(destination.approve(&folder.join("新稿.md")).is_err());
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    }
}
