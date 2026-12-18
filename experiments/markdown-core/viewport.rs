// Included only in rich_thumb_tests::viewport in each isolated archive.
use super::*;
use crate::rich_projection::projection_work::workload;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, rc::Rc, time::Instant};

const FIRST: &str = "First alpha012Omega";
const LAST: &str = "Last alpha012Omega";

// Peaks count simultaneous Create..Delete lifetimes in emitted mount order,
// not native memory, unique IDs over time or estimated document rows.
#[derive(Default)]
pub(super) struct Traffic {
    nodes: HashSet<NodeId>,
    text: HashMap<NodeId, (bool, bool)>,
    peak_nodes: usize,
    peak_text: usize,
    creates: usize,
    deletes: usize,
    text_updates: usize,
    text_bytes: usize,
}

impl Traffic {
    pub(super) fn observe(&mut self, item: &MountItem) {
        match item {
            MountItem::Create { id, .. } => {
                self.creates += 1;
                self.nodes.insert(*id);
                self.peak_nodes = self.peak_nodes.max(self.nodes.len());
            }
            MountItem::Text { id, text, .. } => {
                self.text_updates += 1;
                self.text_bytes += text.text.len();
                self.text
                    .insert(*id, (text.text.contains(FIRST), text.text.contains(LAST)));
                self.peak_text = self.peak_text.max(self.text.len());
            }
            MountItem::Delete { id } => {
                self.deletes += 1;
                self.nodes.remove(id);
                self.text.remove(id);
            }
            _ => {}
        }
    }
}

thread_local! {
    static SOURCE: RefCell<String> = const { RefCell::new(String::new()) };
    static OWNER: RefCell<Option<(Rc<NativeView>, Rc<ModeGate>)>> = const { RefCell::new(None) };
}

#[component]
fn ViewportFixture() -> impl IntoElement {
    let source = SOURCE.with(|s| NativeView::fixture(&s.borrow()));
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    // Reads of the mode signal belong to the mounted reactive owner. Keep
    // the check active through every flush, including both pending pages.
    let mode = gate.rich_mode;
    effect(move || assert!(mode.get(), "viewport left rich mode"));
    let session = gate.session();
    OWNER.with(|slot| slot.replace(Some((source, gate))));
    nsh_base::rich_editor::view::rich_editor()
        .editor(session)
        .classes(crate::app::rich_classes())
        .size_full()
}

// Measure the sentinel text boxes in page coordinates, where Core accounts
// for the outer scroll offset. This asserts geometric intersection only.
fn sample(core: &Core<ApproxTextEngine>, m: &Mounted, phase: &str, ends: [bool; 2]) {
    let t = &m.viewport;
    let outer = m.scroll.unwrap();
    let view = core.measure(outer).unwrap();
    let mut boxes = [None; 2];
    let mut visible = [false; 2];
    for (&id, &(first, last)) in &t.text {
        for (i, found) in [first, last].into_iter().enumerate() {
            if !found {
                continue;
            }
            assert!(t.nodes.contains(&id));
            let b = core.measure(id).expect("mounted endpoint in live tree");
            let x = (b.page.x - view.page.x).0;
            let y = (b.page.y - view.page.y).0;
            let w = b.frame.size.width.0;
            let h = b.frame.size.height.0;
            assert!(boxes[i].replace([x, y, w, h]).is_none());
            visible[i] = w > 0.0
                && h > 0.0
                && x + w > 0.0
                && y + h > 0.0
                && x < view.frame.size.width.0
                && y < view.frame.size.height.0;
        }
    }
    let row = json!({
        "phase":phase, "nodes":t.nodes.len(), "texts":t.text.len(), "boxes":boxes,
        "intersects":visible, "content_height":m.content[&outer].height.0,
        "viewport":[view.frame.size.width.0,view.frame.size.height.0],
    });
    eprintln!("VIEWPORT_SAMPLE {row}");
    assert_eq!(boxes.map(|b| b.is_some()), ends, "{phase}");
    if ends != [true, true] {
        assert_eq!(visible, ends, "{phase}");
    }
}

