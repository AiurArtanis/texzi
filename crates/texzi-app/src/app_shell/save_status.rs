use super::{Document, Shell, display_path};
use crate::origami::color;
use nsh_base::editor::ExternalDocument;
use nsh_core::{AccessibilityRole, prelude::*};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SaveReceipt {
    pub(super) doc_id: u64,
    pub(super) saved_path: PathBuf,
    pub(super) saved_revision: Option<u64>,
    pub(super) newer_edits_at_completion: bool,
}

pub(super) fn is_dirty(doc: &Document) -> bool {
    doc.source.track();
    doc.needs_close_confirmation()
}

pub(super) fn state_label(doc: &Document) -> &'static str {
    state(doc).0
}

fn state(doc: &Document) -> (&'static str, &'static str) {
    if is_dirty(doc) {
        (crate::i18n::text("savestatus.unsaved"), "warning-fg")
    } else if doc.path.with(Option::is_some) {
        (crate::i18n::text("savestatus.saved"), "success-fg")
    } else {
        (crate::i18n::text("savestatus.neverSaved"), "muted-readable")
    }
}

pub(super) fn opened_document(shell: &Shell, path: &Path) -> Option<Rc<Document>> {
    shell.docs.with(|docs| {
        docs.iter()
            .find(|doc| {
                doc.path
                    .with(|candidate| candidate.as_deref().is_some_and(|p| same_path(p, path)))
            })
            .cloned()
    })
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    // The file tree already enumerates real names under the canonical root.
    // Distinct names in a case-sensitive directory are distinct documents.
    a == b
        || a.to_str().is_some()
            && b.to_str().is_some()
            && Path::new(&display_path(a)) == Path::new(&display_path(b))
}

