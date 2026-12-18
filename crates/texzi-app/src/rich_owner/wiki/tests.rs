use super::*;
use crate::{editor_owner::NativeView, rich_projection::markdown_wiki::WikiTarget};
use nsh_base::rich_editor::{state::TextSelection, view::rich_editor};
use nsh_core::{
    Core, EventKind, EventPayload, MountItem, MouseButton, MouseEvent, PayloadValue, PressEvent,
    ROOT_ID, Size, ViewKind,
    element::{Environment, JsEvent, Root},
    geometry::{Point, Points, px},
    keymap::{Keymap, Keystroke, Modifiers},
    platform::Os,
    prelude::*,
};
use nsh_platform_windows::DWriteTextEngine;
use std::{cell::RefCell, fs, path::PathBuf, rc::Rc, time::SystemTime};

mod relative_pdf;

#[test]
fn mounted_alias_edits_copy_and_reopen_keep_authored_target_and_neighbors() {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;
    let original =
        "前 [[QA 名#目标|old]] 后\r\n\r\n[[Local]] next\n\n[ordinary](https://example.invalid)";
    let raw = original.replace("\r\n", "\n");
    for (id, label, at, before, after) in [
        ("alias", "old", 1, "|old]]", "|oXld]]"),
        ("unaliased", "Local", 2, "[[Local]]", "[[Local|LoXcal]]"),
    ] {
        run_case(
            &json!({"id":id,"source":raw,"originalDisk":original,"caretByte":raw.find(label).unwrap()+at,
            "steps":[{"text":"X","ownUndo":true}],"requiresEdit":true,"finalDisk":original.replace(before,after)}),
            "mixed",
        );
    }
    for (id, label, from, to, expected) in [
        ("whole", "old", 0, 3, "[[QA 名#目标|old]]"),
        ("partial", "old", 1, 2, "[[QA 名#目标|l]]"),
        ("whole-original", "Local", 0, 5, "[[Local]]"),
        ("partial-original", "Local", 1, 3, "[[Local|oc]]"),
    ] {
        let pos = raw.find(label).unwrap();
        run_case(
            &json!({"id":id,"source":raw,"originalDisk":original,"caretByte":pos+from,"endByte":pos+to,
            "key":"copy-markdown","clipboard":expected}),
            "mixed",
        );
    }
}

thread_local! {
    static FILE: RefCell<PathBuf> = RefCell::default();
    static GATE: RefCell<Option<Rc<ModeGate>>> = RefCell::default();
    static ACTION: RefCell<Option<Box<dyn FnOnce(&ModeGate)>>> = RefCell::default();
}

#[test]
fn typing_a_note_before_a_wiki_and_editing_its_label_preserves_both() {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;
    for (source, arrows, final_disk) in [
        (
            "A [[Page|old]] and $x$.",
            2,
            "A [^new][[Page|olXd]] and $x$.",
        ),
        (
            "A X [[Page]] and $x$.",
            4,
            "A [^new]X [[Page|PaXge]] and $x$.",
        ),
    ] {
        let mut steps = vec![json!({"text":"[^new]","ownUndo":true,"save":true})];
        steps.extend((0..arrows).map(|_| json!({"key":"ArrowRight","unpublished":true})));
        steps.push(json!({"text":"X","ownUndo":true}));
        let case = json!({"id":"live-note-and-wiki","source":source,"originalDisk":source,
            "caretByte":2,"steps":steps,"finalDisk":final_disk,
            "expectTypedNote":"[^new]","requiresEdit":true});
        run_case(&case, "mixed");
    }
}

#[test]
fn copying_a_formula_between_wiki_and_note_keeps_only_its_source() {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;
    for (raw, ordinal, exact) in [
        (
            "[[Page|别名]]\r\n\r\n$$\rE=mc^2\n$$\r\n\r\n[^a]: 原字",
            0,
            "$$\rE=mc^2\n$$",
        ),
        (
            "| A | B |\r\n| --- | --- |\n| [[Page\\|别名]]$x$ | $y$[^a] |\r\n\r\n[^a]: 原字",
            0,
            "$x$",
        ),
        (
            "| A | B |\r\n| --- | --- |\n| [[Page\\|别名]]$x$ | $y$[^a] |\r\n\r\n[^a]: 原字",
            1,
            "$y$",
        ),
    ] {
        let disk = format!("head\r\n\r\n{raw}");
        let source = disk.replace("\r\n", "\n").replace('\r', "\n");
        run_case(
            &json!({"id":"copy-equation-by-wiki","source":source,"originalDisk":disk,
            "caretByte":0,"copyNode":["quietEquation",ordinal],"key":"copy-markdown","clipboard":exact}),
            "mixed",
        );
    }
}

