use super::{Document, EditorApi, LARGE_BYTES, RichEditorApi, Shell};
use crate::{
    editor_owner::PreparedFile,
    rich_owner::{WikiDestination, WikiError, WikiLink},
    rich_projection::markdown_wiki::WikiTarget,
};
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::prelude::*;
use std::{cell::Cell, path::Path, rc::Rc, sync::atomic::AtomicBool};
use texzi_document::files::paged::FileSource;

pub(super) fn bind(shell: &Rc<Shell>, document: &Rc<Document>, second: bool) {
    let second_active = shell.second_active;
    let (shell, document) = (Rc::downgrade(shell), Rc::downgrade(document));
    let latest = Rc::new(Cell::new(0_u64));
    let retired = latest.clone();
    cleanup(move || retired.set(retired.get().wrapping_add(1)));
    // Both panes can stay mounted across Ctrl+2, Ctrl+1. Retire on departure
    // even if the native focus callbacks have not arrived yet.
    let group_request = latest.clone();
    effect(move || {
        if second_active.get() != second {
            group_request.set(group_request.get().wrapping_add(1));
        }
    });
    effect(move || {
        let Some(document) = document.upgrade() else {
            return;
        };
        let Some(activation) = document
            .gate
            .take_wiki_activation()
            .map(Ok)
            .or_else(|| document.gate.take_markdown_activation().map(Err))
        else {
            return;
        };
        let Some(window) = shell.upgrade() else {
            return;
        };
        let shell = shell.clone();
        let generation = latest.get().wrapping_add(1);
        latest.set(generation);
        let latest = latest.clone();
        let focus_epoch = window.goto_line.focus_epoch();
        // Consuming the request reruns this effect. The window owns the
        // dispatch so the effect's cleanup cannot cancel its own request.
        window.owner.run(|| {
            spawn(async move {
                let Some(shell) = shell.upgrade() else { return };
                let current = || {
                    latest.get() == generation
                        && shell.goto_line.focus_epoch() == focus_epoch
                        && active(&shell, &document, second)
                        && match &activation {
                            Ok(a) => document.gate.accepts_wiki_activation(a),
                            Err(a) => document.gate.accepts_wiki_activation(a),
                        }
                };
                if !current() {
                    return;
                }
                let result = match &activation {
                    Ok(a) => open(&shell, &document, second, &a.link, current).await,
                    Err(a) => open_markdown(&shell, &document, second, &a.link, current).await,
                };
                if let Err(error) = result {
                    shell.notice.set(error);
                }
            });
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

async fn open(
    shell: &Rc<Shell>,
    origin: &Rc<Document>,
    second: bool,
    link: &WikiLink,
    current: impl Fn() -> bool,
) -> Result<(), String> {
    let origin_path = origin.path.get();
    let current = || current() && origin.path.get_untracked() == origin_path;
    let destination = link
        .destination(origin_path.as_deref())
        .map_err(|error| match error {
            WikiError::UnsavedDocument => {
                crate::i18n::text("wiki.saveThisDocumentBeforeFollowingAnotherFile").to_owned()
            }
            WikiError::UnsupportedTarget => {
                crate::i18n::text("wiki.unsupportedWikiLinkTarget").to_owned()
            }
            WikiError::FileUnavailable => {
                crate::i18n::format("wiki.missing", &[("label", &link.label())])
            }
        })?;

    navigate(shell, origin, second, destination, link.heading(), current).await
}

async fn open_markdown(
    shell: &Rc<Shell>,
    origin: &Rc<Document>,
    second: bool,
    href: &str,
    current: impl Fn() -> bool,
) -> Result<(), String> {
    let unavailable = || crate::i18n::text("wiki.unsupportedWikiLinkTarget").to_owned();
    if href.starts_with('#') {
        let analysis = origin.source.markdown_analysis()?;
        let revision = analysis.revision();
        let slug = href.to_owned();
        let byte = blocking(move || {
            let (entries, _) = analysis.outline().ok()?;
            super::link_completion::heading_byte(&entries, &slug)
        })
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(unavailable)?;
        if !current() {
            return Ok(());
        }
        HeadingDestination::At { revision, byte }.apply(origin)?;
        return navigate(
            shell,
            origin,
            second,
            WikiDestination::Current,
            None,
            || true,
        )
        .await;
    }
    let path = origin.path.get().ok_or_else(unavailable)?;
    let root = shell.root.get();
    let target =
        super::link_completion::resolve(&path, root.as_deref(), href).ok_or_else(unavailable)?;
    if let Some(root) = root
        && !shell
            .settings
            .folder_rules(&root)
            .compile()
            .is_some_and(|p| target.strip_prefix(root).is_ok_and(|r| !p.pruned(r)))
    {
        return Err(unavailable());
    }
    if !current() || origin.path.get().as_ref() != Some(&path) {
        return Ok(());
    }
    navigate(
        shell,
        origin,
        second,
        WikiDestination::File(target),
        None,
        current,
    )
    .await
}

async fn navigate(
    shell: &Rc<Shell>,
    origin: &Rc<Document>,
    second: bool,
    destination: WikiDestination,
    heading: Option<&str>,
    current: impl Fn() -> bool,
) -> Result<(), String> {
    let image = matches!(&destination, WikiDestination::ExternalImage(_));
    let target = match destination {
        WikiDestination::Current => {
            let Some(destination) = resolve_heading(origin, heading, current).await? else {
                return Ok(());
            };
            destination.apply(origin)?;
            origin.clone()
        }
        WikiDestination::ExternalPdf(path) | WikiDestination::ExternalImage(path) => {
            let answer = nsh_core::element::open_path(path);
            let shell = Rc::downgrade(shell);
            let origin = Rc::downgrade(origin);
            spawn(async move {
                if let Err(error) = answer.await
                    && let (Some(shell), Some(origin)) = (shell.upgrade(), origin.upgrade())
                    && active(&shell, &origin, second)
                {
                    shell.notice.set(crate::i18n::format(
                        if image { "wiki.image" } else { "wiki.pdf" },
                        &[("error", &error)],
                    ));
                }
            });
            return Ok(());
        }
        WikiDestination::File(path) => {
            let registered = listed_at(shell, &path);
            let new = registered.is_none();
            let listed = match registered {
                Some(document) => document,
                None => read_document(shell, &path)?,
            };
            if !listed.editable_body_ready() {
                return Err(crate::i18n::text("wiki.theDestinationTextIsNotAvailableYet").into());
            }
            // Resolve the heading in the live Store before changing either group.
            let target_current = || {
                current()
                    && match listed_at(shell, &path) {
                        Some(doc) => !new && Rc::ptr_eq(&doc, &listed),
                        None => new,
                    }
            };
            // A sibling allocates two Store views. Never provision it for
            // unresolved headings or requests retired during the async read.
            let Some(destination) = resolve_heading(&listed, heading, target_current).await? else {
                return Ok(());
            };
            let target = if second {
                let view = shell.secondary_document_view(&listed)?;
                if listed.displayed_rich() {
                    view.gate.to_rich();
                }
                view
            } else {
                listed.clone()
            };
            destination.apply(&target)?;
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

pub(super) fn listed_at(shell: &Shell, path: &Path) -> Option<Rc<Document>> {
    shell.docs.with(|docs| {
        docs.iter()
            .find(|document| {
                document.path.with(|known| {
                    known
                        .as_deref()
                        .is_some_and(|known| same_open_path(known, path))
                })
            })
            .cloned()
    })
}

fn same_open_path(known: &Path, canonical: &Path) -> bool {
    known == canonical
        || (super::save_status::same_path(known, canonical)
            && known
                .canonicalize()
                .is_ok_and(|resolved| resolved == canonical))
}

pub(super) fn read_document(shell: &Shell, path: &Path) -> Result<Rc<Document>, String> {
    let source = FileSource::open(path).map_err(|error| error.to_string())?;
    let prepared =
        PreparedFile::from_source(&source, LARGE_BYTES - 1, &AtomicBool::new(false), None)
            .map_err(|error| error.to_string())?;
    let native = shell.owner.run(|| prepared.attach())?;
    Ok(shell.unlisted_document(native, Some(path.to_owned()), None))
}

enum HeadingDestination {
    Unspecified,
    At { revision: u64, byte: usize },
}

// None means the request was retired. A link to a file without a fragment
// deliberately keeps the existing selection.
async fn resolve_heading(
    document: &Document,
    heading: Option<&str>,
    current: impl Fn() -> bool,
) -> Result<Option<HeadingDestination>, String> {
    let Some(heading) = heading else {
        return Ok(Some(HeadingDestination::Unspecified));
    };
    if document.gate.busy() {
        return Err(crate::i18n::text("transform.finishOrCancelTextCompositionFirst").into());
    }
    let rich = document.displayed_rich();
    let view = document.gate.selection_view();
    let (snapshot, epoch) = view.search_snapshot()?;
    let analysis = view.markdown_analysis()?;
    let byte = if let Some(wiki) = analysis.ready_wiki() {
        wiki.heading(heading)
    } else {
        let name = heading.to_owned();
        let lookup = blocking(move || analysis.wiki().map(|wiki| wiki.heading(&name))).await;
        if !current()
            || rich != document.displayed_rich()
            || document.gate.busy()
            || !view.search_snapshot().is_ok_and(|(live, live_epoch)| {
                live.doc == snapshot.doc
                    && live.revision == snapshot.revision
                    && live_epoch == epoch
            })
        {
            return Ok(None);
        }
        lookup
            .map_err(|error| error.to_string())?
            .ok_or(crate::i18n::text(
                "wiki.theDestinationTextIsNotAvailableYet",
            ))?
    };
    let byte = byte.ok_or_else(|| crate::i18n::format("wiki.heading", &[("heading", &heading)]))?;
    Ok(Some(HeadingDestination::At {
        revision: snapshot.revision.0,
        byte,
    }))
}

impl HeadingDestination {
    fn apply(self, document: &Document) -> Result<(), String> {
        let Self::At { revision, byte } = self else {
            return Ok(());
        };
        if !document.displayed_rich() {
            document.source.find_select(revision, &[byte..byte])?;
            return Ok(());
        }
        let pos = document
            .gate
            .with_visible_projection(revision, |projection| projection.rich_position(byte))
            .flatten()
            .ok_or(crate::i18n::text("wiki.cannotNavigateToThisHeadingTextYet"))?;
        let session = document.gate.session();
        let state = session.state();
        let mut transaction = state.tr();
        transaction.set_selection(TextSelection::create(state.doc(), pos, None));
        session
            .dispatch(transaction)
            .map_err(|error| error.to_string())?;
        Ok(())
    }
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
        cell::RefCell,
        env, fs,
        path::PathBuf,
        time::{Instant, SystemTime, UNIX_EPOCH},
    };
    use texzi_markdown::wiki::WikiIndex;

    #[cfg(windows)]
    mod actual_gestures;

    const LINKS: &str = "[[./文档 空间/同 名#活跃 标题|前往]] [[./别处/同 名|另外]] [[./文档 空间/缺少|不存在]] [[./文档 空间/同 名#未写的标题]] [[./文档 空间/样例.pdf|讲义]] [[./文档 空间/不可启动.txt|其他]]";
    const FIRST: &str = "# 盘上 标题\r\n\r\n保留\r\n";
    const SECOND: &str = "# 第二个目标\r\n";

    thread_local! {
        static FIXTURE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        static COMPLETED: RefCell<Option<Result<(), String>>> = const { RefCell::new(None) };
    }

    #[component]
    fn WikiWorkbench() -> impl IntoElement {
        let root = FIXTURE.with(|slot| slot.take().expect("Wiki fixture directory"));
        spawn(async move {
            let completed = exercise_navigation(&root).await;
            COMPLETED.with(|slot| slot.replace(Some(completed)));
        });
        view()
    }

    fn require(condition: bool, failure: &str) -> Result<(), String> {
        condition.then_some(()).ok_or_else(|| failure.to_owned())
    }

    fn listed(shell: &Shell) -> Vec<u64> {
        shell
            .docs
            .with(|docs| docs.iter().map(|doc| doc.id).collect())
    }

    async fn exercise_navigation(root: &Path) -> Result<(), String> {
        let origin_path = root.join("来源.md");
        let target_path = root
            .join("文档 空间/同 名.md")
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let second_path = root
            .join("别处/同 名.md")
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let shell = Shell::new();
        let startup = shell.current().ok_or("startup blank document")?;
        require(
            startup.path.get().is_none(),
            "startup document must be blank",
        )?;
        let existing = shell.add_with_mode(
            NativeView::open_file(&target_path).map_err(|error| error.to_string())?,
            Some(target_path),
            Some(false),
        );
        let body = existing.source.snapshot()?;
        let start = body
            .rope
            .to_string()
            .find("盘上")
            .ok_or("authored heading")?;
        existing.source.edit(
            body.revision,
            body.view_epoch,
            vec![(start..start + "盘上".len(), "活跃".into())],
            ExternalSelections {
                primary: 0,
                ranges: vec![(start, start)],
            },
            ExternalEditKind::Typing,
        )?;
        let edited_revision = existing.source.snapshot()?.revision;
        require(
            edited_revision != body.revision,
            "editing must advance the live revision",
        )?;
        let before_request = existing.source.snapshot()?;
        require(
            resolve_heading(&existing, Some("活跃 标题"), || false)
                .await?
                .is_none(),
            "a retired cold heading request must be discarded",
        )?;
        require(
            existing.source.snapshot()?.selections == before_request.selections,
            "a stale heading completion changed the target selection",
        )?;

        let left = shell.add_with_mode(
            NativeView::open_file(&origin_path).map_err(|error| error.to_string())?,
            Some(origin_path),
            Some(false),
        );
        let origin = shell
            .mount_split(&left, false)
            .ok_or("mount the origin split")?;
        shell.second_active.set(true);
        let before = listed(&shell);
        require(
            before == [startup.id, existing.id, left.id],
            "initial tabs and split ownership",
        )?;
        let index = WikiIndex::new(LINKS);
        let keeps_left = || shell.primary().is_some_and(|doc| Rc::ptr_eq(&doc, &left));
        let current_is_origin = || shell.current().is_some_and(|doc| Rc::ptr_eq(&doc, &origin));

        let view_count = || {
            existing.source.inspect(|store, id| {
                store
                    .read_document(store.view(id).unwrap().doc)
                    .unwrap()
                    .views
                    .len()
            })
        };
        let before_views = view_count();
        for position in [2, 3, 5] {
            let link = &index.links()[position];
            require(
                open(&shell, &origin, true, link, || true).await.is_err(),
                "invalid Wiki target opened",
            )?;
            require(
                current_is_origin() && keeps_left(),
                "invalid target changed either pane",
            )?;
            require(
                view_count() == before_views,
                "invalid navigation leaked a Store view",
            )?;
        }
        open(&shell, &origin, true, &index.links()[4], || true).await?;
        require(
            current_is_origin() && keeps_left(),
            "PDF activation changed either pane",
        )?;

        open(&shell, &origin, true, &index.links()[0], || true).await?;
        let first = shell.current().ok_or("reopened the active edited target")?;
        require(
            shell.second_active.get() && keeps_left(),
            "edited target opened in the wrong group",
        )?;
        require(
            first.id == existing.id && listed(&shell) == before,
            "existing target was duplicated",
        )?;
        let found = first.source.snapshot()?;
        require(
            found.revision == edited_revision,
            "heading jump must keep the live source revision",
        )?;
        require(
            found.selections.ranges == [(start, start)],
            "active heading must map to its exact source byte",
        )?;
        let expected_body = FIRST.replace("盘上", "活跃").replace("\r\n", "\n");
        require(
            found.rope.to_string() == expected_body,
            "target did not keep the complete live body",
        )?;
        require(
            first.source.is_dirty()?,
            "heading jump lost the live unsaved edit",
        )?;

        first.source.find_select(edited_revision, &[0..0])?;
        open_markdown(&shell, &first, true, "#活跃-标题", || true).await?;
        require(
            first.source.snapshot()?.selections.ranges == [(start, start)],
            "authored Markdown fragment must open the live, unsaved heading",
        )?;
        let returned = shell.secondary_document_view(&left)?;
        shell.split.set(Some(returned.clone()));
        open_markdown(&shell, &returned, true, "文档%20空间/同%20名.md", || true).await?;
        require(
            shell.current().is_some_and(|d| d.id == existing.id)
                && keeps_left()
                && existing.source.is_dirty()?
                && listed(&shell) == before,
            "Markdown path must navigate to the existing edited file in the correct group",
        )?;
        shell.split.set(Some(returned.clone()));
        open(&shell, &returned, true, &index.links()[1], || true).await?;
        let second = shell.current().ok_or("opened the other same-name file")?;
        require(
            second.path.get().as_ref() == Some(&second_path),
            "same name resolved to the wrong file",
        )?;
        require(
            shell.second_active.get() && keeps_left(),
            "new target opened in the wrong group",
        )?;
        require(
            second.id != existing.id,
            "different paths must have different documents",
        )?;
        let mut after = before;
        after.push(second.id);
        require(
            listed(&shell) == after,
            "jump must add exactly the other target to the original tabs",
        )?;
        queued_navigation_after_refocus(&shell, &left, &second, &existing, start).await
    }

    async fn queued_navigation_after_refocus(
        shell: &Rc<Shell>,
        left: &Rc<Document>,
        right: &Rc<Document>,
        target: &Rc<Document>,
        heading: usize,
    ) -> Result<(), String> {
        // Use the now warm heading so the only suspension is the dispatch
        // queued by bind. No timing assumptions about the analysis worker.
        target.source.go_to_line_column(3, 2)?;
        let before = target.source.snapshot()?;
        let alias = LINKS.find("前往").unwrap() + "前".len();
        left.source
            .find_select(left.source.snapshot()?.revision, &[alias..alias])?;
        left.gate.to_rich();
        shell.focus_group(1);
        shell.body_focused(left, false, true);
        shell.owner.run(|| bind(shell, left, false));
        let source = left.gate.selection_view().snapshot()?;
        for switch_groups in [true, false] {
            left.gate.open_current_link()?;
            if switch_groups {
                shell.focus_group(2);
                require(active(shell, right, true), "second group never took over")?;
                shell.focus_group(1);
            } else {
                // A later body focus also supersedes the request if the
                // selected pane never changed.
                shell.body_focused(left, false, true);
            }
            let _ = next_frame().await;
            require(
                active(shell, left, false)
                    && left.gate.selection_view().snapshot()?.selections == source.selections
                    && target.source.snapshot()?.selections == before.selections,
                "returning to the same pane revived an obsolete Wiki request",
            )?;
        }
        left.gate.open_current_link()?;
        let _ = next_frame().await;
        require(
            active(shell, target, false)
                && target.source.snapshot()?.selections.ranges == [(heading, heading)],
            "a fresh Wiki request must still navigate to the live heading",
        )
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
        let mut requests = Vec::new();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                requests.extend(batch.items.into_iter().filter_map(|item| match item {
                    MountItem::Command {
                        command: Command::FileRequest { id, request },
                        ..
                    } => Some((id, *request)),
                    _ => None,
                }));
            }
            if COMPLETED.with(|slot| slot.borrow().is_some()) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Wiki heading lookup did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        COMPLETED.with(|slot| {
            slot.take()
                .expect("the Wiki workbench ran every navigation step")
                .expect("the live Wiki navigation workflow completed");
        });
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
