use super::super::reading_column_tests::{inspect, settle_layout};
use super::*;
use nsh_core::{
    Core, EventKind, EventPayload, MountItem, NodeId,
    element::{Environment, Root},
    platform::Os,
};
use nsh_platform_windows::DWriteTextEngine;
use std::{
    fs,
    time::{Instant, SystemTime},
};

fn sample_dir() -> PathBuf {
    let n = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("texzi-viewer-{}-{n}", std::process::id()));
    fs::create_dir(&root).unwrap();
    root
}

#[test]
fn decode_real_files_enforces_identity_pixels_and_offline_isolation() {
    use ::image::{DynamicImage, ImageBuffer, Rgba};
    let root = sample_dir();
    let data = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(13, 7, Rgba([25, 150, 95, 127])));
    let path = root.join("透明图片.png");
    data.save(&path).unwrap();
    let (pic, version) = decode::load(&path).unwrap();
    assert_eq!(pic.natural, [13., 7.]);
    assert!(version.current(&path));
    fs::rename(&path, root.join("before.png")).unwrap();
    data.save(&path).unwrap();
    assert!(
        !version.current(&path),
        "replacement with identical bytes is still a different file"
    );
    let jpg = root.join("新 (图).jpg");
    data.to_rgb8().save(&jpg).unwrap();
    assert_eq!(decode::load(&jpg).unwrap().0.natural, [13., 7.]);
    let tall = root.join("tall.png");
    DynamicImage::new_rgb8(32, 20000).save(&tall).unwrap();
    assert_eq!(decode::load(&tall).unwrap().0.natural, [32., 20000.]);
    fs::write(&path, b"damaged").unwrap();
    assert!(matches!(decode::load(&path), Err("viewer.bad")));
    fs::File::create(&path).unwrap().set_len(25 << 20).unwrap();
    assert!(matches!(decode::load(&path), Err("viewer.limit")));
    let svg = root.join("sample.svg");
    fs::write(&svg,r#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="50"><text x="2" y="26" fill="red">离线</text></svg>"#).unwrap();
    assert_eq!(decode::load(&svg).unwrap().0.natural, [800., 50.]);
    for tag in [
        r#"<image href="https://example.invalid/foo.png"/>"#,
        "<script/>",
    ] {
        fs::write(&svg, format!("<svg>{tag}</svg>")).unwrap();
        assert!(matches!(decode::load(&svg), Err("viewer.svg")));
    }
    fs::remove_dir_all(root).unwrap();
}

thread_local! {
    static NOTE: RefCell<(PathBuf,bool)> = RefCell::default();
    static SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}
#[component]
fn ViewerFixture() -> impl IntoElement {
    let s = Shell::new();
    let (path, rich) = NOTE.with_borrow(Clone::clone);
    // Match Shell::open for the note as well as the pictures. Windows TEMP
    // can use a short name or different casing for the same directory.
    let path = path.canonicalize().unwrap();
    let source = NativeView::open_file(&path).unwrap();
    s.add_with_mode(source, Some(path), Some(rich));
    SHELL.with(|slot| slot.replace(Some(s.clone())));
    render_shell(s)
}
type TestCore = Core<DWriteTextEngine>;
fn mounted(
    path: PathBuf,
    rich: bool,
    dark: bool,
    run: impl FnOnce(&mut TestCore, Rc<Shell>, Vec<MountItem>),
) {
    NOTE.with_borrow_mut(|slot| *slot = (path, rich));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let many = NOTE.with_borrow(|(path, _)| path.ends_with("dozen.md"));
    // Keep all twelve diagrams in the visible viewport. Offscreen regions
    // need not emit a mount even when their CodeCard is live.
    let size = Size::new(px(960.), px(if many { 9000. } else { 720. }));
    let mut core = Core::new(DWriteTextEngine::default(), size);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        dark,
        reduce_motion: true,
        ..Default::default()
    });
    core.mount_root(&Root::of::<ViewerFixture>());
    let mut initial = Vec::new();
    settle_layout(&mut core, |item| initial.push(item));
    run(&mut core, SHELL.with(|slot| slot.take().unwrap()), initial);
}

fn until_picture(core: &mut TestCore) -> (NodeId, NodeId) {
    picture_and_items(core).0
}

fn picture_and_items(core: &mut TestCore) -> ((NodeId, NodeId), Vec<MountItem>) {
    let (mut stage, mut picture) = (None, None);
    let mut items = Vec::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        settle_layout(core, |m| {
            match &m {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref() == Some("texzi.viewer.stage") =>
                {
                    stage = Some(*id)
                }
                MountItem::Image {
                    id,
                    source: Some(src),
                    ..
                } if src.data.as_ref().is_some_and(|d| d.rgba().is_some()) => picture = Some(*id),
                _ => {}
            }
            items.push(m);
        });
        if let (Some(stage), Some(pic)) = (stage, picture) {
            return ((stage, pic), items);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("no preview {stage:?}/{picture:?}")
}

/// The control of the picture that shows all of it.
fn fit_control(core: &mut TestCore, items: &[MountItem]) -> NodeId {
    let fit = inspect(core, || tr("viewer.fit"));
    let controls = items.iter().filter_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(fit)
                && props.accessibility.role == nsh_core::AccessibilityRole::Button =>
        {
            Some(*id)
        }
        _ => None,
    });
    controls.last().expect("a control that fits the picture")
}

