use super::pages::Book;
use super::*;
use std::io;
#[cfg(test)]
mod mounted;

// Resolve worker diagnostics only after returning to the UI owner.
fn translate(message: &str) -> String {
    if let Some(detail) = message.strip_prefix("无法独占分页草稿，请检查其他窗口 · ")
    {
        return crate::i18n::format("paging.busy", &[("error", &detail)]);
    }
    if let Some(detail) = message.strip_prefix("原件或编码已变，未覆盖。分页草稿保留在 ")
    {
        return crate::i18n::format("paging.replaced", &[("path", &detail)]);
    }
    if let Some(detail) = message.strip_prefix("页内容已变，保留分页草稿 ") {
        return crate::i18n::format("paging.draftConflict", &[("path", &detail)]);
    }
    match message {
        "未找到本地恢复目录" => crate::i18n::text("paging.profileMissing"),
        "分页内容编码失败" => crate::i18n::text("paging.encodeError"),
        "原件路径已更改，请另存副本" => crate::i18n::text("paging.moved"),
        "分页内容含空字符或超过 8 MiB，请缩短本页或使用只读预览" => {
            crate::i18n::text("paging.pageLimit")
        }
        "原件已更换或超过 2 GiB，仅可预览" => crate::i18n::text("paging.badSource"),
        "无法无损解码，仅可预览" => crate::i18n::text("paging.badDecode"),
        "分页编辑支持 UTF-8 和 UTF-16，当前编码仅可预览" => {
            crate::i18n::text("paging.encoding")
        }
        "已取消建立分页索引" => crate::i18n::text("paging.indexCancelled"),
        "分页索引超出预算，请增加每页行数" => {
            crate::i18n::text("paging.indexLimit")
        }
        "分页恢复索引不完整" => crate::i18n::text("paging.incomplete"),
        "编码需要校准" => crate::i18n::text("paging.calibrate"),
        "分页边界无效" => crate::i18n::text("paging.badBoundary"),
        "分页字节范围无效" => crate::i18n::text("paging.badRange"),
        "无法严格解码此页" => crate::i18n::text("paging.decodePage"),
        "混合" => crate::i18n::text("paging.mixed"),
        "暂存已达 16 MiB，请先保存或导出修改" => {
            crate::i18n::text("paging.stagedLimit")
        }
        "开头字符会改变 BOM 识别" => crate::i18n::text("paging.bomRisk"),
        "本页无法按原编码保存" => crate::i18n::text("paging.badEncode"),
        "写回后超过 2 GiB，请另存副本" => crate::i18n::text("paging.tooLarge"),
        "写回后原件已被替换，暂存仍保留" => crate::i18n::text("paging.changedAfter"),
        "分页恢复记录无效" => crate::i18n::text("paging.invalidRecord"),
        "分页恢复记录超过预算" => crate::i18n::text("paging.recordLimit"),
        "恢复页超出范围" => crate::i18n::text("paging.invalidRecoveryPage"),
        "原件 BOM 已变，保留分页草稿" => crate::i18n::text("paging.bomChanged"),
        "（安全分段）" => crate::i18n::text("paging.fragment"),
        "检测到分页草稿，请选择分页编辑以恢复" => {
            crate::i18n::text("paging.reopen")
        }
        "正在建立分页索引…" => crate::i18n::text("paging.building"),
        "请先保存分页修改或保留分页草稿并关闭标签，再安装更新" => {
            crate::i18n::text("paging.updateDraft")
        }
        _ => message,
    }
    .to_owned()
}

// The store and its newline provenance are built on the blocking worker.
struct Prepared {
    file: PreparedFile,
    staged: bool,
    endings: &'static str,
}
impl Prepared {
    fn read(book: &Book, n: usize) -> io::Result<Self> {
        let page = book.page(n)?;
        let file =
            PreparedFile::for_page(&page.text, book.format, page.eol).map_err(io::Error::other)?;
        Ok(Self {
            file,
            staged: page.staged,
            endings: page.endings,
        })
    }
}
/// Indexing opens a second handle on a worker. It is recorded here before the
/// UI can receive it, so closing the tab in between still finds it.
#[derive(Default)]
pub(super) struct Opening {
    stopped: AtomicBool,
    file: Mutex<Option<Arc<FileSource>>>,
}
impl Opening {
    fn run(&self, open: impl FnOnce() -> io::Result<Book>) -> io::Result<Book> {
        // Held while opening: the release waits here on its own worker.
        let mut slot = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.stopped.load(Ordering::Acquire) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let book = open()?;
        *slot = Some(book.file());
        Ok(book)
    }
    /// The mounted session owns the file from here on. A later save replaces
    /// it, and the handle of the displaced version must not linger.
    fn received(&self) {
        // Busy means that another indexing run is recording its own file.
        if let Ok(mut slot) = self.file.try_lock() {
            slot.take();
        }
    }
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }
    pub(super) fn close(&self) {
        let file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(file) = file {
            file.close();
        }
    }
}

