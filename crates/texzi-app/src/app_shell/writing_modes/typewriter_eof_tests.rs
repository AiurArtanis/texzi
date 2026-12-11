use super::*;
use crate::app_shell::reading_column_tests::inspect;
use nsh_base::editor::{EditorPosition, EditorSelection};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    ROOT_ID, ViewKind,
    element::{Environment, JsEvent, Root},
    keymap::{Keymap, Keystroke},
    tailwind::state::FOCUSED,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

thread_local! {
    static PANES: RefCell<Option<(Rc<Shell>, [Rc<Document>; 2])>> = const { RefCell::new(None) };
    static LEFT_RICH: Cell<Option<bool>> = const { Cell::new(None) };
}

fn long_document() -> String {
    (0..48)
        .map(|n| format!("Body paragraph {n:02}"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[component]
fn TypewriterSplit() -> impl IntoElement {
    let shell = Shell::new();
    let text = long_document();
    let rich = shell.add_with_mode(
        NativeView::fixture(&text),
        Some("rich.md".into()),
        Some(true),
    );
    let left = LEFT_RICH.get();
    let source = shell.add_with_mode(
        NativeView::fixture(if left == Some(true) {
            "Short paragraph"
        } else {
            &text
        }),
        Some("source.md".into()),
        Some(left.is_some()),
    );
    shell.request_tab_split(
        tab_actions::Target::Document(rich.id),
        tab_drag::Edge::Bottom,
    );
    shell.run(crate::native_menu::TYPEWRITER_COMMAND);
    PANES.with(|slot| slot.replace(Some((shell.clone(), [source, rich]))));
    render_shell(shell)
}

#[derive(Default)]
struct Mounted {
    parents: HashMap<NodeId, NodeId>,
    inputs: HashSet<NodeId>,
    contents: HashMap<NodeId, Size<Points>>,
    rich_scrollers: HashSet<NodeId>,
    keys: Option<Arc<Keymap>>,
}

impl Mounted {
    fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..16 {
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                let mut scrolls = Vec::new();
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("rich-editor-document-scroll") =>
                        {
                            self.rich_scrollers.insert(id);
                        }
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => {
                            self.inputs.insert(id);
                        }
                        MountItem::Insert { parent, child, .. } => {
                            self.parents.insert(child, parent);
                        }
                        MountItem::Delete { id } => {
                            self.inputs.remove(&id);
                            self.parents.remove(&id);
                            self.contents.remove(&id);
                            self.rich_scrollers.remove(&id);
                        }
                        MountItem::ScrollContent { id, size } => {
                            self.contents.insert(id, size);
                        }
                        MountItem::Command {
                            id,
                            command: Command::ScrollTo { x, y, .. },
                        } => {
                            scrolls.push((id, Point::new(x, y)));
                        }
                        _ => {}
                    }
                }
                for (id, requested) in scrolls {
                    let Some(&content) = self.contents.get(&id) else {
                        continue;
                    };
                    let Some(layout) = core.measure(id) else {
                        continue;
                    };
                    let size = layout.frame.size;
                    // The host reports only offsets achievable in the actual mounted content.
                    let offset = Point::new(
                        px(requested
                            .x
                            .0
                            .clamp(0.0, (content.width - size.width).0.max(0.0))),
                        px(requested
                            .y
                            .0
                            .clamp(0.0, (content.height - size.height).0.max(0.0))),
                    );
                    core.set_scroll_offset(id, offset, u32::MAX);
                    core.component_event(
                        id,
                        EventKind::Scroll,
                        &EventPayload::Map(vec![
                            ("offset", PayloadValue::Point(offset)),
                            ("contentSize", PayloadValue::Size(content)),
                            ("size", PayloadValue::Size(size)),
                        ]),
                    );
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        payload,
                    ) => {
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

    fn input(&self, body: NodeId) -> NodeId {
        let matches: Vec<_> = self
            .inputs
            .iter()
            .copied()
            .filter(|&id| {
                let mut ancestor = id;
                while let Some(&parent) = self.parents.get(&ancestor) {
                    if parent == body {
                        return true;
                    }
                    ancestor = parent;
                }
                false
            })
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "one native editor field in the chosen pane: {matches:?}"
        );
        matches[0]
    }

    fn enter(&self, core: &mut Core<ApproxTextEngine>) {
        let stroke = Keystroke::parse_with("enter", false).unwrap();
        let command = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(command as f64))
        ));
    }

    fn scroll_max(&self, core: &Core<ApproxTextEngine>, body: NodeId) -> f32 {
        let body_frame = core.measure(body).unwrap();
        let in_pane = |node| {
            let frame = core.measure(node)?;
            let middle = frame.page.y + frame.frame.size.height / 2.0;
            (frame.frame.size.height > px(0.0)
                && middle >= body_frame.page.y
                && middle < body_frame.page.y + body_frame.frame.size.height)
                .then_some((node, frame.frame.size.height))
        };
        let mut scrollers = self.rich_scrollers.iter().copied().filter_map(in_pane);
        let (scroller, window) = scrollers.next().unwrap_or_else(|| {
            panic!(
                "native rich scroller in pane {body}: {body_frame:?}, candidates {:?}",
                self.rich_scrollers
                    .iter()
                    .map(|&node| (node, core.measure(node)))
                    .collect::<Vec<_>>()
            )
        });
        assert!(
            scrollers.next().is_none(),
            "one rich scroller in each vertical pane"
        );
        (self.contents[&scroller].height - window).max(px(0.0)).0
    }
}

