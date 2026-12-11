//! Owner regressions for the old heading-target sequence. These fixtures do
//! not reproduce a pointer gesture or claim the old GUI target was correct.
use crate::{editor_owner::NativeView, rich_owner::ModeGate, rich_projection::Projection};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::state::{KeyEvent, TextSelection, Transaction, TransactionOrigin},
};
use nsh_core::prelude::*;
use std::rc::Rc;

#[path = "rich_edit_fidelity_tests.rs"]
mod rich_edit_fidelity;

const NEIGHBOR: &str = "a &amp; b \\*转义\\*";
const ORIGINAL: &str = "# 中文标题\na &amp; b \\*转义\\*";

#[derive(Debug, PartialEq, Eq)]
struct ExactBody {
    bytes: Vec<u8>,
    token: texzi_document::StateToken,
    eols: Vec<texzi_document::Eol>,
    profile: texzi_document::Profile,
    origins: String,
    dirty: bool,
}
fn exact(source: &NativeView) -> ExactBody {
    source.inspect(|store, view| {
        let doc = store.view(view).unwrap().doc;
        let s = store.snapshot(doc).unwrap();
        ExactBody {
            bytes: s.body.to_utf8(),
            token: s.token,
            eols: s.body.eols(),
            profile: s.body.profile,
            origins: format!("{:?}", s.body.origins()),
            dirty: store.dirty(doc).unwrap(),
        }
    })
}
fn depth(source: &NativeView) -> (usize, usize) {
    source.inspect(|store, view| store.history_depth(store.view(view).unwrap().doc).unwrap())
}
fn setup(raw: &str) -> (Rc<NativeView>, Rc<NativeView>, Rc<ModeGate>) {
    let source = NativeView::fixture(raw);
    let rich = source.sibling().unwrap();
    let gate = ModeGate::new(source.clone(), rich.clone());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "prepare rich: {}", gate.status.get());
    (source, rich, gate)
}
fn check(
    source: &NativeView,
    rich: &NativeView,
    gate: &ModeGate,
    step: &str,
    raw: &str,
    position: usize,
    source_byte: usize,
) {
    let state = gate.session().state();
    let native = rich.snapshot().unwrap();
    let actual = source.snapshot().unwrap();
    eprintln!(
        "heading step={step} status={:?} revision={} rich_selection={:?} source_selection={:?} history={:?} source={:?}",
        gate.status.get(),
        actual.revision,
        state.selection().to_json(),
        native.selections,
        depth(source),
        actual.rope.to_string()
    );
    assert!(
        gate.status.get().is_empty(),
        "{step}: Owner rejected: {}",
        gate.status.get()
    );
    assert_eq!(
        exact(source).bytes,
        raw.as_bytes(),
        "{step}: authoritative source bytes"
    );
    assert!(
        exact(source).bytes.ends_with(NEIGHBOR.as_bytes()),
        "{step}: entity/escape neighbor bytes must be retained"
    );
    assert_eq!(
        (state.selection().anchor(), state.selection().head()),
        (position, position),
        "{step}: actual rich selection"
    );
    let p = Projection::parse(state.schema(), actual.rope.to_string()).unwrap();
    assert_eq!(
        &p.doc,
        state.doc(),
        "{step}: current session matches authoritative source projection"
    );
    assert_eq!(
        p.source_position(position),
        Some(source_byte),
        "{step}: exact rich/source coordinate"
    );
    assert_eq!(
        native.selections.ranges,
        vec![(source_byte, source_byte)],
        "{step}: actual rich NativeView selection"
    );
    assert_eq!(native.revision, actual.revision);
}
fn select(
    source: &NativeView,
    rich: &NativeView,
    gate: &ModeGate,
    position: usize,
    source_byte: usize,
) {
    let before = exact(source);
    let revision = source.snapshot().unwrap().revision;
    let history = depth(source);
    let state = gate.session().state();
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(state.doc(), position, None));
    gate.session().dispatch(tr).unwrap();
    assert!(
        gate.status.get().is_empty(),
        "select {position}: {}",
        gate.status.get()
    );
    assert_eq!(exact(source), before);
    assert_eq!(source.snapshot().unwrap().revision, revision);
    assert_eq!(depth(source), history);
    assert_eq!(
        rich.snapshot().unwrap().selections.ranges,
        vec![(source_byte, source_byte)]
    );
}
fn publish(source: &NativeView, gate: &ModeGate, step: &str, tr: Transaction, revision_delta: u64) {
    assert!(
        gate.status.get().is_empty(),
        "{step}: previous Owner error: {}",
        gate.status.get()
    );
    let before = source.snapshot().unwrap();
    let state = gate.session().state();
    let projection = Projection::parse(state.schema(), before.rope.to_string()).unwrap();
    let planned = projection.transaction_edits(tr.doc(), std::slice::from_ref(&tr));
    eprintln!(
        "heading attempt step={step} from={:?} to={:?} inputRule={:?} source_patch={planned:?}",
        state.selection().to_json(),
        tr.selection().to_json(),
        tr.get_meta("inputRule$")
    );
    // Always invoke the real Owner, even when this read-only diagnostic sees
    // a bridge failure. A dispatcher Ok alone cannot count as acceptance.
    gate.session().dispatch(tr).unwrap();
    eprintln!(
        "heading receipt step={step} owner_status={:?} revision={} history={:?}",
        gate.status.get(),
        source.snapshot().unwrap().revision,
        depth(source)
    );
    assert!(
        gate.status.get().is_empty(),
        "{step}: actual Owner rejection: {}",
        gate.status.get()
    );
    assert_eq!(
        source.snapshot().unwrap().revision,
        before.revision + revision_delta,
        "{step}: only the expected Store transactions may publish"
    );
    let neighbor = projection.source.find(NEIGHBOR).unwrap();
    for (range, _) in planned.unwrap_or_else(|error| {
        panic!("{step}: source plan failed although Owner accepted: {error}")
    }) {
        assert!(
            range.end <= neighbor,
            "{step}: source patch {range:?} crossed unchanged entity/escape paragraph at {neighbor}"
        );
    }
}
fn input(source: &NativeView, gate: &ModeGate, step: &str, text: &str, revision_delta: u64) {
    let state = gate.session().state();
    let (from, to) = (state.selection().from(), state.selection().to());
    let mut made = None;
    let handled = state
        .plugins()
        .iter()
        .any(|plugin| plugin.handle_text_input(&state, from, to, text, &mut |tr| made = Some(tr)));
    let tr = if handled {
        made.expect("installed input rule handled without a transaction")
    } else {
        let mut tr = state.tr();
        tr.insert_text(text, Some(from), Some(to));
        tr.set_origin(TransactionOrigin::Input);
        tr
    };
    publish(source, gate, step, tr, revision_delta);
}
fn enter(source: &NativeView, gate: &ModeGate) {
    let state = gate.session().state();
    let event = KeyEvent::new("Enter");
    let mut made = None;
    let handled = state
        .plugins()
        .iter()
        .any(|plugin| plugin.handle_key_down(&state, &event, &mut |tr| made = Some(tr)));
    assert!(handled, "installed Enter was not handled");
    publish(
        source,
        gate,
        "installed Enter",
        made.expect("installed Enter handled without a transaction"),
        1,
    );
}
fn assert_format_undo(
    source: &NativeView,
    rich: &NativeView,
    gate: &ModeGate,
    typed: &str,
    typed_position: usize,
    typed_byte: usize,
    formatted: &str,
    position: usize,
    source_byte: usize,
) {
    let converted = exact(source);
    let converted_depth = depth(source);
    let revision = source.snapshot().unwrap().revision;
    gate.shell_history(true).unwrap();
    check(
        source,
        rich,
        gate,
        "Undo formatting restores accepted trigger-space input",
        typed,
        typed_position,
        typed_byte,
    );
    assert_eq!(source.snapshot().unwrap().revision, revision + 1);
    assert_eq!(depth(source), (converted_depth.0 - 1, 1));
    let actual_typed = exact(source);
    gate.shell_history(false).unwrap();
    check(
        source,
        rich,
        gate,
        "Redo formatting",
        formatted,
        position,
        source_byte,
    );
    assert_eq!(
        exact(source),
        converted,
        "Redo restores exact converted token/profile/EOL/provenance/dirty"
    );
    assert_eq!(depth(source), converted_depth);
    gate.to_source();
    assert!(!gate.rich_mode.get());
    gate.shell_history(true).unwrap();
    assert_eq!(
        exact(source),
        actual_typed,
        "Source Undo reaches the same accepted typing state"
    );
    assert_eq!(
        source.snapshot().unwrap().selections.ranges,
        vec![(typed_byte, typed_byte)]
    );
    gate.shell_history(false).unwrap();
    assert_eq!(
        exact(source),
        converted,
        "Source Redo uses the same history"
    );
}