pub(super) struct Session {
    book: Book,
    n: usize,
    source: Rc<NativeView>,
    endings: &'static str,
    staged: bool,
}

impl Session {
    fn mount(book: Book, n: usize, page: Prepared) -> Result<Rc<Self>, String> {
        let source = page.file.attach()?;
        Ok(Rc::new(Self {
            book,
            n,
            source,
            endings: page.endings,
            staged: page.staged,
        }))
    }
    pub(super) fn file(&self) -> Arc<FileSource> {
        self.book.file()
    }
    fn dirty(&self) -> bool {
        self.source.track();
        self.staged || self.source.is_dirty().unwrap_or(true)
    }
    pub(super) fn status(&self) -> String {
        let span = self.book.index[self.n];
        crate::i18n::format(
            "paging.status",
            &[
                ("dirty", &if self.dirty() { "● " } else { "" }),
                ("page", &(self.n + 1)),
                ("total", &self.book.index.len()),
                ("start", &span.first_line),
                ("end", &span.last_line),
                (
                    "part",
                    &if span.continued {
                        crate::i18n::text("paging.fragment")
                    } else {
                        ""
                    },
                ),
                ("encoding", &encoding_name(self.book.format.encoding)),
                ("eol", &translate(self.endings)),
                (
                    "size",
                    &format!("{:.1}", self.book.size() as f64 / MIB as f64),
                ),
                ("count", &self.book.dirty_count()),
            ],
        )
    }
}

pub(super) fn entry(file: Rc<LargeFile>, owner: Owner) -> impl IntoElement {
    let indexing = file.indexing;
    let reading = file.reading;
    let state = file.import_state;
    let draft = file.restored_draft;
    let start = file.clone();
    let too_large = file.len > pages::MAX_FILE;
    view()
        .flex_row()
        .child(when(
            move || !indexing.get(),
            move || {
                let start = start.clone();
                action(
                    if too_large {
                        crate::i18n::text("paging.overLimit")
                    } else {
                        crate::i18n::text("paging.open")
                    },
                    move || start.open_pages(owner),
                )
                .disabled(move || {
                    too_large
                        || reading.get()
                        || draft.get().is_some()
                        || matches!(state.get(), ImportState::Loading | ImportState::Cancelling)
                })
                .test_id("texzi.paging.open")
            },
        ))
        .child(when(
            move || indexing.get(),
            move || {
                let file = file.clone();
                action(crate::i18n::text("paging.cancelIndex"), move || {
                    file.cancel_read();
                    file.indexing.set(false);
                    file.message.set(InspectorMessage::info(crate::i18n::text(
                        "paging.cancelled",
                    )));
                })
            },
        ))
}

impl LargeFile {
    pub(in crate::app_shell) fn editing_pages(&self) -> bool {
        self.editing.get().is_some()
    }
    pub(in crate::app_shell) fn page_dirty(&self) -> bool {
        self.editing
            .get()
            .is_some_and(|s| s.dirty() || s.book.dirty_count() > 0)
    }
    pub(in crate::app_shell) fn page_command(&self, id: &str) -> bool {
        self.editing_pages()
            && !self.writing.get()
            && matches!(
                id,
                "texzi.file.save"
                    | "texzi.file.saveAs"
                    | "texzi.edit.undo"
                    | "texzi.edit.redo"
                    | "texzi.edit.cut"
                    | "texzi.edit.paste"
                    | "texzi.edit.pastePlain"
            )
    }
    pub(in crate::app_shell) fn page_action(
        &self,
        command: EditorCommand,
        doc: &Document,
    ) -> Result<(), String> {
        let state = self
            .editing
            .get()
            .ok_or(crate::i18n::text("paging.notReady"))?;
        if self.writing.get() || state.source.is_composing() {
            return Err(crate::i18n::text("paging.finishFirst").into());
        }
        if matches!(command, EditorCommand::Undo | EditorCommand::Redo) {
            return state.source.undo_redo(command == EditorCommand::Undo);
        }
        let api = doc
            .reference
            .api::<EditorApi>()
            .ok_or(crate::i18n::text("paging.editorNotReady"))?;
        api.run(command);
        api.focus();
        Ok(())
    }

