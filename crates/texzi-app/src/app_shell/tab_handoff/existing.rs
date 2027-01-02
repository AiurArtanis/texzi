//! Only the receiver's provisional tab may be rolled back. Unlike a spawned
//! receiver, this workbench already owns other live documents and drafts.
use super::*;
use nsh_core::element::{run_on_main_thread, timer};

#[derive(Default)]
pub(in crate::app_shell) struct Hover {
    current: Option<(usize, pipe::Hit)>,
}

impl Hover {
    pub(in crate::app_shell) fn clear(&mut self) {
        self.current = None;
    }

    pub(in crate::app_shell) fn update(&mut self, settings: bool) -> bool {
        let Some(hwnd) = pipe::under_pointer() else {
            self.clear();
            return false;
        };
        if self
            .current
            .as_ref()
            .is_none_or(|(previous, _)| *previous != hwnd)
        {
            self.current = Some((hwnd, pipe::connect(hwnd, settings)));
        }
        !matches!(self.current, Some((_, pipe::Hit::Outside)))
    }

    pub(in crate::app_shell) fn release(&mut self) -> Option<pipe::Channel> {
        let (hwnd, pipe::Hit::Connected(mut peer)) = self.current.take()? else {
            return None;
        };
        if pipe::under_pointer() != Some(hwnd) || peer.read::<1>().ok()?? != [1] {
            return None;
        }
        // The receiver may stop following the pointer only after this edge.
        peer.write(&[1]).ok()?;
        Some(peer)
    }
}

fn ready(shell: &Shell, settings: bool) -> bool {
    valid_shell(shell)
        && !shell.tab_drag.local_drag()
        && shell.split.get_untracked().is_none()
        && shell.settings_pane.get_untracked().is_none()
        && shell.results.active.get_untracked().is_none()
        && !shell.settings_active()
        && (!settings || shell.settings_tab.get_untracked() == SettingsTab::Closed)
}

pub(in crate::app_shell) fn install(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    spawn(async move {
        let hwnd = loop {
            let _ = next_frame().await;
            if weak.upgrade().is_none() {
                return;
            }
            if let Ok(Some(hwnd)) = run_on_main_thread(nsh_platform_windows::workbench_handle).await
            {
                break hwnd;
            }
            timer(Duration::from_millis(200)).await;
        };
        let mut listener = pipe::listen(hwnd);
        while let Some(mut peer) = listener.recv().await {
            let Some(shell) = weak.upgrade() else {
                return;
            };
            let result = preview(&shell, hwnd, &mut peer).await;
            shell.tab_drag.incoming.set(false);
            if let Ok((token, settings)) = result
                && ready(&shell, settings)
            {
                receive(&shell, token, settings).await;
            }
        }
    });
}

fn unavailable() -> io::Error {
    io::Error::other(crate::i18n::text("transfer.unavailable"))
}

async fn read_until<const N: usize>(
    peer: &mut pipe::Channel,
    deadline: Instant,
) -> io::Result<[u8; N]> {
    loop {
        if let Some(frame) = peer.read()? {
            return Ok(frame);
        }
        if Instant::now() >= deadline {
            return Err(unavailable());
        }
        timer(Duration::from_millis(16)).await;
    }
}

pub(super) async fn preview(
    shell: &Shell,
    hwnd: usize,
    peer: &mut pipe::Channel,
) -> io::Result<(Token, bool)> {
    let settings = match read_until(peer, Instant::now() + Duration::from_secs(1)).await? {
        [0] => false,
        [1] => true,
        _ => return Err(unavailable()),
    };
    let valid = || pipe::under_pointer() == Some(hwnd) && ready(shell, settings);
    if !valid() {
        return Err(unavailable());
    }
    shell.tab_drag.incoming.set(true);
    let _ = next_frame().await;
    if !valid() {
        return Err(unavailable());
    }
    peer.write(&[1])?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(frame) = peer.read::<1>()? {
            if frame != [1] {
                return Err(unavailable());
            }
            break;
        }
        if !valid() || Instant::now() >= deadline {
            return Err(unavailable());
        }
        timer(Duration::from_millis(24)).await;
    }
    shell.tab_drag.incoming.set(false);
    let bytes = read_until::<64>(peer, Instant::now() + HANDOFF_DEADLINE).await?;
    let token = std::str::from_utf8(&bytes)
        .ok()
        .and_then(Token::parse)
        .ok_or_else(unavailable)?;
    Ok((token, settings))
}

