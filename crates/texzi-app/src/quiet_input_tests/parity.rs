//! Mounted input against the same LF/CRLF seeds as the desktop parity matrix.
use super::*;
use serde_json::{Value, json};
use std::path::Path;

mod editing_073;
mod list_lift;
mod list_tail;
mod paragraph_join;
mod sibling_rows;
mod table_html_atoms;
mod v061_key_sequences;

fn endings(value: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut last = 0;
    for (i, ch) in value.match_indices(['\r', '\n']) {
        if i < last {
            continue;
        }
        let eol = if ch == "\r" && value[i..].starts_with("\r\n") {
            "\r\n"
        } else {
            ch
        };
        result.push(eol);
        last = i + eol.len();
    }
    result
}

pub(super) enum Command<'a> {
    Inspect,
    Slash(Value),
    Equation(Value),
    Note(&'a str),
    Text(&'a str),
    Key(&'a str),
    CutCells(&'a str),
    /// A key, and the plain text that it puts on the clipboard.
    Clip(&'a str, &'a str),
    /// Ctrl+Shift+V, and the text that the clipboard answers with.
    PlainPaste(&'a str),
    MatrixPaste(&'a Value),
    Composition(bool, &'a str),
    Sink(&'a str),
    History(bool),
    /// A command of the toolbar or the palette.
    Run(&'a str),
    Save,
}

pub(super) fn observe(source: &NativeView, gate: &ModeGate) -> Value {
    let state = gate.session().state();
    let at = state.doc().resolve(state.selection().head()).unwrap();
    let path: Vec<_> = (0..=at.depth)
        .map(|i| at.node(i).ty().name().to_owned())
        .collect();
    let (history, dirty) = source.inspect(|store, view| {
        let id = store.view(view).unwrap().doc;
        (store.history_depth(id).unwrap(), store.dirty(id).unwrap())
    });
    let snap = source.snapshot().unwrap();
    let cells = crate::rich_projection::table_alignment::tests::coordinates(&state);
    let cell_ranges = cells.map(|_| gate.selection_view().snapshot().unwrap().selections);
    json!({
        "cellRectangle":cells,
        "sourceRanges":cell_ranges.map(|s| json!({"primary":s.primary,"ranges":s.ranges})),
        "raw": snap.rope.to_string(), "model":gate.plain_model().to_json(), "path":path.join("/"),
        "textContent":at.parent().text_content(), "offset":at.parent_offset,
        "selection":[state.selection().anchor(),state.selection().head()], "revision":snap.revision,
        "status":gate.status.get(),"dirty":dirty,"undos":history.0,"redos":history.1,
        "offersRow":gate.take_row_offer().is_some()
    })
}

pub(super) fn observe_for_replay(source: &NativeView, gate: &ModeGate, exact_keys: bool) -> Value {
    let mut state = observe(source, gate);
    // A replayed fixture also reports where the caret is in the source.
    if exact_keys || std::env::var_os("TEXZI_PARITY_INPUT").is_some() {
        let selection = gate.selection_view().snapshot().unwrap().selections;
        state["keySourceSelection"] =
            json!({"primary":selection.primary, "ranges":selection.ranges});
    }
    state
}

pub(super) fn replay(
    case: &Value,
    file: &Path,
    eol: &str,
    original: &str,
    mut act: impl FnMut(Command<'_>) -> Value,
) {
    let id = case["id"].as_str().unwrap();
    let exact_keys = case["exactKeySequence"] == true;
    let variant = match eol {
        "\n" => "LF",
        "\r\n" => "CRLF",
        "mixed" => "mixed",
        _ => panic!("unsupported EOL fixture"),
    };
    let encode = |raw: &str| {
        let prefix = if case["bom"] == true { "\u{feff}" } else { "" };
        format!("{prefix}{}", raw.replace('\n', eol))
    };
    let record = |stage: &str, value: &Value| {
        eprintln!(
            "QUIET_PARITY {}",
            json!({"id":id,"eol":variant,"stage":stage,"state":value})
        );
    };
    let mut faults = Vec::new();
    let save =
        |act: &mut dyn FnMut(Command<'_>) -> Value, stage: &str, faults: &mut Vec<String>| {
            let mut saved = act(Command::Save);
            if let Some(expected) = case.get("tableRectangle")
                && &saved["cellRectangle"] != expected
            {
                faults.push(format!(
                    "{stage}: lost rectangle {expected}, got {}",
                    saved["cellRectangle"]
                ));
            }
            let bytes = fs::read(file).unwrap();
            let bytes_str = String::from_utf8(bytes).unwrap();
            let matches = if case["originalDisk"].is_string() {
                let logical = bytes_str
                    .strip_prefix('\u{feff}')
                    .unwrap_or(&bytes_str)
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                // Multi-step structural edits can insert or delete mixed line
                // endings. When supplied, require a byte oracle for each save.
                let expected_disk = if let Some(stages) = case["stageDisks"].as_object() {
                    stages.get(stage).and_then(Value::as_str) == Some(bytes_str.as_str())
                } else {
                    case["finalDisk"].as_str() == Some(bytes_str.as_str())
                        || endings(&bytes_str) == endings(original)
                };
                logical == saved["raw"].as_str().unwrap()
                    && expected_disk
                    && bytes_str.starts_with('\u{feff}') == original.starts_with('\u{feff}')
            } else {
                bytes_str == encode(saved["raw"].as_str().unwrap())
            };
            if !matches {
                faults.push(format!("{stage}: disk and Store differ"));
            }
            let model_matches = match (
                case["expectTypedNote"].as_str(),
                case["pendingNotes"].get(stage),
            ) {
                (Some(token), None) if saved["raw"].as_str().unwrap().contains(token) => {
                    crate::rich_projection::footnotes::tests::typed_and_reopened(&saved, token, 1)
                }
                // Only explicitly named history checkpoints before a definition
                // exists can require literal, still editable references.
                (None, Some(note)) => crate::rich_projection::footnotes::tests::typed_and_reopened(
                    &saved,
                    note["token"].as_str().unwrap(),
                    note["count"].as_u64().unwrap() as usize,
                ),
                _ => saved["model"] == saved["reopened"],
            };
            if saved["dirty"] != false || !model_matches {
                faults.push(format!(
                    "{stage}: saved model/dirty state differs from fresh open"
                ));
            }
            saved["disk"] = Value::String(bytes_str);
            record(stage, &saved);
            saved
        };
    let mut prior = act(Command::Inspect);
    let initial = prior.clone();
    let mut last_saved = None;
    record("open", &prior);
    assert_eq!(prior["dirty"], false);
    assert_eq!(prior["undos"], 0);
    let mut expected_undo = Vec::new();
    let mut rule_undo = Vec::new();
    for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let stage = format!("step-{}", i + 1);
        let dirty_before = prior["dirty"].clone();
        let before_depth = prior["undos"].as_u64().unwrap();
        if step["loseReceipt"] == true {
            crate::rich_owner::LOSE_RECEIPT.set(true);
        }
        super::clipboard::HELD.set(step["clipboardHeld"] == true);
        let now = if let Some(args) = step.get("equation") {
            act(Command::Equation(args.clone()))
        } else if let Some(args) = step.get("slash") {
            act(Command::Slash(args.clone()))
        } else if let Some(tsv) = step["cutCells"].as_str() {
            act(Command::CutCells(tsv))
        } else if let Some(id) = step["footnote"].as_str() {
            act(Command::Note(id))
        } else if let Some(payload) = step.get("matrixPaste") {
            act(Command::MatrixPaste(payload))
        } else if let Some(text) = step["text"].as_str() {
            act(Command::Text(text))
        } else if let Some(on) = step["composing"].as_bool() {
            act(Command::Composition(on, step["value"].as_str().unwrap()))
        } else if let Some(input) = step["sink"].as_str() {
            act(Command::Sink(input))
        } else if let Some(undo) = step["undo"].as_bool() {
            act(Command::History(undo))
        } else if let Some(id) = step["command"].as_str() {
            act(Command::Run(id))
        } else if let Some(text) = step["plainPaste"].as_str() {
            act(Command::PlainPaste(text))
        } else if let Some(text) = step["clipboard"].as_str() {
            act(Command::Clip(step["key"].as_str().unwrap(), text))
        } else {
            act(Command::Key(step["key"].as_str().unwrap()))
        };
        record(&stage, &now);
        if step["preserveEditorState"] == true {
            for field in [
                "raw",
                "model",
                "revision",
                "selection",
                "dirty",
                "undos",
                "redos",
                "sourceRanges",
                "cellRectangle",
            ] {
                if now[field] != prior[field] {
                    faults.push(format!("{stage}: protected edit changed {field}"));
                }
            }
        }
        if step["unpublished"] == true
            && (now["revision"] != prior["revision"]
                || now["raw"] != prior["raw"]
                || now["undos"] != prior["undos"])
        {
            faults.push(format!("{stage}: preedit published to Store"));
        }
        for field in [
            "path",
            "textContent",
            "offset",
            "selection",
            "sourceRanges",
            "raw",
            "cellRectangle",
            "undos",
            "offersRow",
        ] {
            if let Some(expected) = step.get(field)
                && &now[field] != expected
            {
                faults.push(format!(
                    "{stage}: {field} expected {expected}, got {}",
                    now[field]
                ));
            }
        }
        if let Some(marked) = step["source"].as_str() {
            let (raw, (start, end)) = super::marked(marked);
            let mut range: (usize, usize) =
                serde_json::from_value(now["keySourceSelection"]["ranges"][0].clone()).unwrap();
            if range.0 > range.1 {
                range = (range.1, range.0);
            }
            if now["raw"] != raw || range != (start, end) {
                faults.push(format!(
                    "{stage}: expected {marked:?}, got {} with {range:?}",
                    now["raw"]
                ));
            }
        }
        if let Some(expected) = step.get("beforeDirty")
            && &dirty_before != expected
        {
            faults.push(format!(
                "{stage}: dirty before input expected {expected}, got {dirty_before}"
            ));
        }
        if let Some(expected) = step["statusContains"].as_str() {
            if !now["status"]
                .as_str()
                .is_some_and(|s| !expected.is_empty() && s.contains(expected))
            {
                faults.push(format!(
                    "{stage}: expected product status {expected:?}, got {}",
                    now["status"]
                ));
            }
        } else if now["status"] != "" {
            faults.push(format!("{stage}: product status {}", now["status"]));
        }
        if step["ownUndo"] == true {
            if now["undos"].as_u64().unwrap() == before_depth + 1 {
                expected_undo.push((before_depth, prior.clone()));
            } else {
                faults.push(format!("{stage}: expected one independent undo record"));
            }
        }
        if let Some(text) = step["ruleText"].as_str() {
            let depth = now["undos"].as_u64().unwrap();
            if depth < 2 {
                faults.push(format!("{stage}: missing typed/structural undo entries"));
            } else {
                rule_undo.push((depth - 1, text.to_owned()));
            }
        }
        if exact_keys {
            if now["selection"][0] != now["selection"][1] {
                faults.push(format!("{stage}: expected a collapsed caret"));
            }
            if now["revision"] == prior["revision"] || now["dirty"] != true {
                faults.push(format!(
                    "{stage}: key did not publish a dirty Store revision"
                ));
            }
            // A deliberate mid-sequence save establishes the disk baseline
            // for every later key, including keys that are not saved yet.
            let expected = last_saved.as_deref().unwrap_or(original);
            if fs::read(file).unwrap().as_slice() != expected.as_bytes() {
                faults.push(format!("{stage}: disk changed before explicit save"));
            }
            // The first failed key owns the failure. Later editing and saves
            // would obscure the refused transaction and its on-disk state.
            assert!(
                faults.is_empty(),
                "{id}/{variant}/{stage}/{}: {}",
                step["key"].as_str().unwrap_or("input"),
                faults.join("; ")
            );
        }
        prior = if step["save"] == true {
            let saved = save(&mut act, &format!("{stage}-save"), &mut faults);
            if exact_keys {
                last_saved = Some(saved["disk"].as_str().unwrap().to_owned());
            }
            saved
        } else {
            now
        };
    }
    let final_state = save(&mut act, "save-final", &mut faults);
    if let Some(expected) = case["finalDisk"].as_str()
        && final_state["disk"] != expected
    {
        faults.push(format!(
            "final disk expected exact original spelling {expected:?}"
        ));
    }
    if let Some(suffix) = case["untouchedSuffix"].as_str()
        && !final_state["raw"].as_str().unwrap().ends_with(suffix)
    {
        faults.push("neighboring source changed".into());
    }
    if let Some(expected) = case["final"].as_str()
        && final_state["disk"] != encode(expected)
    {
        faults.push(format!("final disk expected {expected:?}"));
    }
    let depth = final_state["undos"].as_u64().unwrap();
    if case["requiresEdit"] == true && (depth == 0 || final_state["raw"] == initial["raw"]) {
        faults.push("input did not produce an editable change".into());
    }
    let mut history = vec![final_state.clone()];
    for left in (0..depth).rev() {
        act(Command::History(true));
        let state = save(&mut act, &format!("undo-{left}"), &mut faults);
        if state["undos"] != left {
            faults.push(format!("undo-{left}: history depth"));
        }
        for (_, expected) in expected_undo.iter().filter(|(d, _)| *d == left) {
            if case.get("tableRectangle").is_some()
                && state["sourceRanges"] != expected["sourceRanges"]
            {
                faults.push(format!(
                    "undo-{left}: original source ranges or primary cell changed"
                ));
            }
            if exact_keys
                && (state["selection"] != expected["selection"]
                    || state["keySourceSelection"] != expected["keySourceSelection"])
            {
                faults.push(format!(
                    "undo-{left}: key did not restore the previous caret"
                ));
            }
            if state["model"] != expected["model"] || state["raw"] != expected["raw"] {
                faults.push(format!(
                    "undo-{left}: structural key did not restore previous model/source"
                ));
            }
        }
        for (_, text) in rule_undo.iter().filter(|(d, _)| *d == left) {
            if state["path"] != "doc/paragraph" || state["textContent"].as_str() != Some(text) {
                faults.push(format!("undo-{left}: expected plain typed marker {text:?}"));
            }
        }
        history.push(state);
    }
    let undone = history.last().unwrap();
    if undone["disk"] != original || undone["model"] != initial["model"] {
        faults.push("all undo did not restore original on disk and in editor".into());
    }
    for (index, expected) in history.iter().rev().skip(1).enumerate() {
        act(Command::History(false));
        let state = save(&mut act, &format!("redo-{}", index + 1), &mut faults);
        if exact_keys
            && (state["selection"] != expected["selection"]
                || state["keySourceSelection"] != expected["keySourceSelection"])
        {
            faults.push(format!("redo-{}: intermediate caret mismatch", index + 1));
        }
        if state["disk"] != expected["disk"] || state["model"] != expected["model"] {
            faults.push(format!(
                "redo-{}: intermediate disk or model mismatch",
                index + 1
            ));
        }
    }
    assert!(faults.is_empty(), "{id}/{variant}: {}", faults.join("; "));
}

macro_rules! paired {
    ($name:ident,$id:literal) => {
        mod $name {
            #[test]
            fn lf() {
                super::super::run($id, "\n");
            }
            #[test]
            fn crlf() {
                super::super::run($id, "\r\n");
            }
        }
    };
}
paired!(empty_fence_backspace, "P0-FENCE-EMPTY-BACKSPACE");
paired!(empty_bullet_backspace, "P0-UL-EMPTY-BACKSPACE");
paired!(live_bullet_backspace, "P0-UL-LIVE-BACKSPACE");
paired!(saved_live_bullet_backspace, "P0-UL-LIVE-BACKSPACE-SAVED");
paired!(typed_bullet_backspace, "P0-UL-TYPED-BACKSPACE");
paired!(saved_typed_bullet_backspace, "P0-UL-TYPED-BACKSPACE-SAVED");
paired!(ordered_dot_space, "P0-OL-DOT-SPACE");
paired!(middle_dot_space, "P0-OL-DOT-SPACE-MID");
paired!(typed_fence, "P0-FENCE-KEYS");
paired!(live_fence_backspace, "P0-FENCE-LIVE-BACKSPACE");
paired!(saved_live_fence_backspace, "P0-FENCE-LIVE-BACKSPACE-SAVED");
paired!(empty_fence_enter, "P0-FENCE-EMPTY-ENTER");
paired!(authored_tilde_fence, "P0-FENCE-TILDE-CASE");

#[test]
fn mixed_eol_unclosed_fence_unchanged_save() {
    super::run("P0-FENCE-MIXED-UNCHANGED", "mixed");
}

#[test]
fn mixed_eol_edit_neighbor_of_unclosed_fence() {
    super::run("P0-FENCE-MIXED-NEIGHBOR", "mixed");
}