    fn open_pages(self: &Rc<Self>, owner: Owner) {
        if self.indexing.get()
            || self.reading.get()
            || self.restored_draft.get().is_some()
            || self.editing_pages()
            || matches!(
                self.import_state.get(),
                ImportState::Loading | ImportState::Cancelling | ImportState::BytePreview
            )
        {
            return;
        }
        let source = self.source.clone();
        let choice = self.choice.get();
        let path = self.path.borrow().clone();
        let rows = self.rows;
        let file = self.clone();
        let generation = self.generation.get();
        let cancel = Arc::new(AtomicBool::new(false));
        let opening = self.opening.clone();
        *self.page_cancel.borrow_mut() = Some(cancel.clone());
        self.indexing.set(true);
        self.message
            .set(InspectorMessage::info(crate::i18n::text("paging.indexing")));
        owner.run(|| {
            spawn(async move {
                let result = blocking(move || {
                    let dir =
                        pages::directory().ok_or_else(|| io::Error::other("未找到本地恢复目录"))?;
                    let book =
                        opening.run(|| Book::open(path, &source, choice, rows, &dir, &cancel))?;
                    let n = book.first_dirty().unwrap_or(0);
                    let page = Prepared::read(&book, n)?;
                    Ok::<_, io::Error>((book, n, page))
                })
                .await;
                if generation != file.generation.get() {
                    return;
                }
                file.opening.received();
                file.page_cancel.borrow_mut().take();
                file.indexing.set(false);
                let state = result
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                    .and_then(|(book, n, page)| Session::mount(book, n, page));
                match state {
                    Ok(state) => {
                        file.reader.borrow_mut().take();
                        file.page.set(None);
                        file.message.set(InspectorMessage::info(if state.staged {
                            crate::i18n::text("paging.restored")
                        } else {
                            ""
                        }));
                        file.editing.set(Some(state));
                    }
                    Err(e) => file
                        .message
                        .set(InspectorMessage::error(crate::i18n::format(
                            "paging.openError",
                            &[("error", &translate(&e))],
                        ))),
                }
            })
        });
    }

    pub(in crate::app_shell) fn save_current_page(self: &Rc<Self>, shell: &Rc<Shell>, copy: bool) {
        if copy {
            let shell = shell.clone();
            let file = self.clone();
            let dialog = save_path_dialog(Some(&self.path.borrow()), true);
            let host = shell.draft_dialog_host.clone();
            await_shell_modal(
                &shell.owner,
                shell.modal.clone(),
                || save_overwrite::pick(&host, dialog),
                {
                    let shell = shell.clone();
                    move |result| match result {
                        Ok(Some(path)) => file.perform(&shell, Operation::Export(path)),
                        Err(error) => file.message.set(InspectorMessage::error(error)),
                        _ => (),
                    }
                },
            );
        } else {
            self.perform(shell, Operation::Save(None))
        }
    }

