use super::*;
use nsh_core::{
    MouseButton, MouseEvent, NodeId, Op, PayloadValue, PointerType, PressEvent, TouchEvent,
    TouchPhase, TouchPoint,
    element::{JsEvent, RustCall, RustOp, ToJs},
    geometry::{Point, Points},
    keymap::{Keymap, Keystroke, Modifiers},
};
use nsh_platform_windows::DWriteTextEngine;
use std::{collections::BTreeSet, sync::Arc};

const ORIGIN: &str = "同档双视图.md";
const TARGET: &str = "本地文件.md";
const SOURCE: &str = concat!(
    "\u{feff}---\r\nname: QA-M85\r\n---\n\n# 共同视图\r\n\n",
    "普通正文与 **粗体**、[别名](./本地文件.md)、[[本地文件|Wiki 别名]]。\n",
    "\r\n> [!note]+ 标题\r\n> 引用中持续保留作者字节。\n\n",
    "| 前 | 后 |\r\n| :-- | --: |\n| <em>x</em> | untouched |\r\n\n末尾哨兵无换行",
);
const DESTINATION: &str = "# Wiki 本地目标\n\n邻档保持原样。\n";
const DECOY: &str = "# 同名反例\n";

struct Input {
    root: PathBuf,
    second: bool,
}

struct Mounted {
    shell: Rc<Shell>,
    origin: Rc<Document>,
    left: Rc<Document>,
}

thread_local! {
    static INPUT: RefCell<Option<Input>> = const { RefCell::new(None) };
    static MOUNTED: RefCell<Option<Mounted>> = const { RefCell::new(None) };
}

#[component]
fn ReportWorkspace() -> impl IntoElement {
    let Input { root, second } = INPUT.with(|slot| slot.take().unwrap());
    let shell = Shell::new();
    assert!(
        shell
            .settings
            .apply(crate::settings::MARKDOWN_VIEW, None, Some("source".into()))
    );
    assert!(shell.settings.apply(
        crate::settings::WORKBENCH_LAYOUT,
        None,
        Some("modern".into())
    ));
    shell.root.set(Some(root.clone()));

    let decoy = root.join("别处").join(TARGET);
    let left = shell.add_with_mode(
        NativeView::open_file(&decoy).unwrap(),
        Some(decoy),
        Some(false),
    );
    let origin = root.join("富文").join(ORIGIN);
    let listed = shell.add_with_mode(
        NativeView::open_file(&origin).unwrap(),
        Some(origin),
        Some(false),
    );
    let origin = if second {
        shell.activate_primary(left.id);
        let view = shell.secondary_document_view(&listed).unwrap();
        shell.split.set(Some(view.clone()));
        shell.second_active.set(true);
        view
    } else {
        listed
    };
    origin.source.go_to_line_column(7, 38).unwrap();
    origin.gate.to_rich();
    MOUNTED.with(|slot| {
        slot.replace(Some(Mounted {
            shell: shell.clone(),
            origin,
            left,
        }))
    });
    crate::app_shell::render_shell(shell)
}

#[derive(Default)]
struct Events {
    keys: Option<Arc<Keymap>>,
    rich_contents: BTreeSet<NodeId>,
    focus: Option<NodeId>,
    target_input: Option<NodeId>,
    decoy_input: Option<NodeId>,
}

impl Events {
    fn settle(&mut self, core: &mut Core<DWriteTextEngine>) {
        for _ in 0..8 {
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Events { id, events }
                            if events.contains(EventKind::TextDrop)
                                && events.contains(EventKind::MouseUp) =>
                        {
                            self.rich_contents.insert(id);
                        }
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus = Some(id),
                        MountItem::ViewProps { id, props } => {
                            match props
                                .accessibility
                                .value
                                .as_ref()
                                .and_then(|value| value.text.as_deref())
                            {
                                Some(DESTINATION) => self.target_input = Some(id),
                                Some(DECOY) => self.decoy_input = Some(id),
                                _ => {}
                            }
                        }
                        MountItem::Delete { id } => {
                            self.rich_contents.remove(&id);
                            if self.focus == Some(id) {
                                self.focus = None;
                            }
                            if self.target_input == Some(id) {
                                self.target_input = None;
                            }
                            if self.decoy_input == Some(id) {
                                self.decoy_input = None;
                            }
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(id, kind, payload) => {
                        core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
        }
    }

    fn press(&self, core: &mut Core<DWriteTextEngine>, key: &str) {
        let key = Keystroke::parse_with(key, false).unwrap();
        let command = self
            .keys
            .as_ref()
            .unwrap()
            .find(key, true, false)
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(command as f64)),
        ));
    }
}