pub(super) struct Stage {
    previous: u64,
    settings: bool,
    old_settings: Option<(settings_view::Handoff, Option<PathBuf>)>,
    attached: Option<Rc<Document>>,
}

impl Stage {
    pub(super) fn new(shell: &Shell, settings: bool) -> Result<Self, String> {
        let old_settings = if settings {
            Some(
                shell
                    .settings_view
                    .handoff(shell.root.get_untracked().as_deref())?,
            )
        } else {
            None
        };
        Ok(Self {
            previous: shell.active.get_untracked(),
            settings,
            old_settings,
            attached: None,
        })
    }
    pub(super) fn check(&self, shell: &Shell, payload: &Payload) -> Result<(), String> {
        if self.settings != matches!(payload, Payload::Settings { .. }) {
            return Err(unavailable().to_string());
        }
        match payload {
            Payload::Document { file, state } => {
                if let Some(file) = file {
                    let path = file.path();
                    if save_status::opened_document(shell, &path).is_some()
                        || shell.folder_replace.reserves(&path, None)
                        || shell
                            .tracked_file_locations
                            .borrow()
                            .values()
                            .any(|location| location.pinned.identity() == file.identity)
                        || shell
                            .closed_file_locations
                            .borrow()
                            .values()
                            .any(|location| location.identity() == file.identity)
                    {
                        return Err(unavailable().to_string());
                    }
                }
                if let Some(shared) = &state.shared_draft_id
                    && shell.docs.with(|docs| {
                        docs.iter()
                            .any(|d| d.source.shared_draft_id().as_ref() == Some(shared))
                    })
                {
                    return Err(unavailable().to_string());
                }
            }
            Payload::Settings { .. } => verify_settings_workspace(shell, payload)?,
        }
        Ok(())
    }

    pub(super) fn attach(&mut self, shell: &Shell, doc: Rc<Document>) {
        self.attached = Some(doc.clone());
        shell.docs.update(|docs| docs.push(doc.clone()));
        shell.activate_primary(doc.id);
        tab_actions::move_before(shell, Target::Document(doc.id), None);
    }

    fn rollback(self, shell: &Shell) {
        if let Some(doc) = self.attached {
            shell.active.set(self.previous);
            shell
                .docs
                .update(|docs| docs.retain(|item| !Rc::ptr_eq(item, &doc)));
            shell.release_closed_files();
            let _ = session_recovery::remove_closed_tab(shell, doc.id);
        }
        if let Some((old, scope)) = self.old_settings {
            shell.settings_tab.set(SettingsTab::Closed);
            shell.settings_view.clear_handoff_drafts();
            shell.settings_view.receive_handoff(&old, scope.as_deref());
        }
    }
}

