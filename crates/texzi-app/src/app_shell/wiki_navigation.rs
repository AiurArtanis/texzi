use super::{Document, EditorApi, LARGE_BYTES, RichEditorApi, Shell};
use crate::{
    editor_owner::PreparedFile,
    rich_owner::{WikiDestination, WikiError, WikiIndex, WikiLink},
};
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::prelude::*;
use std::{path::Path, rc::Rc, sync::atomic::AtomicBool};
use texzi_document::files::paged::FileSource;

pub(super) fn bind(shell: &Rc<Shell>, document: &Rc<Document>, second: bool) {
    let (shell, document) = (Rc::downgrade(shell), Rc::downgrade(document));
    effect(move || {
        let Some(document) = document.upgrade() else {
            return;
        };
        let Some(activation) = document.gate.take_wiki_activation() else {
            return;
        };
        let shell = shell.clone();
        spawn(async move {
            let Some(shell) = shell.upgrade() else { return };
            if active(&shell, &document, second)
                && document.gate.accepts_wiki_activation(&activation)
                && let Err(error) = open(&shell, &document, second, &activation.link)
            {
                shell.notice.set(error);
            }
        });
    });
}

fn active(shell: &Shell, document: &Rc<Document>, second: bool) -> bool {
    !shell.settings_active()
        && !shell.modal.get()
        && shell.open_title_menu.with(Option::is_none)
        && shell
            .panel
            .with(|panel| panel.is_empty() || panel == "folder")
        && shell.second_active.get() == second
        && shell
            .current()
            .is_some_and(|active| Rc::ptr_eq(&active, document))
}

fn open(
    shell: &Rc<Shell>,
    origin: &Rc<Document>,
    second: bool,
    link: &WikiLink,
) -> Result<(), String> {
    let origin_path = origin.path.get();
    let destination = link
        .destination(origin_path.as_deref())
        .map_err(|error| match error {
            WikiError::UnsavedDocument => {
                "请先保存当前文档，再打开指向其它文件的 Wiki 链接".to_owned()
            }
            WikiError::UnsupportedTarget => "此 Wiki 链接的目标不受支持".to_owned(),
            WikiError::FileUnavailable => format!("找不到 Wiki 链接目标 · {}", link.label()),
        })?;

    let target = match destination {
        WikiDestination::Current => {
            place_at_heading(origin, link.heading())?;
            origin.clone()
        }
        WikiDestination::ExternalPdf(path) => {
            let answer = nsh_core::element::open_path(path);
            let shell = Rc::downgrade(shell);
            let origin = Rc::downgrade(origin);
            spawn(async move {
                if let Err(error) = answer.await
                    && let (Some(shell), Some(origin)) = (shell.upgrade(), origin.upgrade())
                    && active(&shell, &origin, second)
                {
                    shell.notice.set(format!("无法打开 PDF · {error}"));
                }
            });
            return Ok(());
        }
        WikiDestination::File(path) => {
            let registered = shell.docs.with(|docs| {
                docs.iter()
                    .find(|document| {
                        document.path.with(|known| {
                            known
                                .as_deref()
                                .is_some_and(|known| same_open_path(known, &path))
                        })
                    })
                    .cloned()
            });
            let new = registered.is_none();
            let listed = match registered {
                Some(document) => document,
                None => read_document(shell, &path)?,
            };
            if !listed.editable_body_ready() {
                return Err("Wiki 链接目标尚不可定位正文".into());
            }
            let target = if second {
                let view = shell.secondary_document_view(&listed)?;
                if listed.displayed_rich() {
                    view.gate.to_rich();
                }
                view
            } else {
                listed.clone()
            };
            // Resolve the heading in the live Store before changing either group.
            place_at_heading(&target, link.heading())?;
            batch(|| {
                if new {
                    shell.docs.update(|docs| docs.push(listed));
                }
                if second {
                    shell.leave_editor_document(Some(target.id));
                    shell.recovery_split.borrow_mut().take();
                    shell.split.set(Some(target.clone()));
                } else {
                    shell.activate_primary(target.id);
                }
                shell.remember(&path);
            });
            target
        }
    };

    let group = if second { 2 } else { 1 };
    shell.focus_group(group);
    let focus_epoch = shell.goto_line.focus_epoch();
    let shell = Rc::downgrade(shell);
    spawn(async move {
        let _ = next_frame().await;
        let Some(shell) = shell.upgrade() else { return };
        if !active(&shell, &target, second) {
            return;
        }
        if shell.goto_line.focus_epoch() == focus_epoch {
            shell.focus_group(group);
        }
        if target.displayed_rich() {
            if let Some(editor) = target.rich_reference.api::<RichEditorApi>() {
                editor.reveal_primary_caret(None);
            }
        } else if let Some(editor) = target.reference.api::<EditorApi>() {
            editor.reveal_primary_caret(None);
        }
    });
    Ok(())
}