fn in_workbench<T: 'static>(
    core: &mut Core<DWriteTextEngine>,
    shell: &Rc<Shell>,
    action: impl FnOnce(&Rc<Shell>) -> T + 'static,
) -> T {
    let result = Rc::new(RefCell::new(None));
    let out = result.clone();
    let shell = shell.clone();
    core.apply(Op::Rust(RustOp {
        call: 100,
        run: RustCall::Op(Box::new(move |_| {
            *out.borrow_mut() = Some(shell.owner.run(|| action(&shell)));
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    result.take().expect("workbench callback returned")
}

fn glyph_press(
    session: &nsh_base::rich_editor::view::EditorSession,
    pos: usize,
    ctrl: bool,
) -> PressEvent {
    let caret = session
        .coords_at_pos(pos)
        .expect("coordinate in the rendered line");
    let next = session.coords_at_pos(pos + 1).expect("end of this glyph");
    let position = Point::<Points>::new(
        (caret.origin.x + next.origin.x) / 2.0,
        caret.origin.y + caret.size.height / 2.0,
    );
    let page_start = session
        .page_coords_at_pos(pos)
        .expect("placed rich text")
        .origin;
    let page_position = Point::new(
        position.x + (page_start.x - caret.origin.x),
        position.y + (page_start.y - caret.origin.y),
    );
    PressEvent {
        position,
        page_position,
        modifiers: Modifiers {
            ctrl,
            ..Default::default()
        },
        clicks: 1,
    }
}

fn alias_click(core: &mut Core<DWriteTextEngine>, content: NodeId, press: &PressEvent, down: bool) {
    let phase = if down {
        TouchPhase::Start
    } else {
        TouchPhase::End
    };
    let touch = EventPayload::Touch(Box::new(TouchEvent {
        phase,
        timestamp: if down { 0.0 } else { 1.0 },
        points: vec![TouchPoint {
            id: 1,
            target: content,
            path: if down { vec![content] } else { Vec::new() },
            page: press.page_position,
            location: press.position,
            changed: true,
            pointer_type: PointerType::Mouse,
            pressure: TouchPoint::default_pressure(phase, true),
            tilt_x: 0.0,
            tilt_y: 0.0,
        }],
        activated: None,
        modifiers: press.modifiers,
    }));
    // Windows emits the mouse release before ending its touch responder,
    // which releases the editor's drag, then completes the general press.
    if !down {
        assert!(core.component_event(
            content,
            EventKind::MouseUp,
            &EventPayload::Mouse(MouseEvent::released(
                press.position,
                press.page_position,
                press.modifiers,
                MouseButton::Left,
            )),
        ));
    }
    core.component_event(ROOT_ID, EventKind::Touch, &touch);
    let kind = if down {
        EventKind::PressDown
    } else {
        EventKind::PressUp
    };
    assert!(core.component_event(content, kind, &EventPayload::Press(press.clone())));
}

#[test]
fn reported_wiki_alias_opens_from_keyboard_and_completed_pointer_gesture_in_its_group() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!("texzi-report-wiki-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let cleanup = Cleanup(root.clone());
    for folder in ["富文", "别处"] {
        fs::create_dir(root.join(folder)).unwrap();
    }
    let root = root.canonicalize().unwrap();
    let origin_path = root.join("富文").join(ORIGIN);
    let target_path = root.join("富文").join(TARGET);
    let decoy_path = root.join("别处").join(TARGET);
    assert_eq!((SOURCE.len(), DESTINATION.len()), (275, 43));
    fs::write(&origin_path, SOURCE.as_bytes()).unwrap();
    fs::write(&target_path, DESTINATION.as_bytes()).unwrap();
    fs::write(&decoy_path, DECOY.as_bytes()).unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for second in [false, true] {
        INPUT.with(|slot| {
            slot.replace(Some(Input {
                root: root.clone(),
                second,
            }))
        });
        let size = Size::new(px(1280.0), px(800.0));
        let mut core = Core::new(DWriteTextEngine::default(), size);
        core.set_environment(Environment {
            window: size,
            os: Os::Windows,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(
            &Root::new::<ReportWorkspace>(|| ()).tokens(crate::origami::initial_tokens()),
        );
        let mut events = Events::default();
        events.settle(&mut core);
        let Mounted {
            shell,
            origin,
            left,
        } = MOUNTED.with(|slot| slot.take().expect("rendered workbench"));
        let source = origin.clone();
        let (session, tabs_before) = in_workbench(&mut core, &shell, move |shell| {
            let snapshot = source.source.snapshot().unwrap();
            let text = snapshot.rope.to_string();
            let alias = text.find("Wiki 别名").unwrap() + 1;
            assert_eq!(snapshot.selections.ranges, [(alias, alias)]);
            let alias = source
                .gate
                .with_visible_projection(snapshot.revision, |projection| {
                    projection.rich_position(alias).unwrap()
                })
                .unwrap();
            let session = source.gate.session();
            let state = session.state();
            assert_eq!(state.selection().head(), alias);
            source
                .gate
                .with_visible_projection(snapshot.revision, |projection| {
                    let (range, link) = projection
                        .wiki_at(state.doc(), alias)
                        .expect("the live rich projection recognizes the reported Wiki alias");
                    assert_eq!(link.label(), "Wiki 别名");
                    assert!(range.contains(&alias));
                })
                .expect("current rich projection");
            source
                .rich_reference
                .api::<RichEditorApi>()
                .expect("rich editor mounted")
                .focus();
            (session, listed(shell))
        });
        events.settle(&mut core);
        let focused = events
            .focus
            .expect("the rich editor requested native focus");
        assert!(core.component_event(focused, EventKind::Focus, &EventPayload::None));
        events.settle(&mut core);
        assert!(session.is_focused());

        let still_origin = |core: &mut Core<DWriteTextEngine>| {
            let origin = origin.clone();
            in_workbench(core, &shell, move |shell| {
                assert!(
                    active(shell, &origin, second),
                    "gesture changed the workbench target"
                );
            });
        };
        if second {
            // Deliver the mounted rich key before switching groups, with no task
            // polling between dispatch and the change of active editor.
            events.press(&mut core, "ctrl+enter");
            events.focus = None;
            let expected_left = left.clone();
            let expected_tabs = tabs_before.clone();
            in_workbench(&mut core, &shell, move |shell| {
                shell.focus_group(1);
                assert!(active(shell, &expected_left, false));
                assert_eq!(listed(shell), expected_tabs);
            });
            events.settle(&mut core);
            let expected_left = left.clone();
            let expected_tabs = tabs_before.clone();
            in_workbench(&mut core, &shell, move |shell| {
                assert!(active(shell, &expected_left, false));
                assert_eq!(
                    listed(shell),
                    expected_tabs,
                    "inactive Wiki activation changed tabs"
                );
            });
            assert_eq!(
                events.focus,
                Some(
                    events
                        .decoy_input
                        .expect("the left source editor remains mounted")
                ),
                "inactive Wiki activation must leave focus in the selected group",
            );
            assert!(events.target_input.is_none());

            in_workbench(&mut core, &shell, |shell| shell.focus_group(2));
            events.settle(&mut core);
            still_origin(&mut core);
            assert_eq!(events.focus, Some(focused));
            assert!(core.component_event(focused, EventKind::Focus, &EventPayload::None));
            events.settle(&mut core);
            let [content] = events.rich_contents.iter().copied().collect::<Vec<_>>()[..] else {
                panic!(
                    "expected one rich editor content, got {:?}",
                    events.rich_contents
                );
            };
            // #330: the paragraph at the caret shows its source, so a click
            // elsewhere moves the text of both.
            let glyph = |core: &mut Core<DWriteTextEngine>, label: &'static str| {
                let origin = origin.clone();
                in_workbench(core, &shell, move |_| {
                    let snapshot = origin.source.snapshot().unwrap();
                    let text = snapshot.rope.to_string();
                    let at = text.find(label).unwrap() + label.chars().next().unwrap().len_utf8();
                    let position = origin
                        .gate
                        .with_visible_projection(snapshot.revision, |p| p.rich_position(at));
                    position.flatten().expect("a visible glyph")
                })
            };
            for (label, ctrl) in [("普通正文", true), ("Wiki 别名", false)] {
                let position = glyph(&mut core, label);
                let press = glyph_press(&session, position, ctrl);
                alias_click(&mut core, content, &press, true);
                alias_click(&mut core, content, &press, false);
                events.settle(&mut core);
                still_origin(&mut core);
            }
            let position = glyph(&mut core, "Wiki 别名");
            let press = glyph_press(&session, position, true);
            alias_click(&mut core, content, &press, true);
            events.settle(&mut core);
            still_origin(&mut core);
            alias_click(&mut core, content, &press, false);
        } else {
            events.press(&mut core, "ctrl+enter");
        }
        events.settle(&mut core);
        let expected = target_path.clone();
        in_workbench(&mut core, &shell, move |shell| {
            let document = shell.current().expect("target workbench document");
            assert_eq!(
                document.path.get(),
                Some(expected),
                "actual source group, rich notice: {}",
                origin.gate.status.get()
            );
            assert_eq!(shell.second_active.get(), second);
            assert_eq!(
                document.source.snapshot().unwrap().rope.to_string(),
                DESTINATION
            );
            assert!(!origin.source.is_dirty().unwrap());
            assert!(!document.source.is_dirty().unwrap());
            let tabs = listed(shell);
            assert_eq!(&tabs[..tabs_before.len()], tabs_before.as_slice());
            assert_eq!(&tabs[tabs_before.len()..], [document.id]);
            if second {
                assert!(shell.primary().is_some_and(|doc| Rc::ptr_eq(&doc, &left)));
            }
        });
        assert_eq!(
            events.focus,
            Some(events.target_input.expect("target source editor mounted"))
        );
    }

    assert_eq!(fs::read(origin_path).unwrap(), SOURCE.as_bytes());
    assert_eq!(fs::read(target_path).unwrap(), DESTINATION.as_bytes());
    assert_eq!(fs::read(decoy_path).unwrap(), DECOY.as_bytes());
    drop(cleanup);
}

#[test]
fn reported_quote_boundary_backspace_nests_the_adjacent_heading_and_undoes_once() {
    let source = concat!(
        "# 主标题\n\n主段引用 [[本地文件|目标]]。\n\n> ## 引用内标题\n>\n> 引用正文。\n",
        "\n## 相邻标题\n\n普通正文。[ref][id] 与 &amp; 均保留。\n\n",
        "[id]: ./本地文件.md \"标题\"\n",
    );
    let joined = source.replace("引用正文。\n\n##", "引用正文。\n>\n> ##");
    assert_eq!((source.len(), joined.len()), (195, 198));
    crate::quiet_input_tests::run_case(
        &serde_json::json!({
            "id": "reported-quote-boundary-backspace",
            "source": source,
            "originalDisk": source,
            "caretByte": source.find("相邻标题").unwrap(),
            "key": "backspace",
            "neighbor": "[ref][id] 与 &amp; 均保留。",
            "expected": joined,
        }),
        "\n",
    );
}