/// `fit` is for a picture in the text, where a second press opens its source.
fn zoom_and_restore(core: &mut TestCore, stage: NodeId, pic: NodeId, fit: Option<NodeId>) {
    let view = core.measure(stage).unwrap();
    let original = core.measure(pic).unwrap().frame;
    assert!(original.size.width.0 > 1. && original.size.height.0 > 1.);
    let position = point(view.frame.size.width * 0.4, view.frame.size.height * 0.5);
    let event = nsh_core::WheelEvent::new(
        position,
        view.page + position,
        nsh_core::WheelDelta::Lines(point(0., -3.)),
        Default::default(),
    );
    assert!(core.component_event(stage, EventKind::Wheel, &EventPayload::Wheel(event)));
    settle_layout(core, |_| {});
    let larger = core.measure(pic).unwrap().frame;
    assert!(larger.size.width > original.size.width);
    let before = (position.x.0 - original.origin.x.0) / original.size.width.0;
    let after = (position.x.0 - larger.origin.x.0) / larger.size.width.0;
    assert!((before - after).abs() < 0.01);
    let twice = EventPayload::Press(nsh_core::PressEvent {
        position,
        page_position: view.page + position,
        modifiers: Default::default(),
        clicks: 2,
    });
    let (target, press) = match fit {
        Some(fit) => (fit, EventPayload::None),
        None => (stage, twice),
    };
    assert!(core.component_event(target, EventKind::Press, &press));
    settle_layout(core, |_| {});
    assert_eq!(core.measure(pic).unwrap().frame, original);
}