#[test]
fn old_heading_target_sequence_types_each_hash_inside_the_right_heading_fragment() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    assert_eq!(
        ORIGINAL.len(),
        35,
        "single backslash before each literal star in the original fixture"
    );
    let (source, rich, gate) = setup(ORIGINAL);
    let p = Projection::parse(
        gate.session().state().schema(),
        source.snapshot().unwrap().rope.to_string(),
    )
    .unwrap();
    assert_eq!(p.source_position(1), Some(2));
    assert_eq!(p.source_position(5), Some(14));
    assert_eq!(p.source_position(17), Some(35));
    select(&source, &rich, &gate, 1, 2);
    input(&source, &gate, "乙 at original heading start", "乙", 1);
    check(
        &source,
        &rich,
        &gate,
        "乙",
        "# 乙中文标题\na &amp; b \\*转义\\*",
        2,
        5,
    );
    enter(&source, &gate);
    check(
        &source,
        &rich,
        &gate,
        "split heading after 乙",
        "# 乙\n\n# 中文标题\na &amp; b \\*转义\\*",
        4,
        9,
    );
    assert_eq!(
        gate.session().state().doc().child(1).ty().name(),
        "heading",
        "the right fragment remains a heading, not a paragraph"
    );
    for (step, raw, position, source_byte) in [
        ("hash 1", "# 乙\n\n# #中文标题\na &amp; b \\*转义\\*", 5, 10),
        (
            "hash 2",
            "# 乙\n\n# ##中文标题\na &amp; b \\*转义\\*",
            6,
            11,
        ),
        (
            "hash 3",
            "# 乙\n\n# ###中文标题\na &amp; b \\*转义\\*",
            7,
            12,
        ),
    ] {
        input(&source, &gate, step, "#", 1);
        check(&source, &rich, &gate, step, raw, position, source_byte);
    }
    input(
        &source,
        &gate,
        "trigger space inside existing heading",
        " ",
        2,
    );
    let formatted = "# 乙\n\n### 中文标题\na &amp; b \\*转义\\*";
    check(
        &source,
        &rich,
        &gate,
        "converted existing heading",
        formatted,
        4,
        11,
    );
    assert_eq!(
        gate.session().state().doc().child(1).attrs()["level"],
        serde_json::json!(3)
    );
    assert_format_undo(
        &source,
        &rich,
        &gate,
        "# 乙\n\n# ### 中文标题\na &amp; b \\*转义\\*",
        8,
        13,
        formatted,
        4,
        11,
    );
}