    fn perform(self: &Rc<Self>, shell: &Rc<Shell>, op: Operation) {
        let Some(session) = self.editing.get() else {
            return;
        };
        if self.writing.get() || shell.saving_explicitly.get() || shell.modal.get() {
            return;
        }
        if session.source.is_composing() {
            self.message.set(InspectorMessage::error(crate::i18n::text(
                "paging.finishIme",
            )));
            return;
        }
        let Some(snapshot) = session.source.body_snapshot() else {
            return;
        };
        let n = session.n;
        let mut book = session.book.clone();
        let needs_stage = session.dirty();
        let body = snapshot.body.clone();
        let file = self.clone();
        let current_path = self.path.borrow().clone();
        let shell = shell.clone();
        let owner = shell.owner;
        let close = match &op {
            Operation::Close(id, window, _) => Some((*id, *window)),
            _ => None,
        };
        let save = matches!(op, Operation::Save(_));
        let export = matches!(op, Operation::Export(_));
        shell.saving_explicitly.set(true);
        file.writing.set(true);
        file.message.set(InspectorMessage::info(if save || export {
            crate::i18n::text("paging.writing")
        } else {
            crate::i18n::text("paging.working")
        }));
        owner.run(|| {
            spawn(async move {
                let result = blocking(move || {
                    if matches!(op, Operation::Close(_, _, false)) {
                        book.discard()?;
                        return Ok::<_, io::Error>((book, None, None));
                    }
                    if needs_stage {
                        let bytes = texzi_document::files::encode_body(
                            &body,
                            texzi_document::files::Format {
                                encoding: Encoding::Utf8,
                                bom: false,
                            },
                        )
                        .map_err(|_| io::Error::other("分页内容编码失败"))?;
                        let text = String::from_utf8(bytes).map_err(io::Error::other)?;
                        if let Operation::Export(path) = &op {
                            book.export_with_current(path, n, text)?;
                            return Ok((book, None, None));
                        }
                        book.stage(n, text)?;
                    }
                    // A destination read must not turn an already committed
                    // save into an error on the old source identity. Other
                    // pages keep their contents even if this page is resized.
                    let goto = match &op {
                        Operation::Save(to) => *to,
                        Operation::Turn(to) => Some(*to),
                        _ => None,
                    };
                    let page = goto
                        .map(|i| Prepared::read(&book, i).map(|p| (i, p)))
                        .transpose()?;
                    let endings = if save {
                        Some(book.page(n)?.endings)
                    } else {
                        None
                    };
                    match op {
                        Operation::Save(_) => {
                            if book.path != current_path {
                                book.checkpoint()?;
                                return Err(io::Error::other("原件路径已更改，请另存副本"));
                            }
                            book = book.save(n)?;
                        }
                        Operation::Export(path) => book.export(&path)?,
                        Operation::Turn(_) if !needs_stage => (),
                        Operation::Turn(_) | Operation::Close(..) => book.checkpoint()?,
                    }
                    Ok((book, page, endings))
                })
                .await;
                file.writing.set(false);
                shell.saving_explicitly.set(false);
                if !file
                    .editing
                    .get()
                    .is_some_and(|old| Rc::ptr_eq(&old, &session))
                {
                    return;
                }
                let applied = result
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                    .and_then(|(book, page, endings)| {
                        if save {
                            // Advance the pinned baseline before attaching a
                            // new page. A failed attachment must leave a
                            // usable current page on the newly published file.
                            file.editing.set(Some(Rc::new(Session {
                                book: book.clone(),
                                n,
                                source: session.source.clone(),
                                staged: false,
                                endings: endings.unwrap_or(session.endings),
                            })));
                            session.source.accept_page_save(&snapshot)?;
                        }
                        let same = session
                            .source
                            .body_snapshot()
                            .is_some_and(|s| s.revision == snapshot.revision);
                        if let Some((target, page)) = page
                            && same
                        {
                            file.editing.set(Some(Session::mount(book, target, page)?));
                        }
                        if !same {
                            return Err(crate::i18n::text("paging.changed").into());
                        }
                        Ok(())
                    });
                if let Some((id, window)) = close {
                    if applied.is_ok() {
                        shell.remove(id);
                        session_recovery::checkpoint(&shell, true);
                    }
                    tab_actions::close_finished(
                        &shell,
                        tab_actions::Target::Document(id),
                        applied.is_ok(),
                    );
                    if window && applied.is_ok() {
                        shell.close_window()
                    }
                }
                match applied {
                    Ok(()) if close.is_some() => (),
                    Ok(()) => file.message.set(InspectorMessage::info(if save {
                        crate::i18n::text("paging.saved")
                    } else if export {
                        crate::i18n::text("paging.copied")
                    } else {
                        ""
                    })),
                    Err(e) => {
                        shell.notice.set(crate::i18n::format(
                            "paging.failed",
                            &[("error", &translate(&e))],
                        ));
                        file.message.set(InspectorMessage::error(translate(&e)));
                    }
                }
            })
        });
    }
}

enum Operation {
    Turn(usize),
    Save(Option<usize>),
    Export(PathBuf),
    Close(u64, bool, bool),
}

