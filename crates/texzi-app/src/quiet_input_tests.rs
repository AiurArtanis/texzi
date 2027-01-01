use crate::{editor_owner::NativeView, rich_owner::ModeGate, rich_projection::Projection};
pub(crate) mod clipboard;
mod feedback;
mod issues_080;
mod live_blocks;
mod parity;
mod reference_syntax;
mod replace_paste;
mod source_fidelity;
mod syntax_matrix;
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::{state::TextSelection, view::rich_editor},
};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, PasteEvent, PayloadValue, ROOT_ID,
    Size, ViewKind,
    element::{Environment, Root},
    geometry::px,
    keymap::Keystroke,
    platform::Os,
    prelude::*,
};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Instant, SystemTime},
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static INITIAL_RANGE: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
    static LIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DIAGRAMS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FILE: RefCell<PathBuf> = RefCell::default();
    static ACTION: RefCell<Option<Box<dyn FnOnce(&NativeView, &ModeGate)>>> = RefCell::default();
}
struct FixtureFile(PathBuf);
impl Drop for FixtureFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}
#[component]
fn QuietWorkbench() -> impl IntoElement {
    let source = FILE.with(|p| NativeView::open_file(&p.borrow()).unwrap());
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.set_live_source(LIVE.get());
    gate.set_diagrams(DIAGRAMS.get());
    if let Some(range) = INITIAL_RANGE.take() {
        let snap = source.snapshot().unwrap();
        source
            .select(
                snap.revision,
                snap.view_epoch,
                nsh_base::editor::ExternalSelections {
                    primary: 0,
                    ranges: vec![range],
                },
            )
            .unwrap();
    }
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let editor = rich_editor().editor(gate.session());
    view()
        .child(editor)
        .child(view().label("fixture action").on_press(move |_: &()| {
            let f = ACTION.with(|v| v.take()).unwrap();
            f(&source, &gate);
        }))
}
fn historical_cases() -> Vec<serde_json::Value> {
    serde_json::from_str(include_str!("../../../experiments/quiet-input/cases.json")).unwrap()
}

fn record_historical_disk(stage: &str, path: &Path) {
    if std::env::var_os("TEXZI_PARITY_INPUT").is_some() {
        let disk = fs::read_to_string(path).unwrap();
        eprintln!(
            "QUIET_PARITY {}",
            serde_json::json!({"stage": stage, "state": {"disk": disk}})
        );
    }
}

