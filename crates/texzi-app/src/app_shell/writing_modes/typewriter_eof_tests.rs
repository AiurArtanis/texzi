use super::*;
use crate::app_shell::reading_column_tests::inspect;
use nsh_base::editor::{EditorPosition, EditorRange, EditorSelection};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, MouseButton, MouseEvent,
    NodeId, PayloadValue, PointerType, PressEvent, ROOT_ID, TouchEvent, TouchPhase, TouchPoint,
    ViewKind,
    element::{Environment, JsEvent, Root},
    keymap::{Keymap, Keystroke},
    tailwind::state::FOCUSED,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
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
    pointer_targets: HashSet<NodeId>,
    keys: Option<Arc<Keymap>>,
    focus_requests: Vec<NodeId>,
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
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus_requests.push(id),
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Events { id, events }
                            if events.contains(EventKind::PressDown)
                                && events.contains(EventKind::Touch) =>
                        {
                            self.pointer_targets.insert(id);
                        }
                        MountItem::Events { id, .. } => {
                            self.pointer_targets.remove(&id);
                        }
                        MountItem::ViewProps { id, props }
                            if matches!(
                                props.test_id.as_deref(),
                                Some(
                                    "rich-editor-document-scroll"
                                        | "rich-editor-document-scroll.secondary"
                                )
                            ) =>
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
                        MountItem::Remove { id } => {
                            self.parents.remove(&id);
                        }
                        MountItem::Delete { id } => {
                            self.inputs.remove(&id);
                            self.parents.remove(&id);
                            self.contents.remove(&id);
                            self.rich_scrollers.remove(&id);
                            self.pointer_targets.remove(&id);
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
        self.key(core, "enter");
    }

    fn key(&self, core: &mut Core<ApproxTextEngine>, key: &str) {
        let stroke = Keystroke::parse_with(key, false).unwrap();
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

    fn editor_pointer_path(&self, core: &Core<ApproxTextEngine>, body: NodeId) -> Vec<NodeId> {
        let paths: Vec<_> = self
            .pointer_targets
            .iter()
            .filter_map(|&id| {
                core.measure(id)?;
                let mut path = vec![id];
                let mut in_editor_scroll = false;
                while let Some(&parent) = self.parents.get(path.last().unwrap()) {
                    if parent == body {
                        // Source has two equivalent handlers. Only the rows under
                        // the native scroller are in the interactive tree.
                        in_editor_scroll = path.iter().any(|id| self.contents.contains_key(id));
                    }
                    path.push(parent);
                }
                in_editor_scroll.then_some(path)
            })
            .collect();
        assert_eq!(paths.len(), 1, "one native pointer path: {paths:?}");
        paths.into_iter().next().unwrap()
    }

    fn editor_viewport(
        &self,
        core: &Core<ApproxTextEngine>,
        body: NodeId,
        path: &[NodeId],
    ) -> Bounds<Points> {
        let pane = path.iter().position(|&id| id == body).unwrap();
        path[..pane]
            .iter()
            .rev()
            .find_map(|id| {
                let content = self.contents.get(id)?;
                let view = core.measure(*id)?;
                (content.height > view.frame.size.height)
                    .then(|| Bounds::new(view.page, view.frame.size))
            })
            .expect("the hit rows are inside the editor's vertical viewport")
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

fn pointer_point(
    doc: &Document,
    rich_content_origin: Option<Point<Points>>,
    byte: usize,
) -> Point<Points> {
    if let Some(origin) = rich_content_origin {
        let revision = doc.source.snapshot().unwrap().revision;
        let pos = doc
            .gate
            .with_visible_projection(revision, |p| p.rich_position(byte))
            .flatten()
            .unwrap();
        let session = doc.gate.session();
        let bounds = session.coords_at_pos(pos).unwrap();
        let local = bounds.origin + Point::new(px(0.2), bounds.size.height * 0.5);
        assert_eq!(
            session.pos_at_coords(local),
            Some(pos),
            "source byte {byte}"
        );
        return origin + local;
    }
    let api = doc.reference.api::<EditorApi>().unwrap();
    let utf16 = text_of(doc)[..byte].encode_utf16().count() as u32;
    let at = api.offset_to_position(utf16);
    let bounds = api.range_bounds(EditorRange::new(at, at))[0].page_bounds;
    bounds.origin + Point::new(px(0.2), bounds.size.height * 0.5)
}

struct PointerGesture {
    path: Vec<NodeId>,
    time: f64,
}

impl PointerGesture {
    fn click(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        mounted: &mut Mounted,
        page: Point<Points>,
        clicks: u32,
    ) {
        self.press(core, page, clicks);
        self.release(core, page, clicks);
        mounted.settle(core);
    }

    fn press(&mut self, core: &mut Core<ApproxTextEngine>, page: Point<Points>, clicks: u32) {
        let node = self.path[0];
        let event = self.press_event(core, page, clicks);
        assert!(core.component_event(node, EventKind::PressDown, &EventPayload::Press(event)));
        self.touch(core, TouchPhase::Start, page);
    }

    fn press_event(
        &self,
        core: &Core<ApproxTextEngine>,
        page: Point<Points>,
        clicks: u32,
    ) -> PressEvent {
        PressEvent {
            position: page - core.measure(self.path[0]).unwrap().page,
            page_position: page,
            clicks,
            ..Default::default()
        }
    }

    fn touch(&mut self, core: &mut Core<ApproxTextEngine>, phase: TouchPhase, page: Point<Points>) {
        self.time += 16.0;
        let node = self.path[0];
        core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase,
                timestamp: self.time,
                points: vec![TouchPoint {
                    id: 1,
                    target: node,
                    path: self.path.clone(),
                    page,
                    location: page - core.measure(node).unwrap().page,
                    changed: true,
                    pointer_type: PointerType::Mouse,
                    pressure: TouchPoint::default_pressure(phase, true),
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                }],
                modifiers: Default::default(),
                activated: None,
            })),
        );
    }

    fn release(&mut self, core: &mut Core<ApproxTextEngine>, page: Point<Points>, clicks: u32) {
        self.touch(core, TouchPhase::End, page);
        let node = self.path[0];
        let event = self.press_event(core, page, clicks);
        let mouse =
            MouseEvent::released(event.position, page, Default::default(), MouseButton::Left);
        core.component_event(node, EventKind::MouseUp, &EventPayload::Mouse(mouse));
        core.component_event(node, EventKind::PressUp, &EventPayload::Press(event));
    }
}