#[test]
fn paragraph_heading_input_control_keeps_entity_neighbor_and_separate_format_undo() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let raw = "# 中文标题\n\n\n\na &amp; b \\*转义\\*";
    let (source, rich, gate) = setup(raw);
    select(&source, &rich, &gate, 7, 16);
    for (step, raw, position, source_byte) in [
        (
            "paragraph hash 1",
            "# 中文标题\n\n\\#\n\na &amp; b \\*转义\\*",
            8,
            18,
        ),
        (
            "paragraph hash 2",
            "# 中文标题\n\n\\##\n\na &amp; b \\*转义\\*",
            9,
            19,
        ),
        (
            "paragraph hash 3",
            "# 中文标题\n\n\\###\n\na &amp; b \\*转义\\*",
            10,
            20,
        ),
    ] {
        input(&source, &gate, step, "#", 1);
        check(&source, &rich, &gate, step, raw, position, source_byte);
    }
    input(&source, &gate, "paragraph trigger space", " ", 2);
    let formatted = "# 中文标题\n\n### \n\na &amp; b \\*转义\\*";
    check(
        &source,
        &rich,
        &gate,
        "paragraph converted",
        formatted,
        7,
        20,
    );
    assert_eq!(
        gate.session().state().doc().child(1).attrs()["level"],
        serde_json::json!(3)
    );
    assert_format_undo(
        &source,
        &rich,
        &gate,
        "# 中文标题\n\n\\###&#32;\n\na &amp; b \\*转义\\*",
        11,
        25,
        formatted,
        7,
        20,
    );
}