impl Shell {
    pub(in crate::app_shell) fn confirm_paged_close(
        self: &Rc<Self>,
        doc: Rc<Document>,
        window: bool,
    ) {
        let file = doc.large.as_ref().unwrap().clone();
        let shell = self.clone();
        let dialog = nsh_base::alert_dialog()
            .title(crate::i18n::text("paging.closeTitle"))
            .description(crate::i18n::format(
                "paging.closeBody",
                &[("name", &doc.name())],
            ))
            .cancel("continue", crate::i18n::text("paging.continue"))
            .destructive("discard", crate::i18n::text("paging.discard"))
            .action("keep-drafts", crate::i18n::text("paging.keep"))
            .close_on_escape(true);
        await_shell_modal(
            &self.owner,
            self.modal.clone(),
            || {
                nsh_platform_windows::show_recovered_draft_dialog(
                    &self.draft_dialog_host,
                    dialog,
                    false,
                )
            },
            move |choice| {
                use nsh_platform_windows::RecoveredDraftChoice::{Discard, KeepDrafts};
                match choice {
                    Ok(Some(action @ (Discard | KeepDrafts))) => file.perform(
                        &shell,
                        Operation::Close(doc.id, window, matches!(action, KeepDrafts)),
                    ),
                    _ => tab_actions::close_finished(
                        &shell,
                        tab_actions::Target::Document(doc.id),
                        false,
                    ),
                }
            },
        );
    }
}

pub(super) fn render(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    file: Rc<LargeFile>,
    s: Rc<Session>,
) -> impl IntoElement {
    provide_context(s.source.buffer());
    let stops = shell.clone();
    let busy = file.writing;
    let focus = shell.second_active;
    let input = signal((s.n + 1).to_string());
    let pending = signal(None::<usize>);
    let details = signal(false);
    // Rebuild only the page controls on a language change. The live editor,
    // its composition and the unfinished page decision belong to the page.
    view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(crate::i18n::chrome(move || {
            controls(
                shell.clone(),
                file.clone(),
                s.clone(),
                input,
                pending,
                details,
            )
        }))
        .child(
            nsh_base::editor::editor()
                .element_ref(&doc.body)
                .component_ref(&doc.reference)
                .keyboard_input_id(Some(SharedString::from("texzi.paging.input")))
                .accessibility_label(|| Some(SharedString::from(crate::i18n::text("paging.body"))))
                .line_numbers(true)
                .line_number_padding(4u32)
                .tab_display_width(move || Some(stops.tab_display_width()))
                .soft_wrap(false)
                .font_size(px(14.0))
                .line_height(px(24.0))
                .auto_focus(true)
                .read_only(move || busy.get() || pending.get().is_some())
                .on_focus(move |_: &()| focus.set(false))
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .min_w(px(0.0)),
        )
}