fn same_open_path(known: &Path, canonical: &Path) -> bool {
    known == canonical
        || (super::save_status::same_path(known, canonical)
            && known
                .canonicalize()
                .is_ok_and(|resolved| resolved == canonical))
}

fn read_document(shell: &Shell, path: &Path) -> Result<Rc<Document>, String> {
    let source = FileSource::open(path).map_err(|error| error.to_string())?;
    let prepared =
        PreparedFile::from_source(&source, LARGE_BYTES - 1, &AtomicBool::new(false), None)
            .map_err(|error| error.to_string())?;
    let native = shell.owner.run(|| prepared.attach())?;
    Ok(shell.unlisted_document(native, Some(path.to_owned()), None))
}

fn place_at_heading(document: &Document, heading: Option<&str>) -> Result<(), String> {
    let Some(heading) = heading else {
        return Ok(());
    };
    if document.gate.busy() {
        return Err("请先完成或取消中文组合".into());
    }
    let (snapshot, _) = document.source.search_snapshot()?;
    let source = snapshot.body.source().to_string();
    let byte = WikiIndex::new(&source)
        .heading(heading)
        .ok_or_else(|| format!("找不到 Wiki 链接标题 · {heading}"))?;
    if !document.displayed_rich() {
        return document
            .source
            .find_select(snapshot.revision.0, &[byte..byte]);
    }
    let pos = document
        .gate
        .with_visible_projection(snapshot.revision.0, |projection| {
            projection.rich_position(byte)
        })
        .flatten()
        .ok_or("暂时无法在富文本定位此 Wiki 链接标题")?;
    let session = document.gate.session();
    let state = session.state();
    let mut transaction = state.tr();
    transaction.set_selection(TextSelection::create(state.doc(), pos, None));
    session
        .dispatch(transaction)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_base::editor::{ExternalDocument, ExternalEditKind, ExternalSelections};
    use nsh_core::{
        ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, ROOT_ID, Size,
        element::{Environment, Root},
        file_dialog::FileRequest,
        platform::Os,
    };
    use std::{
        env, fs,
        path::PathBuf,
        time::{Instant, SystemTime, UNIX_EPOCH},
    };

    const LINKS: &str = "[[./文档 空间/同 名#活跃 标题|前往]] [[./别处/同 名|另外]] [[./文档 空间/缺少|不存在]] [[./文档 空间/同 名#未写的标题]] [[./文档 空间/样例.pdf|讲义]] [[./文档 空间/不可启动.txt|其他]]";
    const FIRST: &str = "# 盘上 标题\r\n\r\n保留\r\n";
    const SECOND: &str = "# 第二个目标\r\n";

    thread_local! {
        static FIXTURE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    }

    #[component]
    fn WikiWorkbench() -> impl IntoElement {
        let root = FIXTURE.with(|slot| slot.borrow().clone().unwrap());
        let origin_path = root.join("来源.md");
        let target_path = root.join("文档 空间/同 名.md").canonicalize().unwrap();
        let second_path = root.join("别处/同 名.md").canonicalize().unwrap();
        let shell = Shell::new();
        let existing = shell.add_with_mode(
            NativeView::open_file(&target_path).unwrap(),
            Some(target_path),
            Some(false),
        );
        let body = existing.source.snapshot().unwrap();
        let start = body.rope.to_string().find("盘上").unwrap();
        existing
            .source
            .edit(
                body.revision,
                body.view_epoch,
                vec![(start..start + "盘上".len(), "活跃".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(start, start)],
                },
                ExternalEditKind::Typing,
            )
            .unwrap();
        let origin = shell.add_with_mode(
            NativeView::open_file(&origin_path).unwrap(),
            Some(origin_path),
            Some(false),
        );
        let origin = shell.mount_split(&origin, false).unwrap();
        shell.second_active.set(true);
        let left = shell.primary().unwrap();
        let index = WikiIndex::new(LINKS);

        // An absent file and an absent title both leave the current pane in place.
        for position in [2, 3, 5] {
            let link = &index.links()[position];
            assert!(open(&shell, &origin, true, link).is_err());
            assert!(Rc::ptr_eq(&shell.current().unwrap(), &origin));
        }
        open(&shell, &origin, true, &index.links()[4]).unwrap();
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &origin));
        open(&shell, &origin, true, &index.links()[0]).unwrap();
        let first = shell.current().unwrap();
        assert!(shell.second_active.get());
        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &left));
        assert_eq!(first.id, existing.id);
        let found = first.source.snapshot().unwrap();
        assert_eq!(found.selections.ranges, [(start, start)]);
        assert!(found.rope.to_string().starts_with("# 活跃 标题"));
        assert!(first.source.is_dirty().unwrap());

        let returned = shell.secondary_document_view(&left).unwrap();
        shell.split.set(Some(returned.clone()));
        open(&shell, &returned, true, &index.links()[1]).unwrap();
        let second = shell.current().unwrap();
        assert_eq!(second.path.get().as_ref(), Some(&second_path));
        assert!(shell.second_active.get());
        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &left));
        assert_eq!(shell.docs.with(Vec::len), 3);
        view()
    }

    #[test]
    fn wiki_uses_live_title_and_opens_precise_sibling_path_in_the_same_group() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("texzi-wiki-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let cleanup = Cleanup(root.clone());
        fs::create_dir(root.join("文档 空间")).unwrap();
        fs::create_dir(root.join("别处")).unwrap();
        let files = [
            ("来源.md", LINKS),
            ("文档 空间/同 名.md", FIRST),
            ("别处/同 名.md", SECOND),
            ("别处/缺少.md", "# 同名反例\r\n"),
            ("文档 空间/样例.pdf", "%PDF-1.6\r\n%%EOF\r\n"),
            ("文档 空间/不可启动.txt", "只用来判定过滤范围\n"),
        ];
        for (path, body) in files {
            fs::write(root.join(path), body).unwrap();
        }
        FIXTURE.with(|slot| slot.replace(Some(root)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _enter = runtime.enter();
        let size = Size::new(px(900.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            window: size,
            os: Os::Windows,
            file_requests: true,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<WikiWorkbench>(|| ()));
        core.run_component_tasks();
        core.run_frame(Instant::now());
        let requests = core
            .commit()
            .unwrap()
            .items
            .into_iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    command: Command::FileRequest { id, request },
                    ..
                } => Some((id, *request)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [(request, FileRequest::OpenPath(path))] = requests.as_slice() else {
            panic!("expected the one associated-document request, got {requests:?}");
        };
        assert!(path.is_absolute());
        assert_eq!(
            path.canonicalize().unwrap(),
            cleanup.0.join("文档 空间/样例.pdf").canonicalize().unwrap()
        );
        assert!(core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(*request, Vec::new()),
        ));
        for (path, body) in files {
            assert_eq!(fs::read(cleanup.0.join(path)).unwrap(), body.as_bytes());
        }
    }
}
