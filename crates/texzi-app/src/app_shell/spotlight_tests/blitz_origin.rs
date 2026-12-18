use super::{Harness, rich_origin::checked};
use nsh_base::{
    editor::{EditorApi, EditorPosition, EditorSelection, ExternalDocument},
    rich_editor::view::RichEditorApi,
};
use std::time::Instant;

fn exercise(rich: bool, shortcut: bool, right: bool) {
    scenario(rich, shortcut, right, false)
}
fn scenario(rich: bool, shortcut: bool, right: bool, stale: bool) {
    run(rich, shortcut, right, stale, false)
}
#[test]
fn cancelled_unfocused_blitz_press_does_not_shadow_semantic_invoke() {
    run(false, false, false, false, true)
}
fn run(rich: bool, shortcut: bool, right: bool, stale: bool, invoke: bool) {
    use nsh_core::{
        desktop::{WindowEvent, WindowMode, WindowPlacement, WindowState},
        prelude::*,
    };
    let mut h = Harness::new();
    assert!(h.press("escape").consumed());
    h.pump_editor_layout = true;
    checked(&mut h, move |shell| {
        shell.add_with_mode(
            crate::editor_owner::NativeView::fixture("左🧭右乙"),
            Some("blitz-origin.md".into()),
            Some(rich),
        );
    });
    if right {
        checked(&mut h, move |shell| {
            let second = shell.mount_split(&shell.current().unwrap(), false).unwrap();
            if rich {
                second.gate.to_rich();
            }
            shell.second_active.set(true);
        });
    }
    h.focus_request = None;
    checked(&mut h, |shell| shell.focus_active_page());
    let id = h.focus_request.expect("focused document");
    h.core.set_states(id, nsh_core::tailwind::state::FOCUSED);
    h.core
        .component_event(id, EventKind::Focus, &EventPayload::None);
    h.settle();
    checked(&mut h, move |shell| {
        let doc = shell.current().unwrap();
        assert_eq!(doc.editing_focus.get(), Some(rich));
        if rich {
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_selection(4, 4);
        } else {
            doc.reference
                .api::<EditorApi>()
                .unwrap()
                .set_selections(vec![EditorSelection::caret(EditorPosition::new(0, 3))]);
        }
    });
    checked(&mut h, |shell| {
        let doc = shell.current().unwrap();
        let origin = doc.gate.selection_view().snapshot().unwrap();
        eprintln!(
            "origin {:?} rev={} epoch={}",
            origin.selections.ranges, origin.revision, origin.view_epoch
        );
        assert_eq!(origin.selections.ranges, [(7, 7)]);
        assert!(doc.gate.capture_focus_selection().is_some());
    });
    if shortcut {
        checked(&mut h, move |shell| shell.blitz.test_local_notice(id));
    } else {
        let button = *h
            .control_labels
            .iter()
            .find(|(id, label)| label.as_str() == "闪写" && h.core.listens(**id, EventKind::Press))
            .expect("rail")
            .0;
        assert_eq!(h.frame_regions["texzi.blitz.launch"], button);
        if invoke {
            h.core.set_states(id, 0);
            h.core
                .component_event(id, EventKind::Blur, &EventPayload::None);
            h.settle();
            checked(&mut h, |s| {
                assert_eq!(s.current().unwrap().editing_focus.get(), None)
            });
        }
        for kind in [EventKind::PressDown, EventKind::PressUp] {
            assert!(h.core.component_event(button, kind, &EventPayload::None));
            h.settle();
        }
        h.core.run_frame(Instant::now());
        h.settle();
        assert!(
            !h.frame_regions.contains_key("blitz-window"),
            "cancel never opens"
        );
        if invoke {
            h.core.set_states(id, nsh_core::tailwind::state::FOCUSED);
            h.core
                .component_event(id, EventKind::Focus, &EventPayload::None);
            h.settle();
        } else {
            for kind in [EventKind::PressDown, EventKind::PressUp] {
                assert!(h.core.component_event(button, kind, &EventPayload::None));
            }
        }
        assert!(
            h.core
                .component_event(button, EventKind::Press, &EventPayload::None)
        );
        h.settle();
    }
    assert!(h.control_labels.values().any(|l| l == "关闭闪写"));
    assert!(
        h.control_labels.values().any(|l| l == "回填"),
        "bound draft must offer explicit insertion"
    );
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(440.), px(214.)));
    let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    state.visible = true;
    state.focused = true;
    h.core.component_event(
        h.frame_regions["blitz-window"],
        EventKind::Window,
        &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
    );
    h.settle();
    let draft = h.frame_regions["texzi.blitz.keyboard-input"];
    h.core
        .component_event(draft, EventKind::Focus, &EventPayload::None);
    h.settle();
    h.core.component_event(
        draft,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "星A😀".into(),
            count: 1,
        },
    );
    h.settle();
    if stale && rich {
        checked(&mut h, |s| s.blitz.test_lose_foreground_after_projection());
    } else if stale {
        checked(&mut h, |s| {
            let d = s.current().unwrap();
            let api = d.reference.api::<EditorApi>().unwrap();
            for n in [0, 3] {
                api.set_selections(vec![EditorSelection::caret(EditorPosition::new(0, n))]);
            }
        });
    }
    if shortcut {
        use nsh_core::{PayloadValue, ROOT_ID, keymap::Keystroke};
        let sheet = h.frame_regions["texzi.blitz"];
        let edge = |h: &mut Harness, code: &'static str, kind, ctrl| {
            let mut e = nsh_core::KeyEvent::default();
            e.code = code.into();
            e.modifiers.ctrl = ctrl;
            assert!(h.core.component_event(sheet, kind, &EventPayload::Key(e)));
            h.settle();
        };
        edge(&mut h, "ControlLeft", EventKind::KeyDown, true);
        edge(&mut h, "Enter", EventKind::KeyDown, true);
        let key = Keystroke::parse_with("ctrl+enter", false).unwrap();
        let action = h
            .keys
            .as_ref()
            .unwrap()
            .find_in(h.frame_regions["blitz-window"], key, true, false)
            .fired()
            .expect("bound Ctrl+Enter");
        assert!(h.core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(action as f64))
        ));
        h.settle();
        edge(&mut h, "Enter", EventKind::KeyUp, true);
        checked(&mut h, |s| {
            assert_eq!(
                s.current()
                    .unwrap()
                    .gate
                    .selection_view()
                    .snapshot()
                    .unwrap()
                    .revision,
                0
            )
        });
        edge(&mut h, "ControlLeft", EventKind::KeyUp, false);
    } else {
        let insert = *h
            .control_labels
            .iter()
            .find(|(id, l)| l.as_str() == "回填" && h.core.listens(**id, EventKind::Press))
            .unwrap()
            .0;
        assert!(
            h.core
                .component_event(insert, EventKind::Press, &EventPayload::None)
        );
        h.settle();
    }
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.core.run_frame(Instant::now());
        h.settle();
    }
    checked(&mut h, move |s| {
        assert_eq!(s.second_active.get(), right);
        let d = s.current().unwrap();
        let v = d.gate.selection_view();
        let end = v.snapshot().unwrap();
        assert!(
            d.gate.capture_focus_selection().is_some(),
            "rendered projection agrees with Store"
        );
        if stale {
            assert_eq!(end.rope.to_string(), "左🧭右乙");
            assert_eq!(end.revision, 0);
            assert_eq!(end.selections.ranges, [(7, 7)]);
            if !rich {
                assert!(end.view_epoch > 1);
            }
            assert_eq!(v.can_history(), (false, false));
            assert!(s.blitz.test_refused("星A😀", rich));
            return;
        }
        assert_eq!(end.rope.to_string(), "左🧭星A😀右乙");
        assert_eq!(end.revision, 1);
        assert_eq!(end.selections.ranges, [(15, 15)]);
        assert_eq!(v.can_history(), (true, false));
        d.gate.shell_history(true).unwrap();
        let original = v.snapshot().unwrap();
        assert_eq!(original.rope.to_string(), "左🧭右乙");
        assert_eq!(original.selections.ranges, [(7, 7)]);
        assert_eq!(v.can_history(), (false, true));
    });
}
#[test]
fn source_rail_blitz() {
    exercise(false, false, false)
}
#[test]
fn rich_rail_blitz() {
    exercise(true, false, false)
}
#[test]
fn source_hotkey_blitz() {
    exercise(false, true, false)
}
#[test]
fn rich_hotkey_blitz() {
    exercise(true, true, false)
}
#[test]
fn selection_roundtrip_invalidates_blitz() {
    scenario(false, true, false, true)
}
#[test]
fn last_foreground_check_follows_rich_projection() {
    scenario(true, true, false, true)
}
#[test]
fn right_rich_group_blitz() {
    exercise(true, true, true)
}
#[test]
fn right_group_blitz() {
    exercise(false, false, true)
}