#[component]
fn WikiWorkbench() -> impl IntoElement {
    let source = FILE.with(|f| NativeView::open_file(&f.borrow()).unwrap());
    let gate = ModeGate::new_with_document_path(
        source.clone(),
        source.sibling().unwrap(),
        signal(FILE.with(|f| Some(f.borrow().clone()))),
    );
    gate.to_rich();
    GATE.with(|g| *g.borrow_mut() = Some(gate.clone()));
    view()
        .size_full()
        .child(rich_editor().editor(gate.session()))
        .child(
            view()
                .label("wiki test action")
                .on_press(move |_: &()| ACTION.with(|slot| slot.take().unwrap()(&gate))),
        )
}

#[derive(Default)]
struct Mount {
    sink: Option<u32>,
    action: Option<u32>,
    content: Option<u32>,
    keys: Option<Arc<Keymap>>,
    file_opens: Vec<PathBuf>,
}
impl Mount {
    fn settle(&mut self, core: &mut Core<DWriteTextEngine>) {
        for _ in 0..12 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.sink = Some(id),
                        MountItem::Events { id, events }
                            if events.contains(EventKind::TextDrop)
                                && events.contains(EventKind::MouseUp) =>
                        {
                            self.content = Some(id)
                        }
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref() == Some("wiki test action") =>
                        {
                            self.action = Some(id)
                        }
                        MountItem::Keymap(k) => self.keys = Some(k),
                        MountItem::Command {
                            id: ROOT_ID,
                            command: nsh_core::Command::FileRequest { id, request },
                        } => {
                            let nsh_core::file_dialog::FileRequest::OpenPath(path) = *request
                            else {
                                panic!("unexpected file request");
                            };
                            self.file_opens.push(path);
                            core.component_event(
                                ROOT_ID,
                                EventKind::FileRequest,
                                &EventPayload::file_answer(id, vec![]),
                            );
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(id, kind, payload) => {
                        core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
        }
    }
    fn inspect<T: 'static>(
        &self,
        core: &mut Core<DWriteTextEngine>,
        f: impl FnOnce(&ModeGate) -> T + 'static,
    ) -> T {
        let result = Rc::new(RefCell::new(None));
        let out = result.clone();
        ACTION.with(|s| *s.borrow_mut() = Some(Box::new(move |g| *out.borrow_mut() = Some(f(g)))));
        assert!(core.component_event(self.action.unwrap(), EventKind::Press, &EventPayload::None));
        result.take().unwrap()
    }
}

