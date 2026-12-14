use super::*;
use nsh_platform_windows::RecoveredDraftChoice;

struct RecoveredClose {
    draft: Rc<Document>,
    active: Option<Rc<Document>>,
    second_active: bool,
    focus_epoch: u64,
    original: Option<PathBuf>,
    revision: Option<u64>,
}

impl RecoveredClose {
    fn same_draft(&self, shell: &Shell) -> bool {
        shell
            .docs
            .with(|docs| docs.iter().any(|doc| Rc::ptr_eq(doc, &self.draft)))
            && self.draft.path.get() == self.original
            && !self.draft.gate.busy()
            && self.draft.needs_close_confirmation()
    }

    fn can_close_written_revision(&self, shell: &Shell, revision: u64) -> bool {
        let same_group = shell.second_active.get() == self.second_active
            && match (&self.active, shell.current()) {
                (Some(before), Some(now)) => Rc::ptr_eq(before, &now) && !now.gate.busy(),
                (None, None) => true,
                _ => false,
            };
        same_group
            && shell.draft_close_focus_epoch.get() == self.focus_epoch
            && self.same_draft(shell)
            && self.draft.source.dirty_revision() == Some(revision)
    }

    fn dialog(&self) -> nsh_base::AlertDialogOptions {
        let title = crate::i18n::format("dialog.closeDirty", &[("name", &self.draft.name())]);
        if self.revision.is_none() {
            return nsh_base::alert_dialog()
                .title(title)
                .description(crate::i18n::text(
                    "draftclose.thisRecoveryDraftIsNotEditable",
                ))
                .cancel("continue", crate::i18n::text("draftclose.keepEditing"))
                .destructive("discard", crate::i18n::text("draftclose.discardAndClose"))
                .close_on_escape(true);
        }
        nsh_base::alert_dialog()
            .title(title)
            .description(crate::i18n::text(
                "draftclose.thisDraftWasRecoveredFromYour",
            ))
            .action("save-as", crate::i18n::text("draftclose.saveAs"))
            .destructive("discard", crate::i18n::text("draftclose.discardAndClose"))
            // Windows focuses the last regular action. Enter must continue editing.
            .action("continue", crate::i18n::text("draftclose.keepEditing"))
            .close_on_escape(true)
    }

    #[cfg(not(test))]
    fn dialog_details(&self) -> nsh_platform_windows::RecoveredDraftDetails {
        let editable = self.revision.is_some();
        let (summary, summary_stats) = if editable {
            draft_summary(&self.draft)
        } else {
            (None, None)
        };
        nsh_platform_windows::RecoveredDraftDetails {
            badge: Some(if editable {
                crate::i18n::text("draftclose.recoveryDraftNotSavedToA").into()
            } else {
                crate::i18n::text("draftclose.recoveryDraftReadOnlyPreview").into()
            }),
            document: None,
            summary,
            summary_stats,
        }
    }
}

#[cfg(not(test))]
fn draft_summary(draft: &Document) -> (Option<String>, Option<String>) {
    let Some(body) = draft.source.current_body() else {
        return (None, None);
    };
    // Restored text is stored in UTF-8 in memory. These are draft bytes,
    // independent of the encoding the user may choose when saving a copy.
    let stats = crate::i18n::format(
        "draftclose.stats",
        &[
            ("lines", &body.logical_line_count()),
            ("bytes", &body.len_bytes()),
        ],
    );
    if body.len_bytes() == 0 {
        return (
            Some(crate::i18n::text("draftclose.emptyDraft").into()),
            Some(stats),
        );
    }
    let mut first_line = body.source().chars().take_while(|&ch| ch != '\n');
    let mut excerpt: String = first_line
        .by_ref()
        .take(80)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if first_line.next().is_some() {
        excerpt.push('…');
    }
    (Some(format!("1   {excerpt}")), Some(stats))
}

