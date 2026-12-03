use super::*;
use crate::rich_owner::RichBlockAction as A;

#[test]
fn block_targets_select_copy_delete_drag_and_undo_authored_bytes() {
    let cases = [
        (
            "Header &amp; B\r\n----------",
            "标题 · Header & B",
            "heading",
        ),
        ("> quoted &amp; B", "引用 · quoted & B", "blockquote"),
        (
            "  ~~~~rust\r\n  let x = 1;\r\n  ~~~~  ",
            "代码块 · let x = 1;",
            "codeBlock",
        ),
        ("![图](pic.png \"title\")", "图片 · 图", "paragraph"),
        (
            "| H | J |\r\n| :--- | ---: |\r\n| A | B |",
            "表格 · H",
            "table",
        ),
        ("* * *", "分隔线", "horizontalRule"),
    ];
    for (node, label, ty) in cases {
        let raw = format!("\u{feff}ONE &copy;\r\n\r\n{node}\n\nTAIL\r\n");
        with_grips(&raw, |w| {
            let target = open_menu(w, &format!("拖动{label}"));
            let state = w.sessions()[0].state();
            assert_eq!(state.selection().as_node().unwrap().node().ty().name(), ty);
            run(w, target, A::Copy).unwrap();
            let (_, html) = w
                .last_clip
                .as_ref()
                .expect("Core received clipboard payload");
            let tag = match ty {
                "heading" => "<h2",
                "blockquote" => "<blockquote",
                "codeBlock" => "<pre",
                "table" => "<table",
                "horizontalRule" => "<hr",
                "paragraph" => "pic.png",
                _ => unreachable!(),
            };
            assert!(
                html.contains("data-pm-slice") && html.contains(tag),
                "{ty} {html}"
            );
            w.event(
                ROOT_ID,
                EventKind::ClipboardWrite,
                EventPayload::Map(vec![("written", nsh_core::PayloadValue::Bool(true))]),
            );
            assert_eq!(w.save(), raw.as_bytes());
            run(w, target, A::Delete).unwrap();
            assert_eq!(
                w.save(),
                "\u{feff}ONE &copy;\r\n\r\nTAIL\r\n".as_bytes(),
                "{ty} delete"
            );
            w.undo();
            assert_eq!(w.save(), raw.as_bytes(), "{ty} undo delete");
        });
        with_grips(&raw, |w| {
            let tail = open_menu(w, "拖动段落 · TAIL").pos as usize;
            let target = open_menu(w, &format!("拖动{label}"));
            let session = w.sessions()[0].clone();
            let start = session.node_rect(target.pos as usize).unwrap();
            let end = session.node_rect(tail).unwrap();
            eprintln!(
                "drag {ty} {} => {tail} measured {start:?} => {end:?}",
                target.pos
            );
            assert!(
                start.size.height > px(3.) && end.origin.y > start.origin.y,
                "{ty} geometric hover target"
            );
            let grip = hover(w, &format!("拖动{label}")).unwrap();
            let from = Point::new(start.origin.x + px(3.), start.origin.y + px(3.));
            let below = Point::new(end.origin.x + px(3.), end.origin.y + end.size.height * 0.8);
            touch(w, grip, nsh_core::TouchPhase::Start, from, start.origin, 0.);
            touch(
                w,
                grip,
                nsh_core::TouchPhase::Move,
                below,
                start.origin,
                20.,
            );
            touch(w, grip, nsh_core::TouchPhase::End, below, start.origin, 40.);
            let expected = format!("\u{feff}ONE &copy;\r\n\r\nTAIL\n\n{node}\r\n");
            assert_eq!(w.save(), expected.as_bytes(), "{ty} drag");
            w.undo();
            assert_eq!(w.save(), raw.as_bytes(), "{ty} undo drag");
        });
    }
}

