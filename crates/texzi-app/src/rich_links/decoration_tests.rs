//! Compare the mounted model with the same plugin on a cold document.
//! Counts describe decorations only, never the Store or a displayed frame.
use super::*;
use nsh_base::{editor::ExternalDocument, rich_editor::state::EditorStateConfig};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Work {
    nodes: usize,
    bytes: usize,
    pairs: usize,
}

thread_local! {
    static WORK: Cell<Work> = const { Cell::new(Work { nodes: 0, bytes: 0, pairs: 0 }) };
}

pub(super) fn compared() {
    let mut work = WORK.get();
    work.pairs += 1;
    WORK.set(work);
}

pub(super) fn scanned(bytes: usize) {
    let mut work = WORK.get();
    work.bytes += bytes;
    WORK.set(work);
}

pub(super) fn visited() {
    let mut work = WORK.get();
    work.nodes += 1;
    WORK.set(work);
}

fn links() -> Plugin {
    plugin(
        |_| panic!("decorations opened a link"),
        |_| true,
        |_, _, target| Some(target),
    )
}

fn observe(plugin: &Plugin, state: &EditorState) -> (DecorationSet, Work, u128) {
    WORK.set(Work::default());
    let start = Instant::now();
    let set = plugin.decorations(state).unwrap();
    (set, WORK.take(), start.elapsed().as_nanos())
}

fn model(content: Value) -> EditorState {
    let manager = crate::rich_projection::manager();
    let schema = manager.schema();
    let doc = Node::from_json(schema, &json!({"type":"doc","content":content})).unwrap();
    EditorState::create(EditorStateConfig::new(schema.clone()).doc(doc)).unwrap()
}

fn insert(state: &EditorState, at: usize, text: &str) -> EditorState {
    let mut tr = state.tr();
    tr.insert_text(text, Some(at), Some(at));
    let next = state.apply(tr).unwrap();
    assert!(!next.doc().ptr_eq(state.doc()));
    next
}

#[test]
fn last_host_letter_across_marks_and_neighbor_utf16_shift_match_full_scan() {
    let baseline = model(json!([
        {"type":"paragraph","content":[{"type":"text","text":"前😀"}]},
        {"type":"paragraph","content":[
            {"type":"text","text":"https:"},
            {"type":"text","text":"//","marks":[{"type":"bold"}]}]},
        {"type":"paragraph","content":[{"type":"text","text":"后"}]}
    ]));
    let live = links();
    assert!(observe(&live, &baseline).0.is_empty());
    let start = baseline.doc().child(0).node_size() + 1;
    let after = insert(&baseline, start + 8, "a");
    let (set, work, _) = observe(&live, &after);
    assert_eq!(set, observe(&links(), &after).0);
    let spans = set.find(None, None);
    assert_eq!(spans.len(), 1);
    assert_eq!((spans[0].from, spans[0].to), (start, start + 9));
    assert_eq!(target_at(after.doc(), start + 4).unwrap().href, "https://a");
    let shifted = insert(&after, 2, "𠀀");
    let (moved, rescan, _) = observe(&live, &shifted);
    assert_eq!(moved, observe(&links(), &shifted).0);
    assert_eq!(moved.find(None, None)[0].from, start + 2);
    // A link keeps its place in a block that only moved.
    assert_eq!(rescan.nodes, 1);
    assert_eq!(observe(&live, &shifted).1, Work::default());
    assert_eq!(
        work,
        Work {
            nodes: 1,
            bytes: 9,
            // The changed one from both sides.
            pairs: 4
        }
    );
}