#[test]
fn typewriter_mouse_selection_preserves_scroll_until_keyboard_input_in_both_editors() {
    mouse_selection(&[false, true], false);
}

#[test]
fn holding_inside_a_rich_selection_restores_focus_without_recentering() {
    mouse_selection(&[true], true);
}

#[test]
fn pressing_inside_a_source_selection_restores_focus_without_recentering() {
    mouse_selection(&[false], true);
}

fn mouse_selection(editors: &[bool], refocus: bool) {
    use nsh_core::{
        platform::{Idiom, InputModality},
        time::{Clock, now},
    };

    let size = Size::new(px(680.0), px(820.0));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    for &rich in editors {
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            idiom: Idiom::Desktop,
            window: size,
            reduce_motion: true,
            ..Default::default()
        });
        core.set_input_modality(InputModality::Pointer);
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<TypewriterSplit>(|| ()));
        let mut mounted = Mounted::default();
        mounted.settle(&mut core);
        let (shell, docs) = PANES.with(|slot| slot.take().unwrap());
        let doc = docs[usize::from(rich)].clone();
        let body = inspect(&mut core, {
            let shell = shell.clone();
            let doc = doc.clone();
            move || {
                shell.focus_group(if rich { 2 } else { 1 });
                doc.body.node().unwrap()
            }
        });
        let input = mounted.input(body);
        core.set_states(input, FOCUSED);
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let seed = long_document();
        let offset = |row: usize, column: usize| {
            seed.find(&format!("Body paragraph {row:02}")).unwrap() + column
        };
        inspect(&mut core, {
            let doc = doc.clone();
            let byte = offset(24, 1);
            move || place(&doc, rich, byte)
        });
        mounted.settle(&mut core);
        let mut pointer = PointerGesture {
            path: mounted.editor_pointer_path(&core, body),
            time: 0.0,
        };
        let point = |core: &mut Core<ApproxTextEngine>, node, byte| {
            let doc = doc.clone();
            // PressEvent uses this same mounted node's origin. A rich page query
            // can still be a frame behind a scroll or an inset change.
            let origin = rich.then(|| core.measure(node).unwrap().page);
            inspect(core, move || pointer_point(&doc, origin, byte))
        };
        let read_text = |core: &mut Core<ApproxTextEngine>| {
            let doc = doc.clone();
            inspect(core, move || text_of(&doc))
        };
        let text_input = |core: &mut Core<ApproxTextEngine>, text: &str| {
            assert!(core.component_event(
                input,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: text.into(),
                    count: 1
                },
            ));
        };
        let observe = |core: &mut Core<ApproxTextEngine>| {
            let doc = doc.clone();
            inspect(core, move || {
                let snapshot = doc.gate.selection_view().snapshot().unwrap();
                let scroll = if rich {
                    doc.rich_reference
                        .api::<RichEditorApi>()
                        .unwrap()
                        .scroll_top()
                } else {
                    doc.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .scroll_offset()
                        .y
                        .0
                };
                (scroll, snapshot.revision, snapshot.selections.ranges)
            })
        };
        let (scroll, revision, _) = observe(&mut core);
        assert!(
            scroll > 100.0,
            "the editor starts scrolled into the document"
        );
        if refocus {
            for _ in 0..6 {
                mounted.key(&mut core, "shift+right");
                mounted.settle(&mut core);
            }
            let selected = observe(&mut core);
            assert_eq!(selected.2, [(offset(24, 1), offset(24, 7))]);
            let other = docs[usize::from(!rich)].clone();
            let other_body = inspect(&mut core, move || other.body.node().unwrap());
            let other_input = mounted.input(other_body);
            let focus = |core: &mut Core<ApproxTextEngine>, old, new| {
                core.set_states(old, 0);
                core.component_event(old, EventKind::Blur, &EventPayload::None);
                core.set_states(new, FOCUSED);
                assert!(core.component_event(new, EventKind::Focus, &EventPayload::None));
            };
            // Scroll feedback without a caret change leaves a keyboard selection.
            let pane = pointer.path.iter().position(|id| *id == body).unwrap();
            let scroller =
                pointer.path[..pane]
                    .iter()
                    .rev()
                    .copied()
                    .find(|id| {
                        mounted.contents.get(id).is_some_and(|c| {
                            c.height > core.measure(*id).unwrap().frame.size.height
                        }) && core.scroll_listener(*id).is_some()
                    })
                    .unwrap();
            let shifted = selected.0 - 64.0;
            super::super::tab_scroll_tests::acknowledge_scroll(
                &mut core,
                scroller,
                Point::new(px(0.0), px(shifted)),
            );
            mounted.settle(&mut core);
            focus(&mut core, input, other_input);
            mounted.settle(&mut core);
            let before = observe(&mut core);
            eprintln!("rich={rich} selected={selected:?} blurred={before:?}");
            assert!((before.0 - shifted).abs() <= 1.0);
            assert_eq!(before.2, selected.2);
            let editing = |core: &mut Core<ApproxTextEngine>| {
                let doc = doc.clone();
                inspect(core, move || doc.editing_focus.get())
            };
            assert_eq!(editing(&mut core), None);
            let at = point(&mut core, pointer.path[0], offset(24, 4));
            let viewport = mounted.editor_viewport(&core, body, &pointer.path);
            assert!(at.y > viewport.origin.y && at.y < viewport.origin.y + viewport.size.height);
            assert!(
                (at.y - viewport.origin.y - viewport.size.height * 0.5)
                    .0
                    .abs()
                    > 30.0
            );
            mounted.focus_requests.clear();
            pointer.press(&mut core, at, 1);
            mounted.settle(&mut core);
            assert!(
                mounted.focus_requests.contains(&input),
                "focus requests {:?}",
                mounted.focus_requests
            );
            assert_eq!(mounted.input(body), input);
            focus(&mut core, other_input, input);
            for frame in 1..=2 {
                mounted.settle(&mut core);
                assert_eq!(editing(&mut core), Some(rich));
                let held = observe(&mut core);
                eprintln!("rich={rich} held={frame} {held:?}");
                assert_eq!(held.1, revision);
                if rich {
                    assert_eq!(held.2, before.2);
                } else {
                    assert_eq!(held.2, [(offset(24, 4), offset(24, 4))]);
                }
                assert!(
                    (held.0 - before.0).abs() <= 1.0,
                    "focus jumped while held: {before:?} -> {held:?}"
                );
            }
            pointer.release(&mut core, at, 1);
            mounted.settle(&mut core);
            let released = observe(&mut core);
            assert_eq!(released.2, [(offset(24, 4), offset(24, 4))]);
            assert!((released.0 - before.0).abs() <= 1.0);
            mounted.key(&mut core, "right");
            mounted.settle(&mut core);
            let moved = observe(&mut core);
            assert_ne!(moved.2, released.2);
            assert_eq!(moved.1, revision);
            assert!(
                moved.0 > before.0 + 10.0,
                "keyboard did not center: {moved:?}"
            );
            let d = doc.clone();
            let (distance, line) = inspect(&mut core, move || {
                measure(&d, rich, "keyboard after refocus")
            });
            assert!(distance <= line);
            continue;
        }
        let click = point(&mut core, pointer.path[0], offset(26, 7));
        pointer.press(&mut core, click, 1);
        mounted.settle(&mut core);
        let clicked = observe(&mut core);
        assert_eq!(clicked.1, revision);
        assert_eq!(clicked.2, [(offset(26, 7), offset(26, 7))]);
        assert!(
            (clicked.0 - scroll).abs() <= 1.0,
            "single click jumped: {clicked:?}"
        );
        pointer.release(&mut core, click, 1);
        mounted.settle(&mut core);

        let word = point(&mut core, pointer.path[0], offset(22, 6));
        pointer.click(&mut core, &mut mounted, word, 1);
        pointer.click(&mut core, &mut mounted, word, 2);
        let doubled = observe(&mut core);
        assert_eq!(doubled.1, revision);
        assert_eq!(doubled.2, [(offset(22, 5), offset(22, 14))]);
        assert!(
            (doubled.0 - scroll).abs() <= 1.0,
            "double click jumped: {doubled:?}"
        );

        let start = point(&mut core, pointer.path[0], offset(22, 1));
        let end = point(&mut core, pointer.path[0], offset(26, 3));
        pointer.press(&mut core, start, 1);
        mounted.settle(&mut core);
        pointer.touch(&mut core, TouchPhase::Move, end);
        mounted.settle(&mut core);
        let dragged = observe(&mut core);
        assert_eq!(dragged.1, revision);
        assert_eq!(dragged.2, [(offset(22, 1), offset(26, 3))]);
        assert!(
            (dragged.0 - scroll).abs() <= 1.0,
            "in-view drag jumped: {dragged:?}"
        );
        pointer.release(&mut core, end, 1);
        mounted.settle(&mut core);
        assert_eq!(observe(&mut core), dragged);

        mounted.key(&mut core, "right");
        mounted.settle(&mut core);
        let moved = observe(&mut core);
        assert_eq!(moved.1, revision);
        assert!(matches!(moved.2.as_slice(), [(a, h)] if a == h && *h >= offset(26, 3)));
        assert!(
            moved.0 > scroll + 10.0,
            "keyboard motion must resume centering: {moved:?}"
        );

        let byte = offset(24, 3);
        let click = point(&mut core, pointer.path[0], byte);
        pointer.click(&mut core, &mut mounted, click, 1);
        assert_eq!(observe(&mut core).2, [(byte, byte)]);
        text_input(&mut core, "Z");
        mounted.settle(&mut core);
        let typed = observe(&mut core);
        assert!(
            typed.1 > revision && typed.0 < moved.0 - 10.0,
            "typing must resume centering: {typed:?}"
        );
        let mut expected = seed.clone();
        expected.insert(byte, 'Z');
        assert_eq!(read_text(&mut core), expected);

        let click = point(&mut core, pointer.path[0], offset(22, 2));
        pointer.click(&mut core, &mut mounted, click, 1);
        assert!((observe(&mut core).0 - typed.0).abs() <= 1.0);
        let composition = |composing, text: &str| {
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                ("text", PayloadValue::Str(text.to_owned())),
            ])
        };
        assert!(core.component_event(
            input,
            EventKind::CompositionChange,
            &composition(true, "zhi")
        ));
        text_input(&mut core, "zhi");
        mounted.settle(&mut core);
        assert_eq!(
            observe(&mut core).1,
            typed.1,
            "preedit did not change the document"
        );
        text_input(&mut core, "制");
        assert!(core.component_event(input, EventKind::CompositionChange, &composition(false, "")));
        mounted.settle(&mut core);
        let committed = observe(&mut core);
        assert!(
            committed.1 > typed.1 && committed.0 < typed.0 - 10.0,
            "IME commit must resume centering: {committed:?}"
        );
        expected.insert_str(offset(22, 2), "制");
        assert_eq!(read_text(&mut core), expected);

        // Re-enabling deliberately centers a pointer-positioned caret.
        let edge_anchor = expected.find("BodZy paragraph 24").unwrap() + 1;
        let click = point(&mut core, pointer.path[0], edge_anchor);
        pointer.click(&mut core, &mut mounted, click, 1);
        let positioned = observe(&mut core);
        assert_eq!(positioned.2, [(edge_anchor, edge_anchor)], "rich={rich}");
        assert!((positioned.0 - committed.0).abs() <= 1.0);
        for _ in 0..2 {
            let shell = shell.clone();
            inspect(&mut core, move || {
                shell.run(crate::native_menu::TYPEWRITER_COMMAND)
            });
            mounted.settle(&mut core);
        }
        let enabled = observe(&mut core);
        assert!(
            enabled.0 > committed.0 + 10.0,
            "enabling must center the current caret"
        );

        // Toggling the mode can change layout. Address the current hit rows
        // and the scroll view in their ancestor path, not the pane wrapper.
        pointer.path = mounted.editor_pointer_path(&core, body);
        let viewport = mounted.editor_viewport(&core, body, &pointer.path);
        let edge_start = point(&mut core, pointer.path[0], edge_anchor);
        let bottom = viewport.origin.y + viewport.size.height;
        assert!(
            edge_start.x >= viewport.origin.x
                && edge_start.x < viewport.origin.x + viewport.size.width
                && edge_start.y > viewport.origin.y
                && edge_start.y < bottom,
            "rich={rich}: press {edge_start:?} is outside {viewport:?}"
        );
        let outside = Point::new(edge_start.x, bottom + px(4.0));
        pointer.press(&mut core, edge_start, 1);
        mounted.settle(&mut core);
        let pressed = observe(&mut core);
        eprintln!("typewriter edge rich={rich} anchor={edge_anchor} pressed={pressed:?}");
        assert_eq!(pressed.2, [(edge_anchor, edge_anchor)], "rich={rich}");
        assert!(
            (pressed.0 - enabled.0).abs() <= 1.0,
            "rich={rich} {pressed:?}"
        );
        pointer.touch(&mut core, TouchPhase::Move, outside);
        mounted.settle(&mut core);
        let edge_before = observe(&mut core);
        eprintln!("typewriter edge rich={rich} viewport={viewport:?} before={edge_before:?}");
        assert!(
            (edge_before.0 - pressed.0).abs() <= 1.0,
            "rich={rich} {edge_before:?}"
        );
        let [(anchor, head)] = edge_before.2.as_slice() else {
            panic!("rich={rich}: one edge selection, got {edge_before:?}");
        };
        assert_eq!(*anchor, edge_anchor, "rich={rich} {edge_before:?}");
        assert!(head > anchor, "rich={rich} {edge_before:?}");

        let mut previous_scroll = edge_before.0;
        let mut previous_head = *head;
        let mut previous_step: Option<f32> = None;
        for tick in 1..=3 {
            // The native drag timer is 16 ms. A stationary pointer should
            // produce equal steps rather than a separate caret-centering jump.
            clock.advance_to(now() + Duration::from_millis(16));
            mounted.settle(&mut core);
            let sample = observe(&mut core);
            let [(anchor, head)] = sample.2.as_slice() else {
                panic!("rich={rich} tick={tick}: one edge selection, got {sample:?}");
            };
            let step = sample.0 - previous_scroll;
            eprintln!("typewriter edge rich={rich} tick={tick} step={step} sample={sample:?}");
            assert_eq!(sample.1, committed.1, "rich={rich} tick={tick}");
            assert_eq!(*anchor, edge_anchor, "rich={rich} tick={tick}");
            assert!(*head >= previous_head, "rich={rich} tick={tick}");
            assert!(step > 0.0 && step <= 64.0, "rich={rich} tick={tick}");
            if let Some(previous) = previous_step {
                assert!((step - previous).abs() <= 1.0, "rich={rich} tick={tick}");
            }
            previous_scroll = sample.0;
            previous_head = *head;
            previous_step = Some(step);
        }
        assert!(
            previous_head > *head,
            "rich={rich}: the selection follows the scroll"
        );
        pointer.release(&mut core, outside, 1);
        clock.advance_to(now() + Duration::from_millis(16));
        mounted.settle(&mut core);
        assert_eq!(
            observe(&mut core),
            (
                previous_scroll,
                committed.1,
                vec![(edge_anchor, previous_head)]
            ),
            "rich={rich}: release stops the edge timer and keeps the selection"
        );
    }
}
