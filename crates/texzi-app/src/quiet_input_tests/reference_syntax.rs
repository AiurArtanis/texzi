//! Shared Quiet 0.2.1 seeds: keep the author's markup around an actual edit.
use super::*;
use crate::{rich_controls::ResourceControls, rich_projection::ResourceKind};
use serde_json::{Value, json};

const PREFIX: &str = "---\nowner: 'QA'\n---\n\nGuard *old* &amp;.\n\n";
const TAIL: &str = "\n\nTail  [old](./old.md).\n";
const REFERENCE: &str =
    "QA [label][qa] and [inline](https://example.org/ok)\n\n[qa]: ./old.md \"Author Title\"";
const NETWORK: &str = "https://example.invalid/qa";

fn disk(text: &str, eol: &str) -> String {
    if eol != "mixed" {
        return text.replace('\n', eol);
    }
    let mut out = String::new();
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if let Some(content) = line.strip_suffix('\n') {
            out.push_str(content);
            // Adjacent empty lines must not join a separate CR and LF into one CRLF.
            out.push_str(["\n", "\r", "\r\n"][i % 3]);
        } else {
            out.push_str(line);
        }
    }
    out
}

fn edit(id: &str, body: &str, at: &str, after: &str) {
    let caret = body.find(at).unwrap() + at.len();
    let mut edited = body.to_owned();
    edited.insert_str(caret, after);
    for eol in ["\n", "\r\n", "mixed"] {
        let original = format!("{PREFIX}{body}{TAIL}");
        let expected = format!("{PREFIX}{edited}{TAIL}");
        run_case(
            &json!({
                "id":id, "source":original, "caretByte":PREFIX.len()+caret,
                "originalDisk":disk(&original,eol), "finalDisk":disk(&expected,eol),
                "steps":[{"text":after,"ownUndo":true}], "requiresEdit":true
            }),
            eol,
        );
    }
}

#[test]
fn existing_callout_title_marker_case_and_minus_are_untouched() {
    edit(
        "callout-title",
        "> [!TiP]- QA title\n>   beta  text\n> - one",
        "QA t",
        "X",
    );
}

#[test]
fn existing_callout_body_plus_and_list_spacing_are_untouched() {
    edit(
        "callout-body",
        "> [!tip]+ QA title\n>   beta  text\n> - one",
        ">   b",
        "X",
    );
}

#[test]
fn reference_label_and_neighbor_edits_preserve_the_definition() {
    edit("reference-label", REFERENCE, "QA [l", "X");
    edit("reference-neighbor", REFERENCE, " and", "X");
}

#[test]
fn typing_a_callout_marker_keeps_a_normal_quote() {
    let original = format!("{PREFIX}Z{TAIL}");
    let marker = "> [!tip]+ QA title";
    let mut steps: Vec<Value> = marker.chars().map(|c| json!({"text":c})).collect();
    steps[1]["path"] = json!("doc/blockquote/paragraph");
    steps[1]["textContent"] = json!("");
    let last = steps.last_mut().unwrap();
    last["path"] = json!("doc/blockquote/paragraph");
    last["textContent"] = json!("[!tip]+ QA title");
    for eol in ["\n", "\r\n", "mixed"] {
        run_case(
            &json!({
                "id":"typed-callout","source":original,"caretByte":PREFIX.len(),
                "endByte":PREFIX.len()+1,"originalDisk":disk(&original,eol),
                "steps":steps,"requiresEdit":true,"untouchedSuffix":TAIL
            }),
            eol,
        );
    }
}

#[component]
fn ReferenceWorkbench() -> impl IntoElement {
    let source = FILE.with(|path| NativeView::open_file(&path.borrow()).unwrap());
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    let controls = ResourceControls::new(gate.clone(), source.clone());
    let editor = rich_editor().editor(gate.session());
    view()
        .child(editor)
        .child(view().label("inspect definitions").on_press(move |_: &()| {
        let s = gate.session();
        for (label, href, external) in [
            ("label", "./old.md", false),
            ("blocked", "./old.txt", false),
            ("remote", NETWORK, true),
        ] {
            let state = s.state();
            let raw = source.snapshot().unwrap().rope.to_string();
            let p = Projection::parse(state.schema(), raw.clone()).unwrap();
            let pos = p.rich_position(raw.find(label).unwrap() + 1).unwrap();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), pos, None));
            s.dispatch(tr).unwrap();
            controls.begin(ResourceKind::Link).unwrap();
            assert!(controls.open.get() && controls.reference.get() && !controls.creating.get());
            assert_eq!(controls.url.get(), href);
            assert_eq!(controls.text.get(), label);
            assert_eq!(controls.title.get(), "Author Title");
            eprintln!(
                "reference-properties label={label:?} url={href:?} title={:?} external={external}",
                controls.title.get()
            );
            controls.cancel();
            let markdown = href == "./old.md";
            assert_eq!(gate.current_link_hint().is_some(), external || markdown);
            if markdown {
                gate.open_current_link().unwrap();
                let request = gate
                    .take_markdown_activation()
                    .expect("internal navigation");
                assert_eq!(request.link, href);
                assert!(gate.accepts_wiki_activation(&request));
            } else if external {
                gate.open_current_link().unwrap(); // intercepted below, never sent to the OS
            } else {
                assert!(gate.open_current_link().unwrap_err().contains("HTTP"));
            }
            assert!(gate.take_markdown_activation().is_none());
            assert!(!source.is_dirty().unwrap());
        }
    }))
}

#[test]
fn reference_properties_use_the_definition_and_only_http_is_dispatched() {
    let raw = format!(
        "{PREFIX}{REFERENCE}\n\n[blocked][other] and [remote][net]\n\n[other]: ./old.txt \"Author Title\"\n[net]: {NETWORK} \"Author Title\"{TAIL}"
    );
    let dir = std::env::temp_dir().join(format!("texzi-quiet-reference-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("document.md");
    let _cleanup = FixtureFile(file.clone());
    let bytes = disk(&raw, "mixed");
    fs::write(&file, &bytes).unwrap();
    FILE.with(|path| *path.borrow_mut() = file.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.), px(600.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<ReferenceWorkbench>(|| ()));
    let mut action = None;
    let mut urls = Vec::new();
    let mut pressed = false;
    let mut requests = Vec::new();
    for _ in 0..12 {
        core.run_component_tasks();
        // Follow Engine::open_urls for a window without an embedding URL handler.
        core.take_url_opens(&mut requests);
        for (request, url) in requests.drain(..) {
            core.open_url_on_platform(request, url);
        }
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some("inspect definitions") =>
                    {
                        action = Some(id)
                    }
                    MountItem::Command {
                        id: ROOT_ID,
                        command: nsh_core::Command::OpenUrl { id, url },
                    } => {
                        urls.push(url);
                        core.answer_open_url(id, true);
                    }
                    _ => (),
                }
            }
        }
        if let Some(id) = action.take()
            && !pressed
        {
            pressed = true;
            assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
        }
    }
    assert!(pressed);
    assert_eq!(urls, [NETWORK]);
    assert_eq!(fs::read(file).unwrap(), bytes.as_bytes());
}
