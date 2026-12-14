use std::path::PathBuf;

use crate::workspace::resolve_workspace_root;

const ONE_FOLDER: &str = "一个窗口一次只能打开一个文件夹，已保留原文件树。";

pub(in crate::app_shell) fn local_path(uri: &str) -> Option<PathBuf> {
    let url = url::Url::parse(uri).ok()?;
    (url.scheme() == "file"
        && url
            .host_str()
            .is_none_or(|host| host.eq_ignore_ascii_case("localhost")))
    .then(|| url.to_file_path().ok())
    .flatten()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Offer {
    pub(super) allowed: bool,
    pub(super) hint: String,
}

#[derive(Debug)]
pub(in crate::app_shell) struct Plan {
    files: Vec<(PathBuf, PathBuf)>,
    workspace: Option<PathBuf>,
    failures: Vec<String>,
}

impl Plan {
    pub(in crate::app_shell) fn inspect(uris: &[String]) -> Self {
        let mut files = Vec::new();
        let mut folders = Vec::new();
        let mut failures = Vec::new();
        for uri in uris {
            let Some(path) = local_path(uri) else {
                failures.push(crate::i18n::format("drop.local", &[("uri", &uri)]));
                continue;
            };
            let result = path.canonicalize().and_then(|canonical| {
                let entry = canonical.metadata()?;
                Ok((canonical, entry))
            });
            match result {
                Ok((_, entry)) if entry.is_dir() => match resolve_workspace_root(&path) {
                    Ok(root) => folders.push(root),
                    Err(error) => failures.push(error.to_string()),
                },
                Ok((canonical, entry)) if entry.is_file() => files.push((path, canonical)),
                Ok(_) => failures.push(crate::i18n::format(
                    "drop.unsupported",
                    &[("path", &path.display())],
                )),
                Err(error) => failures.push(format!("{}：{error}", path.display())),
            }
        }
        let workspace = match folders.len() {
            1 => folders.pop(),
            0 => None,
            _ => {
                failures.push(ONE_FOLDER.into());
                None
            }
        };
        Self {
            files,
            workspace,
            failures,
        }
    }

    pub(super) fn admitted(&self) -> bool {
        !self.files.is_empty() || self.workspace.is_some()
    }

    pub(super) fn offer(&self) -> Offer {
        if !self.admitted() {
            let hint = if self.failures.iter().any(|reason| reason == ONE_FOLDER) {
                ONE_FOLDER
            } else if self.failures.is_empty() {
                crate::i18n::text("drop.noLocalFilesOrFoldersToOpen")
            } else {
                self.failures[0].as_str()
            };
            return Offer {
                allowed: false,
                hint: hint.into(),
            };
        }
        let mut hint = match (self.files.len(), &self.workspace) {
            (0, Some(_)) => crate::i18n::text("drop.dropToOpenTheWorkspace").into(),
            (count, Some(_)) => crate::i18n::format("drop.workspace", &[("count", &count)]),
            (count, None) => crate::i18n::format("drop.files", &[("count", &count)]),
        };
        if !self.failures.is_empty() {
            hint.push_str(crate::i18n::text("drop.someItemsCannotBeOpened"));
        }
        Offer {
            allowed: true,
            hint,
        }
    }

    pub(in crate::app_shell) fn open(
        self,
        mut open_file: impl FnMut(PathBuf) -> Result<(), String>,
        mut show_workspace: impl FnMut(PathBuf),
    ) -> Outcome {
        let mut failures = self.failures;
        let mut opened_files = 0;
        for (original, file) in self.files {
            match open_file(file) {
                Ok(()) => opened_files += 1,
                Err(error) => failures.push(format!("{}：{error}", original.display())),
            }
        }
        let workspace = self.workspace.is_some();
        if let Some(root) = self.workspace {
            show_workspace(root);
        }
        Outcome {
            opened_files,
            workspace,
            failures,
        }
    }
}

#[derive(Debug)]
pub(in crate::app_shell) struct Outcome {
    pub(in crate::app_shell) opened_files: usize,
    pub(in crate::app_shell) workspace: bool,
    pub(in crate::app_shell) failures: Vec<String>,
}

impl Outcome {
    pub(in crate::app_shell) fn refused(reason: &str) -> Self {
        Self {
            opened_files: 0,
            workspace: false,
            failures: vec![reason.into()],
        }
    }

    pub(super) fn summary(&self) -> (String, &'static str) {
        let opened = match (self.opened_files, self.workspace) {
            (0, false) => crate::i18n::text("drop.noDroppedItemsOpened").into(),
            (0, true) => crate::i18n::text("drop.openedTheDroppedWorkspace").into(),
            (files, false) => crate::i18n::format("drop.opened", &[("files", &files)]),
            (files, true) => crate::i18n::format("drop.openedWorkspace", &[("files", &files)]),
        };
        if self.failures.is_empty() {
            (opened, "success-fg")
        } else if self.opened_files != 0 || self.workspace {
            (
                crate::i18n::format("drop.partial", &[("opened", &opened)]),
                "error-fg",
            )
        } else {
            (opened, "error-fg")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, fs, path::Path};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let parent = std::env::temp_dir().canonicalize().unwrap();
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            // Use ordinary shell spelling for the synthetic OLE file URIs.
            let parent = PathBuf::from(super::super::super::display_path(&parent));
            let root = parent.join(format!("texzi-drop-policy-{}-{nonce}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn uri(path: &Path) -> String {
        url::Url::from_file_path(path).unwrap().to_string()
    }

    fn background_admission(uris: &[String]) -> bool {
        let probe = std::sync::Arc::new(super::super::DropProbe::default());
        let task = probe.begin(uris.to_vec());
        assert!(
            probe.offer(uris).is_none(),
            "the OLE start must not check the disk"
        );
        let allowed = task();
        assert_eq!(probe.offer(uris).unwrap().allowed, allowed);
        allowed
    }

    #[test]
    fn dropped_folder_policy_preserves_file_only_and_mixed_open_semantics() {
        let fixture = Fixture::new();
        let root = &fixture.0;
        let file = root.join("original % 中文 #.bin");
        let a = root.join("A");
        let b = root.join("B");
        fs::write(&file, b"A\0B").unwrap();
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let audit = RefCell::new(Vec::new());
        let singular = [uri(&a), uri(&file)];
        assert!(background_admission(&singular));
        let plan = Plan::inspect(&singular);
        assert!(plan.offer().allowed);
        let report = plan.open(
            |file| {
                audit.borrow_mut().push(file);
                Ok(())
            },
            |root| audit.borrow_mut().push(root),
        );
        assert!(report.workspace);
        assert_eq!(report.opened_files, 1);
        assert!(report.failures.is_empty());
        assert_eq!(
            *audit.borrow(),
            [file.canonicalize().unwrap(), a.canonicalize().unwrap()]
        );

        let ambiguous = [uri(&a), uri(&b)];
        assert!(!background_admission(&ambiguous));
        let multiple = Plan::inspect(&ambiguous);
        assert!(!multiple.offer().allowed);
        assert!(multiple.offer().hint.contains("一次只能打开一个文件夹"));
        let report = multiple.open(|_| panic!("no files"), |_| panic!("ambiguous folders"));
        assert_eq!(report.failures, [ONE_FOLDER]);

        let mixture = [uri(&a), uri(&b), uri(&file)];
        assert!(background_admission(&mixture));
        let mixed = Plan::inspect(&mixture);
        assert!(mixed.offer().allowed);
        assert!(mixed.offer().hint.contains("部分项目无法打开"));
        let report = mixed.open(
            |source| {
                assert_eq!(source, file.canonicalize().unwrap());
                Ok(())
            },
            |_| panic!("ambiguous folders"),
        );
        assert_eq!(report.opened_files, 1);
        assert!(!report.workspace);
        assert_eq!(report.failures, [ONE_FOLDER]);
        assert_eq!(fs::read(&file).unwrap(), b"A\0B");
        assert!(!a.join(file.file_name().unwrap()).exists());
        assert!(!b.join(file.file_name().unwrap()).exists());
    }

    #[test]
    fn admission_rejects_empty_missing_and_nonlocal_sources_and_reports_actual_open_errors() {
        let fixture = Fixture::new();
        let missing = fixture.0.join("does-not-exist.txt");
        let real = fixture.0.join("existing.txt");
        fs::write(&real, b"unchanged").unwrap();
        assert!(!Plan::inspect(&[]).admitted());
        assert!(!Plan::inspect(&[uri(&missing), "https://example.test/paper".into()]).admitted());
        assert!(local_path(&uri(&real)).is_some());
        assert!(local_path("file://files.example/test.md").is_none());
        let offered = Plan::inspect(&[uri(&real), uri(&missing)]);
        assert!(offered.admitted());
        let report = offered.open(|_| Err("合成打开失败".into()), |_| panic!("no folder"));
        assert_eq!(report.opened_files, 0);
        assert_eq!(report.failures.len(), 2);
        assert_eq!(report.summary(), ("拖入项目未打开".into(), "error-fg"));
        assert_eq!(fs::read(&real).unwrap(), b"unchanged");
    }
}