fn text_of(doc: &Document) -> String {
    String::from_utf8(doc.source.current_body().unwrap().to_utf8()).unwrap()
}

// All source offsets in this fixture are ASCII bytes.
fn place(doc: &Document, rich: bool, byte: usize) {
    if rich {
        let revision = doc.source.snapshot().unwrap().revision;
        let pos = doc
            .gate
            .with_visible_projection(revision, |p| p.rich_position(byte))
            .flatten()
            .unwrap() as u32;
        doc.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .set_selection(pos, pos);
    } else {
        let text = text_of(doc);
        let prefix = &text[..byte];
        let at = EditorPosition::new(
            prefix.bytes().filter(|&b| b == b'\n').count() as u32,
            prefix.rsplit('\n').next().unwrap().len() as u32,
        );
        doc.reference
            .api::<EditorApi>()
            .unwrap()
            .set_selections(vec![EditorSelection::caret(at)]);
    }
}

fn type_text(doc: &Document, rich: bool, value: &str) {
    if rich {
        doc.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .insert_text(value.into());
    } else {
        doc.reference
            .api::<EditorApi>()
            .unwrap()
            .insert(value.into());
    }
}

fn measure(doc: &Document, rich: bool, stage: &str) -> (f32, f32) {
    let (top, line, height, scroll) = if rich {
        let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
        let caret = doc
            .gate
            .session()
            .coords_at_pos(api.selection().head as usize)
            .unwrap();
        (
            api.viewport_caret_top(),
            caret.size.height.0,
            api.paragraph_viewport().unwrap().2,
            api.scroll_top(),
        )
    } else {
        let api = doc.reference.api::<EditorApi>().unwrap();
        let (start, end, height) = api.paragraph_viewport().unwrap();
        let line = api
            .caret_bounds()
            .map_or(end - start, |caret| caret.bounds.size.height.0);
        (
            api.viewport_caret_top(),
            line,
            height,
            api.scroll_offset().y.0,
        )
    };
    let snapshot = doc.gate.selection_view().snapshot().unwrap();
    eprintln!(
        "typewriter rich={rich} stage={stage} revision={} selections={:?} top={top:?} line={line} viewport={height} scroll={scroll}",
        snapshot.revision, snapshot.selections.ranges
    );
    let top = top.expect("the active caret must remain visible");
    assert!(
        height > 4.0 * line && line > 0.0 && scroll > 0.0,
        "measured scrolled editor"
    );
    ((top + line * 0.5 - height * 0.5).abs(), line)
}

