use super::pages::Book;
use super::*;
use std::io;
#[cfg(test)]
mod mounted;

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
    fn dirty(&self) -> bool {
        self.source.track();
        self.staged || self.source.is_dirty().unwrap_or(true)
    }
    pub(super) fn status(&self) -> String {
        let span = self.book.index[self.n];
        format!(
            "{}第 {}/{} 页 · 行 {}–{}{} · {} · {} · {:.1} MiB · 暂存 {} 页",
            if self.dirty() { "● " } else { "" },
            self.n + 1,
            self.book.index.len(),
            span.first_line,
            span.last_line,
            if span.continued {
                "（安全分段）"
            } else {
                ""
            },
            encoding_name(self.book.format.encoding),
            self.endings,
            self.book.size() as f64 / MIB as f64,
            self.book.dirty_count()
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
                        "超过 2 GiB，仅可预览"
                    } else {
                        "分页编辑"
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
                action("取消建立索引", move || {
                    file.cancel_read();
                    file.indexing.set(false);
                    file.message
                        .set(InspectorMessage::info("已取消，保留原预览"));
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
        let state = self.editing.get().ok_or("尚未建立分页索引")?;
        if self.writing.get() || state.source.is_composing() {
            return Err("请先完成当前操作".into());
        }
        if matches!(command, EditorCommand::Undo | EditorCommand::Redo) {
            return state.source.undo_redo(command == EditorCommand::Undo);
        }
        let api = doc.reference.api::<EditorApi>().ok_or("分页编辑器未就绪")?;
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
        *self.page_cancel.borrow_mut() = Some(cancel.clone());
        self.indexing.set(true);
        self.message.set(InspectorMessage::info(
            "正在检查编码并建立分页索引，页数待定…",
        ));
        owner.run(|| {
            spawn(async move {
                let result = blocking(move || {
                    let dir =
                        pages::directory().ok_or_else(|| io::Error::other("未找到本地恢复目录"))?;
                    let book = Book::open(path, &source, choice, rows, &dir, &cancel)?;
                    let n = book.first_dirty().unwrap_or(0);
                    let page = Prepared::read(&book, n)?;
                    Ok::<_, io::Error>((book, n, page))
                })
                .await;
                if generation != file.generation.get() {
                    return;
                }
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
                            "已找回暂存页，原件未改"
                        } else {
                            ""
                        }));
                        file.editing.set(Some(state));
                    }
                    Err(e) => file.message.set(InspectorMessage::error(format!(
                        "无法分页编辑，仍可预览 · {e}"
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
            self.message
                .set(InspectorMessage::error("请先完成中文组合"));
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
            "正在写入…"
        } else {
            "正在处理分页…"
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
                            return Err("本页有更新，已保留最新编辑".into());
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
                        "本页已保存，其他暂存页未写回"
                    } else if export {
                        "副本已包含所有修改，原件未改"
                    } else {
                        ""
                    })),
                    Err(e) => {
                        shell.notice.set(format!("分页操作失败 · {e}"));
                        file.message.set(InspectorMessage::error(e));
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
            .title("关闭前处理分页修改")
            .description(format!(
                "{}\n保留后请重新打开原件并选择分页编辑，以找回所有暂存页。",
                doc.name()
            ))
            .cancel("continue", "继续编辑")
            .destructive("discard", "放弃并关闭")
            .action("keep-drafts", "保留草稿并关闭")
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
    let n = s.n;
    let count = s.book.index.len();
    let busy = file.writing;
    let message = file.message;
    let input = signal((n + 1).to_string());
    let pending = signal(None::<usize>);
    let details = signal(false);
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
                message.set(InspectorMessage::error("页码超出范围"));
                return;
            }
            if to == n {
                return;
            }
            if current.source.is_composing() {
                message.set(InspectorMessage::error("请先完成中文组合"));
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
            action_caption("上一页", "‹", move || prev(n.saturating_sub(1)))
                .test_id("texzi.paging.prev")
                .disabled(move || busy.get() || n == 0 || pending.get().is_some()),
        )
        .child(
            form_input()
                .label("跳至页码")
                .h(px(24.0))
                .w(px(49.0))
                .tabular_nums()
                .value(move || input.get())
                .on_change(move |v: &str| input.set(v.to_string()))
                .on_submit(move |_: &str| submit()),
        )
        .child(action("转到", jump).disabled(move || busy.get() || pending.get().is_some()))
        .child(
            action_caption("下一页", "›", move || next(n + 1))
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
                format!(
                    "行 {}–{} · {} · {} · {:.1} MiB",
                    span.first_line,
                    span.last_line,
                    encoding_name(s.book.format.encoding),
                    s.endings,
                    s.book.size() as f64 / MIB as f64
                )
            })
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1),
        )
        .child(action("详情", move || details.set(!details.get())))
        .child(
            action_caption("保存本页", "保存", move || {
                save_file.save_current_page(&save_shell, false)
            })
            .test_id("texzi.paging.save")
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
    let focus = shell.second_active;
    view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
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
                        action("先保存并翻页", move || save(true))
                            .test_id("texzi.paging.save-turn"),
                    )
                    .child(
                        action("暂存修改并翻页", move || keep(false)).test_id("texzi.paging.stage"),
                    )
                    .child(
                        action("取消", move || {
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
                    .child(action("重试写回", move || {
                        file.save_current_page(&retry, false)
                    }))
                    .child(action("另存副本", move || {
                        copy.save_current_page(&export, true)
                    }))
            },
        ))
        .child(
            nsh_base::editor::editor()
                .element_ref(&doc.body)
                .component_ref(&doc.reference)
                .keyboard_input_id(Some(SharedString::from("texzi.paging.input")))
                .accessibility_label("分页编辑正文，行号从本页开始")
                .line_numbers(true)
                .line_number_padding(4u32)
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