fn controls(
    shell: Rc<Shell>,
    file: Rc<LargeFile>,
    s: Rc<Session>,
    input: Signal<String>,
    pending: Signal<Option<usize>>,
    details: Signal<bool>,
) -> impl IntoElement {
    let n = s.n;
    let count = s.book.index.len();
    let busy = file.writing;
    let message = file.message;
    let status = s.clone();
    let dirty = s.clone();
    let span = s.book.index[n];
    let info = move || format!("{} · [{}, {}) B", status.status(), span.start, span.end);
    let short = move || {
        format!(
            "{}{}/{}",
            if dirty.dirty() { "● " } else { "" },
            n + 1,
            count
        )
    };
    let navigate = {
        let shell = shell.clone();
        let file = file.clone();
        let current = s.clone();
        move |to: usize| {
            input.set((n + 1).to_string());
            if busy.get() || pending.get().is_some() {
                return;
            }
            if to >= count {
                message.set(InspectorMessage::error(crate::i18n::text(
                    "paging.invalidPage",
                )));
                return;
            }
            if to == n {
                return;
            }
            if current.source.is_composing() {
                message.set(InspectorMessage::error(crate::i18n::text(
                    "paging.finishIme",
                )));
                return;
            }
            if current.dirty() {
                pending.set(Some(to))
            } else {
                file.perform(&shell, Operation::Turn(to))
            }
        }
    };
    let prev = navigate.clone();
    let next = navigate.clone();
    let jump = move || {
        navigate(
            input
                .get()
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|v| v.checked_sub(1))
                .unwrap_or(count),
        )
    };
    let submit = jump.clone();
    let save_shell = shell.clone();
    let save_file = file.clone();
    let more = info.clone();
    let command_bar = view()
        .test_id("texzi.paging.bar")
        .h(px(36.0))
        .flex_shrink_0()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .px(px(4.0))
        .bg(|| color("paper-subtle"))
        .text_size(px(font_size("meta")))
        .text_color(|| color("ink-1"))
        .child(
            action_caption(crate::i18n::text("paging.previous"), "‹", move || {
                prev(n.saturating_sub(1))
            })
            .test_id("texzi.paging.prev")
            .disabled(move || busy.get() || n == 0 || pending.get().is_some()),
        )
        .child(
            form_input()
                .label(crate::i18n::text("paging.jumpLabel"))
                .h(px(24.0))
                .w(px(49.0))
                .tabular_nums()
                .value(move || input.get())
                .on_change(move |v: &str| input.set(v.to_string()))
                .on_submit(move |_: &str| submit()),
        )
        .child(
            action(crate::i18n::text("paging.go"), jump)
                .disabled(move || busy.get() || pending.get().is_some()),
        )
        .child(
            action_caption(crate::i18n::text("paging.next"), "›", move || next(n + 1))
                .test_id("texzi.paging.next")
                .disabled(move || busy.get() || n + 1 == count || pending.get().is_some()),
        )
        .child(
            text(short)
                .label(info)
                .tabular_nums()
                .min_w(px(0.0))
                .flex_shrink(1.0)
                .number_of_lines(1),
        )
        .child(
            text(move || {
                crate::i18n::format(
                    "paging.lines",
                    &[
                        ("start", &span.first_line),
                        ("end", &span.last_line),
                        ("encoding", &encoding_name(s.book.format.encoding)),
                        ("eol", &translate(s.endings)),
                        ("size", &format!("{:.1}", s.book.size() as f64 / MIB as f64)),
                    ],
                )
            })
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1),
        )
        .child(action(crate::i18n::text("paging.details"), move || {
            details.set(!details.get())
        }))
        .child(
            action_caption(
                crate::i18n::text("paging.savePage"),
                crate::i18n::text("paging.save"),
                move || save_file.save_current_page(&save_shell, false),
            )
            .test_id("texzi.paging.save")
            .accessibility_hint(hints::binding("texzi.file.save"))
            .child(hints::with_label(
                hints::Group::Paging,
                "",
                || crate::i18n::text("paging.savePage"),
                "texzi.file.save",
                || true,
            ))
            .disabled(move || busy.get() || pending.get().is_some()),
        );
    let choose = {
        let shell = shell.clone();
        let file = file.clone();
        move |save: bool| {
            if let Some(to) = pending.get() {
                pending.set(None);
                file.perform(
                    &shell,
                    if save {
                        Operation::Save(Some(to))
                    } else {
                        Operation::Turn(to)
                    },
                );
            }
        }
    };
    let staging = choose.clone();
    let retry = shell.clone();
    let retry_file = file.clone();
    let export = shell.clone();
    let export_file = file.clone();
    view()
        .w_full()
        .min_w(px(0.0))
        .flex_shrink_0()
        .child(command_bar)
        .child(when(
            move || details.get(),
            move || {
                text(more.clone())
                    .text_color(|| color("ink-1"))
                    .text_size(px(font_size("meta")))
            },
        ))
        .child(when(
            move || pending.get().is_some(),
            move || {
                let save = choose.clone();
                let keep = staging.clone();
                view()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(4.0))
                    .py(px(4.0))
                    .bg(|| color("paper-subtle"))
                    .child(
                        action(crate::i18n::text("paging.saveTurn"), move || save(true))
                            .test_id("texzi.paging.save-turn"),
                    )
                    .child(
                        action(crate::i18n::text("paging.stageTurn"), move || keep(false))
                            .test_id("texzi.paging.stage"),
                    )
                    .child(
                        action(crate::i18n::text("paging.cancel"), move || {
                            pending.set(None);
                            input.set((n + 1).to_string())
                        })
                        .test_id("texzi.paging.cancel"),
                    )
            },
        ))
        .child(when(
            move || message.with(|m| !m.text.is_empty()),
            move || {
                view()
                    .min_w(px(0.0))
                    .px(px(6.0))
                    .py(px(3.0))
                    .bg(|| color("paper-subtle"))
                    .child(
                        text(move || message.get().text)
                            .text_size(px(font_size("meta")))
                            .text_color(move || {
                                if message.get().is_error {
                                    color("error-fg")
                                } else {
                                    color("muted-readable")
                                }
                            }),
                    )
            },
        ))
        .child(when(
            move || message.with(|m| m.is_error),
            move || {
                let retry = retry.clone();
                let file = retry_file.clone();
                let export = export.clone();
                let copy = export_file.clone();
                view()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(4.0))
                    .child(action(crate::i18n::text("paging.retry"), move || {
                        file.save_current_page(&retry, false)
                    }))
                    .child(action(crate::i18n::text("paging.export"), move || {
                        copy.save_current_page(&export, true)
                    }))
            },
        ))
}