#[test]
#[ignore = "isolated Markdown viewport mount and thumb handoff"]
fn measure_viewport() {
    let shape = std::env::var("TEXZI_MEASURE_SHAPE").unwrap();
    let bytes: usize = std::env::var("TEXZI_MEASURE_BYTES")
        .unwrap()
        .parse()
        .unwrap();
    assert!(matches!(
        shape.as_str(),
        "mixed" | "prose" | "structured" | "long"
    ));
    assert!((100_000..=20_000_000).contains(&bytes));
    let original = workload(&shape, bytes);
    let digest = format!("{:x}", Sha256::digest(original.as_bytes()));
    SOURCE.with(|s| s.replace(original));

    let size = Size::new(px(800.0), px(600.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let mut m = Mounted::default();
    let start = Instant::now();
    core.mount_root(&Root::new::<ViewportFixture>(|| ()));
    m.flush(&mut core);
    let mount_us = start.elapsed().as_micros();
    let (source, gate) = OWNER.with(|slot| slot.take().unwrap());
    let session = gate.session();
    let blocks = session.state().doc().child_count();
    let single = shape == "long";
    if single {
        assert_eq!(blocks, 1);
    } else {
        assert!(blocks > 300, "no cross-block thumb for {blocks} blocks");
    }
    let revision = source.snapshot().unwrap().revision;
    let initial = session.state().selection().clone();
    let input = m.input.unwrap();
    let receiver = m.receiver;
    let outer = if single {
        assert_eq!(receiver, None);
        assert_eq!(m.scrolls.len(), 1);
        *m.scrolls.iter().next().unwrap()
    } else {
        m.parents[&receiver.expect("windowed editor")]
    };
    assert!(m.scrolls.contains(&outer));
    m.scroll = Some(outer);
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    m.flush(&mut core);
    let check = |core: &Core<ApproxTextEngine>, m: &Mounted| {
        assert_eq!(m.receiver, receiver);
        assert_eq!(m.input, Some(input));
        assert!(m.viewport.nodes.contains(&input) && core.measure(input).is_some());
        assert!(session.is_focused() && !session.composing());
        let state = session.state();
        assert_eq!(
            (state.selection().anchor(), state.selection().head()),
            (initial.anchor(), initial.head())
        );
        assert_eq!(source.snapshot().unwrap().revision, revision);
        // The harness is outside Core's reactive scope between flushes.
        // Inspect the same Store directly without subscribing the test thread.
        source.inspect(|store, view| {
            let doc = store.view(view).unwrap().doc;
            assert_eq!(store.history_depth(doc).unwrap(), (0, 0));
            let bytes = store.snapshot(doc).unwrap().body.to_utf8();
            SOURCE.with(|s| assert!(bytes == s.borrow().as_bytes()));
        });
    };
    check(&core, &m);
    sample(&core, &m, "head", [true, single]);
    if !single {
        m.event(&mut core, "thumbBegin", json!([1]));
    }
    let mut moves = Vec::new();
    for (fraction, pending, phase) in [(1.0_f32, "to_tail", "tail"), (0.0, "to_head", "return")] {
        let start = Instant::now();
        if single {
            // The unwindowed editor has no thumb receiver. Scroll its actual
            // outer container, then measure the same long text's page box.
            let max = (m.content[&outer].height - m.frames[&outer].size.height).0;
            assert!(max > 600.0);
            let offset = fraction * max;
            core.set_scroll_offset(outer, Point::new(px(0.0), px(offset)), 0);
            m.flush(&mut core);
            let apply_us = start.elapsed().as_micros();
            assert!(m.requests.is_empty());
            check(&core, &m);
            sample(&core, &m, phase, [true, true]);
            moves.push(json!({"fraction":fraction,"offset":offset,"apply_us":apply_us}));
            continue;
        }
        m.event(&mut core, "thumbTarget", json!([1, fraction]));
        m.flush(&mut core);
        let prepare_us = start.elapsed().as_micros();
        assert!(m.requests.is_empty());
        sample(&core, &m, pending, [true, true]);
        check(&core, &m);
        let start = Instant::now();
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        m.flush(&mut core);
        let [(node, 1, ticket, requested)] = m.requests[..] else {
            panic!("expected one fenced request: {:?}", m.requests)
        };
        assert_eq!((Some(node), requested), (receiver, fraction));
        m.requests.clear();
        let max = (m.content[&outer].height - m.frames[&outer].size.height).0;
        assert!(max > 600.0);
        let offset = requested * max;
        core.set_scroll_offset(outer, Point::new(px(0.0), px(offset)), 0);
        m.event(&mut core, "thumbApplied", json!([1, ticket, offset]));
        m.flush(&mut core);
        let apply_us = start.elapsed().as_micros();
        check(&core, &m);
        sample(&core, &m, phase, [fraction == 0.0, fraction == 1.0]);
        moves.push(json!({
            "fraction":fraction, "ticket":ticket, "offset":offset,
            "prepare_us":prepare_us, "apply_us":apply_us,
        }));
    }
    let t = &m.viewport;
    eprintln!(
        "VIEWPORT_RESULT {}",
        json!({
            "shape":shape, "bytes":bytes, "sha256":digest, "blocks":blocks, "mount_us":mount_us,
            "moves":moves, "input":input, "receiver":receiver, "revision":revision,
            "selection":[initial.anchor(), initial.head()], "history":[0,0],
            "peak_nodes":t.peak_nodes, "peak_texts":t.peak_text, "creates":t.creates,
            "deletes":t.deletes, "text_updates":t.text_updates, "text_payload_bytes":t.text_bytes,
        })
    );
}