thread_local! {
    static COPIED: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

/// Text and HTML that Ctrl+C puts on the clipboard for a marked selection.
pub(crate) fn copied(source: &str, eol: &str) -> (String, String) {
    run_case(
        &serde_json::json!({"id":"copied","source":source,"key":"copied"}),
        eol,
    );
    COPIED.take().unwrap()
}

/// A source with `|` at the caret, or `‹` and `›` around the selection.
pub(crate) fn marked(text: &str) -> (String, (usize, usize)) {
    match text.find('‹') {
        Some(start) => {
            let raw = text.replace('‹', "");
            let end = raw.find('›').unwrap();
            (raw.replace('›', ""), (start, end))
        }
        None => {
            // Tables have bars of their own.
            let mark = if text.contains('¦') { '¦' } else { '|' };
            let at = text.find(mark).unwrap();
            (text.replacen(mark, "", 1), (at, at))
        }
    }
}

/// The same for "copy as Markdown" of a whole document.
pub(crate) fn copied_as_markdown(source: &str, eol: &str) -> (String, String) {
    run_case(
        &serde_json::json!({"id":"copied","source":source,"caretByte":0,"switchFromSource":true,"key":"copied","markdown":true}),
        eol,
    );
    COPIED.take().unwrap()
}

fn run(id: &str, eol: &str) {
    let mut cases = historical_cases();
    cases.extend(
        serde_json::from_str::<Vec<serde_json::Value>>(include_str!(
            "../../../experiments/quiet-input/parity-input.json"
        ))
        .unwrap(),
    );
    let case = cases.iter().find(|c| c["id"] == id).unwrap();
    run_case(case, eol);
}

pub(crate) fn run_case(case: &serde_json::Value, eol: &str) {
    run_case_on_platform(case, eol, Os::Windows);
}

pub(crate) fn run_case_on_platform(case: &serde_json::Value, eol: &str, os: Os) {
    run_observed_case(case, eol, os, None);
}

pub(crate) fn run_observed_case(
    case: &serde_json::Value,
    eol: &str,
    os: Os,
    observer: Option<fn(&NativeView, &ModeGate, usize, usize)>,
) {
    let id = case["id"].as_str().unwrap();
    let marked = case["source"].as_str().unwrap();
    let (byte, end, raw) = if let Some(byte) = case["caretByte"].as_u64() {
        let end = case["endByte"].as_u64().unwrap_or(byte) as usize;
        assert!(marked.get(byte as usize..end).is_some());
        (byte as usize, end, marked.to_owned())
    } else if let Some(start) = marked.find('‹') {
        let raw = marked.replace('‹', "");
        (start, raw.find('›').unwrap(), raw.replace('›', ""))
    } else {
        let pos = marked.find('|').unwrap();
        (pos, pos, marked.replace('|', ""))
    };
    let original = if let Some(disk) = case["originalDisk"].as_str() {
        assert_eq!(
            disk.trim_start_matches('\u{feff}')
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
            raw
        );
        disk.to_owned()
    } else if case["bom"] == true {
        format!("\u{feff}{}", raw.replace('\n', eol))
    } else {
        raw.replace('\n', eol)
    };
    let dir = std::env::temp_dir().join(format!(
        "quiet-input-{}-{}-{}",
        std::process::id(),
        NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("fixture.md");
    let _cleanup = FixtureFile(file.clone());
    fs::write(&file, &original).unwrap();
    if case.get("steps").is_none() {
        record_historical_disk("open", &file);
    }
    FILE.with(|p| *p.borrow_mut() = file.clone());
    let rt = Rc::new(
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap(),
    );
    let _runtime = rt.enter();
    let switch = case["switchFromSource"] == true;
    LIVE.set(case["live"] == true);
    DIAGRAMS.set(case["diagrams"] == true);
    let reverse_selection = case["reverseSelection"] == true;
    INITIAL_RANGE.set(switch.then_some(if reverse_selection {
        (end, byte)
    } else {
        (byte, end)
    }));
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.), px(600.)));
    let mut env = Environment::default();
    env.os = os;
    env.clipboard_write_result = os == Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<QuietWorkbench>(|| ()));
    let mut input = None;
    let mut action = None;
    for _ in 0..5 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Create {
                        id,
                        kind: ViewKind::Input,
                    } => {
                        assert!(input.replace(id).is_none());
                    }
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some("fixture action") =>
                    {
                        action = Some(id);
                    }
                    _ => (),
                }
            }
        }
    }
    let sink = input.expect("mounted editor input");
    let action = action.unwrap();
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    let mut keys = None;
    for _ in 0..5 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::Keymap(map) = item {
                    keys = Some(map);
                }
            }
        }
    }
    let keys = keys.expect("focused editor installs native key bindings");
    macro_rules! owner {
        ($f:expr) => {{
            let result = Rc::new(RefCell::new(None));
            let slot = result.clone();
            ACTION.with(|v| {
                *v.borrow_mut() = Some(Box::new(move |source, gate| {
                    *slot.borrow_mut() = Some(($f)(source, gate));
                }))
            });
            assert!(core.component_event(action, EventKind::Press, &EventPayload::None));
            result.take().expect("owner action completed")
        }};
    }
    let rectangle = case
        .get("initialTableRectangle")
        .or_else(|| case.get("tableRectangle"))
        .cloned();
    let copy_node = case.get("copyNode").cloned();
    let spacing = case["autoCjkSpacing"].as_bool();
    let tab_width = case["tabWidth"].as_u64();
    let trigger = case["slashTrigger"]
        .as_str()
        .map(crate::rich_owner::SlashTrigger::from_setting);
    let (session, before, rev) = owner!(move |source: &NativeView, gate: &ModeGate| {
        if let Some(enabled) = spacing {
            gate.set_auto_cjk_spacing(enabled);
        }
        if let Some(trigger) = trigger {
            gate.set_slash_trigger(trigger);
        }
        if let Some(width) = tab_width {
            gate.set_tab_width(width as usize);
        }
        let session = gate.session();
        let state = session.state();
        if switch {
            // Keep the actual view handoff, including table and object normalization.
            return (session.clone(), state, source.snapshot().unwrap().revision);
        }
        let raw = source.snapshot().unwrap().rope.to_string();
        let projection = Projection::parse(state.schema(), raw).unwrap();
        let pos = projection.rich_position(byte).expect("exact source caret");
        let mut tr = state.tr();
        let to = projection.rich_position(end).expect("exact selection end");
        let (anchor, head) = if reverse_selection {
            (to, pos)
        } else {
            (pos, to)
        };
        let selection = if let Some(node) = copy_node {
            Projection::copy_test_node(&state, &node)
        } else {
            rectangle.as_ref().map_or_else(
                || TextSelection::create(state.doc(), anchor, Some(head)),
                |cells| crate::rich_projection::table_alignment::tests::rectangle(&state, cells),
            )
        };
        tr.set_selection(selection);
        session.dispatch(tr).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        (
            session.clone(),
            session.state(),
            source.snapshot().unwrap().revision,
        )
    });
    let mut elapsed = std::time::Duration::ZERO;
    let mut timings = Vec::new();
    let mut through_commit = Vec::new();
    // What the platform's input holds. A key that the editor has no use for
    // leaves it alone, and the next text is added to it.
    let mut held = None;
    macro_rules! event {
        ($node:expr,$kind:expr,$p:expr) => {{
            let payload = $p;
            let start = Instant::now();
            let handled = core.component_event($node, $kind, &payload);
            let duration = start.elapsed();
            elapsed += duration;
            timings.push(duration.as_micros());
            assert!(handled);
            core.run_component_tasks();
            let batch = core.commit();
            through_commit.push(start.elapsed().as_micros());
            for item in batch.into_iter().flat_map(|batch| batch.items) {
                match item {
                    MountItem::InputValue { id, text, .. } if id == sink => held = Some(text),
                    MountItem::Command { command, .. } if clipboard::is_write(&command) => {
                        clipboard::answer(&mut core);
                    }
                    _ => {}
                }
            }
        }};
    }
    macro_rules! change {
        ($kind:expr,$p:expr) => {
            event!(sink, $kind, $p)
        };
    }
    if case.get("steps").is_some() {
        let exact_keys = case["exactKeySequence"] == true
            || case["steps"]
                .as_array()
                .is_some_and(|steps| steps.iter().any(|step| step.get("source").is_some()));
        let mut sink_value = String::new();
        let mut step = 0;
        parity::replay(case, &file, eol, &original, |command| {
            // Changed blocks that are read again count like a complete import.
            let reads = || {
                use crate::rich_projection::{FULL_PARSE_COUNT, local_parse::FOLLOWED};
                FULL_PARSE_COUNT.get() + FOLLOWED.get().0
            };
            let before = observer.map(|_| reads());
            use parity::Command;
            match command {
                Command::Equation(args) => {
                    owner!(move |_: &NativeView, g: &ModeGate| {
                        crate::rich_owner::test_equation_action(g, &args)
                    });
                }
                Command::Slash(args) => {
                    owner!(move |_: &NativeView, g: &ModeGate| {
                        crate::rich_owner::test_slash_action(g, &args)
                    });
                }
                Command::Run(id) => {
                    let id = id.to_owned();
                    owner!(move |source: &NativeView, g: &ModeGate| {
                        if let Err(error) = crate::rich_commands::run(g, source, &id, true) {
                            g.status.set(error);
                        }
                    });
                }
                Command::Note(id) => {
                    let id = id.to_owned();
                    owner!(move |_: &NativeView, g: &ModeGate| {
                        crate::rich_owner::activate_test_reference(g, &id)
                    });
                }
                Command::Text(value) => {
                    sink_value.push_str(value);
                    change!(
                        EventKind::ChangeText,
                        EventPayload::Text {
                            text: sink_value.clone(),
                            count: 1
                        }
                    );
                }
                Command::Composition(on, value) => {
                    change!(
                        EventKind::CompositionChange,
                        EventPayload::Map(vec![
                            ("composing", PayloadValue::Bool(on)),
                            ("text", PayloadValue::Str(value.to_owned())),
                        ])
                    );
                }
                Command::Sink(value) => {
                    sink_value = value.to_owned();
                    change!(
                        EventKind::ChangeText,
                        EventPayload::Text {
                            text: sink_value.clone(),
                            count: 1
                        }
                    );
                }
                Command::CutCells(tsv) => {
                    clipboard::cut_cells(&mut core, &keys, tsv);
                    sink_value.clear();
                }
                Command::Clip(key, text) => {
                    assert_eq!(clipboard::text(&mut core, &keys, key), text, "{key}");
                    sink_value.clear();
                }
                Command::PlainPaste(text) => {
                    let id = clipboard::read_plain(&mut core, &keys);
                    let answer = vec![
                        ("id", PayloadValue::Number(id as f64)),
                        ("has", PayloadValue::Bool(true)),
                        ("text", PayloadValue::Str(text.to_owned())),
                    ];
                    event!(ROOT_ID, EventKind::Clipboard, EventPayload::Map(answer));
                    sink_value.clear();
                }
                Command::MatrixPaste(payload) => {
                    let mut paste = PasteEvent::new(payload["text"].as_str().unwrap_or_default());
                    paste.html = payload["html"].as_str().unwrap_or_default().to_owned();
                    if let Some(from) = payload.get("copyCellsFrom").cloned() {
                        let original = owner!(move |_: &NativeView, gate: &ModeGate| {
                            let session = gate.session();
                            let state = session.state();
                            let original = state.selection().clone();
                            let mut tr = state.tr();
                            tr.set_selection(
                                crate::rich_projection::table_alignment::tests::rectangle(
                                    &state, &from,
                                ),
                            );
                            session.dispatch(tr).unwrap();
                            original
                        });
                        let copied = clipboard::copy_cells(&mut core, &keys);
                        paste.text = copied.0;
                        paste.html = copied.1;
                        owner!(move |_: &NativeView, gate: &ModeGate| {
                            let session = gate.session();
                            let mut tr = session.state().tr();
                            tr.set_selection(original);
                            session.dispatch(tr).unwrap();
                        });
                    }
                    change!(EventKind::Paste, EventPayload::Paste(Box::new(paste)));
                    sink_value.clear();
                }
                Command::Key(key) => {
                    let stroke = Keystroke::parse_with(key, false).unwrap();
                    let binding = keys.find(stroke, true, false).fired().expect("mounted key");
                    event!(
                        ROOT_ID,
                        EventKind::KeyCommand,
                        EventPayload::Value(PayloadValue::Number(binding as f64))
                    );
                    if let Some(value) = held.take() {
                        sink_value = value;
                    }
                }
                Command::History(undo) => {
                    owner!(move |_: &NativeView, g: &ModeGate| g.shell_history(undo).unwrap());
                }
                Command::Save => {
                    let (r, path) = (rt.clone(), file.clone());
                    return owner!(move |s: &NativeView, g: &ModeGate| {
                        r.block_on(s.save_file(path.clone(), true, false)).unwrap();
                        let reopened = NativeView::open_file(&path).unwrap();
                        let parsed = Projection::parse(
                            g.session().state().schema(),
                            reopened.snapshot().unwrap().rope.to_string(),
                        )
                        .unwrap();
                        let mut value = parity::observe_for_replay(s, g, exact_keys);
                        value["reopened"] = parsed.doc.to_json();
                        value
                    });
                }
                Command::Inspect => (),
            }
            if let (Some(observe), Some(before)) = (observer, before) {
                eprintln!("PARITY_CHECK seed={id} eol={eol:?} step={step}");
                let count = reads() - before;
                owner!(move |s: &NativeView, g: &ModeGate| observe(s, g, step, count));
                step += 1;
            }
            owner!(move |s: &NativeView, g: &ModeGate| parity::observe_for_replay(s, g, exact_keys))
        });
        return;
    }
    if case["key"] == "commit" {
        let composition = |on: bool, text: &str| {
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(on)),
                ("text", PayloadValue::Str(text.to_owned())),
            ])
        };
        let text = |s: &str| EventPayload::Text {
            text: s.to_owned(),
            count: 1,
        };
        for committed in [false, true] {
            change!(EventKind::CompositionChange, composition(true, "zhi"));
            change!(EventKind::ChangeText, text("zhi"));
            assert!(session.composing());
            assert_eq!(
                owner!(|s: &NativeView, _: &ModeGate| s.snapshot().unwrap().revision),
                rev
            );
            assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
            change!(
                EventKind::ChangeText,
                text(if committed { "制" } else { "" })
            );
            change!(EventKind::CompositionChange, composition(false, ""));
            if !committed {
                assert_eq!(
                    owner!(|s: &NativeView, _: &ModeGate| s.snapshot().unwrap().revision),
                    rev
                );
                assert_eq!(session.state().doc(), before.doc());
            }
        }
    } else if case["key"] == "copy" {
        clipboard::copy(&mut core, &keys, &session, case["text"].as_str().unwrap());
        assert_eq!(
            owner!(|s: &NativeView, _: &ModeGate| s.snapshot().unwrap().revision),
            rev
        );
        assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
        return;
    } else if case["key"] == "copy-markdown-source" {
        let ranges: Vec<(usize, usize)> = serde_json::from_value(case["ranges"].clone()).unwrap();
        owner!(move |s: &NativeView, g: &ModeGate| {
            g.to_source();
            assert!(!g.rich_mode.get());
            let snap = s.snapshot().unwrap();
            s.select(
                snap.revision,
                snap.view_epoch,
                nsh_base::editor::ExternalSelections { primary: 0, ranges },
            )
            .unwrap();
            let before = s.snapshot().unwrap();
            let depths = || s.inspect(|st, v| st.history_depth(st.view(v).unwrap().doc).unwrap());
            let history = depths();
            let id = crate::rich_owner::COPY_MARKDOWN;
            let sibling = s.sibling_source().unwrap();
            assert!(crate::rich_commands::availability(g, &sibling, id, false).is_err());
            assert!(crate::rich_commands::availability_all(g, s, false, &[id])[id].is_ok());
            assert!(crate::rich_commands::availability(g, s, id, false).is_ok());
            assert!(matches!(
                crate::rich_commands::run(g, s, id, false),
                Ok(crate::rich_commands::Outcome::Applied {
                    body_changed: false
                })
            ));
            let after = s.snapshot().unwrap();
            assert_eq!(
                (before.revision, before.view_epoch, before.selections),
                (after.revision, after.view_epoch, after.selections)
            );
            assert_eq!(history, depths());
        });
        assert_eq!(
            clipboard::markdown_result(&mut core),
            case["clipboard"].as_str().unwrap()
        );
        assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
        return;
    } else if case["key"] == "copied" {
        COPIED.set(Some(if case["markdown"] == true {
            (clipboard::markdown(&mut core, &keys), String::new())
        } else {
            clipboard::selection(&mut core, &keys)
        }));
        return;
    } else if case["key"] == "copy-markdown" {
        let before = owner!(|s: &NativeView, g: &ModeGate| parity::observe(s, g));
        let value = clipboard::markdown(&mut core, &keys);
        assert_eq!(value, case["clipboard"].as_str().unwrap());
        assert_eq!(
            owner!(|s: &NativeView, g: &ModeGate| parity::observe(s, g)),
            before
        );
        assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
        eprintln!(
            "QUIET_COPY {}",
            serde_json::json!({"id":id,"payload":value,"state":before})
        );
        return;
    } else if case["key"] == "paste" {
        let mut paste = PasteEvent::new(case["text"].as_str().unwrap());
        paste.html = case["html"].as_str().unwrap_or_default().to_owned();
        let resource = case["pasteResource"].as_str();
        match resource {
            Some("file") => paste.uris.push("file:///C:/synthetic/fixture.pdf".into()),
            Some("image") => {
                let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgSGj4DwADJAHgh2eUVgAAAABJRU5ErkJggg==";
                let (_, bytes) = nsh_core::platform::clipboard::decode_data_uri(png).unwrap();
                paste.files.push(nsh_core::PastedFile::image(bytes));
            }
            None => (),
            Some(other) => panic!("unknown paste resource {other}"),
        }
        change!(EventKind::Paste, EventPayload::Paste(Box::new(paste)));
        if resource.is_some() && case["expected"].is_null() {
            // This isolated RichEditor has no attachment consumer. A file event must
            // not be reinterpreted as HTML or as the co-advertised text.
            let revision = owner!(|s: &NativeView, _: &ModeGate| s.snapshot().unwrap().revision);
            assert_eq!(revision, rev);
            assert_eq!(session.state().doc(), before.doc());
            assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
            return;
        }
    } else if case["key"] == "plain-paste" {
        let request = clipboard::read_plain(&mut core, &keys);
        if case["blurBeforeClipboard"] == true {
            change!(EventKind::Blur, EventPayload::None);
        }
        event!(
            ROOT_ID,
            EventKind::Clipboard,
            EventPayload::Map(vec![
                ("id", PayloadValue::Number(request as f64)),
                ("has", PayloadValue::Bool(true)),
                (
                    "text",
                    PayloadValue::Str(case["text"].as_str().unwrap().into())
                )
            ])
        );
        if case["blurBeforeClipboard"] == true {
            assert_eq!(session.state().doc(), before.doc());
            assert_eq!(
                owner!(|s: &NativeView, _: &ModeGate| s.snapshot().unwrap().revision),
                rev
            );
            assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
            return;
        }
    } else {
        if let Some(prefix) = case["type"].as_str() {
            let mut value = String::new();
            for ch in prefix.chars() {
                value.push(ch);
                change!(
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: value.clone(),
                        count: 1
                    }
                );
                owner!(|_: &NativeView, g: &ModeGate| assert!(
                    g.status.get().is_empty(),
                    "{}",
                    g.status.get()
                ));
            }
        }
        if case["key"] != "type" {
            let key = case["key"].as_str().unwrap().to_ascii_lowercase();
            let stroke = Keystroke::parse_with(&key, false).unwrap();
            let binding = keys
                .find(stroke, true, false)
                .fired()
                .expect("focus-scoped key binding");
            event!(
                ROOT_ID,
                EventKind::KeyCommand,
                EventPayload::Value(PayloadValue::Number(binding as f64))
            );
        }
    }
    let micros = elapsed.as_micros();
    if case["key"] == "commit" {
        let checkpoint = (rt.clone(), file.clone());
        owner!(move |s: &NativeView, _: &ModeGate| checkpoint
            .0
            .block_on(s.save_file(checkpoint.1, true, false))
            .unwrap());
        let committed = fs::read(&file).unwrap();
        let binding = keys
            .find(
                Keystroke::parse_with("backspace", false).unwrap(),
                true,
                false,
            )
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64))
        ));
        let checkpoint = (rt.clone(), file.clone());
        owner!(move |s: &NativeView, g: &ModeGate| {
            assert!(
                g.status.get().is_empty(),
                "backspace after IME: {}",
                g.status.get()
            );
            assert_eq!(g.session().state().doc().child(0).ty().name(), "heading");
            assert!(g.session().state().doc().child(0).text_content().is_empty());
            checkpoint
                .0
                .block_on(s.save_file(checkpoint.1, true, false))
                .unwrap();
        });
        let deleted = fs::read_to_string(&file).unwrap();
        assert_eq!(
            deleted.trim_start_matches(['#', ' ']),
            format!("{eol}{eol}后文")
        );
        let checkpoint = (rt.clone(), file.clone());
        owner!(move |s: &NativeView, g: &ModeGate| {
            g.shell_history(true).unwrap();
            checkpoint
                .0
                .block_on(s.save_file(checkpoint.1, true, false))
                .unwrap();
        });
        assert_eq!(fs::read(&file).unwrap(), committed);
    }
    let rt = rt.clone();
    let (r, path) = (rt.clone(), file.clone());
    let after = owner!(move |source: &NativeView, gate: &ModeGate| {
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert!(source.snapshot().unwrap().revision > rev);
        let after = gate.session().state();
        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        r.block_on(source.save_file(path, true, false)).unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            after.doc().to_json(),
            gate.session().state().doc().to_json()
        );
        after
    });
    assert_ne!(after.doc(), before.doc());
    if matches!(id, "H1-05a" | "H1-05b") {
        let caret = after.doc().resolve(after.selection().head()).unwrap();
        assert_eq!(caret.parent().ty().name(), "paragraph");
        assert_eq!(caret.parent().content().size(), 0);
    }
    let disk = fs::read_to_string(&file).unwrap();
    record_historical_disk("save-edit", &file);
    eprintln!(
        "quiet {id} eol={eol:?} dispatch_us={micros} events_us={timings:?} actual={disk:?} kind={}",
        after.doc().child(0).ty().name()
    );
    eprintln!(
        "QUIET_TIMING {}",
        serde_json::json!({
            "id":id,"eol":if eol=="\n" {"LF"} else {"CRLF"},
            "dispatchUs":timings,"throughCoreCommitUs":through_commit
        })
    );
    if let Some(kind) = case["kind"].as_str() {
        assert_eq!(after.doc().child(0).ty().name(), kind);
    }
    assert!(disk.contains(case["neighbor"].as_str().unwrap()));
    let path = file.clone();
    let typed = case["type"].as_str().map(str::to_owned);
    let first_undo = case["firstUndoKind"].as_str().map(|k| {
        (
            k.to_owned(),
            case["firstUndoText"].as_str().unwrap().to_owned(),
        )
    });
    let converts = case.get("kind").is_some()
        && case["kind"] != "paragraph"
        && typed.is_some()
        && before.doc().child(0).ty().name() == "paragraph";
    owner!(move |source: &NativeView, gate: &ModeGate| {
        let reopen = |expected: &nsh_base::rich_editor::model::Node| {
            let doc = NativeView::open_file(&path).unwrap();
            let p = Projection::parse(
                &expected.ty().schema(),
                doc.snapshot().unwrap().rope.to_string(),
            )
            .unwrap();
            assert_eq!(&p.doc, expected);
        };
        reopen(after.doc());
        let depth = source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap().0);
        assert!(depth > 0);
        if converts && first_undo.is_none() {
            // #330: each blank begins a step of the typing. Behind `#` and `-`
            // it is an entity until the conversion, and goes on with them.
            let typing = match typed.as_deref() {
                Some("> ") => 2,
                Some("[ ] ") => 3,
                _ => 1,
            };
            assert_eq!(
                depth,
                typing + 1,
                "typing and conversion are independent history entries"
            );
        }
        if typed.is_none() {
            assert_eq!(depth, 1, "single action");
        }
        gate.shell_history(true).unwrap();
        let undo = gate.session().state();
        if let Some((kind, text)) = first_undo {
            assert_eq!(undo.doc().child(0).ty().name(), kind);
            assert_eq!(undo.doc().child(0).text_content(), text);
        } else if converts {
            assert_eq!(undo.doc().child(0).ty().name(), "paragraph");
            assert_eq!(
                undo.doc().child(0).text_content(),
                format!("{}{}", typed.unwrap(), before.doc().child(0).text_content())
            );
        }
        rt.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        reopen(undo.doc());
        record_historical_disk("save-first-undo", &path);
        for _ in 1..depth {
            gate.shell_history(true).unwrap();
        }
        rt.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        reopen(before.doc());
        record_historical_disk("save-restored", &path);
    });
    assert_eq!(fs::read(&file).unwrap(), original.as_bytes());
    if let Some(expected) = case["expected"].as_str() {
        assert_eq!(disk, expected.replace('\n', eol));
    }
}
macro_rules! fixture {
    ($name:ident,$id:literal) => {
        #[test]
        fn $name() {
            for eol in ["\n", "\r\n"] {
                run($id, eol);
            }
        }
    };
}
fixture!(heading_bare_enter, "H1-05a");
fixture!(heading_spaced_enter, "H1-05b");
fixture!(heading_spaced_composition, "H1-08");
fixture!(heading_bare_composition, "H1-08-bare");
fixture!(list_continuation, "M-02");
fixture!(plain_paragraph, "M-01");
fixture!(selected_paste, "P-01");
fixture!(code_paste, "M-05");
fixture!(quote_typing, "T-quote");
fixture!(heading_typing, "T-heading");
fixture!(bullet_typing, "T-list");
fixture!(task_typing, "T-task");
fixture!(fence_language, "T-fence-cpp");
fixture!(backspace_heading, "B-heading");
fixture!(heading_with_entity_and_mark, "T-heading-entity");
fixture!(literal_markers_in_code, "N-code");
fixture!(task_after_bullet, "T-GFM");
fixture!(across_bold_link, "M-04");
fixture!(v5_six_hashes, "V5-H6");
fixture!(v5_seven_hashes, "V5-H7");
fixture!(v5_fence_literal, "V5-F-literal");
fixture!(v5_equal_tilde_close, "V5-F-close");
fixture!(v5_backtick_join, "V5-F-join");
fixture!(v5_longer_close, "V5-F-long");
fixture!(v5_plain_close, "V5-F-plain");
