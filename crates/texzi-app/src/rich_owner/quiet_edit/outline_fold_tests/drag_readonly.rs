//! Host-requested block drag against the actual mounted view. The synthetic
//! mouse event establishes a content-to-page transform. No native input is sent.
use super::*;
use nsh_core::{MouseEvent, Point};

pub(super) fn drag(w: &mut Mounted, from: usize, onto: usize, editable: bool) {
    let source = w.sessions()[0].clone();
    let first = source.node_rect(from).expect("source block is mounted");
    let last = source
        .node_rect(onto)
        .expect("destination block is mounted");
    assert!(last.origin.y > first.origin.y);
    let origin = Point::new(first.origin.x + px(3.), first.origin.y + px(3.));
    let mut moved = MouseEvent::default();
    moved.position = origin;
    moved.page_position = origin;
    let content = *w
        .content
        .iter()
        .find(|id| w.left(**id))
        .expect("left content");
    w.event(content, EventKind::MouseMove, EventPayload::Mouse(moved));
    assert!(source.page_node_rect(from).is_some());
    source.drag_block(from, origin);
    w.settle();
    assert_eq!(
        source.state().selection().as_node().is_some(),
        editable,
        "source selection after starting drag"
    );
    // After the destination's midpoint, inside its own measured rectangle.
    let drop_at = Point::new(
        last.origin.x + px(3.),
        last.origin.y + last.size.height * 0.8,
    );
    source.drag_to(drop_at);
    w.settle();
    source.end_drag();
    w.settle();
}

