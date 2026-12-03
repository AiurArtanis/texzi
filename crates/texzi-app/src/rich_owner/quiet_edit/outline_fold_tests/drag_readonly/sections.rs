use super::*;

fn pointer_drop(w: &mut Mounted, source: &str, target: &str, below: bool) {
    let end = open_menu(w, target).pos as usize;
    let start = open_menu(w, source).pos as usize;
    let session = w.sessions()[0].clone();
    let a = session.node_rect(start).unwrap();
    let b = session.node_rect(end).unwrap();
    let grip = hover(w, source).unwrap();
    let point = Point::new(a.origin.x + px(3.), a.origin.y + px(3.));
    let target = Point::new(
        b.origin.x + px(3.),
        b.origin.y + b.size.height * if below { 0.80 } else { 0.20 },
    );
    touch(w, grip, nsh_core::TouchPhase::Start, point, a.origin, 0.);
    touch(w, grip, nsh_core::TouchPhase::Move, target, a.origin, 20.);
    touch(w, grip, nsh_core::TouchPhase::End, target, a.origin, 40.);
}
#[test]
fn closed_heading_moves_entire_section_without_opening_and_undoes_source() {
    let former = "# First\r\n\r\nTXT-A";
    let section = "# Second\n\nHidden &amp; abc\r\n\r\n## Child\n\nKid [ref](a.md)";
    let ending = "\n\n# Third\r\n\r\nTAIL\n";
    let raw = format!("\u{feff}{former}\r\n\r\n{section}{ending}");
    with_grips(&raw, |w| {
        let hidden = w.position("Hidden");
        w.click("折叠正文 · Second");
        assert_eq!(w.geometry(hidden), [false, true]);
        pointer_drop(w, "拖动标题 · Second", "拖动标题 · First", false);
        let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
        assert_eq!(
            String::from_utf8(w.save()).unwrap(),
            format!("\u{feff}{section}\r\n\r\n{former}{ending}"),
            "{status}"
        );
        let hidden = w.position("Hidden");
        assert_eq!(w.geometry(hidden), [false, true]);
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}
#[test]
fn between_distinct_same_depth_lists_move_authored_item_and_one_undo() {
    for (raw, source, target, below, expected) in [
        (
            "- A\n- B &amp; X\r\n\nbreak\n\n- C\n- D\n",
            "拖动列表项 · B & X",
            "拖动列表项 · C",
            true,
            "- A\n\nbreak\n\n- C\n- B &amp; X\r\n- D\n",
        ),
        (
            "- A\n- B\n\nbreak &copy;\n\n- C\r\n- D\n",
            "拖动列表项 · C",
            "拖动列表项 · B",
            false,
            "- A\n- C\r\n- B\n\nbreak &copy;\n\n- D\n",
        ),
        (
            "- A\r\n- B\n\nbreak\n\n- C\n- D",
            "拖动列表项 · B",
            "拖动列表项 · D",
            true,
            "- A\n\nbreak\n\n- C\n- D\r\n- B",
        ),
        (
            "- A\n- B\n\nbreak\n\n- C\r\n- D",
            "拖动列表项 · D",
            "拖动列表项 · B",
            false,
            "- A\r\n- D\n- B\n\nbreak\n\n- C",
        ),
        (
            "- Left\n  - A\n  - B &amp;\r\n- Right\n  - C\n  - D\n",
            "拖动列表项 · B &",
            "拖动列表项 · C",
            true,
            "- Left\n  - A\n- Right\n  - C\n  - B &amp;\r\n  - D\n",
        ),
    ] {
        with_grips(raw, |w| {
            pointer_drop(w, source, target, below);
            let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
            assert_eq!(String::from_utf8(w.save()).unwrap(), expected, "{status}");
            w.undo();
            assert_eq!(w.save(), raw.as_bytes());
        });
    }
}

#[test]
fn closed_section_moves_toward_eof_and_refuses_unmapped_hidden_definition() {
    for (hidden, allowed) in [
        ("hidden\r\n\r\n## Child\n\ncode", true),
        (
            "hidden\r\n\r\n[unrendered]: /keep\n\n## Child\n\ncode",
            false,
        ),
    ] {
        let first = format!("# Closed\n\n{hidden}");
        let mid = "# Mid\n\nOpen";
        let tail = "\n\n# End\n\nTail";
        let original = format!("{first}\r\n\r\n{mid}{tail}");
        with_grips(&original, |w| {
            w.click("折叠正文 · Closed");
            pointer_drop(w, "拖动标题 · Closed", "拖动段落 · Open", true);
            let dirty = w.action(|(s, _)| s.is_dirty().unwrap());
            assert_eq!(dirty, allowed);
            if allowed {
                assert_eq!(w.save(), format!("{mid}\r\n\r\n{first}{tail}").as_bytes());
                let pos = w.position("hidden");
                assert_eq!(w.geometry(pos), [false, true]);
                w.undo();
            } else {
                let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
                assert!(status.contains("源边界"), "{status}");
                let pos = w.position("hidden");
                assert_eq!(w.geometry(pos), [false, true]);
            }
            assert_eq!(w.save(), original.as_bytes());
        });
    }
}