#[test]
fn replacing_a_preview_never_edits_the_note_and_explicit_link_is_one_undo() {
    let root = sample_dir();
    let path = root.join("note.md");
    fs::write(&path, "左右").unwrap();
    let invalid = root.join("bad.png");
    fs::write(&invalid, "not a picture").unwrap();
    let valid = root.join("diagram (A).png");
    ::image::DynamicImage::new_rgba8(81, 50)
        .save(&valid)
        .unwrap();
    let stamp = decode::load(&valid).unwrap().1;
    let bytes = fs::read(&valid).unwrap();
    for rich in [false, true] {
        mounted(path.clone(), rich, false, |core, s, _| {
            settle_layout(core, |_| {});
            let a = s.clone();
            let (old, generation) = inspect(core, {
                let valid = valid.clone();
                let invalid = invalid.clone();
                move || {
                    let doc = a.current().unwrap();
                    let old = doc.source.snapshot().unwrap().revision;
                    a.open(&invalid);
                    let stale = a.viewer.generation.get_untracked();
                    a.open(&valid);
                    assert!(a.current().is_none());
                    assert!(link::insert(&a, stamp, stale).is_err());
                    (old, a.viewer.generation.get_untracked())
                }
            });
            let (stage, pic) = until_picture(core);
            zoom_and_restore(core, stage, pic, None);
            let a = s.clone();
            let copy = decode::load(&valid).unwrap().0;
            inspect(core, move || {
                expand(&a, copy);
            });
            let (full_stage, full_pic) = until_picture(core);
            assert_ne!(full_stage, stage);
            zoom_and_restore(core, full_stage, full_pic, None);
            let a = s.clone();
            inspect(core, move || {
                assert!(a.viewer.expanded());
                a.handle_escape();
                assert!(!a.viewer.expanded());
                assert!(a.viewer.active.get());
            });
            settle_layout(core, |_| {});
            let a = s.clone();
            inspect(core, move || {
                let doc = a.selected_document().unwrap();
                assert_eq!(doc.source.snapshot().unwrap().revision, old);
                assert_eq!(doc.source.text().unwrap(), "左右");
                link::insert(&a, stamp, generation).unwrap();
                assert!(link::insert(&a, stamp, generation).is_err());
                assert_eq!(doc.source.text().unwrap(), "![](diagram%20%28A%29.png)左右");
                doc.gate.shell_history(true).unwrap();
                assert_eq!(doc.source.text().unwrap(), "左右");
            });
        });
        assert_eq!(fs::read(&valid).unwrap(), bytes);
        assert_eq!(fs::read(&path).unwrap(), "左右".as_bytes());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saved_as_note_links_its_sibling_image_without_exposing_directory_aliases() {
    let root = sample_dir();
    let original = root.join("original.md");
    fs::write(&original, "左右").unwrap();
    let folder = root.join("Save As");
    fs::create_dir(&folder).unwrap();
    let alias = root.join("SAVE AS");
    let canonical = folder.canonicalize().unwrap();
    // A case-sensitive volume may give the other spelling a different identity.
    let target = if alias.canonicalize().ok().as_ref() == Some(&canonical) {
        alias
    } else {
        folder.clone()
    }
    .join("saved.md");
    let image = folder.join("chart (A).png");
    ::image::DynamicImage::new_rgba8(10, 8)
        .save(&image)
        .unwrap();
    let stamp = decode::load(&image).unwrap().1;
    let bytes = fs::read(&image).unwrap();
    let picture = image.canonicalize().unwrap();
    assert_eq!(
        link::image_href(&original.canonicalize().unwrap(), &picture).as_deref(),
        Some("Save%20As/chart%20%28A%29.png")
    );
    let expected = "![](chart%20%28A%29.png)左右";
    mounted(original.clone(), false, false, |core, shell, _| {
        let selected = target.clone();
        let picture = image.clone();
        inspect(core, move || {
            let doc = shell.current().unwrap();
            let rt = tokio::runtime::Handle::current();
            let saved = rt
                .block_on(doc.source.save_file(selected.clone(), false, false))
                .unwrap();
            let path = saved.shared_destination.as_deref().unwrap_or(&selected);
            shell.bind_saved_path(&doc, path);
            shell.open(&picture);
            let generation = shell.viewer.generation.get_untracked();
            link::insert(&shell, stamp, generation).unwrap();
            assert_eq!(doc.source.text().unwrap(), expected);
            rt.block_on(doc.source.save_file(path.to_owned(), true, false))
                .unwrap();
            let reopened = NativeView::open_file(path).unwrap();
            assert_eq!(reopened.text().unwrap(), expected);
        });
    });
    assert_eq!(fs::read(&original).unwrap(), "左右".as_bytes());
    assert_eq!(fs::read(&target).unwrap(), expected.as_bytes());
    assert_eq!(fs::read(&image).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn embedded_diagram_drag_moves_the_zoomed_image_without_selecting_prose() {
    use nsh_core::{PointerType, ROOT_ID, TouchEvent, TouchPhase, TouchPoint};

    let root = sample_dir();
    let path = root.join("drag.md");
    let source =
        "前面的正文\n\n~~~mermaid\nflowchart LR\n A[开始] --> B[完成]\n~~~\n\n后面的正文\n";
    fs::write(&path, source).unwrap();
    mounted(path.clone(), true, false, |core, s, _| {
        let ((stage, pic), items) = picture_and_items(core);
        let fit = fit_control(core, &items);
        let view = core.measure(stage).unwrap();
        let original = core.measure(pic).unwrap().frame;
        let position = point(view.frame.size.width * 0.4, view.frame.size.height * 0.5);
        let wheel = nsh_core::WheelEvent::new(
            position,
            view.page + position,
            nsh_core::WheelDelta::Lines(point(0., -3.)),
            Default::default(),
        );
        assert!(core.component_event(stage, EventKind::Wheel, &EventPayload::Wheel(wheel)));
        settle_layout(core, |_| {});
        let zoomed = core.measure(pic).unwrap().frame;
        assert!(zoomed.size.width > original.size.width);
        let snapshot = |core: &mut TestCore| {
            let shell = s.clone();
            inspect(core, move || {
                let d = shell.current().unwrap();
                let rich = d.gate.selection_view().snapshot().unwrap();
                let raw = d.source.snapshot().unwrap();
                assert_eq!(d.source.text().unwrap(), source);
                (
                    raw.revision,
                    raw.selections.ranges,
                    rich.revision,
                    rich.selections.ranges,
                )
            })
        };
        let before = snapshot(core);
        // Include the enclosing editor in negotiation, as the Windows hit path does.
        let mut path = Vec::new();
        core.key_path(stage, &mut path);
        assert_eq!(path.first(), Some(&stage));
        assert!(path.len() > 1);
        for (phase, timestamp, distance) in [
            (TouchPhase::Start, 0., 0.),
            (TouchPhase::Move, 16., 2.),
            (TouchPhase::Move, 32., 18.),
            (TouchPhase::Move, 48., 40.),
            (TouchPhase::End, 64., 40.),
        ] {
            let location = position - point(px(distance), px(distance));
            core.component_event(
                ROOT_ID,
                EventKind::Touch,
                &EventPayload::Touch(Box::new(TouchEvent {
                    phase,
                    timestamp,
                    points: vec![TouchPoint {
                        id: 1,
                        target: stage,
                        path: path.clone(),
                        page: view.page + location,
                        location,
                        changed: true,
                        pointer_type: PointerType::Mouse,
                        pressure: 0.5,
                        tilt_x: 0.,
                        tilt_y: 0.,
                    }],
                    modifiers: Default::default(),
                    activated: None,
                })),
            );
            settle_layout(core, |_| {});
            let actual = core.measure(pic).unwrap().frame;
            let delta = if distance <= 3. { px(0.) } else { px(distance) };
            assert_eq!(actual.size, zoomed.size);
            assert_eq!(
                actual.origin,
                zoomed.origin - point(delta, delta),
                "{phase:?}"
            );
            assert_eq!(snapshot(core), before);
        }
        // A second press opens the source (#330), so the control shows all of it.
        assert!(core.component_event(fit, EventKind::Press, &EventPayload::None));
        settle_layout(core, |_| {});
        assert_eq!(core.measure(pic).unwrap().frame, original);
        assert_eq!(snapshot(core), before);
    });
    assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn inline_chinese_diagrams_keep_the_exact_fence_and_return_to_source() {
    let root = sample_dir();
    let path = root.join("diagram.md");
    for (dark, body) in [
        (false, "flowchart LR\r\n A[一段很长的中文标签] --> B[完成]"),
        (true, "sequenceDiagram\r\n 用户->>服务: 中文消息"),
        (true, "mindmap\r\n  根节点\r\n    一个长标签"),
    ] {
        let fence = format!("~~~mermaid\r\n{body}\r\n~~~");
        let prefix = "前文\r\n\r\n";
        let source = format!("{prefix}{fence}\n\n后文\n");
        fs::write(&path, &source).unwrap();
        mounted(path.clone(), true, dark, |core, s, _| {
            let ((stage, pic), items) = picture_and_items(core);
            let fit = fit_control(core, &items);
            zoom_and_restore(core, stage, pic, Some(fit));
            let expected = source.clone();
            let fence = fence.replace("\r\n", "\n");
            let start = prefix.replace("\r\n", "\n").len();
            let range = start..start + fence.replace("\r\n", "\n").len();
            inspect(core, move || {
                let d = s.current().unwrap();
                let before = d.source.snapshot().unwrap().revision;
                assert!(
                    d.gate
                        .edit_mermaid_block(before + 1, range.clone())
                        .is_err()
                );
                assert!(d.gate.edit_mermaid_block(before, 0..6).is_err());
                // The source opens in its place, and only that block's.
                d.gate.edit_mermaid_block(before, range.clone()).unwrap();
                assert!(d.gate.rich_mode.get_untracked());
                let shown = d.gate.session().state();
                let block = shown.doc().child(1);
                assert_eq!(block.ty().name(), "codeBlock");
                assert_eq!(block.text_content(), fence);
                let snap = d.gate.selection_view().snapshot().unwrap();
                assert_eq!(snap.revision, before);
                let caret = range.start + "~~~mermaid\n".len();
                assert_eq!(snap.selections.ranges, vec![(caret, caret)]);
                // Without the display at the caret, the whole view changes.
                d.gate.set_live_source(false);
                d.gate.edit_mermaid_block(before, range.clone()).unwrap();
                assert!(!d.gate.rich_mode.get_untracked());
                let snap = d.source.snapshot().unwrap();
                assert_eq!(snap.revision, before);
                assert_eq!(snap.selections.ranges, vec![(range.start, range.end)]);
                assert_eq!(d.source.text().unwrap(), expected.replace("\r\n", "\n"));
                let bytes = d.source.inspect(|store, id| {
                    store
                        .snapshot(store.view(id).unwrap().doc)
                        .unwrap()
                        .body
                        .to_utf8()
                });
                assert_eq!(bytes, expected.as_bytes());
            });
        });
        assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
    }
    fs::remove_dir_all(root).unwrap();
}

/// C06, #330. The first press selects the diagram. Enter, a second press and
/// the button open its source, and its size has the wheel and the controls.
#[test]
fn a_press_selects_a_diagram_and_the_next_step_opens_its_source() {
    use nsh_core::{PayloadValue, ROOT_ID, keymap::Keystroke};

    let root = sample_dir();
    let path = root.join("object.md");
    let body = "flowchart LR\n A[开始] --> B[完成]";
    let fence = format!("~~~mermaid\n{body}\n~~~");
    let source = format!("前文\n\n{fence}\n\n后文");
    let start = source.find(&fence).unwrap();
    let (range, first) = (start..start + fence.len(), start + "~~~mermaid\n".len());
    fs::write(&path, &source).unwrap();
    mounted(path.clone(), true, false, |core, s, initial| {
        let (seen, mut items) = picture_and_items(core);
        // The card is made anew when the source opens or closes.
        let seen = Cell::new(seen);
        let settle = |core: &mut TestCore, items: &mut Vec<MountItem>| {
            settle_layout(core, |item| {
                let (stage, picture) = seen.get();
                match &item {
                    MountItem::ViewProps { id, props }
                        if props.test_id.as_deref() == Some("texzi.viewer.stage") =>
                    {
                        seen.set((*id, picture))
                    }
                    MountItem::Image {
                        id,
                        source: Some(src),
                        ..
                    } if src.data.as_ref().is_some_and(|d| d.rgba().is_some()) => {
                        seen.set((stage, *id))
                    }
                    _ => {}
                }
                items.push(item);
            });
        };
        let input = initial.iter().find_map(|item| match item {
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::Input,
            } => Some(*id),
            _ => None,
        });
        assert!(core.component_event(input.unwrap(), EventKind::Focus, &EventPayload::None));
        settle(core, &mut items);
        let keys = items.iter().rev().find_map(|item| match item {
            MountItem::Keymap(keys) => Some(keys.clone()),
            _ => None,
        });
        let keys = keys.expect("the keys of the focused editor");
        let shell = s.clone();
        let doc = inspect(core, move || shell.current().unwrap());
        // Whether an object is selected, where, and what its block shows.
        let look = |core: &mut TestCore| {
            let (doc, source) = (doc.clone(), source.clone());
            inspect(core, move || {
                let state = doc.gate.session().state();
                let rich = doc.gate.selection_view().snapshot().unwrap();
                assert_eq!(doc.source.text().unwrap(), source);
                assert_eq!(rich.revision, 0);
                assert_eq!(doc.gate.status.get_untracked(), "");
                (
                    state.selection().as_node().is_some(),
                    rich.selections.ranges[0],
                    state.doc().child(1).text_content(),
                )
            })
        };
        let items = RefCell::new(items);
        let press = |core: &mut TestCore, clicks: u32| {
            for clicks in 1..=clicks {
                let stage = seen.get().0;
                let position = point(px(40.), px(40.));
                let press = nsh_core::PressEvent {
                    position,
                    page_position: core.measure(stage).unwrap().page + position,
                    modifiers: Default::default(),
                    clicks,
                };
                assert!(core.component_event(stage, EventKind::Press, &EventPayload::Press(press)));
                settle(core, &mut items.borrow_mut());
            }
        };
        let key = |core: &mut TestCore, key: &str| {
            let stroke = Keystroke::parse_with(key, false).unwrap();
            let command = keys.find(stroke, true, false);
            let command = command.fired().unwrap_or_else(|| panic!("no key {key}"));
            let command = EventPayload::Value(PayloadValue::Number(command as f64));
            assert!(core.component_event(ROOT_ID, EventKind::KeyCommand, &command));
            settle(core, &mut items.borrow_mut());
        };
        let selected = (true, (range.start, range.end), body.to_owned());
        let open = (false, (first, first), fence.clone());
        let picture = core.measure(seen.get().1).unwrap().frame.size;

        press(core, 1);
        assert_eq!(look(core), selected);
        key(core, "enter");
        assert_eq!(look(core), open);
        // The picture below the open source is only a preview.
        press(core, 2);
        assert_eq!(look(core), open);
        key(core, "escape");
        assert_eq!(look(core).2, body);
        press(core, 2);
        assert_eq!(look(core), open);
        key(core, "escape");

        // The size of the picture is not touched by any of this.
        assert_eq!(core.measure(seen.get().1).unwrap().frame.size, picture);
        let at = point(px(40.), px(40.));
        let wheel = nsh_core::WheelEvent::new(
            at,
            core.measure(seen.get().0).unwrap().page + at,
            nsh_core::WheelDelta::Lines(point(0., -3.)),
            Default::default(),
        );
        assert!(core.component_event(seen.get().0, EventKind::Wheel, &EventPayload::Wheel(wheel)));
        settle_layout(core, |_| {});
        let larger = core.measure(seen.get().1).unwrap().frame.size;
        assert!(larger.width > picture.width);
        press(core, 1);
        assert_eq!(look(core), selected);
        assert_eq!(core.measure(seen.get().1).unwrap().frame.size, larger);
        let fit = fit_control(core, &items.borrow());
        assert!(core.component_event(fit, EventKind::Press, &EventPayload::None));
        settle_layout(core, |_| {});
        assert_eq!(core.measure(seen.get().1).unwrap().frame.size, picture);
        assert_eq!(look(core), selected);

        // A press that is older than the text, or meant for another block, and
        // one while an input method composes do nothing.
        let (d, r) = (doc.clone(), range.clone());
        inspect(core, move || {
            for (revision, range) in [(1, r.clone()), (0, 0..6), (0, r.start..r.end - 1)] {
                assert!(d.gate.select_diagram(revision, range.clone()).is_err());
                assert!(d.gate.edit_mermaid_block(revision, range).is_err());
            }
        });
        key(core, "left");
        assert!(!look(core).0);
        let input = input.unwrap();
        let compose = |core: &mut TestCore, on: bool| {
            let state = vec![
                ("composing", PayloadValue::Bool(on)),
                ("text", PayloadValue::Str("zhong".into())),
            ];
            let state = EventPayload::Map(state);
            assert!(core.component_event(input, EventKind::CompositionChange, &state));
            settle_layout(core, |_| {});
        };
        let before = look(core);
        compose(core, true);
        press(core, 2);
        let d = doc.clone();
        inspect(core, move || {
            assert!(d.gate.status.get_untracked().contains("组合"));
            d.gate.status.set(String::new());
        });
        assert_eq!(look(core), before);
        compose(core, false);
        press(core, 1);
        assert_eq!(look(core), selected);
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    fs::remove_dir_all(root).unwrap();
}

/// C11. A diagram that comes to the place of a deleted one has no picture yet.
#[test]
fn a_new_diagram_never_shows_the_picture_of_the_one_before_it() {
    let root = sample_dir();
    let path = root.join("other.md");
    let good = "~~~mermaid\nflowchart LR\n A --> B\n~~~";
    let wrong = "~~~mermaid\nflowchart LR\n C -->[\n~~~";
    fs::write(&path, format!("前文\n\n{good}\n\n后文")).unwrap();
    mounted(path.clone(), true, false, |core, s, _| {
        until_picture(core);
        let doc = inspect(core, move || s.current().unwrap());
        let write = |core: &mut TestCore, from: &'static str, to: &'static str| {
            let doc = doc.clone();
            inspect(core, move || {
                let source = doc.source.sibling_source().unwrap();
                let now = source.snapshot().unwrap();
                let at = now.rope.to_string().find(from).unwrap();
                let after = nsh_base::editor::ExternalSelections {
                    primary: 0,
                    ranges: vec![(0, 0)],
                };
                let edits = vec![(at..at + from.len(), to.into())];
                let kind = texzi_document::InputKind::Structural;
                source
                    .edit_scoped(now.revision, now.view_epoch, edits, after, kind)
                    .unwrap();
                source.notify();
            });
        };
        let invalid = inspect(core, || tr("viewer.invalid"));
        // What the card has when it says what is wrong with the text.
        let watch = |core: &mut TestCore| {
            let (mut kept, mut said) = (false, false);
            let start = Instant::now();
            while !said && start.elapsed() < Duration::from_secs(5) {
                settle_layout(core, |item| match item {
                    MountItem::ViewProps { props, .. }
                        if props.test_id.as_deref() == Some("texzi.mermaid.kept") =>
                    {
                        kept = true;
                    }
                    MountItem::Text { text, .. } if text.text.contains(invalid) => said = true,
                    _ => {}
                });
                std::thread::sleep(Duration::from_millis(15));
            }
            assert!(said);
            kept
        };
        // A mistake in the diagram itself keeps the picture.
        write(core, "A --> B", "A -->[");
        assert!(watch(core));
        write(core, "A -->[", "A --> B");
        until_picture(core);
        // Deleted, and another one begins at the same byte.
        write(core, "~~~mermaid\nflowchart LR\n A --> B\n~~~\n\n", "");
        settle_layout(core, |_| {});
        write(
            core,
            "后文",
            "~~~mermaid\nflowchart LR\n C -->[\n~~~\n\n后文",
        );
        assert!(!watch(core));
        let d = doc.clone();
        let expected = format!("前文\n\n{wrong}\n\n后文");
        inspect(core, move || assert_eq!(d.source.text().unwrap(), expected));
    });
    fs::remove_dir_all(root).unwrap();
}

/// C11. In one step there is no moment without a diagram, and the two begin and
/// end alike. The other view wrote over all of it, or over all between its
/// fences, as it was pasted or cut down to what differs.
#[test]
fn a_diagram_written_over_in_one_step_never_shows_the_picture_before() {
    use nsh_base::editor::ExternalSelections;
    const GOOD: &str = "~~~mermaid\nflowchart LR\n A --> B\n~~~";
    const WRONG: &str = "~~~mermaid\nflowchart LR\n C -->[\n~~~";
    /// What is written, what was selected there, whether it is the same diagram.
    type Step = (&'static [(&'static str, &'static str)], &'static str, bool);
    const LAST: (&str, &str) = ("A --> B", "C -->[");
    const STEPS: [Step; 8] = [
        (&[(GOOD, WRONG)], "", false),
        (&[LAST], GOOD, false),
        (
            &[("flowchart LR\n A --> B", "flowchart LR\n C -->[")],
            "",
            false,
        ),
        (&[LAST], "flowchart LR\n A --> B", false),
        (&[LAST], "A --> B", true),
        // Side by side, with a line break between them, and with a word left.
        (
            &[
                ("flowchart LR\n", "flowchart TD\n"),
                (" A --> B", " C -->["),
            ],
            "",
            false,
        ),
        (&[("flowchart LR", "flowchart TD"), LAST], "", false),
        (&[("LR", "TD"), LAST], "", true),
    ];
    // Written behind the code before that, without a look at it. A blank is
    // nothing of the diagram that could be left, and a line is.
    let [.., parts, _, _] = STEPS;
    let unseen = [(" ", parts), ("\n B --> D", (parts.0, parts.1, true))];
    let steps = STEPS.into_iter().map(|step| ("", step)).chain(unseen);
    let root = sample_dir();
    let path = root.join("over.md");
    for (first, (edits, selected, same)) in steps {
        fs::write(&path, format!("前文\n\n{GOOD}\n\n后文")).unwrap();
        mounted(path.clone(), true, false, |core, s, _| {
            until_picture(core);
            let doc = inspect(core, move || s.current().unwrap());
            let invalid = inspect(core, || tr("viewer.invalid"));
            // Whether the picture is there when the card says what is wrong.
            let watch = |core: &mut TestCore| {
                let (mut kept, mut said) = (false, false);
                let start = Instant::now();
                while !said && start.elapsed() < Duration::from_secs(5) {
                    settle_layout(core, |item| match item {
                        MountItem::ViewProps { props, .. }
                            if props.test_id.as_deref() == Some("texzi.mermaid.kept") =>
                        {
                            kept = true;
                        }
                        MountItem::Text { text, .. } if text.text.contains(invalid) => said = true,
                        _ => {}
                    });
                    std::thread::sleep(Duration::from_millis(15));
                }
                assert!(said, "{first:?} {edits:?} {selected:?}");
                kept
            };
            let d = doc.clone();
            inspect(core, move || {
                let source = d.source.sibling_source().unwrap();
                let kind = texzi_document::InputKind::Paste;
                let caret = |at: usize| ExternalSelections {
                    primary: 0,
                    ranges: vec![(at, at)],
                };
                let mut now = source.snapshot().unwrap();
                if !first.is_empty() {
                    let at = now.rope.to_string().find("B\n~~~").unwrap() + 1;
                    let (revision, epoch) = (now.revision, now.view_epoch);
                    let edit = vec![(at..at, first.to_owned())];
                    source
                        .edit_scoped(revision, epoch, edit, caret(at), kind)
                        .unwrap();
                    now = source.snapshot().unwrap();
                }
                let text = now.rope.to_string();
                let place = |part: &str| {
                    let at = text.find(part).unwrap();
                    at..at + part.len()
                };
                let all = place(selected);
                let now = source
                    .select(
                        now.revision,
                        now.view_epoch,
                        ExternalSelections {
                            primary: 0,
                            ranges: vec![(all.start, all.end)],
                        },
                    )
                    .unwrap();
                // Each one is as long as what it replaces, but for the last one.
                let (from, to) = edits.last().unwrap();
                let after = caret(place(from).start + to.len());
                let edits = edits.iter().map(|(from, to)| (place(from), to.to_string()));
                source
                    .edit_scoped(now.revision, now.view_epoch, edits.collect(), after, kind)
                    .unwrap();
                source.notify();
            });
            assert_eq!(watch(core), same, "{first:?} {edits:?} {selected:?}");
            // Taken back, and written again, by the view that did not write it.
            for undo in [true, false] {
                let d = doc.clone();
                inspect(core, move || d.gate.shell_history(undo).unwrap());
                if undo {
                    until_picture(core);
                }
            }
            assert_eq!(watch(core), same, "again {first:?} {edits:?} {selected:?}");
            let d = doc.clone();
            let good = GOOD.replace("B\n~~~", &format!("B{first}\n~~~"));
            let wrong = edits
                .iter()
                .fold(good, |text, (from, to)| text.replacen(from, to, 1));
            let expected = format!("前文\n\n{wrong}\n\n后文");
            inspect(core, move || assert_eq!(d.source.text().unwrap(), expected));
        });
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn all_nine_documented_fences_mount_offline_without_changing_source() {
    let root = sample_dir();
    let path = root.join("examples.md");
    let guide = include_str!("../../../../../docs/MERMAID.md").replace("\r\n", "\n");
    let mut seen = 0;
    for part in guide.split("```mermaid\n").skip(1) {
        let (body, _) = part.split_once("\n```").unwrap();
        let source = format!("```mermaid\n{body}\n```");
        fs::write(&path, &source).unwrap();
        mounted(path.clone(), true, seen % 2 == 1, |core, s, _| {
            until_picture(core);
            inspect(core, move || {
                assert_eq!(s.current().unwrap().source.text().unwrap(), source)
            });
        });
        seen += 1;
    }
    assert_eq!(seen, 9);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pending_diagram_is_retired_by_an_edit_and_unsupported_syntax_stays_editable() {
    use nsh_base::editor::ExternalSelections;
    let root = sample_dir();
    let path = root.join("late.md");
    let original = "~~~mermaid\nflowchart LR\n A --> B\n~~~";
    fs::write(&path, original).unwrap();
    mounted(path.clone(), true, false, |core, s, _| {
        settle_layout(core, |_| {});
        // Arm the real debounce, then replace from the other editor before
        // polling it again. It must not present the old graph.
        let doc = inspect(core, move || s.current().unwrap());
        let d = doc.clone();
        let replacement = "~~~mermaid\nerDiagram\n A ||--|| B : relates\n~~~";
        inspect(core, move || {
            let source = d.source.sibling_source().unwrap();
            let before = source.snapshot().unwrap();
            source
                .edit_scoped(
                    before.revision,
                    before.view_epoch,
                    vec![(0..original.len(), replacement.into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(0, 0)],
                    },
                    texzi_document::InputKind::Structural,
                )
                .unwrap();
            source.notify();
        });
        let start = Instant::now();
        let mut unsupported = false;
        let message = inspect(core, || {
            crate::i18n::format("viewer.unsupportedType", &[("kind", &"erDiagram")])
        });
        while !unsupported && start.elapsed() < Duration::from_secs(5) {
            settle_layout(core, |item| match item {
                MountItem::Text { text, .. } if text.text == message => unsupported = true,
                MountItem::Image {
                    source: Some(src), ..
                } if src.data.as_ref().is_some_and(|d| d.rgba().is_some()) => {
                    panic!("stale diagram")
                }
                _ => {}
            });
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(unsupported);
        inspect(core, move || {
            assert_eq!(doc.source.text().unwrap(), replacement);
            let revision = doc.source.snapshot().unwrap().revision;
            doc.gate
                .edit_mermaid_block(revision, 0..replacement.len())
                .unwrap();
        });
    });
    assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mermaid_setting_round_trips_independently_of_default_markdown_mode() {
    let root = sample_dir();
    let path = root.join("settings.json");
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let prefs = settings::Settings::update_fixture(path.clone());
    assert_eq!(prefs.effective(settings::MERMAID_PREVIEW, None).0, true);
    let mode = prefs.effective(settings::MARKDOWN_VIEW, None);
    assert!(prefs.apply(settings::MERMAID_PREVIEW, None, Some(false.into())));
    let other = settings::Settings::update_fixture(path);
    assert_eq!(other.effective(settings::MERMAID_PREVIEW, None).0, false);
    assert_eq!(other.effective(settings::MARKDOWN_VIEW, None), mode);
    assert!(!other.apply(settings::MERMAID_PREVIEW, None, Some("bad".into())));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn twelve_fences_drain_without_retrying_by_editing_the_note() {
    let root = sample_dir();
    let path = root.join("dozen.md");
    let body = (0..12)
        .map(|n| format!("~~~mermaid\nflowchart LR\n A[步骤{n}] --> B[完成]\n~~~"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let body = format!("正文\n\n{body}");
    fs::write(&path, &body).unwrap();
    mounted(path.clone(), true, false, |core, s, initial| {
        let start = Instant::now();
        let mut stages = std::collections::HashSet::new();
        let mut busy = 0;
        let mut images = Vec::new();
        let message = inspect(core, || tr("viewer.busy"));
        let mut cards = std::collections::HashSet::new();
        let mut collected = initial;
        while stages.len() < 12 && start.elapsed() < Duration::from_secs(12) {
            settle_layout(core, |item| collected.push(item));
            collected.drain(..).for_each(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref() == Some("texzi.viewer.stage") =>
                {
                    stages.insert(id);
                }
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref() == Some("texzi.mermaid") =>
                {
                    cards.insert(id);
                }
                MountItem::Image {
                    source: Some(src), ..
                } if src
                    .data
                    .as_ref()
                    .is_some_and(|d| d.rgba().is_some_and(|(w, h, _)| w.max(h) == 1280)) =>
                {
                    images.push(src.data.unwrap());
                }
                MountItem::Text { text, .. } if text.text == message => {
                    busy += 1;
                }
                MountItem::Text { text, .. }
                    if text.text.contains("图表")
                        || text.text.contains("预览")
                        || text.text.contains("SVG") =>
                {
                    eprintln!("label={}", text.text)
                }
                _ => {}
            });
            std::thread::sleep(Duration::from_millis(15));
        }
        eprintln!("cards={}", cards.len());
        eprintln!(
            "diagram_count={} busy={} elapsed={:?}",
            stages.len(),
            busy,
            start.elapsed()
        );
        assert_eq!(stages.len(), 12);
        assert_eq!(busy, 0);
        inspect(core, move || {
            let doc = s.current().unwrap();
            assert!(!doc.source.is_dirty().unwrap());
            let session = doc.gate.session();
            let mut tr = session.state().tr();
            tr.insert_text("新", Some(1), Some(1));
            session.dispatch(tr).unwrap();
            assert!(doc.source.text().unwrap().starts_with("新正文"));
        });
        let loading = inspect(core, || tr("viewer.loading"));
        eprintln!(
            "rgba_bytes={}",
            images
                .iter()
                .map(|i| i.rgba().unwrap().2.len())
                .sum::<usize>()
        );
        assert_eq!(images.len(), 12);
        let mut placeholders = 0;
        let mut reattached = 0;
        let mut rebound = std::collections::HashSet::new();
        settle_layout(core, |item| match item {
            MountItem::Text { text, .. } if text.text == loading => {
                placeholders += 1;
            }
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("texzi.viewer.stage") =>
            {
                rebound.insert(id);
            }
            MountItem::Image {
                source: Some(src), ..
            } => {
                if let Some((w, h, new)) = src.data.as_ref().and_then(|d| d.rgba())
                    && w.max(h) == 1280
                {
                    assert!(
                        images
                            .iter()
                            .any(|old| std::ptr::eq(old.rgba().unwrap().2, new)),
                        "redecoded an unchanged diagram"
                    );
                    reattached += 1;
                }
            }
            _ => {}
        });
        let live = stages
            .union(&rebound)
            .filter(|&&id| core.measure(id).is_some())
            .count();
        eprintln!("stages_after_edit={live} existing_rgba_rebound={reattached}");
        assert_eq!(
            placeholders, 0,
            "reintroduced a loading placeholder after a prose edit"
        );
        assert_eq!(live, 12);
    });
    assert_eq!(fs::read(&path).unwrap(), body.as_bytes());
    fs::remove_dir_all(root).unwrap();
}

#[component]
fn ContrastPreviewFixture() -> impl IntoElement {
    crate::origami::VisualPreferences::install_spotlight_fixture()(
        Some(false),
        false,
        Some([0x000000, 0xffffff, 0xffff00, 0x000000]),
    );
    crate::origami::install(Default::default);
    let shell = Shell::new();
    shell.viewer.active.set(true);
    shell.viewer.path.set(Some("visible.png".into()));
    view()
        .size_full()
        .child(tab(shell.clone(), false))
        .child(tab(shell, true))
        .child(button("retry-test", || {}))
}

#[test]
fn system_highlight_uses_its_paired_text_for_image_tabs_and_retry() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(720.), px(480.));
    let mut core = Core::new(DWriteTextEngine::default(), size);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::of::<ContrastPreviewFixture>());
    let mut found = std::collections::HashMap::new();
    settle_layout(&mut core, |item| {
        if let MountItem::Text { id, text, .. } = item
            && matches!(text.text.as_str(), "visible.png" | "retry-test")
        {
            found.insert(id, (text.text.clone(), text.spans[0].style.color));
        }
    });
    assert!(
        found
            .values()
            .filter(|(label, _)| label == "visible.png")
            .count()
            >= 2
    );
    assert!(found.values().any(|(label, _)| label == "retry-test"));
    for (label, ink) in found.values() {
        assert_eq!(*ink, nsh_core::Color(0x000000ff), "{label}");
    }
}

/// While the author writes, the last picture stays: alone during the drawing,
/// and with the reason as long as the text cannot be drawn.
#[test]
fn a_diagram_with_a_mistake_keeps_its_last_picture_and_says_why() {
    let root = sample_dir();
    let path = root.join("mistake.md");
    let good = "~~~mermaid\nflowchart LR\n A[开始] --> B[完成]\n~~~\n\n后文";
    fs::write(&path, good).unwrap();
    mounted(path.clone(), true, false, |core, s, initial| {
        until_picture(core);
        let input = initial
            .iter()
            .find_map(|item| match item {
                MountItem::Create {
                    id,
                    kind: nsh_core::ViewKind::Input,
                } => Some(*id),
                _ => None,
            })
            .unwrap();
        let doc = inspect(core, move || s.current().unwrap());
        let place = |core: &mut TestCore, at: usize| {
            let doc = doc.clone();
            inspect(core, move || {
                let revision = doc.source.snapshot().unwrap().revision;
                doc.gate
                    .command(|| doc.gate.go_to_source(revision, at, true))
                    .unwrap();
            });
        };
        let type_text = |core: &mut TestCore, text: &str| {
            let text = EventPayload::Text {
                text: text.to_owned(),
                count: 1,
            };
            assert!(core.component_event(input, EventKind::ChangeText, &text));
        };
        // What the card shows after a change of its text.
        let watch = |core: &mut TestCore, wanted: &str| {
            let (mut kept, mut texts, mut images) = (false, Vec::new(), 0);
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                settle_layout(core, |item| match item {
                    MountItem::ViewProps { props, .. }
                        if props.test_id.as_deref() == Some("texzi.mermaid.kept") =>
                    {
                        kept = true;
                    }
                    MountItem::Text { text, .. } => texts.push(text.text.to_string()),
                    MountItem::Image {
                        source: Some(src), ..
                    } if src.data.as_ref().is_some_and(|d| d.rgba().is_some()) => images += 1,
                    _ => {}
                });
                if texts.iter().any(|text| text.contains(wanted)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            assert!(texts.iter().any(|text| text.contains(wanted)), "{texts:?}");
            (kept, images, texts)
        };
        let (invalid, note, loading) = inspect(core, || {
            (
                tr("viewer.invalid"),
                tr("viewer.keptPicture"),
                tr("viewer.loading"),
            )
        });
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        place(core, good.find("\n~~~\n").unwrap());
        type_text(core, "[");
        let (kept, images, texts) = watch(core, invalid);
        assert!(kept && images > 0, "{texts:?}");
        assert!(texts.iter().any(|text| text.contains(note)), "{texts:?}");
        assert!(!texts.iter().any(|text| text == loading), "{texts:?}");
        let d = doc.clone();
        let bad = good.replace("完成]", "完成][");
        inspect(core, move || assert_eq!(d.source.text().unwrap(), bad));
    });
    fs::remove_dir_all(root).unwrap();
}