#[test]
fn visible_sibling_grips_move_only_the_selected_item_or_quote_child() {
    let cases = [
        (
            "- A\n* B &amp; X\n* C\n",
            "列表项 · B & X",
            "列表项 · C",
            "- A\n* C\n* B &amp; X\n",
        ),
        (
            "4) A\n8) B &amp; X\n2) C\n",
            "列表项 · B & X",
            "列表项 · C",
            "4) A\n2) C\n8) B &amp; X\n",
        ),
        (
            "- [x] A\n- [X] B &amp; X\n- [ ] C\n",
            "任务项 · B & X",
            "任务项 · C",
            "- [x] A\n- [ ] C\n- [X] B &amp; X\n",
        ),
        (
            "- Root\n  - A\n  - B &amp; X\n  - C\n",
            "列表项 · B & X",
            "列表项 · C",
            "- Root\n  - A\n  - C\n  - B &amp; X\n",
        ),
        (
            "> A\n>\n> B &amp; X\n>\n> C\n",
            "段落 · B & X",
            "段落 · C",
            "> A\n>\n> C\n>\n> B &amp; X\n",
        ),
    ];
    for (raw, first, last, expected) in cases {
        with_grips(raw, |w| {
            let end = open_menu(w, &format!("拖动{last}")).pos as usize;
            let target = open_menu(w, &format!("拖动{first}"));
            let start = target.pos as usize;
            let state = w.sessions()[0].state();
            assert!(state.selection().resolved_from().depth > 0, "{first}");
            assert!(w.action(move |(_, g)| g[0].can_block_action(&target, A::Copy)));
            drag(w, start, end, true);
            let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
            assert_eq!(w.save(), expected.as_bytes(), "{first} {status}");
            w.undo();
            assert_eq!(w.save(), raw.as_bytes(), "{first} undo");
        });
    }
}
#[test]
fn callout_children_and_table_cells_do_not_get_paragraph_grips() {
    with_grips(
        "> [!NOTE] note\n>\n> HIDDEN\n\n| H |\n| --- |\n| CELL |\n",
        |w| {
            assert!(hover(w, "拖动段落 · HIDDEN").is_none());
            assert!(hover(w, "拖动段落 · CELL").is_none());
            assert!(!w.action(|(n, _)| n.is_dirty().unwrap()));
        },
    );
}

#[test]
fn nested_menu_deletes_one_item_and_expires_without_touching_its_siblings() {
    let raw = "﻿- root\r\n  - [x] A\r\n  - [X] B &amp; X\r\n  - [ ] C\r\n";
    with_grips(raw, |w| {
        let target = open_menu(w, "拖动任务项 · B & X");
        run(w, target, A::Delete).unwrap();
        assert_eq!(
            w.save(),
            raw.replace("  - [X] B &amp; X\r\n", "").as_bytes()
        );
        assert!(!w.action(move |(_, g)| g[0].can_block_action(&target, A::Delete)));
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}
#[test]
fn heading_menu_changes_setext_level_and_inserts_after_the_authored_block() {
    let raw = "Title &amp;\r\n-----\r\n\r\nTAIL\r\n";
    with_grips(raw, |w| {
        let target = open_menu(w, "拖动标题 · Title &");
        run(w, target, A::Heading(3)).unwrap();
        assert_eq!(w.save(), b"### Title &amp;\r\n\r\nTAIL\r\n");
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
        let target = open_menu(w, "拖动标题 · Title &");
        run(
            w,
            target,
            A::AddBelow(crate::rich_owner::SlashKind::Heading(2)),
        )
        .unwrap();
        assert_eq!(w.save(), b"Title &amp;\r\n-----\r\n\r\n## \r\n\r\nTAIL\r\n");
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn drag_across_incompatible_list_parents_or_hidden_definitions_preserves_source() {
    let cases = [
        (
            "- A\n- B\n\nbreak\n\n1) C\n2) D\n",
            "列表项 · B",
            "列表项 · C",
        ),
        ("# H\n\n[key]: /path\n\nTAIL\n", "标题 · H", "段落 · TAIL"),
    ];
    for (raw, start, end) in cases {
        with_grips(raw, |w| {
            let dst = open_menu(w, &format!("拖动{end}")).pos as usize;
            let src = open_menu(w, &format!("拖动{start}")).pos as usize;
            drag(w, src, dst, true);
            let (dirty, status) = w.action(|(n, g)| {
                (
                    n.is_dirty().unwrap(),
                    g[0].status.get_untracked().to_string(),
                )
            });
            assert!(!dirty && status.contains("源边界"), "{start} {status}");
            assert_eq!(w.save(), raw.as_bytes());
        });
    }
}

#[test]
fn nested_hover_shows_only_the_innermost_grip_and_restores_the_outer_one_on_leave() {
    with_grips("> FIRST\n>\n> SECOND\n", |w| {
        let row = |w: &Mounted, mut id: u32| loop {
            if w.core.listens(id, EventKind::MouseEnter) {
                break id;
            }
            id = w.parents[&id];
        };
        let outer_label = "拖动引用 · FIRST";
        let inner_label = "拖动段落 · SECOND";
        let found = hover(w, outer_label).unwrap();
        let outer = row(w, found);
        let found = hover(w, inner_label).unwrap();
        let inner = row(w, found);
        assert_ne!(inner, outer);
        for id in [outer, inner] {
            w.event(
                id,
                EventKind::MouseEnter,
                EventPayload::Mouse(MouseEvent::default()),
            );
        }
        assert!(w.named(inner_label).into_iter().any(|id| w.left(id)));
        assert!(!w.named(outer_label).into_iter().any(|id| w.left(id)));
        w.event(
            inner,
            EventKind::MouseLeave,
            EventPayload::Mouse(MouseEvent::default()),
        );
        assert!(w.named(outer_label).into_iter().any(|id| w.left(id)));
        assert!(!w.named(inner_label).into_iter().any(|id| w.left(id)));
    });
}