pub(super) async fn receive(shell: &Rc<Shell>, token: Token, settings: bool) {
    let Ok(mut stage) = Stage::new(shell, settings) else {
        return;
    };
    shell.handoff_pending.set(true);
    if let Some(doc) = shell.primary() {
        session_recovery::keep_scroll(&doc);
    }
    let result = receive_into(shell, token, Some(&mut stage)).await;
    match result {
        Ok(Received::Confirmed) => {
            shell.handoff_pending.set(false);
            shell.settings_view.set_transfer_pending(false);
            if settings {
                shell.settings_view.focus_after_handoff();
            } else {
                shell.restore_editor_focus();
            }
            session_recovery::checkpoint(shell, true);
        }
        Ok(Received::Uncertain(error)) => hold_unresolved(shell, &error),
        Err(error) => {
            stage.rollback(shell);
            shell.handoff_pending.set(false);
            shell.settings_view.set_transfer_pending(false);
            shell.restore_editor_focus();
            session_recovery::checkpoint(shell, true);
            failure(shell, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core,
        element::{Environment, Root},
        platform::Os,
    };
    thread_local! {static PAIR:RefCell<Option<Rc<Shell>>>=const{RefCell::new(None)};}

    #[component]
    fn TwoWindows() -> impl IntoElement {
        let window = Shell::new();
        let blank = window.active.get();
        let original = window.add_with_mode(
            NativeView::recover_file(
                "原有草稿\n".into(),
                settings::new_document_format("utf-8", "LF").0,
                texzi_document::Eol::Lf,
                None,
                None,
            )
            .unwrap(),
            None,
            Some(false),
        );
        assert!(ready(&window, true));
        let previous = window.settings_view.handoff(None).unwrap();
        let transfer = serde_json::from_value::<settings_view::Handoff>(serde_json::json!({
            "folder_scope":false,"category":"常用","query":"字号","target":null,
            "drafts":{(settings::FONT_SIZE):"23"},"focus":settings::FONT_SIZE,
            "selection":[1,2],"scroll_y":42.
        }))
        .unwrap();
        let payload = Payload::Settings {
            state: transfer.clone(),
            workspace: None,
        };
        let saved = Stage::new(&window, true).unwrap();
        assert!(
            Stage::new(&window, false)
                .unwrap()
                .check(&window, &payload)
                .is_err()
        );
        saved.check(&window, &payload).unwrap();
        attach_settings(&window, &transfer, None).unwrap();
        assert!(window.settings_view.handoff(None).unwrap().0 == transfer);
        assert_eq!(
            window.settings.effective(settings::FONT_SIZE, None).0,
            serde_json::json!(16)
        );
        assert!(!ready(&window, true));
        saved.rollback(&window);
        window.settings_view.set_transfer_pending(false);
        assert!(window.settings_view.handoff(None).unwrap() == previous);
        assert_eq!(window.settings_tab.get(), SettingsTab::Closed);
        assert!(Rc::ptr_eq(&original, &window.current().unwrap()));
        window.settings_tab.set(SettingsTab::Inactive);
        assert!(!ready(&window, true));
        assert!(ready(&window, false));
        let src = Shell::new();
        let incoming = src.add_with_mode(
            NativeView::recover_file(
                "未命名🧭\r\n".into(),
                settings::new_document_format("utf-8", "LF").0,
                texzi_document::Eol::Lf,
                None,
                None,
            )
            .unwrap(),
            None,
            Some(false),
        );
        let (state, body) = EditorHandoff::capture(&incoming).unwrap();
        let mut stage = Stage::new(&window, false).unwrap();
        stage
            .check(
                &window,
                &Payload::Document {
                    state: state.clone(),
                    file: None,
                },
            )
            .unwrap();
        let doc = state.attach(&window, None, None, body).unwrap();
        stage.attach(&window, doc.clone());
        assert!(Rc::ptr_eq(&window.current().unwrap(), &doc));
        assert_eq!(
            tab_actions::targets(&window),
            [
                Target::Document(blank),
                Target::Document(original.id),
                Target::Settings,
                Target::Document(doc.id)
            ]
        );
        assert_eq!(
            doc.source.current_body().unwrap().to_utf8(),
            incoming.source.current_body().unwrap().to_utf8()
        );
        stage.rollback(&window);
        assert!(Rc::ptr_eq(&original, &window.current().unwrap()));
        assert_eq!(
            original.source.current_body().unwrap().to_utf8(),
            "原有草稿\n".as_bytes()
        );
        assert_eq!(
            tab_actions::targets(&window),
            [
                Target::Document(blank),
                Target::Document(original.id),
                Target::Settings
            ]
        );
        window.tab_drag.incoming.set(true);
        moved_notice(&window, true);
        PAIR.with(|p| p.replace(Some(window.clone())));
        tab_drag::preview(window)
    }

    #[test]
    fn append_settings_and_untitled_preserve_the_target_and_restore_only_the_staged_tab() {
        let clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
        let _entered = clock.enter();
        let size = size(px(800.), px(600.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<TwoWindows>(|| ()).tokens(crate::origami::initial_tokens()));
        let commit = core.commit().unwrap();
        assert!(commit.items.iter().any(|item|matches!(item,nsh_core::MountItem::ViewProps{props,..} if props.test_id.as_deref()==Some("texzi.tabs.drop-existing"))));
        let window = PAIR.with(|p| p.take().unwrap());
        core.run_component_tasks();
        use crate::app_shell::reading_column_tests::inspect;
        let notice = window.notice;
        let start = clock.now();
        clock.advance_to(start + Duration::from_millis(4999));
        core.run_component_tasks();
        assert_eq!(
            inspect(&mut core, move || notice.get_untracked()),
            crate::i18n::text("transfer.movedToExisting")
        );
        clock.advance_to(start + Duration::from_millis(5000));
        core.run_component_tasks();
        assert!(inspect(&mut core, move || notice.get_untracked()).is_empty());
        inspect(&mut core, move || {
            window.owner.run(|| {
                moved_notice(&window, false);
                window.notice.set("原标签已保留".to_owned());
            })
        });
        core.run_component_tasks();
        clock.advance_to(start + Duration::from_secs(11));
        core.run_component_tasks();
        assert_eq!(
            inspect(&mut core, move || notice.get_untracked()),
            "原标签已保留"
        );
    }
}