#[test]
fn typewriter_tail_tracks_only_the_active_long_rich_pane_and_clamps_when_it_leaves() {
    use crate::app_shell::session_recovery::EditorView;

    let size = Size::new(px(680.0), px(820.0));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for short in [false, true] {
        LEFT_RICH.set(Some(short));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            reduce_motion: true,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<TypewriterSplit>(|| ()));
        let mut mounted = Mounted::default();
        mounted.settle(&mut core);
        LEFT_RICH.set(None);
        let (shell, [left, right]) = PANES.with(|slot| slot.take().unwrap());
        for doc in [&left, &right] {
            let doc = doc.clone();
            assert!(inspect(&mut core, move || doc.displayed_rich()));
        }
        let bodies = [left.clone(), right.clone()]
            .map(|doc| inspect(&mut core, move || doc.body.node().unwrap()));
        let toggle = |core: &mut Core<ApproxTextEngine>| {
            let shell = shell.clone();
            inspect(core, move || {
                shell.run(crate::native_menu::TYPEWRITER_COMMAND)
            });
        };
        let scroll = |core: &mut Core<ApproxTextEngine>, offset: Option<f32>| {
            let doc = right.clone();
            inspect(core, move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                if let Some(offset) = offset {
                    api.set_scroll_top(offset);
                }
                api.scroll_top()
            })
        };
        inspect(&mut core, {
            let shell = shell.clone();
            move || shell.focus_group(2)
        });
        toggle(&mut core);
        mounted.settle(&mut core);
        let [left_normal, right_normal] = bodies.map(|body| mounted.scroll_max(&core, body));
        assert!(right_normal > 200.0);

        let legal = right_normal / 2.0;
        scroll(&mut core, Some(legal));
        mounted.settle(&mut core);
        toggle(&mut core);
        mounted.settle(&mut core);
        let right_extended = mounted.scroll_max(&core, bodies[1]);
        assert!(right_extended > right_normal + 100.0);
        assert_eq!(mounted.scroll_max(&core, bodies[0]), left_normal);
        toggle(&mut core);
        mounted.settle(&mut core);
        assert_eq!(mounted.scroll_max(&core, bodies[1]), right_normal);
        assert!((scroll(&mut core, None) - legal).abs() <= 1.0);

        toggle(&mut core);
        mounted.settle(&mut core);
        assert_eq!(mounted.scroll_max(&core, bodies[1]), right_extended);
        scroll(&mut core, Some(right_normal));
        mounted.settle(&mut core);
        let capture = |core: &mut Core<ApproxTextEngine>| {
            let doc = right.clone();
            inspect(core, move || {
                serde_json::to_value(EditorView::capture(&doc)).unwrap()
            })
        };
        let normal_view = capture(&mut core);
        assert!(!normal_view["reading_anchor"].is_null());
        let tail_offset = (right_normal + right_extended) / 2.0;
        scroll(&mut core, Some(tail_offset));
        mounted.settle(&mut core);
        let tail_view = capture(&mut core);
        let live_anchor = inspect(&mut core, {
            let doc = right.clone();
            move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                let anchor = api.reading_anchor().unwrap();
                (anchor.position(), anchor.viewport_offset())
            }
        });
        eprintln!(
            "typewriter recovery normal={} from_tail={} live_position={} live_offset={}",
            normal_view["reading_anchor"],
            tail_view["reading_anchor"],
            live_anchor.0,
            live_anchor.1,
        );
        assert!((scroll(&mut core, None) - tail_offset).abs() <= 1.0);
        let saved_top = |view: &serde_json::Value| view["scroll"][1].as_f64().unwrap();
        assert!((saved_top(&tail_view) - saved_top(&normal_view)).abs() <= 1.0);
        let normal_anchor = &normal_view["reading_anchor"]["Rich"];
        let tail_anchor = &tail_view["reading_anchor"]["Rich"];
        assert_ne!(
            live_anchor.0 as u64,
            normal_anchor["position"].as_u64().unwrap(),
            "interactive reading uses the actual scrolled viewport"
        );
        assert_eq!(
            tail_anchor["position"], normal_anchor["position"],
            "durable reading must use the authored row at the ordinary scroll limit"
        );
        assert_eq!(tail_anchor["downstream"], normal_anchor["downstream"]);
        assert!(
            (tail_anchor["offset"].as_f64().unwrap() - normal_anchor["offset"].as_f64().unwrap())
                .abs()
                <= 1.0
        );

        let smaller = Size::new(size.width, px(700.0));
        core.set_viewport(smaller);
        mounted.settle(&mut core);
        assert!(mounted.scroll_max(&core, bodies[1]) > tail_offset);
        let mut restored = Vec::new();
        for view in [normal_view, tail_view] {
            scroll(&mut core, Some(0.0));
            mounted.settle(&mut core);
            let view: EditorView = serde_json::from_value(view).unwrap();
            let doc = right.clone();
            inspect(&mut core, move || view.restore_reading_anchor(&doc));
            mounted.settle(&mut core);
            restored.push(scroll(&mut core, None));
        }
        assert!(restored[0] > 200.0);
        assert!((restored[0] - restored[1]).abs() <= 1.0, "{restored:?}");
        core.set_viewport(size);
        mounted.settle(&mut core);

        scroll(&mut core, Some(right_extended));
        mounted.settle(&mut core);
        let (before, recovery) = inspect(&mut core, {
            let doc = right.clone();
            move || {
                (
                    doc.source.snapshot().unwrap(),
                    serde_json::to_value(EditorView::capture(&doc)).unwrap(),
                )
            }
        });
        assert!((scroll(&mut core, None) - right_extended).abs() <= 1.0);
        let saved = recovery["scroll"][1].as_f64().unwrap() as f32;
        assert!(
            (saved - right_normal).abs() <= 1.0,
            "recovery scroll: {saved}"
        );
        toggle(&mut core);
        mounted.settle(&mut core);
        assert_eq!(mounted.scroll_max(&core, bodies[1]), right_normal);
        assert!((scroll(&mut core, None) - right_normal).abs() <= 1.0);
        let after = inspect(&mut core, {
            let doc = right.clone();
            move || doc.source.snapshot().unwrap()
        });
        assert_eq!(after.revision, before.revision);
        assert_eq!(after.rope.to_string(), before.rope.to_string());
        assert_eq!(after.selections, before.selections);

        toggle(&mut core);
        mounted.settle(&mut core);
        assert_eq!(mounted.scroll_max(&core, bodies[1]), right_extended);
        inspect(&mut core, {
            let shell = shell.clone();
            move || shell.focus_group(1)
        });
        mounted.settle(&mut core);
        let left_active = mounted.scroll_max(&core, bodies[0]);
        assert_eq!(mounted.scroll_max(&core, bodies[1]), right_normal);
        if short {
            assert_eq!(left_active, left_normal);
        } else {
            assert!(left_active > left_normal + 100.0);
        }
        inspect(&mut core, {
            let shell = shell.clone();
            move || shell.focus_group(2)
        });
        mounted.settle(&mut core);
        assert_eq!(mounted.scroll_max(&core, bodies[0]), left_normal);
        assert_eq!(mounted.scroll_max(&core, bodies[1]), right_extended);

        scroll(&mut core, Some(0.0));
        let sink = mounted.input(bodies[1]);
        core.set_states(sink, FOCUSED);
        assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
        mounted.settle(&mut core);
        inspect(&mut core, {
            let doc = right.clone();
            move || {
                place(&doc, true, 0);
                type_text(&doc, true, "Q");
            }
        });
        mounted.settle(&mut core);
        assert_eq!(
            scroll(&mut core, None),
            0.0,
            "document head still clamps to zero"
        );
        assert_eq!(
            inspect(&mut core, move || text_of(&left)),
            if short {
                "Short paragraph".to_owned()
            } else {
                long_document()
            }
        );
        eprintln!(
            "typewriter tail short_neighbor={short} normal={right_normal} extended={right_extended} legal={legal} recovered={saved} left={left_normal}->{left_active}"
        );
    }
}

