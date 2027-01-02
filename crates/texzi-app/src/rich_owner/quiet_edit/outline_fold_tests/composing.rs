//! #330: what an input method composes belongs to the place where it was begun.
//! Until it is done the pointer changes neither the text nor the caret.
use super::*;
use nsh_core::{MouseButton, PointerType, TouchEvent, TouchPhase, TouchPoint, keymap::Modifiers};

/// The pointer goes down at `from`, `clicks` times, moves to `to` and goes up.
fn pointer(w: &mut Mounted, from: Point<Points>, to: Point<Points>, clicks: u32, ctrl: bool) {
    let content = *w.content.iter().find(|&&id| w.left(id)).unwrap();
    let origin = w.core.measure(content).unwrap().page;
    let modifiers = Modifiers {
        ctrl,
        ..Default::default()
    };
    let press = |at, clicks| {
        EventPayload::Press(PressEvent {
            position: at,
            page_position: origin + at,
            clicks,
            modifiers,
            ..Default::default()
        })
    };
    let mut path = vec![content];
    while let Some(parent) = w.parents.get(path.last().unwrap()) {
        path.push(*parent);
    }
    for click in 1..=clicks {
        w.event(content, EventKind::PressDown, press(from, click));
        let route = [
            (TouchPhase::Start, from),
            (TouchPhase::Move, to),
            (TouchPhase::End, to),
        ];
        for (i, (phase, at)) in route.into_iter().enumerate() {
            if i == 1 && from == to {
                continue;
            }
            let touch = TouchPoint {
                id: 1,
                target: content,
                path: path.clone(),
                page: origin + at,
                location: at,
                changed: true,
                tilt_x: 0.,
                tilt_y: 0.,
                pointer_type: PointerType::Mouse,
                pressure: TouchPoint::default_pressure(phase, true),
            };
            let touch = TouchEvent {
                phase,
                timestamp: i as f64 * 20.,
                points: vec![touch],
                activated: None,
                modifiers,
            };
            let touch = EventPayload::Touch(Box::new(touch));
            w.core.component_event(ROOT_ID, EventKind::Touch, &touch);
            w.settle();
        }
        let release = MouseEvent::released(to, origin + to, modifiers, MouseButton::Left);
        w.event(content, EventKind::MouseUp, EventPayload::Mouse(release));
        w.event(content, EventKind::PressUp, press(to, click));
    }
}

fn compose(w: &mut Mounted, composing: bool, text: &str) {
    let sink = w.left_sink();
    let state = [
        ("composing", PayloadValue::Bool(composing)),
        ("text", PayloadValue::Str(text.to_owned())),
    ];
    w.event(
        sink,
        EventKind::CompositionChange,
        EventPayload::Map(state.to_vec()),
    );
}

fn input(w: &mut Mounted, text: &str) {
    let sink = w.left_sink();
    let text = EventPayload::Text {
        text: text.to_owned(),
        count: 1,
    };
    w.event(sink, EventKind::ChangeText, text);
}

/// The text, how often it changed, and everything the view says of its caret.
fn state(w: &mut Mounted) -> String {
    w.action(|(source, gates)| {
        let shown = gates[0].session().state();
        let rich = gates[0].selection_view().snapshot().unwrap();
        let history = source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap());
        format!(
            "{:?} {:?} {:?} {} {} {:?} {history:?}",
            rich.rope.to_string(),
            shown.doc().text_content(),
            (shown.selection().anchor(), shown.selection().head()),
            rich.revision,
            rich.view_epoch,
            rich.selections,
        )
    })
}

fn text(w: &mut Mounted) -> String {
    w.action(|(source, _)| source.snapshot().unwrap().rope.to_string())
}

const TEXT: &str = "甲乙丙\n\n丁 **戊** 己\n\n- [ ] 任务 庚辛\n\n末段";