fn same_filename(path: &Path, other: &Path) -> bool {
    path.file_name()
        .zip(other.file_name())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn filename(path: &Path) -> String {
    path.file_name().map_or_else(
        || display_path(path),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(super) fn workspace_relative(path: &Path, root: &Path) -> Option<String> {
    let with_slashes = |path: &Path| {
        path.components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    };
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(with_slashes(relative));
    }
    // Opened paths can have the verbatim prefix even when Save As gives us
    // the ordinary Win32 path, with different drive or directory casing.
    path.to_str()?;
    root.to_str()?;
    let ordinary_path = display_path(path);
    let ordinary_root = display_path(root);
    let mut parts = Path::new(&ordinary_path).components();
    for root_part in Path::new(&ordinary_root).components() {
        if !parts
            .next()?
            .as_os_str()
            .eq_ignore_ascii_case(root_part.as_os_str())
        {
            return None;
        }
    }
    Some(with_slashes(parts.as_path()))
}

fn short_with_parent(path: &Path, root: Option<&Path>) -> String {
    if let Some(relative) = root.and_then(|root| workspace_relative(path, root))
        && !relative.is_empty()
    {
        return relative;
    }
    if let Some(parent) = path.parent().and_then(Path::file_name) {
        return format!("{}\\{}", parent.to_string_lossy(), filename(path));
    }
    display_path(path)
}

pub(super) fn disambiguated_label(shell: &Shell, doc_id: u64, path: &Path) -> String {
    let collides = |other: &Path| same_filename(path, other) && !same_path(path, other);
    let mut peers = shell.docs.with(|docs| {
        docs.iter()
            .filter(|doc| doc.id != doc_id)
            .filter_map(|doc| {
                doc.path
                    .with(|p| p.as_deref().filter(|p| collides(p)).map(Path::to_owned))
            })
            .collect::<Vec<_>>()
    });
    if let Some(active) = shell.current()
        && active.id == doc_id
        && let Some(current) = active.path.get().filter(|p| collides(p))
    {
        peers.push(current);
    }
    if let Some(receipt) = shell.last_save_receipt.get()
        && collides(&receipt.saved_path)
    {
        peers.push(receipt.saved_path);
    }
    if peers.is_empty() {
        return filename(path);
    }

    let root = shell.root.get();
    let label = short_with_parent(path, root.as_deref());
    if peers.iter().any(|other| {
        label
            .replace('\\', "/")
            .eq_ignore_ascii_case(&short_with_parent(other, root.as_deref()).replace('\\', "/"))
    }) {
        display_path(path)
    } else {
        label
    }
}

fn document_label(shell: &Shell, doc: &Document) -> String {
    doc.path
        .with(|path| {
            path.as_deref()
                .map(|path| disambiguated_label(shell, doc.id, path))
        })
        .unwrap_or_else(|| doc.name())
}

fn full_document_label(doc: &Document) -> String {
    doc.path
        .with(|path| path.as_deref().map(display_path))
        .unwrap_or_else(|| doc.name())
}

pub(super) fn tab_accessibility_label(shell: &Shell, doc: &Document) -> String {
    crate::i18n::format(
        "document.tabLabel",
        &[
            ("name", &document_label(shell, doc)),
            ("state", &state_label(doc)),
        ],
    )
}

pub(super) fn split_tab_accessibility_label(doc: &Document, group: u8) -> String {
    crate::i18n::format(
        "document.groupLabel",
        &[
            ("group", &group),
            ("name", &full_document_label(doc)),
            ("state", &state_label(doc)),
        ],
    )
}

pub(super) fn window_title(shell: &Shell) -> String {
    let mut parts = Vec::new();
    if let Some(doc) = shell.current() {
        let prefix = if is_dirty(&doc) { "● " } else { "" };
        parts.push(format!("{prefix}{}", document_label(shell, &doc)));
    } else if shell.settings_active() {
        parts.push(crate::i18n::text("common.settings").to_owned());
    }
    if let Some(root) = shell.recovery_workspace_path() {
        parts.push(filename(&root));
    }
    if parts.is_empty() {
        return crate::i18n::text("savestatus.texziNativeEditor").to_owned();
    }
    parts.push("texzi".to_owned());
    parts.join(" — ")
}

pub(super) struct SaveClock {
    doc: u64,
    local: String,
}

impl PartialEq for SaveClock {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

pub(super) fn show_clock(shell: &Shell, doc: u64) {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    let mut time = SYSTEMTIME::default();
    // SAFETY: the API fills a live SYSTEMTIME.
    unsafe { GetLocalTime(&mut time) };
    let current = Rc::new(SaveClock {
        doc,
        local: format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond),
    });
    let clock = shell.save_clock;
    // Separate even two saves in the same second.
    clock.set(Some(current.clone()));
    shell.owner.run(|| {
        set_timeout(std::time::Duration::from_secs(10), move || {
            if clock
                .get_untracked()
                .is_some_and(|latest| Rc::ptr_eq(&latest, &current))
            {
                clock.set(None);
            }
        });
    });
}

pub(super) fn primary(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        let doc = shell.current()?;
        let (state, tone) = state(&doc);
        let group = if shell.split.with(Option::is_some) {
            if shell.second_active.get() {
                crate::i18n::text("savestatus.group2")
            } else {
                crate::i18n::text("savestatus.group1")
            }
        } else {
            ""
        };
        let full = format!("{group}{} · {state}", full_document_label(&doc));
        let clock = shell
            .save_clock
            .get()
            .filter(|c| c.doc == doc.id && !is_dirty(&doc));
        let full = match &clock {
            Some(c) => format!("{full} · {}", c.local),
            None => full,
        };
        Some(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .flex_shrink_0()
                .role(AccessibilityRole::Group)
                .accessible(true)
                .label(full)
                .child(
                    view()
                        .size(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(move || color(tone)),
                )
                .child(clock.map(|c| {
                    text(c.local.clone())
                        .number_of_lines(1)
                        .text_color(move || color(tone))
                })),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_core::{
        ApproxTextEngine, Core, Size,
        element::{Environment, Root},
        platform::Os,
    };

    #[test]
    fn labels_keep_directory_boundaries_and_verbatim_save_as_paths() {
        let root = Path::new(r"\\?\C:\工程");
        let in_root = Path::new(r"c:\工程\east\notes.txt");
        let outside = Path::new(r"c:\工程二\east\notes.txt");
        assert_eq!(short_with_parent(in_root, Some(root)), "east/notes.txt");
        assert_eq!(short_with_parent(outside, Some(root)), "east\\notes.txt");
        assert!(same_path(in_root, Path::new(r"\\?\C:\工程\east\notes.txt")));
        assert!(!same_path(
            in_root,
            Path::new(r"\\?\C:\工程\east\Notes.txt")
        ));
        assert!(!same_path(in_root, outside));
    }

    #[component]
    fn CaseSensitiveTreeFixture() -> impl IntoElement {
        let shell = Shell::new();
        for (filename, change_format) in [("notes.txt", true), ("Notes.txt", false)] {
            let source = NativeView::fixture("text\n");
            if change_format {
                assert!(
                    source
                        .convert_line_endings(texzi_document::Eol::CrLf)
                        .unwrap()
                );
            }
            shell.add_with_mode(
                source,
                Some(Path::new(r"\\?\C:\case-sensitive").join(filename)),
                Some(false),
            );
        }
        let lower = opened_document(&shell, Path::new(r"C:\case-sensitive\notes.txt")).unwrap();
        let upper = opened_document(&shell, Path::new(r"C:\case-sensitive\Notes.txt")).unwrap();
        assert_ne!(lower.id, upper.id);
        assert!(is_dirty(&lower));
        assert!(!is_dirty(&upper));
        view()
    }

    #[test]
    fn tree_paths_keep_case_sensitive_file_entries_distinct() {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(500.0), px(400.0)));
        core.set_environment(Environment {
            os: Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<CaseSensitiveTreeFixture>(|| ()));
        for _ in 0..4 {
            core.run_component_tasks();
            let _ = core.commit();
        }
    }

    #[component]
    fn SaveStatusFixture() -> impl IntoElement {
        let shell = Shell::new();
        let root = Path::new(r"C:\workspace");
        shell.root.set(Some(root.to_owned()));

        let blank = shell.current().unwrap();
        assert_eq!(state_label(&blank), "未落盘");
        let a_path = root.join(r"east\notes.txt");
        let a = shell.add_with_mode(
            NativeView::fixture("A\n"),
            Some(a_path.clone()),
            Some(false),
        );
        assert_eq!(state_label(&a), "已保存");
        let b_path = root.join(r"west\notes.txt");
        let b = shell.add_with_mode(
            NativeView::fixture("B\n"),
            Some(b_path.clone()),
            Some(false),
        );

        assert!(
            a.source
                .convert_line_endings(texzi_document::Eol::CrLf)
                .unwrap()
        );
        let receipt = SaveReceipt {
            doc_id: a.id,
            saved_path: a_path.clone(),
            saved_revision: Some(1),
            newer_edits_at_completion: true,
        };
        shell.last_save_receipt.set(Some(receipt.clone()));
        assert_eq!(
            tab_accessibility_label(&shell, &a),
            "east/notes.txt（未保存）"
        );
        assert_eq!(
            split_tab_accessibility_label(&b, 2),
            r"编辑组 2：C:\workspace\west\notes.txt（已保存）"
        );
        assert_eq!(window_title(&shell), "west/notes.txt — workspace — texzi");
        assert!(Rc::ptr_eq(&opened_document(&shell, &a_path).unwrap(), &a));

        assert_eq!(
            disambiguated_label(&shell, a.id, &receipt.saved_path),
            "east/notes.txt"
        );
        shell.activate_primary(a.id);
        assert_eq!(window_title(&shell), "● east/notes.txt — workspace — texzi");
        a.source.undo_redo(true).unwrap();
        assert_eq!(state_label(&a), "已保存");
        assert_eq!(window_title(&shell), "east/notes.txt — workspace — texzi");

        // The receipt still names the written destination when its tab closes.
        shell.activate_primary(b.id);
        shell.docs.update(|docs| docs.retain(|doc| doc.id != a.id));
        assert_eq!(
            tab_accessibility_label(&shell, &b),
            "west/notes.txt（已保存）"
        );
        assert_eq!(shell.last_save_receipt.get(), Some(receipt));

        view().size_full().flex_row().child(primary(shell.clone()))
    }

    #[test]
    fn line_ending_only_edits_and_other_document_receipts_have_independent_state() {
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(335.0),
                height: px(100.0),
            },
        );
        core.set_environment(Environment {
            os: Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<SaveStatusFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
    }

    #[test]
    fn successful_save_clock_refreshes_for_ten_seconds_and_tracks_the_active_document() {
        use super::super::reading_column_tests::{inspect, settle_layout};
        use nsh_core::time::{Clock, now};
        use std::{
            cell::RefCell,
            time::{Duration, SystemTime},
        };
        thread_local! {
            static MOUNT: RefCell<Option<(Rc<Shell>,u64,u64)>> = const { RefCell::new(None) };
        }
        #[component]
        fn SaveClockFixture() -> impl IntoElement {
            let shell = Shell::new();
            let a = shell.add_with_mode(NativeView::fixture("a"), Some("a.md".into()), Some(false));
            let b = shell.add_with_mode(NativeView::fixture("b"), Some("b.md".into()), Some(false));
            shell.activate_primary(a.id);
            MOUNT.with(|slot| slot.replace(Some((shell.clone(), a.id, b.id))));
            primary(shell)
        }
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, Size::new(px(335.), px(40.)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<SaveClockFixture>(|| ()));
        let mut labels = std::collections::HashMap::new();
        let mut visible = |core: &mut Core<ApproxTextEngine>| {
            settle_layout(core, |item| match item {
                nsh_core::MountItem::Text { id, text, .. } => {
                    labels.insert(id, text.visible_text().into_owned());
                }
                nsh_core::MountItem::Delete { id } => {
                    labels.remove(&id);
                }
                _ => {}
            });
            labels.iter().any(|(id, s)| {
                s.len() == 8
                    && s.split(':').count() == 3
                    && core
                        .measure(*id)
                        .is_some_and(|m| m.frame.size.width.0 > 0.0)
            })
        };
        assert!(!visible(&mut core));
        let (shell, a, b) = MOUNT.with(|slot| slot.take().unwrap());
        assert_ne!(a, b);
        let save = || {
            let shell = shell.clone();
            move || {
                let doc = shell.current().unwrap();
                shell.record_save(&doc, &doc.path.get().unwrap(), Some(0), false);
            }
        };
        inspect(&mut core, save());
        assert!(visible(&mut core));
        clock.advance_to(now() + Duration::from_secs(6));
        inspect(&mut core, save());
        assert!(visible(&mut core));
        clock.advance_to(now() + Duration::from_secs(5));
        assert!(visible(&mut core));
        let select = |id| {
            let shell = shell.clone();
            move || {
                assert_eq!(shell.save_clock.get().unwrap().doc, a);
                shell.activate_primary(id);
                assert_eq!(shell.current().unwrap().id, id);
            }
        };
        inspect(&mut core, select(b));
        assert!(!visible(&mut core));
        inspect(&mut core, select(a));
        assert!(visible(&mut core));
        let split = |right| {
            let shell = shell.clone();
            move || {
                shell.split.set(Some(
                    shell.docs.get().into_iter().find(|d| d.id == b).unwrap(),
                ));
                shell.second_active.set(right);
                assert_eq!(shell.current().unwrap().id, if right { b } else { a });
            }
        };
        inspect(&mut core, split(true));
        assert!(!visible(&mut core));
        inspect(&mut core, split(false));
        assert!(visible(&mut core));
        clock.advance_to(now() + Duration::from_secs(5));
        assert!(!visible(&mut core));
    }

    const LONG_NAME: &str = "这是一份用于验证窄窗状态栏仍能保留写盘操作与状态字样的长文件名.txt";
    const NOTICE: &str = "无法写入另一份文档：请保留当前修改并检查工作区目录的权限";

    #[derive(Clone, PartialEq, Props)]
    struct NarrowStatusProps {
        multi_selection: bool,
        receipt: bool,
        notice: bool,
    }

    #[component]
    fn NarrowStatusFixture(props: NarrowStatusProps) -> impl IntoElement {
        use nsh_base::editor::{ExternalDocument, ExternalSelections};

        let shell = Shell::new();
        let doc = shell.add_with_mode(
            NativeView::fixture("river river river\n"),
            Some(PathBuf::from(r"C:\workspace").join(LONG_NAME)),
            Some(false),
        );
        assert!(
            doc.source
                .convert_line_endings(texzi_document::Eol::CrLf)
                .unwrap()
        );
        if props.multi_selection {
            let snapshot = doc.source.snapshot().unwrap();
            doc.source
                .select(
                    snapshot.revision,
                    snapshot.view_epoch,
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(0, 5), (6, 11), (12, 17)],
                    },
                )
                .unwrap();
        }
        if props.receipt {
            shell.last_save_receipt.set(Some(SaveReceipt {
                doc_id: 100,
                saved_path: r"C:\other-folder\previous-receipt.txt".into(),
                saved_revision: Some(7),
                newer_edits_at_completion: true,
            }));
        }
        if props.notice {
            shell.notice.set(NOTICE.into());
        }
        super::super::status_bar(shell)
    }

    #[test]
    fn narrow_slots_keep_the_status_dot_and_actions_inside_335_dip() {
        for multi_selection in [false, true] {
            check_status_slots(335.0, multi_selection, true, false);
            check_status_slots(335.0, multi_selection, true, true);
        }
    }

    #[test]
    fn status_actions_keep_the_right_edge_without_a_save_receipt() {
        for width in [335.0, 960.0] {
            check_status_slots(width, false, false, false);
        }
    }

    fn check_status_slots(width: f32, multi_selection: bool, receipt: bool, notice: bool) {
        use nsh_core::{
            MountItem,
            desktop::{WindowMode, WindowPlacement, WindowState},
            geometry::point,
        };
        use std::collections::BTreeMap;

        let size = Size::new(px(width), px(40.0));
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size);
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            window_state: Some(WindowState::new(
                bounds,
                WindowPlacement::new(WindowMode::Normal, bounds),
            )),
            ..Default::default()
        });
        core.mount_root(&Root::new::<NarrowStatusFixture>(move || {
            NarrowStatusProps {
                multi_selection,
                receipt,
                notice,
            }
        }));
        let mut names = BTreeMap::new();
        for _ in 0..6 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label.as_deref() {
                                names.insert(label.to_owned(), id);
                            }
                        }
                        MountItem::Text { id, text, .. } if text.text == "未保存" => {
                            names.insert(text.visible_text().into_owned(), id);
                        }
                        MountItem::Delete { id } => names.retain(|_, node| *node != id),
                        _ => {}
                    }
                }
            }
        }

        let primary = format!(r"C:\workspace\{LONG_NAME} · 未保存");
        let full_receipt =
            r"最近已保存：C:\other-folder\previous-receipt.txt · 仍有较新的未保存修改";
        assert!(names.contains_key(&primary));
        let cursor = if multi_selection {
            "3 个光标，共选中 15 个字符，快捷键 Ctrl+G"
        } else {
            "转到行与列，当前第 1 行第 1 列，快捷键 Ctrl+G"
        };
        let language = "选择语言模式（当前：纯文本）";
        assert!(!names.contains_key("未保存"));
        for label in [&primary[..], cursor, "转换换行符（当前：CRLF）", language] {
            let node = names
                .get(label)
                .unwrap_or_else(|| panic!("{label} must be mounted"));
            let bounds = core.measure(*node).unwrap();
            assert!(bounds.frame.size.width.0 > 0.0, "{label}");
            assert!(
                bounds.page.x.0 >= 0.0 && bounds.page.x.0 + bounds.frame.size.width.0 <= width,
                "{label}: {bounds:?}"
            );
        }
        let language = core.measure(names[language]).unwrap();
        let right = language.page.x.0 + language.frame.size.width.0;
        assert!((right - (width - 12.0)).abs() < 0.1, "{language:?}");
        assert!(!names.contains_key(full_receipt));
        if notice {
            let notice = core.measure(names[NOTICE]).unwrap();
            let cursor = core.measure(names[cursor]).unwrap();
            assert!(notice.frame.size.width.0 > 0.0);
            assert!(notice.page.x.0 + notice.frame.size.width.0 <= cursor.page.x.0);
        }
    }
}