#[test]
fn enter_at_chinese_heading_end_creates_room_for_h3_before_entity_paragraph() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let (source, rich, gate) = setup(ORIGINAL);
    select(&source, &rich, &gate, 5, 14);
    enter(&source, &gate);
    let initial_gap = "# 中文标题\n\n\n\na &amp; b \\*转义\\*";
    check(
        &source,
        &rich,
        &gate,
        "empty paragraph below H1",
        initial_gap,
        7,
        16,
    );
    for _ in 0..3 {
        input(&source, &gate, "hash in new paragraph", "#", 1);
    }
    input(&source, &gate, "heading trigger", " ", 2);
    input(&source, &gate, "H3 title", "新标题", 1);
    let raw = "# 中文标题\n\n### 新标题\n\na &amp; b \\*转义\\*";
    check(&source, &rich, &gate, "H3 below H1", raw, 10, 29);
    assert_eq!(
        gate.session().state().doc().child(1).attrs()["level"],
        serde_json::json!(3)
    );
}

struct HeadingKeySample {
    body: ExactBody,
    status: String,
    state: nsh_base::rich_editor::state::EditorState,
    source_selection: nsh_base::editor::ExternalSelections,
    history: (usize, usize),
}

thread_local! {
    static HEADING_KEY_CASE: std::cell::Cell<(&'static str, &'static str)> =
        const { std::cell::Cell::new(("", "")) };
    static HEADING_KEY_SAMPLE: std::cell::RefCell<Option<HeadingKeySample>> =
        const { std::cell::RefCell::new(None) };
}

#[component]
fn HeadingKeyFixture() -> impl IntoElement {
    let (raw, clear) = HEADING_KEY_CASE.get();
    let (source, rich, gate) = setup(raw);
    let state = gate.session().state();
    let mut base = 0;
    let heading = state
        .doc()
        .content()
        .iter()
        .find(|block| {
            if block.ty().name() == "heading" {
                return true;
            }
            base += block.node_size();
            false
        })
        .unwrap();
    let start = base + 1;
    let end = start + heading.content().size();
    let mut select = state.tr();
    let initial = if clear == "backspace" { end } else { start };
    select.set_selection(TextSelection::create(
        state.doc(),
        if clear == "cross-block" {
            start + 1
        } else {
            initial
        },
        match clear {
            "selection" => Some(end),
            "cross-block" => Some(end + 3),
            _ => None,
        },
    ));
    gate.session().dispatch(select).unwrap();
    let session = gate.session();
    on_key("f7", move |_| {
        assert!(gate.session().is_focused());
        HEADING_KEY_SAMPLE.with(|slot| {
            slot.replace(Some(HeadingKeySample {
                body: exact(&source),
                state: gate.session().state(),
                status: gate.status.get(),
                source_selection: rich.snapshot().unwrap().selections,
                history: depth(&source),
            }))
        });
    });
    nsh_base::rich_editor::view::rich_editor()
        .editor(session)
        .classes(crate::app::rich_classes())
        .size_full()
}

