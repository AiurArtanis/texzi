use super::*;
use crate::quick_open::FolderRules;
use texzi_search::Rope;

fn named_buffer(path: PathBuf) -> Buffer {
    Buffer {
        id: 7,
        name: "草稿.md".into(),
        path: Some(path),
        dirty: true,
        snapshot: Some((12, Rope::from_str("甲\n新稿🌟\n乙"))),
    }
}

#[test]
fn mixed_sources_keep_unsaved_bytes_disclose_skips_and_never_export_the_root() {
    let base = std::env::temp_dir().join(format!(
        "texzi-collect-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&base).unwrap();
    let root = base.canonicalize().unwrap();
    let dir = root.join("notes");
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("草稿.md");
    std::fs::write(&path, "旧稿").unwrap();
    std::fs::write(dir.join("a 2.md"), "甲\r\n乙").unwrap();
    std::fs::write(dir.join("b.txt"), "B").unwrap();
    std::fs::write(dir.join("icon.png"), b"not text").unwrap();
    std::fs::write(dir.join("bad.txt"), [0xff, 0x30]).unwrap();
    std::fs::write(dir.join("bad.bin"), [0, 1]).unwrap();
    std::fs::write(dir.join("huge.txt"), vec![b'a'; scan::BYTES + 1]).unwrap();
    std::fs::write(dir.join("secret.md"), "secret").unwrap();
    let policy = FolderRules {
        exclude_globs: vec!["notes/secret.md".into()],
        ..Default::default()
    }
    .compile();
    let stop = AtomicBool::new(false);
    let mut p = scan::run(
        Some(root.clone()),
        policy,
        Request::Paths(vec![path.clone(), dir.clone()]),
        vec![named_buffer(path)],
        &stop,
    );
    assert_eq!(p.items.len(), 3);
    assert_eq!(p.items[0].text.as_ref(), "甲\n新稿🌟\n乙");
    assert!(p.items[0].dirty);
    assert!(!p.items[1].dirty);
    for reason in [
        "collect.duplicate",
        "collect.binary",
        "collect.excluded",
        "collect.limit",
        "collect.encoding",
    ] {
        assert!(
            p.skipped.iter().any(|(_, r)| *r == reason),
            "{reason} {:?}",
            p.skipped
        );
    }
    let link = compose(&p, Format::Links, false).0;
    assert!(link.contains("(./notes/a%202.md)"));
    assert!(!link.contains("texzi-collect-"));
    for format in [Format::Quote, Format::Full, Format::Links] {
        let hidden = compose(&p, format, true).0;
        assert!(!hidden.contains("notes/"));
        assert!(!hidden.contains("secret"));
        assert!(!hidden.contains("旧稿"));
    }
    let quote = compose(&p, Format::Quote, false).0;
    assert!(quote.contains("> 甲\n> 新稿🌟\n> 乙"));
    p.items.swap(0, 2);
    let full = compose(&p, Format::Full, false).0;
    assert!(full.starts_with("### notes/b.txt"));
    let old = p.items[1].version.clone();
    std::fs::write(dir.join("a 2.md"), "丙\r\n乙").unwrap();
    assert!(old != scan::read_disk(&dir.join("a 2.md"), &stop).unwrap().0);
    assert_eq!(full, compose(&p, Format::Full, false).0);
    stop.store(true, Ordering::Release);
    assert!(
        scan::run(
            Some(root),
            FolderRules::default().compile(),
            Request::Paths(vec![dir]),
            vec![],
            &stop
        )
        .items
        .is_empty()
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn repeated_hits_use_the_actual_revision_and_utf8_byte_range() {
    let hit = |revision, range, text: &str| Hit {
        path: None,
        doc: Some(7),
        raw_digest: None,
        revision: Some(revision),
        range,
        text: text.into(),
    };
    let rows = vec![
        hit(12, 4..14, "新稿🌟"),
        hit(12, 4..14, "新稿🌟"),
        hit(11, 4..14, "新稿🌟"),
        hit(12, 5..14, "新稿🌟"),
        hit(12, 4..14, "旧稿🌟"),
        hit(12, 0..3, "甲"),
    ];
    let mut buffer = named_buffer("unused".into());
    buffer.path = None;
    let p = scan::run(
        None,
        None,
        Request::Hits(rows),
        vec![buffer],
        &AtomicBool::new(false),
    );
    assert_eq!(p.items.len(), 2);
    assert_eq!(p.items[0].text.as_ref(), "新稿🌟");
    assert_eq!(
        p.skipped
            .iter()
            .filter(|(_, r)| *r == "collect.changed")
            .count(),
        3
    );
    assert_eq!(
        p.skipped
            .iter()
            .filter(|(_, r)| *r == "collect.duplicate")
            .count(),
        1
    );
}

#[test]
fn an_over_budget_selection_is_not_returned_as_a_prefix() {
    let text = "a".repeat(scan::BYTES + 1);
    let hit = Hit {
        path: None,
        doc: Some(7),
        raw_digest: None,
        revision: Some(1),
        range: 0..text.len(),
        text: String::new(),
    };
    let b = Buffer {
        id: 7,
        name: "X".into(),
        path: None,
        dirty: true,
        snapshot: Some((1, Rope::from_str(&text))),
    };
    let p = scan::run(
        None,
        None,
        Request::Hits(vec![hit]),
        vec![b],
        &AtomicBool::new(false),
    );
    assert!(p.items.is_empty());
    assert_eq!(p.skipped[0].1, "collect.limit");
}
#[test]
fn disk_hits_reject_unrelated_line_edits_and_newer_buffers() {
    let root = std::env::temp_dir().canonicalize().unwrap();
    let path = root.join(format!(
        "collect-result-{}-{}.md",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let first = "旧稿\r\n命中";
    std::fs::write(&path, first).unwrap();
    let hit = || Hit {
        path: Some(path.clone()),
        doc: None,
        revision: None,
        raw_digest: Some(Sha256::digest(first.as_bytes()).into()),
        range: 7..13,
        text: "命中".into(),
    };
    let run = |buffers| {
        scan::run(
            Some(root.clone()),
            None,
            Request::Hits(vec![hit()]),
            buffers,
            &AtomicBool::new(false),
        )
    };
    let initial = run(vec![]);
    assert_eq!(initial.items.len(), 1);
    let newer = Buffer {
        id: 1,
        name: "changed".into(),
        path: Some(path.clone()),
        dirty: true,
        snapshot: Some((1, Rope::from_str("新稿\n命中"))),
    };
    assert_eq!(run(vec![newer]).skipped[0].1, "collect.changed");
    std::fs::write(&path, "新稿\r\n命中").unwrap();
    let stale = run(vec![]);
    assert!(stale.items.is_empty());
    assert_eq!(stale.skipped[0].1, "collect.changed");
    assert_eq!(initial.items[0].text.as_ref(), "命中");
    std::fs::remove_file(path).unwrap();
}

#[component]
fn InsertFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(NativeView::fixture("甲乙"), None, Some(false));
    let before = doc.source.snapshot().unwrap();
    let stale = Target::capture(&shell).unwrap();
    doc.source
        .find_select(before.revision, std::slice::from_ref(&(3..3)))
        .unwrap();
    assert!(stale.insert(&shell, "错").is_err());
    let target = Target::capture(&shell).unwrap();
    target.insert(&shell, "🌟\n中").unwrap();
    assert_eq!(doc.source.text().unwrap(), "甲🌟\n中乙");
    assert!(target.insert(&shell, "重复").is_err());
    doc.gate.shell_history(true).unwrap();
    assert_eq!(doc.source.text().unwrap(), "甲乙");
    let original = Target::capture(&shell).unwrap();
    let other = shell.add_with_mode(NativeView::fixture("邻文"), None, Some(false));
    assert!(original.insert(&shell, "错误目标").is_err());
    assert_eq!(other.source.text().unwrap(), "邻文");
    assert_eq!(doc.source.text().unwrap(), "甲乙");
    nsh_core::prelude::view()
}

#[test]
fn insert_checks_document_selection_revision_and_undo() {
    use nsh_core::{
        ApproxTextEngine, Core, Size,
        element::{Environment, Root},
        platform::Os,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(900.0), px(600.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::of::<InsertFixture>());
    core.run_component_tasks();
    core.commit().expect("insert fixture mounts");
}

#[cfg(windows)]
mod mounted {
    use super::*;
    use crate::app_shell::reading_column_tests::{inspect, settle_layout};
    use nsh_core::{
        ApproxTextEngine, Color, Command, Core, MountItem, Size,
        element::{Environment, Root},
        platform::Os,
    };

    thread_local! {
        static OWNER: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    }

    #[component]
    fn CollectPreview() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_with_mode(NativeView::fixture("正文保持不变"), None, Some(false));
        let stamp = shell.blitz.collection_stamp().unwrap();
        shell
            .blitz
            .collect(&shell, stamp, "已有草稿", false)
            .unwrap();
        let mut preview = Preview::default();
        for n in 1..=4 {
            preview.items.push(Item {
                label: format!("notes/稿件{n}.md"),
                path: None,
                version: Version::Buffer(n, 1),
                dirty: n == 1,
                range: 0..6,
                text: "摘录".into(),
            });
        }
        preview.skip("图.png".into(), "collect.binary");
        shell.collect.data.set(Some(Rc::new(preview)));
        shell.panel.set(PANEL.into());
        OWNER.with(|store| store.replace(Some(shell.clone())));
        nsh_core::prelude::view()
            .relative()
            .w_full()
            .h_full()
            .child(text("背景正文".repeat(64)))
            .child(crate::app_shell::collect::view(shell))
    }

    #[test]
    fn narrow_preview_is_opaque_and_all_three_actions_remain_reachable_without_copy() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        for (dark, cancel_id) in [
            (false, "texzi.collect.cancel"),
            (true, "texzi.collect.close"),
        ] {
            let size = Size::new(px(335.), px(320.));
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_task_runtime(runtime.handle().clone());
            core.set_environment(Environment {
                os: Os::Windows,
                window: size,
                dark,
                reduce_motion: true,
                ..Default::default()
            });
            let mut tokens = nsh_base::tokens_of(None).unwrap();
            let paper = Color(if dark { 0x101010ff } else { 0xfafafaff });
            tokens.set_color("paper", paper.into());
            tokens.set_color("iris", Color(0x4567abff).into());
            tokens.set_color("selected-bg", Color(0x123456ff).into());
            core.set_tokens(tokens);
            core.mount_root(&Root::of::<CollectPreview>());
            let mut names = HashMap::new();
            let mut colors = HashMap::new();
            let mut extents = HashMap::new();
            let mut selected = HashMap::new();
            let mut buttons = HashMap::new();
            // A clipped scroll child is only materialized when the viewport approaches it.
            for pass in 0..2 {
                if pass == 1 {
                    let scroll = names["texzi.collect.scroll"];
                    let port = core.measure(scroll).unwrap();
                    let bottom: &Size<Points> = &extents[&scroll];
                    let max = bottom.height.0 - port.frame.size.height.0;
                    eprintln!("collect extent={bottom:?} port={port:?}");
                    core.set_scroll_offset(scroll, point(px(0.), px(max)), u32::MAX);
                }
                settle_layout(&mut core, |item| match item {
                    MountItem::ViewProps { id, props } => {
                        if let Some(name) = props.test_id {
                            names.insert(name.to_string(), id);
                        }
                        if props.accessibility.role == nsh_core::AccessibilityRole::Button {
                            selected.insert(id, props.accessibility.state.selected);
                            buttons.insert(id, props.accessibility.label);
                        }
                    }
                    MountItem::AccessibilityLabel { id, label } if buttons.contains_key(&id) => {
                        buttons.insert(id, label);
                    }
                    MountItem::Delete { id } => {
                        buttons.remove(&id);
                    }
                    MountItem::ViewStyle { id, style } => {
                        colors.insert(id, style.background_color);
                    }
                    MountItem::ScrollContent { id, size } => {
                        extents.insert(id, size);
                    }
                    MountItem::Command {
                        command: Command::SetClipboard(_),
                        ..
                    } => panic!("preview copied implicitly"),
                    _ => {}
                });
            }
            // ButtonElement exposes its mounted press target via its accessibility label.
            let matching = |label: &str| {
                buttons
                    .iter()
                    .filter_map(|(&id, name)| {
                        (name.as_deref() == Some(label) && core.measure(id).is_some()).then_some(id)
                    })
                    .collect::<Vec<_>>()
            };
            for (key, label) in [
                ("new", tr("collect.new").to_owned()),
                ("append", tr("collect.append").to_owned()),
                ("links", format!("✓ {}", tr("collect.links"))),
                ("quote", tr("collect.quote").to_owned()),
            ] {
                let ids = matching(&label);
                assert_eq!(ids.len(), 1, "{key} {buttons:?}");
                names.insert(format!("texzi.collect.{key}"), ids[0]);
            }
            let mut cancels = matching(tr("collect.cancel"));
            assert_eq!(cancels.len(), 2);
            cancels.sort_by(|a, b| {
                core.measure(*a)
                    .unwrap()
                    .page
                    .y
                    .0
                    .total_cmp(&core.measure(*b).unwrap().page.y.0)
            });
            names.insert("texzi.collect.close".into(), cancels[0]);
            names.insert("texzi.collect.cancel".into(), cancels[1]);
            assert_eq!(colors[&names["texzi.collect.paper"]], paper);
            assert_ne!(colors[&names["texzi.collect.scrim"]].0 & 255, 0);
            assert_eq!(colors[&names["texzi.collect.new"]], Color(0x4567abff));
            assert!(selected[&names["texzi.collect.links"]]);
            assert!(!selected[&names["texzi.collect.quote"]]);
            let scroll = names["texzi.collect.scroll"];
            let port = core.measure(scroll).unwrap();
            let close = core.measure(names["texzi.collect.close"]).unwrap();
            assert!(close.page.y.0 + close.frame.size.height.0 <= port.page.y.0);
            let max = extents[&scroll].height.0 - port.frame.size.height.0;
            assert!(max > 0.);
            for key in [
                "texzi.collect.preview",
                "texzi.collect.new",
                "texzi.collect.append",
                "texzi.collect.cancel",
            ] {
                core.set_scroll_offset(scroll, point(px(0.), px(0.)), u32::MAX);
                let id = names[key];
                let top = core.measure(id).unwrap().page.y.0 - port.page.y.0;
                core.set_scroll_offset(scroll, point(px(0.), px(top.clamp(0., max))), u32::MAX);
                let item = core.measure(id).unwrap();
                assert!(item.frame.size.width.0 > 0. && item.frame.size.height.0 > 0.);
                assert!(
                    item.page.x.0 >= port.page.x.0
                        && item.page.x.0 + item.frame.size.width.0
                            <= port.page.x.0 + port.frame.size.width.0,
                    "{key} {item:?}"
                );
                assert!(
                    item.page.y.0 >= port.page.y.0 - 1.
                        && item.page.y.0 + item.frame.size.height.0
                            <= port.page.y.0 + port.frame.size.height.0 + 1.,
                    "{key} {item:?}"
                );
            }
            let shell = OWNER.take().unwrap();
            let owner = shell.clone();
            let stamp = inspect(&mut core, move || owner.blitz.collection_stamp());
            assert!(core.component_event(names[cancel_id], EventKind::Press, &EventPayload::None));
            settle_layout(&mut core, |item| {
                assert!(!matches!(
                    item,
                    MountItem::Command {
                        command: Command::SetClipboard(_),
                        ..
                    }
                ))
            });
            inspect(&mut core, move || {
                assert!(shell.panel.get().is_empty());
                assert_eq!(shell.blitz.collection_stamp(), stamp);
                assert_eq!(
                    shell.current().unwrap().source.text().unwrap(),
                    "正文保持不变"
                );
            });
        }
    }

    #[test]
    fn links_preserve_url_components_and_never_emit_other_volumes() {
        let folder = Path::new(r"\\?\D:\库\notes");
        let source = Path::new(r"D:\库\研究\甲 (一)#%20&copy;.md");
        let href = relative_href(folder, source).unwrap();
        assert_eq!(href, "../研究/甲%20%28一%29%23%2520%26copy;.md");
        let file = url::Url::from_file_path(r"D:\库\notes\summary.md").unwrap();
        assert_eq!(file.join(&href).unwrap().to_file_path().unwrap(), source);
        assert_eq!(
            relative_href(
                Path::new(r"\\?\UNC\host\share\notes"),
                Path::new(r"\\host\share\文.md")
            )
            .as_deref(),
            Some("../文.md")
        );
        for (base, path) in [
            (r"D:\notes", r"C:\a.md"),
            (r"D:\notes", r"\\.\D:\a.md"),
            (r"\\host\share\notes", r"\\host\other\a.md"),
            (r"\\host\share\notes", r"\\other\share\a.md"),
            (r"D:\notes", r"D:\a\..\secret.md"),
            (r"D:\notes", "relative.md"),
        ] {
            assert_eq!(relative_href(Path::new(base), Path::new(path)), None);
        }
    }

    #[test]
    fn links_insert_relative_to_the_captured_document_and_undo() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(960.), px(640.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            reduce_motion: true,
            ..Default::default()
        });
        core.mount_root(&Root::new::<FirstCollect>(|| ()).tokens(crate::origami::initial_tokens()));
        settle_layout(&mut core, |_| {});
        let shell = OWNER.take().unwrap();
        let root = std::env::temp_dir().join(format!(
            "collect-links-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::create_dir(root.join("research")).unwrap();
        let source = root.join("research/a.md");
        let dest = root.join("notes/summary.md");
        std::fs::write(&source, "素材").unwrap();
        std::fs::write(&dest, "原稿").unwrap();
        let base = root.clone();
        let (shell, doc, source, dest, mut data, target) = inspect(&mut core, move || {
            let doc = shell.add_with_mode(
                NativeView::open_file(&dest).unwrap(),
                Some(dest.clone()),
                Some(false),
            );
            let target = Target::capture(&shell).unwrap();
            let mut data = Preview::default();
            data.items.push(Item {
                label: "research/a.md".into(),
                path: Some(source.clone()),
                version: Version::Buffer(7, 1),
                dirty: false,
                range: 0..6,
                text: "素材".into(),
            });
            data.root = Some(base);
            begin(&shell);
            shell.collect.data.set(Some(Rc::new(data.clone())));
            (shell, doc, source, dest, data, target)
        });
        for confirm in [false, true] {
            let mut ids = Vec::new();
            settle_layout(&mut core, |item| {
                if let MountItem::ViewProps { id, props } = item
                    && props.accessibility.role == nsh_core::AccessibilityRole::Button
                    && props
                        .accessibility
                        .label
                        .as_deref()
                        .is_some_and(|label| label.starts_with(tr("collect.insert")))
                {
                    ids.push(id);
                }
            });
            assert_eq!(ids.len(), 1, "confirm={confirm}");
            inspect(&mut core, {
                let shell = shell.clone();
                move || {
                    let data = shell.collect.data.get().unwrap();
                    assert_eq!(shell.current().unwrap().source.text().unwrap(), "原稿");
                    assert_eq!(
                        compose(&data, Format::Links, false).0,
                        if confirm {
                            "- [research/a.md](../research/a.md)"
                        } else {
                            "- [research/a.md](./research/a.md)"
                        }
                    );
                }
            });
            assert!(core.component_event(ids[0], EventKind::Press, &EventPayload::None));
        }
        let base = root.clone();
        inspect(&mut core, move || {
            let payload = "- [research/a.md](../research/a.md)";
            let text = doc.source.text().unwrap();
            assert_eq!(text, "- [research/a.md](../research/a.md)原稿");
            let href = text.split_once("](").unwrap().1.split_once(')').unwrap().0;
            assert_eq!(
                dest.parent().unwrap().join(href).canonicalize().unwrap(),
                source
            );
            assert!(!text.contains(&base.to_string_lossy().to_string()));
            assert!(target.insert(&shell, payload).is_err());
            doc.gate.shell_history(true).unwrap();
            assert_eq!(doc.source.text().unwrap(), "原稿");

            data.root = Some(base.join("research"));
            data.destination = None;
            assert_eq!(
                compose(&data, Format::Links, false).0,
                "- [research/a.md](./a.md)"
            );
            let other = data.directed(Some(Destination::Save(PathBuf::from(r"Z:\出稿.md"))));
            assert_eq!(
                compose(&other, Format::Links, false),
                ("- [research/a.md]".into(), true)
            );
            data.items.push(Item {
                label: "同名.md".into(),
                path: Some(dest.clone()),
                ..data.items[0].clone()
            });
            begin(&shell);
            shell.collect.mode.set(Format::Links);
            let export = base.join("final.md");
            let preview = Rc::new(data.directed(Some(Destination::Save(export.clone()))));
            let (content, missing) = compose(&preview, Format::Links, false);
            assert!(!missing);
            assert_eq!(
                content,
                "- [research/a.md](./research/a.md)\n- [同名.md](./notes/summary.md)"
            );
            shell.collect.data.set(Some(preview.clone()));
            std::fs::write(&export, "先到").unwrap();
            assert!(
                runtime
                    .block_on(panel::save(&shell, &preview, &content))
                    .is_err()
            );
            assert_eq!(std::fs::read_to_string(&export).unwrap(), "先到");
            std::fs::remove_file(&export).unwrap();
            assert!(
                runtime
                    .block_on(panel::save(&shell, &preview, &"x".repeat(scan::BYTES + 1)))
                    .is_err()
            );
            assert!(!export.exists());
            runtime
                .block_on(panel::save(&shell, &preview, &content))
                .unwrap();
            assert_eq!(std::fs::read(&export).unwrap(), content.as_bytes());
            assert!(
                shell
                    .collect
                    .last
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .0
                    .destination
                    .is_none()
            );
            assert_eq!(doc.source.text().unwrap(), "原稿");
        });
        drop(core);
        std::fs::remove_file(root.join("final.md")).unwrap();
        for (dir, file) in [("notes", "summary.md"), ("research", "a.md")] {
            let folder = root.join(dir);
            assert_eq!(
                std::fs::read_to_string(folder.join(file)).unwrap(),
                if dir == "notes" { "原稿" } else { "素材" }
            );
            std::fs::remove_file(folder.join(file)).unwrap();
            std::fs::remove_dir(folder).unwrap();
        }
        std::fs::remove_dir(root).unwrap();
    }

    #[component]
    fn FirstCollect() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_with_mode(NativeView::fixture("正文保持不变"), None, Some(false));
        OWNER.with(|store| store.replace(Some(shell.clone())));
        crate::app_shell::render_shell(shell)
    }

    #[test]
    fn first_new_from_the_mounted_preview_opens_once_and_dismisses() {
        use nsh_core::desktop::DesktopCommand;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(960.), px(640.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            reduce_motion: true,
            ..Default::default()
        });
        core.mount_root(&Root::new::<FirstCollect>(|| ()).tokens(crate::origami::initial_tokens()));
        let mut buttons = HashMap::new();
        let mut opens = 0;
        let settle = |core: &mut Core<ApproxTextEngine>,
                      buttons: &mut HashMap<_, String>,
                      opens: &mut usize| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.role == nsh_core::AccessibilityRole::Button =>
                {
                    buttons.insert(
                        id,
                        props
                            .accessibility
                            .label
                            .as_deref()
                            .unwrap_or_default()
                            .to_owned(),
                    );
                }
                MountItem::AccessibilityLabel { id, label } if buttons.contains_key(&id) => {
                    buttons.insert(id, label.as_deref().unwrap_or_default().to_owned());
                }
                MountItem::Delete { id } => {
                    buttons.remove(&id);
                }
                MountItem::Command {
                    command: Command::SetClipboard(_),
                    ..
                } => panic!("implicit clipboard"),
                MountItem::Command {
                    command: Command::Desktop(cmd),
                    ..
                } if matches!(&*cmd,DesktopCommand::OpenWindow(open) if open.options.id=="texzi-blitz") =>
                {
                    *opens += 1;
                }
                _ => {}
            });
        };
        settle(&mut core, &mut buttons, &mut opens);
        let shell = OWNER.take().unwrap();
        let expected = "- [东 甲/同名.md](./东%20甲/同名.md)\n- [新稿.md](./新稿.md) (未保存缓冲稿)\n- [西 乙/同名.md](./西%20乙/同名.md)";
        inspect(&mut core, {
            let shell = shell.clone();
            move || {
                assert!(!shell.blitz.collection_stamp().unwrap().1);
                begin(&shell);
                let mut preview = Preview {
                    root: Some(PathBuf::from(r"D:\work")),
                    ..Preview::default()
                };
                for (i, name) in ["东 甲/同名.md", "新稿.md", "西 乙/同名.md"]
                    .iter()
                    .enumerate()
                {
                    preview.items.push(Item {
                        label: name.to_string(),
                        path: Some(preview.root.as_ref().unwrap().join(name)),
                        version: Version::Buffer(i as u64, 1),
                        dirty: i == 1,
                        range: 0..6,
                        text: "星轨".into(),
                    });
                }
                assert_eq!(compose(&preview, Format::Links, false).0, expected);
                shell.collect.data.set(Some(Rc::new(preview)));
            }
        });
        for (key, count) in [("collect.new", 1), ("collect.append", 2)] {
            settle(&mut core, &mut buttons, &mut opens);
            assert_eq!(
                buttons.values().any(|s| s == tr("collect.append")),
                count == 2
            );
            let mut choices = buttons.iter().filter(|(_, s)| s.as_str() == tr(key));
            let id = *choices.next().expect("mounted action").0;
            assert!(choices.next().is_none());
            assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut buttons, &mut opens);
            assert!(
                !buttons
                    .values()
                    .any(|s| s == tr("collect.new") || s == tr("collect.append"))
            );
            inspect(&mut core, {
                let shell = shell.clone();
                move || {
                    eprintln!(
                        "action={key} opens={opens} panel={} feedback={} stamp={:?}",
                        shell.panel.get(),
                        shell.collect.feedback.get(),
                        shell.blitz.collection_stamp()
                    );
                    assert!(shell.panel.get().is_empty());
                    assert!(shell.collect.data.get().is_none());
                    assert_eq!(opens, 1);
                    assert_eq!(
                        shell.blitz.test_collected_draft(),
                        vec![expected; count].join("\n\n")
                    );
                    assert_eq!(
                        shell.current().unwrap().source.text().unwrap(),
                        "正文保持不变"
                    );
                    if count == 1 {
                        reopen(&shell);
                    }
                }
            });
        }
    }
}
