//! The card of an offer is pressed in a mounted window with two panes.
use super::super::*;
use super::KEY;
use crate::{editor_owner::NativeView, table_controls::cell_position};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Command as MountCommand, Core, EventKind, EventPayload,
    MountItem, NodeId, Op, PayloadValue,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::{collections::BTreeMap, time::Instant};

const TABLE: &str = "| a | b |\n|:--|--:|\n| c | d |\n\nafter\n";
const OTHER: &str = "| e | f |\n|---|---|\n| g | h |\n\nother\n";
const PASTED: &str = "x|y";
const UNDO_AND_EDIT: &str = "撤销并编辑整行源码";
/// The cells that the tests paste into.
const HEAD: (usize, usize) = (0, 0);
const BODY: (usize, usize) = (1, 0);

#[derive(Clone)]
struct Panes {
    shell: Rc<Shell>,
    left: Rc<Document>,
    right: Rc<Document>,
}

thread_local! {
    static PANES: RefCell<Option<Panes>> = const { RefCell::new(None) };
}

fn workbench(same_document: bool) -> View {
    let shell = Shell::new();
    let path = |name: &str| Some(PathBuf::from(format!(r"C:\texzi-test\{name}.md")));
    let left = shell.add_with_mode(NativeView::fixture(TABLE), path("left"), Some(true));
    let right = if same_document {
        let right = shell.mount_split(&left, false).unwrap();
        right.gate.to_rich();
        right
    } else {
        let right = shell.make_document(2, NativeView::fixture(OTHER), path("right"), None, true);
        shell.split.set(Some(right.clone()));
        right
    };
    assert!(left.displayed_rich() && right.displayed_rich());
    shell.second_active.set(false);
    PANES.set(Some(Panes {
        shell: shell.clone(),
        left,
        right,
    }));
    view()
        .size_full()
        .child(groups(shell.clone()))
        .child(notifications::layer(shell))
}

#[component]
fn TwoDocuments() -> impl IntoElement {
    workbench(false)
}

#[component]
fn OneDocumentTwice() -> impl IntoElement {
    workbench(true)
}

/// What a press that came too late must leave alone.
#[derive(Debug, PartialEq)]
struct Kept {
    texts: [String; 2],
    revisions: [u64; 2],
    history: [(bool, bool); 2],
    second_active: bool,
    editing: [Option<bool>; 2],
    focus: Option<NodeId>,
}

struct Window {
    core: Core<ApproxTextEngine>,
    buttons: BTreeMap<NodeId, String>,
    /// Where the last request for the keyboard went.
    focus: Option<NodeId>,
    /// Known once the window is mounted.
    panes: Option<Panes>,
    // Dropped after the tree that has its tasks.
    runtime: tokio::runtime::Runtime,
}