#[test]
fn suppressed_or_unresolved_explicit_mark_is_not_a_link_free_document() {
    for deny_at_source in [false, true] {
        let enabled = Arc::new(AtomicBool::new(false));
        let can = enabled.clone();
        let source = enabled.clone();
        let live = plugin(
            |_| panic!("open"),
            move |_| deny_at_source || can.load(Ordering::Relaxed),
            move |_, _, target| {
                (!deny_at_source || source.load(Ordering::Relaxed)).then_some(target)
            },
        );
        let before = model(json!([
            {"type":"paragraph","content":[{"type":"text","text":"front"}]},
            {"type":"paragraph","content":[{"type":"text","text":"site",
              "marks":[{"type":"link","attrs":{"href":"https://target.test"}}]}]}
        ]));
        assert!(observe(&live, &before).0.is_empty());
        enabled.store(true, Ordering::Relaxed);
        let after = insert(&before, 2, "e");
        assert!(before.doc().child(1).ptr_eq(after.doc().child(1)));
        let (set, work, _) = observe(&live, &after);
        assert_eq!(work.nodes, 2);
        assert_eq!(set, observe(&links(), &after).0);
        assert_eq!(set.find(None, None).len(), 1);
    }
}

#[test]
fn a_second_changed_sibling_structure_or_view_cannot_reuse_a_negative_result() {
    let before = model(json!([
        {"type":"paragraph","content":[{"type":"text","text":"alpha"}]},
        {"type":"paragraph","content":[{"type":"text","text":"https://"}]}
    ]));
    let left = links();
    let right = links();
    assert!(observe(&left, &before).0.is_empty());
    let mid = insert(&before, 2, "X");
    let after = insert(&mid, mid.doc().content().size() - 1, "b");
    let (set, work, _) = observe(&left, &after);
    assert_eq!(work.nodes, 2);
    assert_eq!(set.find(None, None).len(), 1);
    assert_eq!(set, observe(&links(), &after).0);
    assert_eq!(observe(&right, &mid).1.nodes, 2);
    assert_eq!(observe(&left, &after).1, Work::default());
    let mut split = mid.tr();
    split.split(2, 1, None).unwrap();
    let split = mid.apply(split).unwrap();
    let (current, work, _) = observe(&right, &split);
    // The two halves; the paragraph below did not change.
    assert_eq!(work.nodes, 2);
    assert_eq!(current, observe(&links(), &split).0);
}

#[test]
fn sibling_views_track_authored_links_through_insert_undo_and_redo() {
    use crate::{editor_owner::NativeView, rich_owner::ModeGate};
    use nsh_base::rich_editor::state::{TextSelection, TransactionOrigin};

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture("word\r\n\r\n[site](https://target.test)\n");
    let left = ModeGate::new(source.clone(), source.sibling().unwrap());
    let right = ModeGate::new(source.sibling_source().unwrap(), source.sibling().unwrap());
    left.to_rich();
    right.to_rich();
    let plugins = [links(), links()];
    let check = |word: &str| {
        assert_eq!(
            source.current_body().unwrap().to_utf8(),
            format!("{word}\r\n\r\n[site](https://target.test)\n").as_bytes()
        );
        for (gate, plugin) in [&left, &right].into_iter().zip(&plugins) {
            let state = gate.session().state();
            let set = observe(plugin, &state).0;
            assert_eq!(set, observe(&links(), &state).0);
            let from = word.encode_utf16().count() + 3;
            let spans = set.find(None, None);
            assert_eq!(spans.len(), 1);
            assert_eq!((spans[0].from, spans[0].to), (from, from + 4));
            assert_eq!(
                target_at(state.doc(), from).unwrap().href,
                "https://target.test"
            );
        }
    };
    check("word");
    let session = left.session();
    let state = session.state();
    let mut select = state.tr();
    select.set_selection(TextSelection::create(state.doc(), 3, None));
    session.dispatch(select).unwrap();
    let mut tr = session.state().tr();
    tr.insert_text("X", None, None);
    tr.set_origin(TransactionOrigin::Input);
    session.dispatch(tr).unwrap();
    check("woXrd");
    left.shell_history(true).unwrap();
    check("word");
    left.shell_history(false).unwrap();
    check("woXrd");
}