#[test]
fn vertically_split_typewriter_keeps_the_edited_last_line_near_the_middle() {
    let size = Size::new(px(680.0), px(820.0));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: nsh_core::platform::Os::Windows,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<TypewriterSplit>(|| ()));
    let mut mounted = Mounted::default();
    mounted.settle(&mut core);
    let (shell, docs) = PANES.with(|slot| slot.take().unwrap());
    let bodies = docs
        .clone()
        .map(|doc| inspect(&mut core, move || doc.body.node().unwrap()));
    let [first, second] = bodies.map(|node| core.measure(node).unwrap());
    assert!(second.page.y >= first.page.y + first.frame.size.height - px(1.0));
    assert!((first.frame.size.width - second.frame.size.width).0.abs() <= 1.0);

    let seed = long_document();
    let mut expected = [seed.clone(), seed.clone()];
    let mut samples = Vec::new();
    let mut previous = None;
    // Complete both mid-document controls before testing end-of-file.
    for eof in [false, true] {
        for (i, doc) in docs.iter().enumerate() {
            let rich = i == 1;
            let active = shell.clone();
            inspect(&mut core, move || active.focus_group((i + 1) as u8));
            let input = mounted.input(bodies[i]);
            if let Some(old) = previous.replace(input) {
                core.set_states(old, 0);
                core.component_event(old, EventKind::Blur, &EventPayload::None);
            }
            core.set_states(input, FOCUSED);
            assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
            mounted.settle(&mut core);
            let byte = if eof {
                expected[i].len()
            } else {
                expected[i].find("paragraph 24").unwrap()
            };
            let view = doc.clone();
            inspect(&mut core, move || {
                assert_eq!(view.editing_focus.get(), Some(rich));
                place(&view, rich, byte);
            });
            mounted.settle(&mut core);
            let mut cursor = byte;
            for &(stage, input_text) in if eof {
                &[
                    ("last-text", " append"),
                    ("enter", ""),
                    ("last-word", "Next"),
                ][..]
            } else {
                &[("middle", "new ")][..]
            } {
                if stage == "enter" {
                    mounted.enter(&mut core);
                } else {
                    let view = doc.clone();
                    inspect(&mut core, move || type_text(&view, rich, input_text));
                }
                mounted.settle(&mut core);
                let inserted = if stage == "enter" {
                    if rich { "\n\n" } else { "\n" }
                } else {
                    input_text
                };
                expected[i].insert_str(cursor, inserted);
                cursor += inserted.len();
                let view = doc.clone();
                let neighbor = docs[1 - i].clone();
                let (actual, other, selections, geom) = inspect(&mut core, move || {
                    (
                        text_of(&view),
                        text_of(&neighbor),
                        view.gate
                            .selection_view()
                            .snapshot()
                            .unwrap()
                            .selections
                            .ranges,
                        measure(&view, rich, stage),
                    )
                });
                assert_eq!(actual, expected[i], "{rich} {stage} edited source");
                assert_eq!(other, expected[1 - i], "{rich} {stage} inactive document");
                assert_eq!(
                    selections,
                    [(cursor, cursor)],
                    "{rich} {stage} source caret"
                );
                samples.push((rich, stage, geom));
            }
        }
    }
    for (rich, stage, (error, line)) in samples {
        assert!(
            error <= line + 1.0,
            "rich={rich} stage={stage}: caret center misses viewport center by {error} DIP (line={line})"
        );
    }
}