#[derive(Default)]
struct HeadingKeys {
    input: Option<nsh_core::NodeId>,
    keys: Option<std::sync::Arc<nsh_core::keymap::Keymap>>,
}

impl HeadingKeys {
    fn drive(&mut self, core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>) {
        use nsh_core::{MountItem, ViewKind};
        for _ in 0..8 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.input = Some(id),
                        _ => {}
                    }
                }
            }
        }
    }

    fn press(&mut self, core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>, name: &str) {
        use nsh_core::{EventKind, EventPayload, PayloadValue, ROOT_ID, keymap::Keystroke};
        let stroke = Keystroke::parse_with(name, false).unwrap();
        let binding = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64)),
        ));
        self.drive(core);
    }
}

#[test]
fn heading_deletion_keys_publish_the_empty_heading_boundary_transaction() {
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload,
        element::{Environment, Root},
        platform::Os,
    };
    let cases = [
        ("start", "# 标题\n\n后文", "backspace", "backspace"),
        (
            "middle-prev",
            "前文\n\n# 标题\n\n后文",
            "backspace",
            "backspace",
        ),
        ("middle-next", "前文\n\n# 标题\n\n后文", "delete", "delete"),
        ("end", "前文\n\n# 标题", "selection", "delete"),
        ("start-single", "# 标题\n后文", "backspace", "backspace"),
        (
            "middle-single",
            "前文\n# 标题\n后文",
            "backspace",
            "backspace",
        ),
        (
            "closing-ATX",
            "# 标题 ###\n\n## 保留",
            "selection",
            "backspace",
        ),
        ("empty-tight-enter", "#\n\n后文", "empty", "enter"),
        ("empty-spaced-backspace", "# \n\n后文", "empty", "backspace"),
        ("empty-tight-delete", "#\n\n后文", "empty", "delete"),
        ("empty-spaced-delete", "# \n\n后文", "empty", "delete"),
        ("setext-1", "标题\n====\n\n保留", "selection", "delete"),
        ("setext-2", "标题\n----\n\n保留", "selection", "backspace"),
        (
            "end-with-terminal",
            "前文\n\n# 标题\n",
            "selection",
            "backspace",
        ),
        ("only-Backspace", "# 标题", "selection", "backspace"),
        ("only-Delete", "# 标题", "selection", "delete"),
        (
            "same-adjacent",
            "前文\n\n# \n\n#  \n\n后文",
            "empty",
            "backspace",
        ),
        (
            "opaque-next",
            "前文\n\n# 标题\n\n<div>原样保留</div>",
            "selection",
            "backspace",
        ),
        (
            "cross-block",
            "# 标题\n\n后文\n\n保留",
            "cross-block",
            "delete",
        ),
    ];
    let expected = [
        ("\n\n后文", 1, 0),
        ("前文\n\n后文", 3, 6),
        ("前文\n\n后文", 5, 8),
        ("前文", 3, 6),
        ("\n\n后文", 1, 0),
        ("前文\n\n后文", 3, 6),
        ("\n\n## 保留", 1, 0),
        ("#\n\n\n\n后文", 3, 3),
        ("\n\n后文", 1, 0),
        ("后文", 1, 0),
        ("后文", 1, 0),
        ("保留", 1, 0),
        ("\n\n保留", 1, 0),
        ("前文\n", 3, 6),
        ("", 1, 0),
        ("", 1, 0),
        ("前文\n\n#  \n\n后文", 3, 6),
        ("前文\n\n<div>原样保留</div>", 3, 6),
        ("# 标文\n\n保留", 2, 5),
    ];
    assert_eq!(cases.len(), expected.len());
    let mut failed = Vec::new();
    for ((case, raw, clear, boundary), (expected, caret, source_byte)) in
        cases.into_iter().zip(expected)
    {
        let size = Size::new(px(640.0), px(450.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        core.set_environment(environment);
        HEADING_KEY_CASE.set((raw, clear));
        core.mount_root(&Root::new::<HeadingKeyFixture>(|| ()));
        let mut keys = HeadingKeys::default();
        keys.drive(&mut core);
        assert!(core.component_event(keys.input.unwrap(), EventKind::Focus, &EventPayload::None));
        keys.drive(&mut core);
        let sequence = match clear {
            "empty" | "cross-block" => vec![boundary],
            "selection" => vec!["delete", boundary],
            _ => vec![clear, clear, boundary],
        };
        let mut committed = 0;
        for (index, name) in sequence.iter().enumerate() {
            keys.press(&mut core, name);
            keys.press(&mut core, "f7");
            let actual = HEADING_KEY_SAMPLE.with(|slot| slot.borrow_mut().take().unwrap());
            let raw = std::str::from_utf8(&actual.body.bytes).unwrap();
            let pos = actual.state.selection().anchor();
            let last = index + 1 == sequence.len();
            if !(case.starts_with("only-") && last) {
                committed += 1;
            }
            eprintln!(
                "{case}/{name}: status={:?}, source={raw:?}, caret={pos}, source_selection={:?}, history={:?}",
                actual.status, actual.source_selection, actual.history
            );
            if !actual.status.is_empty() {
                failed.push(format!("{case}/{name}: {}", actual.status));
                break;
            }
            assert_eq!(actual.history, (committed, 0), "{case}/{name}");
            assert!(actual.body.dirty, "{case}/{name}");
            let projection = Projection::parse(actual.state.schema(), raw.to_owned()).unwrap();
            assert_eq!(&projection.doc, actual.state.doc(), "{case}/{name}");
            assert_eq!(actual.state.selection().head(), pos, "{case}/{name}");
            if last {
                assert_eq!(raw, expected, "{case}");
                assert_eq!(pos, caret, "{case}");
                assert_eq!(
                    actual.source_selection.ranges,
                    [(source_byte, source_byte)],
                    "{case}"
                );
            } else {
                match case {
                    "closing-ATX" => assert_eq!(raw, "#  ###\n\n## 保留"),
                    "setext-1" => assert_eq!(raw, "# \n\n保留"),
                    "setext-2" => assert_eq!(raw, "## \n\n保留"),
                    _ => {}
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn heading_body_deletion_keeps_authored_delimiters_when_saved_and_reopened() {
    use serde_json::json;

    let tail = "\n\n邻 __Keep__ &amp; [文](x.md)";
    let at = |key: &str, path: &str, offset: usize| json!({"key": key, "path": path, "offset": offset, "ownUndo": true, "save": true});
    let cases = [
        (
            "backspace-into-heading",
            "# 标题 ###\n\n正|文 __未变__",
            vec![
                at("backspace", "doc/paragraph", 0),
                at("backspace", "doc/heading", 2),
                at("backspace", "doc/heading", 1),
            ],
            "# 标文 __未变__ ###",
        ),
        (
            "delete-into-body",
            "## 标题| ##\n\n正文 __未变__",
            vec![
                at("delete", "doc/heading", 2),
                at("delete", "doc/heading", 2),
            ],
            "## 标题文 __未变__ ##",
        ),
        (
            "select-across-heading-body",
            "## 标‹题 ##\n\n正›文 __未变__",
            vec![at("delete", "doc/heading", 1)],
            "## 标文 __未变__ ##",
        ),
        (
            "delete-entire-heading-then-body",
            "# |标题 ###\n\n正文 __未变__",
            vec![
                at("delete", "doc/heading", 0),
                at("delete", "doc/heading", 0),
                at("delete", "doc/paragraph", 0),
                at("delete", "doc/paragraph", 0),
            ],
            "文 __未变__",
        ),
        (
            "backspace-into-setext",
            "标题\n=====\n\n|正文 __未变__",
            vec![at("backspace", "doc/heading", 2)],
            "标题正文 __未变__\n=====",
        ),
    ];
    for (id, source, steps, expected) in cases {
        let case = json!({"id": id, "source": format!("{source}{tail}"), "steps": steps,
            "final": format!("{expected}{tail}"), "requiresEdit": true, "bom": true});
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }
    // Different line endings on either side of the edit make it possible to
    // detect regeneration of the untouched block even after the model agrees.
    let mixed = json!({"id": "author-mixed-heading-body", "source": format!("# 标题 ###\n\n|正文 __未变__{tail}"),
        "originalDisk": "\u{feff}# 标题 ###\r\n\n正文 __未变__\n\r\n邻 __Keep__ &amp; [文](x.md)",
        "steps": [at("backspace", "doc/heading", 2)], "requiresEdit": true,
        "finalDisk": "\u{feff}# 标题正文 __未变__ ###\n\r\n邻 __Keep__ &amp; [文](x.md)"});
    crate::quiet_input_tests::run_case(&mixed, "mixed");
}

#[test]
fn heading_deletion_preserves_disk_serialization_through_save_undo_and_reopen() {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let io = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "texzi-heading-delete-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let cases = [
        (
            "\u{feff}前文 &amp; \\*保留\\*\r\n\r\n# \n\n后文\r\n\r\n<div>原样保留</div>",
            "\u{feff}前文 &amp; \\*保留\\*\n\n后文\r\n\r\n<div>原样保留</div>",
            "Backspace",
            false,
        ),
        (
            "\u{feff}# 标题 ###\r\n\r\n## 保留\n",
            "\u{feff}#  ###\r\n\r\n## 保留\n",
            "Delete",
            true,
        ),
        (
            "\u{feff}标题\r\n====\n\n保留\r\n",
            "\u{feff}# \n\n保留\r\n",
            "Delete",
            true,
        ),
    ];
    for (index, (original, expected, key, select_text)) in cases.into_iter().enumerate() {
        let path = dir.join(format!("标题-{index}.md"));
        fs::write(&path, original).unwrap();
        let source = NativeView::open_file(&path).unwrap();
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich.clone());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let before = exact(&source);
        let initial = gate.session().state();
        let mut heading_start = 1;
        let heading = initial
            .doc()
            .content()
            .iter()
            .find(|block| {
                if block.ty().name() == "heading" {
                    return true;
                }
                heading_start += block.node_size();
                false
            })
            .unwrap();
        let mut selection = initial.tr();
        selection.set_selection(TextSelection::create(
            initial.doc(),
            heading_start,
            select_text.then(|| heading_start + heading.content().size()),
        ));
        gate.session().dispatch(selection).unwrap();
        let original_selection = rich.snapshot().unwrap().selections;
        let state = gate.session().state();
        let mut transaction = None;
        assert!(state.plugins().iter().any(|plugin| plugin.handle_key_down(
            &state,
            &KeyEvent::new(key),
            &mut |tr| transaction = Some(tr),
        )));
        gate.session().dispatch(transaction.unwrap()).unwrap();
        assert!(
            gate.status.get().is_empty(),
            "{index}: {}",
            gate.status.get()
        );
        assert_eq!(depth(&source), (1, 0));
        assert!(exact(&source).dirty);
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());

        let edited = gate.session().state();
        io.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            expected.as_bytes(),
            "case {index}"
        );
        assert!(!exact(&source).dirty);
        let reopen = || {
            let reopened = NativeView::open_file(&path).unwrap();
            let gate = ModeGate::new(reopened.clone(), reopened.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            gate.session().state().doc().to_json()
        };
        assert_eq!(reopen(), edited.doc().to_json());

        gate.shell_history(true).unwrap();
        assert_eq!(gate.session().state().doc(), initial.doc());
        assert_eq!(rich.snapshot().unwrap().selections, original_selection);
        assert_eq!(depth(&source), (0, 1));
        assert_eq!(
            exact(&source),
            ExactBody {
                dirty: true,
                ..before
            }
        );
        io.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            original.as_bytes(),
            "undo case {index}"
        );
        assert_eq!(reopen(), initial.doc().to_json());
        eprintln!(
            "disk heading case {index}: save, independent reopen, single undo, resave and reopen verified"
        );
        fs::remove_file(&path).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}
