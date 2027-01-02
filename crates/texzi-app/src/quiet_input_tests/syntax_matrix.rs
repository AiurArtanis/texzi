//! Replay one authored syntax fixture and action in isolation against the mounted editor.
//! The caller supplies the common three-editor corpus; run each row as a separate process.
use super::run_case;
use serde_json::{Value, json};
use std::{env, fs};
use unicode_segmentation::UnicodeSegmentation;

/// The workbench shows the block at the caret as source. The recorded results
/// are from the ordinary display, so this one is asked for.
fn in_display(case: &Value) -> Value {
    let mut case = case.clone();
    if env::var_os("TEXZI_PARITY_LIVE").is_some() {
        case["live"] = json!(true);
        case["switchFromSource"] = json!(true);
    }
    case
}

/// Replay a caller-supplied synthetic action sequence without changing product sources.
#[test]
#[ignore = "set TEXZI_PARITY_INPUT, TEXZI_PARITY_ID and TEXZI_PARITY_EOL"]
fn sequence() {
    let path = env::var_os("TEXZI_PARITY_INPUT").expect("fixture JSON path");
    let metadata = fs::metadata(&path).unwrap();
    assert!(
        metadata.is_file() && metadata.len() <= 1024 * 1024,
        "fixture file limit"
    );
    let cases: Vec<Value> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert!(cases.len() <= 256, "fixture count limit");
    let id = env::var("TEXZI_PARITY_ID").unwrap();
    let mut matches = cases.iter().filter(|case| case["id"] == id);
    let case = matches.next().expect("exact requested fixture ID");
    assert!(matches.next().is_none(), "fixture ID must be unique");
    if let Some(steps) = case.get("steps") {
        assert!(steps.as_array().is_some_and(|steps| steps.len() <= 64));
    } else {
        assert!(
            super::historical_cases().contains(case),
            "legacy actions must match a checked-in historical fixture"
        );
    }
    let eol = match env::var("TEXZI_PARITY_EOL").unwrap().as_str() {
        "LF" => "\n",
        "CRLF" => "\r\n",
        "mixed" if case["originalDisk"].is_string() => "mixed",
        _ => panic!("unsupported line ending"),
    };
    run_case(&in_display(case), eol);
}

#[test]
#[ignore = "set TEXZI_PARITY_MATRIX, TEXZI_PARITY_ID, TEXZI_PARITY_ACTION and TEXZI_PARITY_EOL"]
fn replay() {
    let corpus: Value = serde_json::from_slice(
        &fs::read(env::var_os("TEXZI_PARITY_MATRIX").expect("fixture matrix")).unwrap(),
    )
    .unwrap();
    let id = env::var("TEXZI_PARITY_ID").unwrap();
    let action = env::var("TEXZI_PARITY_ACTION").unwrap();
    let fixture = corpus["syntax"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == id)
        .expect("exact fixture");
    let mut seed = fixture["seed"].as_str().unwrap().to_owned();
    if let Some(marker) = fixture["expandEach"].as_str() {
        let level: usize = env::var("TEXZI_PARITY_LEVEL").unwrap().parse().unwrap();
        assert!(
            fixture["expandCounts"]
                .as_array()
                .unwrap()
                .contains(&json!(level))
        );
        seed = seed.replace("{level}", &marker.repeat(level));
    }
    let caret = seed.find('¦').unwrap();
    let text = seed.replacen('¦', "", 1);
    let from = text.find('⟦');
    let text = text.replacen('⟦', "", 1);
    let to = text.find('⟧');
    let raw = text.replacen('⟧', "", 1);
    let selection = action == "select-replace";
    let left = if selection { from.unwrap() } else { caret };
    let right = if selection { to.unwrap() } else { caret };
    let prev = raw[..left].graphemes(true).next_back().map_or(0, str::len);
    let next = raw[right..].graphemes(true).next().map_or(0, str::len);
    let (steps, edit) = match action.as_str() {
        "type" | "select-replace" => (json!([{"text":"q"}]), Some((left, right, "q"))),
        "uppercase" => (json!([{"text":"Q"}]), Some((left, right, "Q"))),
        "backspace" => (json!([{"key":"backspace"}]), Some((left - prev, right, ""))),
        "delete" => (json!([{"key":"delete"}]), Some((left, right + next, ""))),
        "move-edit" => (
            json!([{"key":"left"},{"text":"q"}]),
            Some((left - prev, left - prev, "q")),
        ),
        "enter" => (json!([{"key":"enter"}]), None),
        "shift-enter" => (json!([{"key":"shift+enter"}]), None),
        "ime" => (
            json!([
                {"composing":true,"value":"zhongwen","unpublished":true},
                {"sink":"zhongwen","unpublished":true},
                {"sink":"中文","unpublished":true},
                {"composing":false,"value":""}
            ]),
            Some((left, right, "中文")),
        ),
        _ => panic!("action {action} requires a different input surface"),
    };
    let mut case = json!({"id":format!("{id}-{action}"),"source":raw,"caretByte":left,
        "endByte":right,"steps":steps,"bom":fixture["bom"]==true,"requiresEdit":true});
    if action == "delete" && fixture["protectPairedTagOnDelete"] == true {
        case["requiresEdit"] = json!(false);
        case["steps"][0]["statusContains"] = json!("源码");
        case["steps"][0]["preserveEditorState"] = json!(true);
        case["final"] = json!(raw);
    } else if let Some((a, b, inserted)) = edit {
        let mut expected = raw.to_owned();
        expected.replace_range(a..b, inserted);
        case["final"] = Value::String(expected);
    }
    if let Some((_, tail)) = raw.rsplit_once("\n\nQA-tail") {
        case["untouchedSuffix"] = Value::String(format!("QA-tail{tail}"));
    }
    let eol = match env::var("TEXZI_PARITY_EOL").unwrap().as_str() {
        "LF" => "\n",
        "CRLF" => "\r\n",
        _ => panic!("unsupported line ending"),
    };
    run_case(&in_display(&case), eol);
}