/// C03. The press came before the text of the input method, which then went
/// into the paragraph under the pointer.
#[test]
fn a_press_while_an_input_method_composes_moves_nothing() {
    for live in [true, false] {
        for commit in [true, false] {
            with_doc(TEXT, |w| {
                w.action(move |(_, gates)| gates[0].set_live_source(live));
                w.place(3, 3);
                let sink = w.left_sink();
                w.event(sink, EventKind::Focus, EventPayload::None);
                w.key("shift+right");
                w.key("left");
                compose(w, true, "zhong");
                input(w, "zhong");
                let begun = state(w);
                let at = |w: &mut Mounted, word: &str| {
                    let pos = w.position(word);
                    let bounds = w.sessions()[0].coords_at_pos(pos).unwrap();
                    Point::new(
                        bounds.origin.x + px(1.),
                        bounds.origin.y + bounds.size.height * 0.5,
                    )
                };
                let (one, two) = (at(w, "己"), at(w, "末段"));
                for (from, to, clicks, ctrl) in [
                    (one, one, 1, false),
                    (two, two, 2, false),
                    (two, two, 3, false),
                    (one, two, 1, false),
                    (two, one, 1, true),
                ] {
                    pointer(w, from, to, clicks, ctrl);
                    assert_eq!(state(w), begun, "{live} {clicks} {ctrl}");
                    assert!(w.sessions()[0].composing());
                }
                // An input method that is cancelled takes its letters back.
                input(w, if commit { "中" } else { "" });
                compose(w, false, "");
                if commit {
                    assert_eq!(text(w), TEXT.replacen("乙丙", "乙中丙", 1), "{live}");
                    w.undo();
                }
                assert_eq!(text(w), TEXT, "one step takes it back");
                // From now on the pointer does what it always does.
                pointer(w, two, two, 1, false);
                input(w, "新");
                assert_eq!(text(w), TEXT.replacen("末段", "新末段", 1), "{live}");
            });
        }
    }
}

/// N03. A row or a column that is dragged shows a line where it would go. An
/// input method that begins ends the drag, and the line goes with it.
#[test]
fn a_table_drag_that_an_input_method_ends_leaves_no_line_behind() {
    use crate::{
        rich_projection::table_alignment::tests::rectangle, table_controls::cell_position,
    };
    const TABLE: &str = "邻\n\n| a | b |\n|---|---|\n| c | d |\n| e | f |\n";
    for column in [false, true] {
        with_doc(TABLE, |w| {
            let sink = w.left_sink();
            w.event(sink, EventKind::Focus, EventPayload::None);
            let session = w.sessions()[0].clone();
            let (line, moved) = if column {
                (
                    [1, 0, 0, 2, 0],
                    "邻\n\n| b | a |\n|---|---|\n| d | c |\n| f | e |\n",
                )
            } else {
                (
                    [1, 1, 0, 1, 1],
                    "邻\n\n| a | b |\n|---|---|\n| e | f |\n| c | d |\n",
                )
            };
            for composed in [true, false] {
                w.action(move |(_, gates)| {
                    let session = gates[0].session();
                    let state = session.state();
                    let mut tr = state.tr();
                    tr.set_selection(rectangle(&state, &serde_json::json!(line)));
                    session.dispatch(tr).unwrap();
                });
                let doc = session.state().doc().clone();
                let table = doc.child(0).node_size();
                let grid = session.table_viewport(table);
                let grid = grid.or_else(|| session.node_rect(table)).unwrap();
                let cell = |row, col| {
                    let at = cell_position(&doc, 1, row, col).unwrap() - 2;
                    session.node_rect(at).unwrap()
                };
                let grip = |row, col| {
                    let cell = cell(row, col);
                    let middle = cell.size * 0.5;
                    match column {
                        true => Point::new(cell.origin.x + middle.width, grid.origin.y),
                        false => Point::new(grid.origin.x, cell.origin.y + middle.height),
                    }
                };
                let (from, to) = match column {
                    true => (grip(0, 0), grip(0, 1)),
                    false => (grip(1, 0), grip(2, 0)),
                };
                let content = *w.content.iter().find(|&&id| w.left(id)).unwrap();
                let mut mouse = MouseEvent::default();
                (mouse.position, mouse.page_position) = (from, from);
                w.event(content, EventKind::MouseMove, EventPayload::Mouse(mouse));
                let press = PressEvent {
                    position: from,
                    page_position: from,
                    clicks: 1,
                    ..Default::default()
                };
                w.event(content, EventKind::PressDown, EventPayload::Press(press));
                session.drag_to(to);
                w.settle();
                assert_eq!(w.drop_lines.len(), 1, "column {column}");
                if composed {
                    compose(w, true, "zhong");
                    input(w, "zhong");
                    assert!(w.drop_lines.is_empty(), "column {column}");
                }
                // The pointer goes on all the same, and comes up.
                session.drag_to(from);
                session.drag_to(to);
                w.settle();
                assert_eq!(w.drop_lines.is_empty(), composed, "column {column}");
                session.end_drag();
                w.settle();
                assert!(w.drop_lines.is_empty());
                if composed {
                    input(w, "");
                    compose(w, false, "");
                    assert_eq!(text(w), TABLE);
                }
            }
            assert_eq!(text(w), moved);
            w.undo();
            assert_eq!(text(w), TABLE);
        });
    }
}