impl Window {
    fn run<T>(same_document: bool, test: impl FnOnce(&mut Window) -> T) -> T {
        let size = Size::new(px(1100.0), px(630.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        core.set_task_runtime(runtime.handle().clone());
        let handle = runtime.handle().clone();
        let _entered = handle.enter();
        if same_document {
            core.mount_root(&Root::new::<OneDocumentTwice>(|| ()));
        } else {
            core.mount_root(&Root::new::<TwoDocuments>(|| ()));
        }
        let mut window = Window {
            core,
            buttons: BTreeMap::new(),
            focus: None,
            panes: None,
            runtime,
        };
        window.settle();
        window.panes = Some(PANES.take().expect("mounted panes"));
        let result = test(&mut window);
        let Window { core, runtime, .. } = window;
        drop(core);
        drop(runtime);
        result
    }

    fn settle(&mut self) {
        for _ in 0..12 {
            self.core.run_component_tasks();
            self.core.run_frame(Instant::now());
            let items = self.core.commit().map(|batch| batch.items);
            for item in items.into_iter().flatten() {
                match item {
                    MountItem::ViewProps { id, props } => {
                        let label = props.accessibility.label.as_deref();
                        match label
                            .filter(|_| props.accessibility.role == AccessibilityRole::Button)
                        {
                            Some(label) => self.buttons.insert(id, label.to_owned()),
                            None => self.buttons.remove(&id),
                        };
                    }
                    MountItem::Command {
                        id,
                        command: MountCommand::Focus,
                    } => self.focus = Some(id),
                    MountItem::Delete { id } => {
                        self.buttons.remove(&id);
                    }
                    _ => {}
                }
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout
                        | EventKind::TextLayout
                        | EventKind::FocusIn
                        | EventKind::FocusOut),
                        payload,
                    ) => {
                        self.core.component_event(id, kind, &payload);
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

    /// Runs `act` as the window would, and what it causes.
    fn act<T: 'static>(&mut self, act: impl Fn(&Panes) -> T + 'static) -> T {
        let panes = self.panes.clone().unwrap();
        let result = Rc::new(RefCell::new(None));
        let output = result.clone();
        self.core
            .apply(Op::Rust(RustOp {
                call: 1,
                run: RustCall::Op(Box::new(move |_| {
                    output.replace(Some(act(&panes)));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
        self.settle();
        result.take().expect("ran in the window")
    }

    fn event(&mut self, id: NodeId, kind: EventKind, payload: &EventPayload) {
        assert!(self.core.component_event(id, kind, payload));
        self.settle();
    }

    /// The user's own way into a pane: its editor asks for the keyboard and
    /// gets it.
    fn enter(&mut self, second: bool) -> NodeId {
        self.focus = None;
        self.act(move |panes| panes.shell.focus_group(if second { 2 } else { 1 }));
        let sink = self.focus.expect("the editor asks for the keyboard");
        self.event(sink, EventKind::Focus, &EventPayload::None);
        sink
    }

    /// Pastes `PASTED` behind the letter of `cell` with the platform's event,
    /// and leaves the press of the card that this brings.
    fn paste(&mut self, second: bool, cell: (usize, usize)) -> Rc<dyn Fn()> {
        let sink = self.enter(second);
        self.act(move |panes| {
            let pane = if second { &panes.right } else { &panes.left };
            let state = pane.gate.session().state();
            let at = cell_position(state.doc(), 0, cell.0, cell.1).unwrap() as u32;
            let api = pane.rich_reference.api::<RichEditorApi>().unwrap();
            // Inside the paragraph of the cell, behind its letter.
            api.set_selection(at + 2, at + 2);
        });
        let mut paste = nsh_core::PasteEvent::default();
        paste.text = PASTED.into();
        self.event(
            sink,
            EventKind::Paste,
            &EventPayload::Paste(Box::new(paste)),
        );
        let text = self.kept().texts[usize::from(second)].clone();
        assert!(text.contains(r"x\|y"), "{text}");
        assert!(self.card().is_some(), "the card offers the row");
        let press = self.act(|panes| panes.shell.notifications.press_under_way(KEY));
        press.expect("a card with a button")
    }

    fn card(&self) -> Option<NodeId> {
        let mut found = self
            .buttons
            .iter()
            .filter_map(|(&id, label)| (label == UNDO_AND_EDIT).then_some(id));
        let card = found.next();
        assert_eq!(found.next(), None, "one card at a time");
        card
    }

    fn kept(&mut self) -> Kept {
        let focus = self.focus;
        self.act(move |Panes { shell, left, right }| {
            let both = [left, right];
            let now = both.map(|doc| doc.source.snapshot().unwrap());
            Kept {
                texts: [0, 1].map(|i| now[i].rope.to_string()),
                revisions: [0, 1].map(|i| now[i].revision),
                history: both.map(|doc| doc.source.has_undo_redo().unwrap()),
                second_active: shell.second_active.get(),
                editing: both.map(|doc| doc.editing_focus.get()),
                focus,
            }
        })
    }

    /// Delivers `press` and expects that it only leaves a word about it.
    fn refuse(&mut self, press: &Rc<dyn Fn()>, notice: &str, context: &str) {
        let before = self.kept();
        let press = press.clone();
        self.act(move |panes| {
            panes.shell.notice.set(String::new());
            press();
        });
        let said = self.act(|panes| panes.shell.notice.get());
        assert!(said.contains(notice), "{context}: {said}");
        assert_eq!(self.kept(), before, "{context}");
    }
}

#[test]
fn an_offer_is_withdrawn_when_the_other_document_becomes_active() {
    for second in [false, true] {
        Window::run(false, |window| {
            let context = format!("pasted in the second pane: {second}");
            let press = window.paste(second, BODY);
            let pasted = window.kept();
            assert_eq!(pasted.second_active, second);
            window.enter(!second);
            assert_eq!(window.card(), None, "{context}");
            let after = window.kept();
            assert_eq!(after.second_active, !second);
            assert_eq!(after.texts, pasted.texts, "{context}");
            assert_eq!(after.history, pasted.history, "{context}");
            window.refuse(&press, "已经失效", &context);
            // It does not come back to life with its pane.
            window.enter(second);
            assert_eq!(window.card(), None, "{context}");
            window.refuse(&press, "已经失效", &context);
        });
    }
}

#[test]
fn a_press_in_the_same_turn_as_the_switch_of_the_pane_changes_nothing() {
    Window::run(false, |window| {
        let press = window.paste(false, BODY);
        let before = window.kept();
        window.act(move |panes| {
            panes.shell.second_active.set(true);
            press();
        });
        let after = window.kept();
        assert!(after.second_active);
        assert_eq!(after.texts, before.texts);
        assert_eq!(after.revisions, before.revisions);
        assert_eq!(after.history, before.history);
        assert_eq!(after.focus, before.focus);
        assert_eq!(window.card(), None);
    });
}

#[test]
fn an_offer_ends_with_its_tab_its_view_and_the_page_over_it() {
    type Leave = fn(&Panes);
    let ways: [(&str, Leave); 3] = [
        ("the tab is closed", |panes| {
            panes.shell.remove(panes.left.id);
        }),
        ("the source view", |panes| {
            panes.left.gate.to_source();
            assert!(!panes.left.displayed_rich());
        }),
        ("the settings", |panes| panes.shell.open_settings(false)),
    ];
    for (context, leave) in ways {
        Window::run(false, |window| {
            let press = window.paste(false, BODY);
            let before = window.kept();
            window.act(leave);
            assert_eq!(window.card(), None, "{context}");
            let after = window.kept();
            assert_eq!(after.texts, before.texts, "{context}");
            assert_eq!(after.history, before.history, "{context}");
            window.refuse(&press, "已经失效", context);
        });
    }
}

#[test]
fn a_press_is_refused_while_something_holds_the_editor() {
    type Hold = fn(&Panes, bool);
    let holds: [(&str, Hold); 5] = [
        ("a modal dialog", |panes, on| panes.shell.modal.set(on)),
        ("the hand-over of a tab", |panes, on| {
            panes.shell.handoff_pending.set(on);
        }),
        ("a switch of the view", |panes, on| {
            panes.left.pending_mode.set(on.then_some(false));
        }),
        ("a dialog of the editor", |panes, on| {
            panes.left.controls.resources.open.set(on);
        }),
        ("a read-only view", |panes, on| {
            panes.left.gate.session().set_editable(!on);
        }),
    ];
    for (context, hold) in holds {
        Window::run(false, |window| {
            let press = window.paste(false, BODY);
            window.act(move |panes| hold(panes, true));
            window.refuse(&press, "已经失效", context);
            window.act(move |panes| hold(panes, false));
            // One press, one answer.
            window.refuse(&press, "已经失效", context);
        });
    }
}

#[test]
fn a_press_is_refused_during_a_composition() {
    Window::run(false, |window| {
        let press = window.paste(false, BODY);
        let sink = window.focus.unwrap();
        let composing = EventPayload::Map(vec![("composing", PayloadValue::Bool(true))]);
        window.event(sink, EventKind::CompositionChange, &composing);
        assert!(window.act(|panes| panes.left.gate.busy()));
        window.refuse(&press, "已经失效", "a composition");
        assert!(window.act(|panes| panes.left.gate.busy()));
    });
}

#[test]
fn an_offer_ends_with_an_edit_of_the_same_text_in_the_other_pane() {
    let edit = |window: &mut Window| {
        window.act(|panes| {
            let now = panes.right.source.snapshot().unwrap();
            let end = now.rope.len_bytes();
            let caret = nsh_base::editor::ExternalSelections {
                primary: 0,
                ranges: vec![(end, end)],
            };
            panes
                .right
                .source
                .edit_scoped(
                    now.revision,
                    now.view_epoch,
                    vec![(end..end, "more\n".into())],
                    caret,
                    texzi_document::InputKind::Structural,
                )
                .unwrap();
        });
        let texts = window.kept().texts;
        assert!(texts.iter().all(|text| text.ends_with("after\nmore\n")));
    };
    // The text changes while the first pane stays the active one.
    Window::run(true, |window| {
        let press = window.paste(false, BODY);
        edit(window);
        window.refuse(&press, "没有自动撤销", "an edit from elsewhere");
    });
    // The user goes there to edit, and comes back.
    Window::run(true, |window| {
        let press = window.paste(false, BODY);
        window.enter(true);
        assert_eq!(window.card(), None);
        window.refuse(&press, "已经失效", "the same text, another pane");
        edit(window);
        window.refuse(&press, "已经失效", "the same text, changed there");
        window.enter(false);
        window.refuse(&press, "已经失效", "back in the first pane");
    });
}

#[test]
fn the_button_takes_the_paste_back_and_opens_the_head_with_its_alignments() {
    for same_document in [false, true] {
        for moved in [false, true] {
            Window::run(same_document, |window| {
                let context = format!("same document: {same_document}, caret moved: {moved}");
                let sink = {
                    window.paste(false, HEAD);
                    window.focus.unwrap()
                };
                let other = window.kept().texts[1].clone();
                if moved {
                    // The offer is about the paste, wherever the caret is by now.
                    window.act(|panes| {
                        let state = panes.left.gate.session().state();
                        let end = state.doc().content().size() as u32 - 1;
                        let api = panes.left.rich_reference.api::<RichEditorApi>().unwrap();
                        api.set_selection(end, end);
                    });
                    assert!(window.card().is_some(), "{context}");
                }
                window.focus = None;
                let card = window.card().unwrap();
                window.event(card, EventKind::Press, &EventPayload::None);
                assert_eq!(window.card(), None, "{context}");
                let after = window.kept();
                assert_eq!(after.texts[0], TABLE, "{context}");
                if same_document {
                    assert_eq!(after.texts[1], TABLE, "{context}");
                } else {
                    assert_eq!(after.texts[1], other, "{context}");
                }
                assert_eq!(after.history[0], (false, true), "{context}");
                assert_eq!(after.focus, Some(sink), "{context}");
                assert!(!after.second_active, "{context}");
                let shown = window.act(|panes| {
                    let state = panes.left.gate.session().state();
                    let head = state.selection().resolved_head();
                    head.parent().text_content()
                });
                assert_eq!(shown, "| a | b |\n|:--|--:|", "{context}");
            });
        }
    }
}
