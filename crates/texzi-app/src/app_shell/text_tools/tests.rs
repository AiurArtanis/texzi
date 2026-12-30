use super::*;
use crate::{editor_owner::NativeView, toolbox_catalog::TOOLS};
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, Op, Size,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::time::Instant;

thread_local! {
    static OPEN: RefCell<Option<(String, &'static str, bool)>> = const { RefCell::new(None) };
    static MOUNTED: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
}

#[component]
fn Editor() -> impl IntoElement {
    let (raw, name, rich) = OPEN.take().unwrap();
    let shell = Shell::new();
    let doc = shell.add_with_mode(NativeView::fixture(&raw), Some(name.into()), Some(rich));
    MOUNTED.set(Some((shell.clone(), doc)));
    groups(shell)
}

struct Fixture {
    core: Core<ApproxTextEngine>,
    shell: Rc<Shell>,
    doc: Rc<Document>,
    _runtime: tokio::runtime::Runtime,
}

impl Fixture {
    fn new(raw: &str, name: &'static str, rich: bool) -> Self {
        OPEN.set(Some((raw.into(), name, rich)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let window = Size::new(px(900.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<Editor>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
        let (shell, doc) = MOUNTED.take().expect("mounted editor");
        let mut fixture = Self {
            core,
            shell,
            doc,
            _runtime: runtime,
        };
        fixture.settle();
        assert_eq!(fixture.with(|_, doc| doc.displayed_rich()), rich);
        fixture
    }

    fn settle(&mut self) {
        for _ in 0..12 {
            self.core.run_component_tasks();
            self.core.run_frame(Instant::now());
            let _ = self.core.commit();
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        data,
                    ) => {
                        self.core.component_event(id, kind, &data);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        self.core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
        }
    }

    fn with<T: 'static>(
        &mut self,
        action: impl FnOnce(&Rc<Shell>, &Rc<Document>) -> T + 'static,
    ) -> T {
        let (shell, doc) = (self.shell.clone(), self.doc.clone());
        let done = Rc::new(RefCell::new(None));
        let result = done.clone();
        self.core
            .apply(Op::Rust(RustOp {
                call: 1,
                run: RustCall::Op(Box::new(move |_| {
                    result.replace(Some(action(&shell, &doc)));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
        self.settle();
        done.take().unwrap()
    }

    /// Selects the first match of `text` in rich text, or puts the caret there.
    fn select_rich(&mut self, text: &'static str, caret: bool) {
        self.with(move |_, doc| {
            let state = doc.gate.session().state();
            let mut found = None;
            state.doc().descendants(&mut |node, position, _, _| {
                if let (None, Some(at)) = (found, node.text().and_then(|value| value.find(text))) {
                    let start = node.text().unwrap()[..at].encode_utf16().count();
                    found = Some(position + start);
                }
                true
            });
            let from = found.expect("text in one node");
            let to = from
                + if caret {
                    0
                } else {
                    text.encode_utf16().count()
                };
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), from, Some(to)));
            doc.gate.session().dispatch(tr).unwrap();
        });
    }

    fn run(&mut self, id: &'static str) -> String {
        self.with(move |shell, _| {
            shell.notice.set(String::new());
            run(shell, id);
        });
        self.with(|shell, _| shell.notice.get())
    }

    fn blocked(&mut self, id: &'static str) -> Option<Block> {
        self.with(move |shell, _| block(tool_by_id(id).unwrap(), &Context::read(shell)))
    }

    fn text(&mut self) -> String {
        self.with(|_, doc| String::from_utf8(doc.source.current_body().unwrap().to_utf8()).unwrap())
    }

    fn undo(&mut self) {
        self.with(|_, doc| doc.gate.shell_history(true).unwrap());
    }
}

const RICH: &str =
    "Hello **bold** (some text)\r\n\r\n- item\r\n\r\n> quoted\r\n\r\nplain words\r\n";

#[test]
fn every_added_command_has_an_action_in_each_view_it_offers() {
    let unavailable = crate::i18n::text("shell.actionUnavailable");
    for rich in [false, true] {
        for tool in TOOLS.iter().filter(|tool| handles(tool.id)) {
            let offered = match tool.view {
                Support::Plain => !rich,
                Support::Rich | Support::Semantic => rich,
                _ => true,
            };
            if !offered || tool.id.starts_with("texzi.find.") {
                continue;
            }
            let mut fixture = Fixture::new("one (two)\n\nthree", "notes.md", rich);
            let notice = fixture.run(tool.id);
            assert_ne!(notice, unavailable, "{} rich={rich}", tool.id);
        }
    }
}

#[test]
fn rich_case_tools_keep_marks_and_refuse_to_join_across_them() {
    let mut fixture = Fixture::new(RICH, "notes.md", true);
    fixture.with(|_, doc| {
        let state = doc.gate.session().state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), 1, Some(11)));
        doc.gate.session().dispatch(tr).unwrap();
    });
    assert_eq!(fixture.blocked("texzi.text.upper"), None);
    let mixed = fixture.blocked("texzi.text.snake").unwrap();
    assert!(mixed.switch && !mixed.reason.is_empty());
    assert_eq!(fixture.run("texzi.text.upper"), "");
    assert_eq!(
        fixture.text(),
        RICH.replace("Hello **bold**", "HELLO **BOLD**")
    );
    fixture.undo();
    assert_eq!(fixture.text(), RICH);
}

#[test]
fn rich_selection_tools_stay_in_the_block() {
    let mut fixture = Fixture::new(RICH, "notes.md", true);
    let selected = |fixture: &mut Fixture| {
        fixture.with(|_, doc| {
            let state = doc.gate.session().state();
            let selection = state.selection();
            (selection.from(), selection.to())
        })
    };
    fixture.select_rich("ome text", true);
    assert_eq!(fixture.run("texzi.selection.word"), "");
    let (from, to) = selected(&mut fixture);
    assert_eq!(to - from, "some".len());
    assert_eq!(fixture.run("texzi.selection.brackets"), "");
    let (from, to) = selected(&mut fixture);
    assert_eq!(to - from, "some text".len());
    assert!(!fixture.run("texzi.selection.brackets").is_empty());
    assert_eq!(fixture.run("texzi.selection.paragraph"), "");
    let (from, to) = selected(&mut fixture);
    assert_eq!(to - from, "Hello bold (some text)".len());
    assert_eq!(fixture.text(), RICH);
}

#[test]
fn rich_block_styles_change_one_block_and_undo_together() {
    let mut fixture = Fixture::new(RICH, "notes.md", true);
    for (id, block) in [
        ("texzi.markdown.heading2", "## plain words"),
        ("texzi.markdown.bulletList", "- plain words"),
        ("texzi.markdown.orderedList", "1. plain words"),
        ("texzi.markdown.taskList", "- [ ] plain words"),
        ("texzi.markdown.blockquote", "> plain words"),
    ] {
        fixture.select_rich("plain", true);
        assert_eq!(fixture.blocked(id), None, "{id}");
        assert_eq!(fixture.run(id), "", "{id}");
        assert_eq!(fixture.text(), RICH.replace("plain words", block), "{id}");
        fixture.undo();
        assert_eq!(fixture.text(), RICH, "{id}");
    }
    fixture.select_rich("item", true);
    assert_eq!(fixture.run("texzi.markdown.bulletList"), "");
    assert_eq!(fixture.text(), RICH.replace("- item", "item"));
}

#[test]
fn unmet_requirements_name_a_reason_and_offer_plain_text_only_when_it_helps() {
    let mut fixture = Fixture::new(RICH, "notes.md", true);
    assert_eq!(fixture.blocked("texzi.selection.line"), None);
    let lines = fixture.blocked("texzi.text.sortAsc").unwrap();
    assert!(lines.switch);
    fixture.select_rich("quoted", true);
    assert!(fixture.blocked("texzi.markdown.blockquote").unwrap().switch);
    let json = fixture.blocked("texzi.text.minifyJson").unwrap();
    assert_ne!(json.reason, "");

    let mut plain = Fixture::new("a\nb", "notes.txt", false);
    assert_eq!(plain.blocked("texzi.text.sortAsc"), None);
    let markdown = plain.blocked("texzi.markdown.bulletList").unwrap();
    assert_eq!(markdown.reason, crate::i18n::text("tool.markdownOnly"));
    assert!(!markdown.switch);
    let selection = plain.blocked("texzi.text.upper").unwrap();
    assert_eq!(selection.reason, crate::i18n::text("tool.selectFirst"));
    let carets = plain.blocked("texzi.multicursor.removeLast").unwrap();
    assert_eq!(carets.reason, crate::i18n::text("tool.oneCaret"));
}

#[test]
fn plain_text_fallback_switches_the_view_and_then_runs_the_command() {
    let mut fixture = Fixture::new(RICH, "notes.md", true);
    fixture.select_rich("item", true);
    fixture.with(|shell, _| switch_and_run(shell, "texzi.text.sortAsc"));
    assert!(!fixture.with(|_, doc| doc.displayed_rich()));
    assert_eq!(fixture.with(|shell, _| shell.panel.get()), "text-transform");
    assert_eq!(fixture.text(), RICH);
}

#[test]
fn generated_identifiers_are_random_version_4() {
    let (first, second) = (uuid().unwrap(), uuid().unwrap());
    assert_ne!(first, second);
    assert_eq!(first.len(), 36);
    assert_eq!(
        first
            .match_indices('-')
            .map(|(at, _)| at)
            .collect::<Vec<_>>(),
        [8, 13, 18, 23]
    );
    assert_eq!(first.as_bytes()[14], b'4');
    assert!(matches!(first.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
}