impl Shell {
    pub(super) fn confirm_unsaved_tab_close(self: &Rc<Self>, draft: Rc<Document>) {
        let name = draft.name();
        let path = draft.path.get();
        let revision = draft.source.dirty_revision();
        let target = tab_actions::Target::Document(draft.id);
        let allow_recovery = revision.is_some() && session_recovery::can_keep_drafts(self);
        let mut dialog = nsh_base::alert_dialog()
            .title(crate::i18n::text(
                "draftclose.keepUnsavedChangesBeforeClosing",
            ))
            .description(if allow_recovery {
                crate::i18n::text("draftclose.keepTheseChangesAsARecovery")
            } else {
                crate::i18n::text("draftclose.thisWindowCannotKeepARecovery")
            })
            .cancel("continue", crate::i18n::text("draftclose.keepEditing"))
            .destructive("discard", crate::i18n::text("draftclose.discardAndClose"))
            .close_on_escape(true);
        if allow_recovery {
            dialog = dialog.action(
                "keep-drafts",
                crate::i18n::text("draftclose.keepDraftAndClose"),
            );
        }
        self.modal.set(true);
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let choice = shell.unsaved_tab_close_choice(dialog, &name).await;
                let mut closed = false;
                let live = shell
                    .docs
                    .with(|docs| docs.iter().any(|doc| Rc::ptr_eq(doc, &draft)))
                    && draft.source.dirty_revision() == revision
                    && draft.path.get() == path
                    && !draft.gate.busy()
                    && draft.needs_close_confirmation();
                let result = match choice {
                    Ok(Some(RecoveredDraftChoice::Discard)) if live => {
                        session_recovery::remove_closed_tab(&shell, draft.id).map(|()| {
                            Some(crate::i18n::format("draft.discarded", &[("name", &name)]))
                        })
                    }
                    Ok(Some(RecoveredDraftChoice::KeepDrafts)) if live && allow_recovery => {
                        session_recovery::retain_closed_tab(&shell, &draft)
                            .await
                            .map(|()| Some(crate::i18n::format("draft.kept", &[("name", &name)])))
                    }
                    Ok(Some(RecoveredDraftChoice::Discard | RecoveredDraftChoice::KeepDrafts)) => {
                        Err(std::io::Error::other(crate::i18n::text(
                            "draftclose.tabChangedConfirmAgain",
                        )))
                    }
                    Ok(_) => Ok(None),
                    Err(error) => Err(std::io::Error::other(error)),
                };
                shell.modal.set(false);
                match result {
                    Ok(Some(message)) => {
                        shell.remove_tab(draft.id, CloseHistory::Forget);
                        shell.notice.set(message);
                        session_recovery::checkpoint(&shell, true);
                        closed = true;
                    }
                    Ok(None) => {}
                    Err(error) => shell.explain(
                        crate::i18n::text("draftclose.cannotCloseUnsavedTab"),
                        &error.to_string(),
                    ),
                }
                shell.restore_editor_focus();
                tab_actions::close_finished(&shell, target, closed);
            });
        });
    }

    async fn unsaved_tab_close_choice(
        &self,
        dialog: nsh_base::AlertDialogOptions,
        document: &str,
    ) -> Result<Option<RecoveredDraftChoice>, String> {
        #[cfg(not(test))]
        {
            self.owner
                .run(|| {
                    nsh_platform_windows::show_recovered_draft_dialog_with_details(
                        &self.draft_dialog_host,
                        dialog,
                        false,
                        nsh_platform_windows::RecoveredDraftDetails {
                            document: Some(document.to_owned()),
                            ..Default::default()
                        },
                    )
                })
                .await
        }
        #[cfg(test)]
        {
            let description = format!(
                "{document}\n{}",
                dialog.description.as_deref().unwrap_or_default()
            );
            let dialog = dialog.description(description);
            let answer = self.owner.run(|| dialog.show()).await?;
            Ok(match answer.action.as_deref() {
                Some("discard") => Some(RecoveredDraftChoice::Discard),
                Some("keep-drafts") => Some(RecoveredDraftChoice::KeepDrafts),
                _ => None,
            })
        }
    }

    pub(super) fn watch_draft_close_focus(self: &Rc<Self>) {
        let shell = self.clone();
        effect(move || {
            let _ = (
                shell.active.get(),
                shell.second_active.get(),
                shell.settings_active(),
            );
            let epoch = &shell.draft_close_focus_epoch;
            epoch.set(epoch.get().wrapping_add(1));
        });
    }

    pub(super) fn confirm_recovered_close(self: &Rc<Self>, draft: Rc<Document>) {
        let active = self.current();
        if active.as_ref().is_some_and(|doc| doc.gate.busy()) {
            self.notice
                .set(crate::i18n::text("draftclose.finishOrCancelCompositionFirst").into());
            return;
        }
        let pending = RecoveredClose {
            active,
            second_active: self.second_active.get(),
            focus_epoch: self.draft_close_focus_epoch.get(),
            original: draft.path.get(),
            revision: draft
                .editable_body_ready()
                .then(|| draft.source.dirty_revision())
                .flatten(),
            draft,
        };
        let shell = self.clone();
        self.modal.set(true);
        self.owner.run(|| {
            spawn(async move {
                let result = shell.recovered_close(&pending).await;
                shell.modal.set(false);
                let target = tab_actions::Target::Document(pending.draft.id);
                tab_actions::close_finished(&shell, target, !tab_actions::exists(&shell, target));
                if let Err(error) = result {
                    shell.explain(
                        crate::i18n::text("draftclose.cannotCloseRecoveryDraft"),
                        &error,
                    );
                } else if !shell.current().is_some_and(|doc| doc.gate.busy()) {
                    shell.restore_editor_focus();
                }
            });
        });
    }

    async fn recovered_close(self: &Rc<Self>, pending: &RecoveredClose) -> Result<(), String> {
        let mut resume_save_as = false;
        loop {
            match self.recovered_close_choice(pending, resume_save_as).await? {
                Some(RecoveredDraftChoice::Discard)
                    if pending.same_draft(self)
                        && pending.revision.is_none_or(|revision| {
                            pending.draft.source.dirty_revision() == Some(revision)
                        }) =>
                {
                    session_recovery::remove_closed_tab(self, pending.draft.id).map_err(
                        |error| crate::i18n::format("draft.updateFailed", &[("error", &error)]),
                    )?;
                    self.remove_tab(pending.draft.id, CloseHistory::Forget);
                    return Ok(());
                }
                Some(RecoveredDraftChoice::SaveAs) => {
                    let Some(revision) = pending.revision else {
                        return Ok(());
                    };
                    let Some((path, written_revision)) =
                        self.write_recovered_copy(pending, revision).await?
                    else {
                        resume_save_as = true;
                        continue;
                    };
                    self.remember(&path);
                    let newer = pending.draft.source.dirty_revision() != Some(written_revision);
                    self.record_save(&pending.draft, &path, Some(written_revision), newer);
                    let location = display_path(&path);
                    if !pending.can_close_written_revision(self, written_revision) {
                        self.notice.set(crate::i18n::format(
                            "draft.savedVersion",
                            &[("location", &location)],
                        ));
                        return Ok(());
                    }
                    session_recovery::remove_closed_tab(self, pending.draft.id).map_err(
                        |error| {
                            crate::i18n::format(
                                "draft.savedCopy",
                                &[("location", &location), ("error", &error)],
                            )
                        },
                    )?;
                    self.remove_tab(pending.draft.id, CloseHistory::SavedCopy(path));
                    self.notice.set(crate::i18n::format(
                        "draft.savedAs",
                        &[("location", &location)],
                    ));
                    return Ok(());
                }
                _ => return Ok(()),
            }
        }
    }

    async fn recovered_close_choice(
        &self,
        pending: &RecoveredClose,
        resume_save_as: bool,
    ) -> Result<Option<RecoveredDraftChoice>, String> {
        #[cfg(not(test))]
        {
            self.owner
                .run(|| {
                    nsh_platform_windows::show_recovered_draft_dialog_with_details(
                        &self.draft_dialog_host,
                        pending.dialog(),
                        resume_save_as,
                        pending.dialog_details(),
                    )
                })
                .await
        }
        // Core fixtures verify the same actions and persistence without a native AppWindow.
        #[cfg(test)]
        {
            let _ = resume_save_as;
            let answer = self.owner.run(|| pending.dialog().show()).await?;
            Ok(match answer.action.as_deref() {
                Some("continue") => Some(RecoveredDraftChoice::Continue),
                Some("discard") => Some(RecoveredDraftChoice::Discard),
                Some("save-as") => Some(RecoveredDraftChoice::SaveAs),
                _ => None,
            })
        }
    }

    async fn write_recovered_copy(
        self: &Rc<Self>,
        pending: &RecoveredClose,
        revision: u64,
    ) -> Result<Option<(PathBuf, u64)>, String> {
        let changed = crate::i18n::text("draftclose.theDraftOrActiveEditorGroup");
        while pending.can_close_written_revision(self, revision) {
            let picker = save_path_dialog(pending.original.as_deref(), true);
            #[cfg(not(test))]
            let chosen = self
                .owner
                .run(|| {
                    nsh_platform_windows::pick_recovered_draft_save_path(
                        &self.draft_dialog_host,
                        picker,
                    )
                })
                .await?;
            #[cfg(test)]
            let chosen = self.owner.run(|| pick_save_path(picker)).await?;
            let Some(path) = chosen else {
                self.notice
                    .set(crate::i18n::text("draftclose.saveAsCanceledDraftRemainsOpen").into());
                return Ok(None);
            };
            let mut use_utf8 = false;
            let write_error = loop {
                if !pending.can_close_written_revision(self, revision) {
                    return Err(changed.into());
                }
                if pending.original.as_ref().is_some_and(|original| {
                    display_path(original).eq_ignore_ascii_case(&display_path(&path))
                }) {
                    break crate::i18n::text("draftclose.chooseADifferentFileNameFrom").into();
                }
                self.notice.set(crate::i18n::format(
                    "draftclose.saving",
                    &[("name", &pending.draft.name())],
                ));
                match pending
                    .draft
                    .source
                    .write_draft_copy(path.clone(), revision, use_utf8)
                    .await
                {
                    Ok(Some(written)) => return Ok(Some((path, written))),
                    Ok(None) => return Err(changed.into()),
                    Err(SaveError::Encoding) => {
                        if !self.confirm_save_as_utf8().await? {
                            self.notice.set(
                                crate::i18n::text("draftclose.saveAsCanceledDraftRemainsOpen")
                                    .into(),
                            );
                            return Ok(None);
                        }
                        use_utf8 = true;
                    }
                    Err(SaveError::Other(error)) => break error,
                }
            };
            self.notice
                .set(crate::i18n::text("draftclose.saveAsFailedDraftRemainsOpen").into());
            let answer = self
                .owner
                .run(|| {
                    nsh_base::alert_dialog()
                        .title(crate::i18n::text("draftclose.saveAsFailed"))
                        .description(crate::i18n::format(
                            "draft.writeError",
                            &[("write_error", &write_error)],
                        ))
                        .action(
                            "choose",
                            crate::i18n::text("draftclose.chooseAnotherLocation"),
                        )
                        .cancel("back", crate::i18n::text("draftclose.back"))
                        .close_on_escape(true)
                        .show()
                })
                .await?;
            if answer.action.as_deref() != Some("choose") {
                return Ok(None);
            }
        }
        Err(changed.into())
    }
}