#[test]
fn mounted_ctrl_release_and_ctrl_enter_deliver_only_current_authored_request() {
    let root = std::env::temp_dir().join(format!(
        "texzi-wiki-mounted-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let file = root.join("源.md");
    let raw = "QA [[./笔记 空间#目标 标题|别名]] TERM\r\n\r\n# 目标 标题\n\n\x60[[代码]]\x60 和 [[#目标 标题]]。\n";
    fs::write(&file, raw).unwrap();
    FILE.with(|f| *f.borrow_mut() = file.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut core = Core::new(DWriteTextEngine::default(), Size::new(px(900.), px(480.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<WikiWorkbench>(|| ()));
    let mut m = Mount::default();
    m.settle(&mut core);
    assert!(core.component_event(m.sink.unwrap(), EventKind::Focus, &EventPayload::None));
    m.settle(&mut core);
    let session = GATE.with(|g| g.borrow().as_ref().unwrap().session());
    assert_eq!(
        session.state().doc().child(0).text_content(),
        "QA 别名 TERM"
    );
    let pos = 4;
    let coords = session.coords_at_pos(pos).unwrap();
    let next = session.coords_at_pos(pos + 1).unwrap();
    let local = Point::new(
        px((coords.origin.x.0 + next.origin.x.0) / 2.),
        px(coords.origin.y.0 + coords.size.height.0 / 2.),
    );
    // This synthetic workbench starts at the root origin; use the platform
    // geometry's own page origin when the backend has already measured it.
    let page = session.page_coords_at_pos(pos).map_or(local, |p| {
        Point::new(
            p.origin.x + (local.x - coords.origin.x),
            p.origin.y + (local.y - coords.origin.y),
        )
    });
    let content = m.content.unwrap();
    let pointer = |core: &mut Core<DWriteTextEngine>,
                   at: Point<Points>,
                   page: Point<Points>,
                   ctrl: bool,
                   down: bool| {
        let modifiers = Modifiers {
            ctrl,
            ..Default::default()
        };
        let (kind, payload) = if down {
            (
                EventKind::PressDown,
                EventPayload::Press(PressEvent {
                    position: at,
                    page_position: page,
                    modifiers,
                    clicks: 1,
                }),
            )
        } else {
            (
                EventKind::MouseUp,
                EventPayload::Mouse(MouseEvent::released(at, page, modifiers, MouseButton::Left)),
            )
        };
        assert!(core.component_event(content, kind, &payload));
    };
    let bound = m.inspect(&mut core, move |g| {
        let owner = g.active.borrow().as_ref().unwrap().clone();
        owner.wiki_at(&owner.session.state(), pos)
    });
    assert_eq!(
        bound.map(|(r, l)| (r, l.label().to_owned())),
        Some((4..6, "别名".to_owned()))
    );
    pointer(&mut core, local, page, true, true);
    m.settle(&mut core);
    assert!(m.inspect(&mut core, |g| g.take_wiki_activation()).is_none());
    pointer(&mut core, local, page, true, false);
    let clicked = m
        .inspect(&mut core, |g| g.take_wiki_activation())
        .expect("completed modified click on the alias glyph");
    assert_eq!(clicked.link.label(), "别名");
    assert_eq!(clicked.link.heading(), Some("目标 标题"));
    assert_eq!(&raw[clicked.link.source.clone()], clicked.link.authored());
    assert!(m.inspect(&mut core, |g| g.take_wiki_activation()).is_none());
    pointer(&mut core, local, page, false, true);
    pointer(&mut core, local, page, false, false);
    m.settle(&mut core);
    assert!(m.inspect(&mut core, |g| g.take_wiki_activation()).is_none());

    let second = m.inspect(&mut core, |g| {
        let owner = g.active.borrow().as_ref().unwrap().clone();
        let p = owner.projection.borrow();
        let source = p.source.find("[[#目标 标题]]").unwrap() + 2;
        let at = p.rich_position(source).unwrap();
        drop(p);
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), at, None));
        owner.session.dispatch(tr).unwrap();
        at
    });
    m.settle(&mut core);
    let stroke = Keystroke::parse_with("ctrl+enter", false).unwrap();
    let command = m
        .keys
        .as_ref()
        .unwrap()
        .find(stroke, true, false)
        .fired()
        .unwrap();
    assert!(core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(command as f64))
    ));
    let key = m
        .inspect(&mut core, |g| g.take_wiki_activation())
        .expect("registered Ctrl+Enter");
    assert_eq!(key.link.authored(), "[[#目标 标题]]");
    assert_eq!(key.link.destination(None), Ok(WikiDestination::Current));
    assert_eq!(session.state().selection().head(), second);
    let current = key.clone();
    assert!(m.inspect(&mut core, move |g| g.accepts_wiki_activation(&current)));
    assert_eq!(fs::read(&file).unwrap(), raw.as_bytes());
    assert!(!m.inspect(&mut core, |g| g.source.is_dirty().unwrap()));
    m.inspect(&mut core, move |g| {
        let source = g.rich.sibling().unwrap();
        let other = ModeGate::new(source.clone(), source.sibling().unwrap());
        other.to_rich();
        assert!(!other.accepts_wiki_activation(&key));
        let owner = g.active.borrow().as_ref().unwrap().clone();
        let state = owner.session.state();
        let mut tr = state.tr();
        tr.insert_text("X", None, None);
        owner.session.dispatch(tr).unwrap();
        assert!(
            !g.accepts_wiki_activation(&key),
            "an edit invalidates the activation"
        );
    });
    fs::remove_file(&file).unwrap();
    fs::remove_dir(&root).unwrap();
    GATE.with(|g| g.take());
}