#[test]
fn last_root_only_lives_as_long_as_its_plugin() {
    let live = links();
    let visit = |label: &str| {
        let state = model(json!([{"type":"paragraph","content":[{"type":"text","text":label}]}]));
        let weak = Arc::downgrade(state.doc().child(0).child(0).text_arc().unwrap());
        assert!(observe(&live, &state).0.is_empty());
        weak
    };
    let first = visit("first");
    assert!(first.upgrade().is_some());
    let second = visit("second");
    assert!(first.upgrade().is_none());
    assert!(second.upgrade().is_some());
    drop(live);
    assert!(second.upgrade().is_none());
}

#[test]
#[ignore = "explicit #129 short document, ten mounted keys, saves, cold reads and history"]
fn mounted_link_work_matches_cold_decorations_at_every_revision() {
    use sha2::{Digest, Sha256};
    const WORDS: [&str; 11] = ["", "X", "", "A", "AB", "ABC", "ABCD", "ABC", "AB", "A", ""];
    const AT: usize = 34;
    thread_local! {
        static LIVE: RefCell<Option<Plugin>> = const { RefCell::new(None) };
    }
    fn original() -> String {
        format!("中文 English 😀 | 0123456789 {}\n\n", "x".repeat(24)).repeat(20_000)
    }
    let raw = original();
    assert_eq!(
        format!("{:x}", Sha256::digest(raw.as_bytes())),
        "49094af107c5bd8078ec1c02f854ea840c3e5173bc8d7c8542c20fcc2fe3596c"
    );
    let mut steps = Vec::new();
    for (i, pair) in WORDS.windows(2).enumerate() {
        let mut step = if let Some(text) = pair[1].strip_prefix(pair[0]) {
            json!({"text":text})
        } else {
            json!({"key":"backspace"})
        };
        step["ownUndo"] = true.into();
        step["save"] = matches!(i + 1, 6 | 10).into();
        steps.push(step);
    }
    let case = json!({
        "id":"link-work", "source":raw, "caretByte":AT,
        "exactKeySequence":true, "steps":steps, "final":raw
    });
    LIVE.set(Some(links()));
    crate::quiet_input_tests::run_observed_case(
        &case,
        "\n",
        nsh_core::platform::Os::Windows,
        Some(|_, gate, step, full| {
            let state = gate.session().state();
            let live = LIVE.with_borrow(|p| p.as_ref().unwrap().clone());
            let cold = links();
            let (old, new) = if step % 2 == 0 {
                (observe(&cold, &state), observe(&live, &state))
            } else {
                let actual = observe(&live, &state);
                (observe(&cold, &state), actual)
            };
            let view = gate.selection_view();
            let snap = view.snapshot().unwrap();
            eprintln!(
                "LINK_WORK step={step} revision={} bytes={} cold_nodes={} cold_bytes={} live_nodes={} live_bytes={} pairs={} cold_ns={} live_ns={}",
                snap.revision,
                snap.rope.len_bytes(),
                old.1.nodes,
                old.1.bytes,
                new.1.nodes,
                new.1.bytes,
                new.1.pairs,
                old.2,
                new.2
            );
            assert_eq!(old.0, new.0);
            assert!(new.0.is_empty());
            assert_eq!(observe(&live, &state).1, Work::default());
            if let Some(word) = WORDS.get(step) {
                let at = AT + word.len();
                let mut expected = original();
                expected.insert_str(AT, word);
                assert!(view.current_body().unwrap().to_utf8() == expected.as_bytes());
                assert_eq!(snap.selections.ranges, [(at, at)]);
                assert_eq!(snap.revision, step as u64);
                assert_eq!(full, 0);
                assert_eq!(
                    old.1,
                    Work {
                        nodes: 20_001,
                        pairs: 0,
                        bytes: 1_140_000 + word.len()
                    }
                );
                if step != 0 {
                    assert_eq!(
                        new.1,
                        Work {
                            nodes: 1,
                            pairs: 20_001,
                            bytes: 57 + word.len()
                        }
                    );
                }
                view.fence();
            }
        }),
    );
    drop(LIVE.take());
}