#[test]
fn paragraph_drag_between_measured_blocks_saves_and_undoes_exact_source() {
    let raw = "ALPHA\n\nBRAVO\n\nCHARLIE\n";
    let expected = "ALPHA\n\nCHARLIE\n\nBRAVO\n";
    let mut oracle =
        quiet_core::editor::core::Core::new(quiet_core::markdown::parse_file(raw, "fixture", None));
    let id = |name: &str| {
        quiet_core::editor::core::units(&oracle.doc)
            .into_iter()
            .find(|u| oracle.text_of(u.id).is_some_and(|t| t.text == name))
            .unwrap()
            .id
    };
    let (b, c) = (id("BRAVO"), id("CHARLIE"));
    oracle.move_block(b, c, true);
    let words: Vec<_> = oracle
        .doc
        .blocks
        .iter()
        .map(|b| b.text.text.as_str())
        .collect();
    assert_eq!(words, ["ALPHA", "CHARLIE", "BRAVO"]);
    with_doc(raw, |w| {
        let from = w.position("BRAVO") - 1;
        let onto = w.position("CHARLIE") - 1;
        drag(w, from, onto, true);
        let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
        let bytes = w.save();
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            expected,
            "status {status}"
        );
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn read_only_fold_keeps_view_navigation_but_refuses_typing_and_paragraph_drag() {
    with_doc(SOURCE, |w| {
        let session = w.sessions()[0].clone();
        session.set_editable(false);
        w.settle();
        let first = w.position("One");
        let private = w.position("private");
        let tail = w.position("Two");
        w.place(first, first);
        w.click("折叠正文 · One");
        assert_eq!(w.geometry(private), [false, true]);
        w.type_q();
        w.key("enter");
        drag(w, first - 1, tail - 1, false);
        assert_eq!(w.geometry(private), [false, true]);
        assert!(!w.action(|(native, _)| native.is_dirty().unwrap()));
        w.click("展开正文 · One");
        assert_eq!(w.geometry(private), [true, true]);
        assert_eq!(w.save(), SOURCE.as_bytes());
    });
}

fn with_grips(source: &str, run: impl FnOnce(&mut Mounted)) {
    MENUS.with_borrow_mut(Vec::clear);
    GRIPS.with(|g| g.set(true));
    with_doc(source, run);
    GRIPS.with(|g| g.set(false));
}

fn hover(w: &mut Mounted, label: &str) -> Option<u32> {
    let rows: Vec<_> = w
        .parents
        .keys()
        .filter(|&&id| w.left(id) && w.core.listens(id, EventKind::MouseEnter))
        .copied()
        .collect();
    // Simulate leaving the previous row before finding the next pointer owner.
    for row in &rows {
        if w.core.listens(*row, EventKind::MouseLeave) {
            w.event(
                *row,
                EventKind::MouseLeave,
                EventPayload::Mouse(MouseEvent::default()),
            );
        }
    }
    for row in rows {
        w.event(
            row,
            EventKind::MouseEnter,
            EventPayload::Mouse(MouseEvent::default()),
        );
        if let Some(grip) = w.named(label).into_iter().find(|id| w.left(*id)) {
            return Some(grip);
        }
        if w.core.listens(row, EventKind::MouseLeave) {
            w.event(
                row,
                EventKind::MouseLeave,
                EventPayload::Mouse(MouseEvent::default()),
            );
        }
    }
    None
}

pub(super) fn touch(
    w: &mut Mounted,
    grip: u32,
    phase: nsh_core::TouchPhase,
    page: Point<Points>,
    origin: Point<Points>,
    timestamp: f64,
) {
    use nsh_core::{PointerType, TouchEvent, TouchPoint};
    let mut path = vec![grip];
    let mut current = grip;
    while let Some(&parent) = w.parents.get(&current) {
        path.push(parent);
        current = parent;
    }
    let p = TouchPoint {
        id: 1,
        target: grip,
        path,
        page,
        location: Point::new(page.x - origin.x, page.y - origin.y),
        changed: true,
        pointer_type: PointerType::Mouse,
        pressure: TouchPoint::default_pressure(phase, true),
        tilt_x: 0.,
        tilt_y: 0.,
    };
    // The Core returns false after forwarding root Touch to its responder; the
    // measured source selection and disk below independently prove delivery.
    w.core.component_event(
        ROOT_ID,
        EventKind::Touch,
        &EventPayload::Touch(Box::new(TouchEvent {
            phase,
            timestamp,
            points: vec![p],
            activated: None,
            modifiers: Default::default(),
        })),
    );
    w.settle();
}

#[test]
fn mounted_grip_commits_one_drop_after_threshold_and_ignores_cancel_and_read_only() {
    use nsh_core::TouchPhase;
    let raw = "\u{feff}ALPHA\r\n\r\nBRAVO &amp; B\r\n\r\nCHARLIE\r\n";
    let expected = "\u{feff}ALPHA\r\n\r\nCHARLIE\r\n\r\nBRAVO &amp; B\r\n";
    with_grips(raw, |w| {
        let source = w.sessions()[0].clone();
        let b = w.position("BRAVO") - 1;
        let c = w.position("CHARLIE") - 1;
        let label = "拖动段落 · BRAVO & B";
        let grip = hover(w, label).expect("author's nonempty paragraph offers its real grip");
        let from = source.node_rect(b).unwrap();
        let onto = source.node_rect(c).unwrap();
        let origin = from.origin;
        let start = Point::new(origin.x + px(3.), origin.y + px(3.));
        let below = Point::new(
            onto.origin.x + px(3.),
            onto.origin.y + onto.size.height * 0.8,
        );
        for (dx, phase) in [
            (1., TouchPhase::End),
            (7., TouchPhase::End),
            (22., TouchPhase::Cancel),
        ] {
            let dest = Point::new(start.x, start.y + px(dx));
            touch(w, grip, TouchPhase::Start, start, origin, 0.);
            touch(w, grip, TouchPhase::Move, dest, origin, 20.);
            touch(w, grip, phase, dest, origin, 30.);
            let mut press = nsh_core::PressEvent::default();
            press.clicks = 1;
            press.page_position = dest;
            w.event(grip, EventKind::Press, EventPayload::Press(press));
            MENUS.with_borrow(|entries| {
                assert_eq!(
                    entries.len(),
                    1,
                    "only the first short press opened the menu"
                );
                if dx < 2. {
                    let state = source.state();
                    let node = state.doc().node_at(b).unwrap();
                    let sel = state.selection();
                    assert!(sel.as_node().is_some());
                    assert_eq!((sel.from(), sel.to()), (b, b + node.node_size()));
                    assert_eq!(
                        (entries[0].pos as usize, entries[0].revision),
                        (b, state.revision())
                    );
                    assert_eq!((entries[0].page_x, entries[0].page_y), (dest.x.0, dest.y.0));
                }
            });
            assert!(
                !w.action(|(n, _)| n.is_dirty().unwrap()),
                "distance {dx}, {phase:?}"
            );
            assert_eq!(w.save(), raw.as_bytes());
        }
        touch(w, grip, TouchPhase::Start, start, origin, 100.);
        touch(w, grip, TouchPhase::Move, below, origin, 120.);
        assert!(source.state().selection().as_node().is_some());
        touch(w, grip, TouchPhase::End, below, origin, 130.);
        MENUS.with_borrow(|entries| {
            assert_eq!(entries.len(), 1, "drop cannot open the short-click menu")
        });
        let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
        let bytes = w.save();
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            expected,
            "after drop: {status}"
        );
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
        source.set_editable(false);
        w.settle();
        assert!(
            hover(w, label).is_none(),
            "read-only paragraphs have no grip"
        );
    });
}

fn open_menu(w: &mut Mounted, label: &str) -> RichEditorBlockMenu {
    let grip = hover(w, label).expect("active paragraph grip");
    let mut press = nsh_core::PressEvent::default();
    press.clicks = 1;
    press.page_position = Point::new(px(9.), px(35.));
    MENUS.with_borrow_mut(Vec::clear);
    w.event(grip, EventKind::Press, EventPayload::Press(press));
    MENUS.with_borrow(|v| {
        assert_eq!(v.len(), 1);
        v[0]
    })
}
fn run(
    w: &mut Mounted,
    target: RichEditorBlockMenu,
    action: crate::rich_owner::RichBlockAction,
) -> Result<crate::rich_owner::SlashOutcome, String> {
    w.action(move |(_, g)| {
        assert!(g[0].can_block_action(&target, action));
        g[0].run_block_action(&target, action)
    })
}

#[test]
fn block_menu_conversions_delete_and_add_preserve_neighbor_spelling_and_undo() {
    use crate::rich_owner::{RichBlockAction as A, SlashKind, SlashOutcome};
    for (action, middle) in [
        (A::Heading(3), "### Bravo &amp; B"),
        (A::Quote, "> Bravo &amp; B"),
        (A::Ordered, "1. Bravo &amp; B"),
        (A::Bullet, "- Bravo &amp; B"),
        (A::Todo, "- [ ] Bravo &amp; B"),
        (A::Code, "~~~\r\nBravo & B\r\n~~~"),
        (A::Delete, ""),
        (
            A::AddBelow(SlashKind::Heading(2)),
            "Bravo &amp; B\r\n\r\n## ",
        ),
    ] {
        let raw = "\u{feff}ALPHA &copy;\r\n\r\nBravo &amp; B\r\n\r\nCHARLIE\r\n";
        with_grips(raw, |w| {
            let target = open_menu(w, "拖动段落 · Bravo & B");
            assert!(!w.action(move |(_, g)| g[0].can_block_action(&target, A::Outdent)));
            assert_eq!(
                run(w, target, action),
                Ok(SlashOutcome::Applied),
                "{action:?}"
            );
            let expected = if middle.is_empty() {
                raw.replace("Bravo &amp; B\r\n\r\n", "")
            } else {
                raw.replace("Bravo &amp; B", middle)
            };
            assert_eq!(
                std::str::from_utf8(&w.save()).unwrap(),
                expected,
                "{action:?}"
            );
            assert!(
                !w.action(move |(_, g)| g[0].can_block_action(&target, A::Delete)),
                "expired menu"
            );
            w.undo();
            assert_eq!(w.save(), raw.as_bytes(), "{action:?} undo");
        });
    }
}

#[test]
fn block_menu_preserves_authored_list_bytes_when_indenting_a_paragraph() {
    use crate::rich_owner::RichBlockAction as A;
    let raw = "01) PRIOR &amp; X\r\n\r\nBravo &amp; B\n\nend";
    with_grips(raw, |w| {
        let target = open_menu(w, "拖动段落 · Bravo & B");
        run(w, target, A::Indent).unwrap();
        assert_eq!(
            std::str::from_utf8(&w.save()).unwrap(),
            "01) PRIOR &amp; X\r\n\r\n    Bravo &amp; B\n\nend"
        );
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}
#[test]
fn block_cut_needs_platform_ack_and_original_selection() {
    use crate::rich_owner::RichBlockAction as A;
    use nsh_core::PayloadValue as V;
    let raw = "first\r\n\r\nBravo &amp; B\n\ntail\r\n";
    with_grips(raw, |w| {
        let ack = |w: &mut Mounted, ok| {
            w.event(
                ROOT_ID,
                EventKind::ClipboardWrite,
                EventPayload::Map(vec![("written", V::Bool(ok))]),
            );
        };
        for (action, acknowledged, move_away) in [
            (A::Copy, true, false),
            (A::Cut, false, false),
            (A::Cut, true, true),
            (A::Cut, true, false),
        ] {
            let target = open_menu(w, "拖动段落 · Bravo & B");
            run(w, target, action).unwrap();
            assert!(w.last_clip.as_ref().is_some_and(
                |(text, html)| text.contains("Bravo & B") && html.contains("data-pm-slice")
            ));
            assert!(!w.action(|(n, _)| n.is_dirty().unwrap()));
            if move_away {
                let here = w.position("tail");
                w.place(here, here);
            }
            ack(w, acknowledged);
            let expected = if action == A::Cut && acknowledged && !move_away {
                "first\r\n\r\ntail\r\n"
            } else {
                raw
            };
            assert_eq!(std::str::from_utf8(&w.save()).unwrap(), expected);
        }
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn add_below_inline_form_creates_its_own_paragraph() {
    use crate::rich_owner::{RichBlockAction as A, SlashKind, SlashOutcome};
    for kind in [SlashKind::Text, SlashKind::Link, SlashKind::Image] {
        let raw = "before\r\n\r\nBravo &amp; B\r\n\r\nafter";
        with_grips(raw, |w| {
            let target = open_menu(w, "拖动段落 · Bravo & B");
            let outcome = run(w, target, A::AddBelow(kind)).unwrap();
            assert!(matches!(
                (kind, outcome),
                (SlashKind::Text, SlashOutcome::Applied)
                    | (SlashKind::Link, SlashOutcome::Link)
                    | (SlashKind::Image, SlashOutcome::Image(_))
            ));
            let state = w.sessions()[0].state();
            let at = state.selection().resolved_head();
            assert_eq!(at.index(0), 2);
            assert_eq!(at.parent().content().size(), 0);
            assert_eq!(
                std::str::from_utf8(&w.save()).unwrap(),
                "before\r\n\r\nBravo &amp; B\r\n\r\n\r\n\r\nafter"
            );
            w.undo();
            assert_eq!(w.save(), raw.as_bytes());
        });
    }
}

#[test]
fn moving_past_two_paragraphs_preserves_internal_mixed_endings_and_entity_bytes() {
    let raw = "first\r\n\r\nBravo &amp; B\nBravo two\r\n\r\nThird\n\nFourth\r\n";
    let expected = "first\r\n\r\nThird\n\nFourth\r\n\r\nBravo &amp; B\nBravo two\r\n";
    with_grips(raw, |w| {
        let from = w.position("Bravo") - 1;
        let onto = w.position("Fourth") - 1;
        drag(w, from, onto, true);
        assert_eq!(std::str::from_utf8(&w.save()).unwrap(), expected);
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn empty_plus_requests_only_insertion_and_targets_the_existing_blank() {
    use crate::rich_owner::{RichBlockAction as A, SlashKind, SlashOutcome};
    let raw = "first &amp; A\r\n\r\n\r\n\r\nlast";
    for kind in [SlashKind::Link, SlashKind::Heading(1), SlashKind::Todo] {
        with_grips(raw, |w| {
            let target = open_menu(w, "在空段落插入");
            assert!(target.insert_only);
            let state = w.sessions()[0].state();
            assert!(state.selection().empty());
            assert_eq!(state.selection().head(), target.pos as usize + 1);
            for action in [
                A::Delete,
                A::Cut,
                A::Copy,
                A::Heading(1),
                A::AddBelow(SlashKind::Text),
            ] {
                assert!(!w.action(move |(_, g)| g[0].can_block_action(&target, action)));
            }
            assert_eq!(w.save(), raw.as_bytes());
            let outcome = run(w, target, A::AddBelow(kind)).unwrap();
            if kind == SlashKind::Link {
                assert_eq!(outcome, SlashOutcome::Link);
                assert_eq!(w.save(), raw.as_bytes());
                let source = w.sessions()[0].clone();
                let grip = hover(w, "在空段落插入").unwrap();
                let origin = source.node_rect(target.pos as usize).unwrap().origin;
                let start = Point::new(origin.x + px(2.), origin.y + px(2.));
                let end = Point::new(start.x, start.y + px(24.));
                MENUS.with_borrow_mut(Vec::clear);
                touch(w, grip, nsh_core::TouchPhase::Start, start, origin, 0.);
                touch(w, grip, nsh_core::TouchPhase::Move, end, origin, 20.);
                touch(w, grip, nsh_core::TouchPhase::End, end, origin, 30.);
                let mut release = nsh_core::PressEvent::default();
                release.clicks = 1;
                release.page_position = end;
                w.event(grip, EventKind::Press, EventPayload::Press(release));
                MENUS.with_borrow(|v| assert!(v.is_empty()));
                assert!(source.state().selection().empty());
                assert_eq!(w.save(), raw.as_bytes());
                source.set_editable(false);
                w.settle();
                assert!(hover(w, "在空段落插入").is_none());
                assert!(!w.action(move |(_, g)| g[0].can_block_action(&target, A::AddBelow(kind))));
            } else {
                assert_eq!(outcome, SlashOutcome::Applied);
                let marker = if kind == SlashKind::Todo {
                    "- [ ] "
                } else {
                    "# "
                };
                let expected = format!("first &amp; A\r\n\r\n{marker}\r\n\r\nlast");
                assert_eq!(std::str::from_utf8(&w.save()).unwrap(), expected);
                w.undo();
                assert_eq!(w.save(), raw.as_bytes());
            }
        })
    }
}

mod pointer_contract;
mod sections;
mod targets;
