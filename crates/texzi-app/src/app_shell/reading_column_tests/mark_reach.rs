//! A block has its decorations as soon as it is in view: when the document
//! opens, and when the section around it is unfolded.
use super::*;
use nsh_base::rich_editor::state::Decoration;
use nsh_core::{AttributedText, EventKind, EventPayload};

const TEXT: &str =
    "# One\n\nplain #mark here\n\n```json\n{\"key\": 1}\n```\n\nhidden word\n\n# Two\n\nlast\n";

#[component]
fn ReachFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(TEXT),
        Some("reach.md".into()),
        Some(true),
    );
    MOUNTED.with(|slot| slot.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[derive(Default)]
struct Texts {
    drawn: HashMap<NodeId, AttributedText>,
    labels: HashMap<NodeId, String>,
}

impl Texts {
    fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
        settle_layout(core, |item| match item {
            MountItem::Text { id, text, .. } => {
                self.drawn.insert(id, (*text).clone());
            }
            MountItem::ViewProps { id, props } => {
                if let Some(label) = props.accessibility.label {
                    self.labels.insert(id, label.to_string());
                }
            }
            MountItem::AccessibilityLabel {
                id,
                label: Some(label),
            } => {
                self.labels.insert(id, label.to_string());
            }
            MountItem::Delete { id } => {
                self.drawn.remove(&id);
                self.labels.remove(&id);
            }
            _ => {}
        });
    }

    fn drawn(&self, text: &str) -> Option<&AttributedText> {
        self.drawn.values().find(|drawn| drawn.text == text)
    }

    fn press(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
        let button = self.labels.iter().find(|(_, own)| *own == label);
        let button = *button.unwrap_or_else(|| panic!("no {label}")).0;
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        self.settle(core);
    }

    /// The tag, the key of the code and the marked word stand out.
    fn assert_marked(&self, word: bool, when: &str) {
        let differs = |text: &str, at: u32| {
            let drawn = self
                .drawn(text)
                .unwrap_or_else(|| panic!("{when}: no {text:?}"));
            let style = |at| drawn.span_at(at).unwrap().style.clone();
            style(0) != style(at)
        };
        assert!(differs("plain #mark here", 7), "{when}: the tag");
        assert!(differs("{\"key\": 1}", 2), "{when}: the code");
        assert_eq!(differs("hidden word", 7), word, "{when}: the word");
    }
}

#[test]
fn a_block_has_its_decorations_when_it_opens_and_when_it_is_unfolded() {
    let window = Size::new(px(1200.), px(900.));
    let mut core = Core::new(ApproxTextEngine, window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ReachFixture>(|| ()).tokens(crate::origami::initial_tokens()));
    let mut texts = Texts::default();
    texts.settle(&mut core);
    let (_shell, doc) = MOUNTED.with(|slot| slot.take().unwrap());
    texts.assert_marked(false, "opened");

    // A search colours its matches, in folded sections as well.
    let search = |core: &mut Core<ApproxTextEngine>, found: bool| {
        let marked = doc.clone();
        inspect(core, move || {
            let api = marked.rich_reference.api::<RichEditorApi>().unwrap();
            let (mut at, class) = (None, serde_json::json!("bg-(--apricot-soft)"));
            let state = marked.gate.session().state();
            state.doc().descendants(&mut |node, pos, _, _| {
                if node.text() == Some("hidden word") {
                    at = Some(pos + 7);
                }
                true
            });
            let at = at.unwrap();
            let attrs = [("class".into(), class)].into_iter().collect();
            let mark = Decoration::inline(at, at + 4, attrs);
            api.set_external_decorations(found.then_some(mark).into_iter().collect());
        });
    };
    search(&mut core, true);
    texts.settle(&mut core);
    texts.assert_marked(true, "found");

    texts.press(&mut core, "折叠正文 · One");
    assert!(texts.drawn("hidden word").is_none(), "it is folded");
    for found in [false, true] {
        search(&mut core, found);
        texts.settle(&mut core);
    }
    texts.press(&mut core, "展开正文 · One");
    texts.assert_marked(true, "unfolded");
}
