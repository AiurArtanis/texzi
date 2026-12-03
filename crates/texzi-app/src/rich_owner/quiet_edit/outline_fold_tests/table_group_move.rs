//! Core delivers the real table-grip press on measured DirectWrite geometry.
use super::*;
use crate::rich_projection::table_alignment::tests::{coordinates, rectangle};
use crate::table_controls::cell_position;
use nsh_core::{MouseEvent, Point, PressEvent};
use serde_json::json;

const SOURCE: &str = "邻 &copy;\n\n| HA | HB | HC | HD |\n| :----|-----: | :---: | --- |\n| A1 |  *A2* | A3 | A4 |\n| B1 | B2  | B3 | B4 |\n| C1 | C2 | C3 | C4 |\n| D1 | D2 | D3 | D4 |\n\n尾 &amp;\n";

#[derive(Clone, Copy, PartialEq, Debug)]
enum DropCase {
    Outside,
    ShiftOutside,
    Inside,
    Header,
    SelectionChanged,
}
fn disk(raw: &str, eol: &str) -> String {
    if eol != "mixed" {
        return raw.replace('\n', eol);
    }
    let mut out = String::from("\u{feff}");
    for (index, line) in raw.lines().enumerate() {
        out.push_str(line);
        out.push_str(if index % 2 == 0 { "\r\n" } else { "\n" });
    }
    out
}
fn attempt(column: bool, eol: &str, drop: DropCase) {
    let own = drop == DropCase::Inside;
    let moved = matches!(drop, DropCase::Outside | DropCase::ShiftOutside);
    // The second table deliberately shares headings and cell values with the drag target.
    let neighbor = if drop == DropCase::ShiftOutside {
        "\n旁表 &copy;\n\n| HA | HB | HC | HD |\n| :----|-----: | :---: | --- |\n| A1 | A2 | A3 | A4 |\n| B1 | B2  | B3 | B4 |\n| C1 | C2 | C3 | C4 |\n| D1 | D2 | D3 | D4 |\n\n旁表尾 &amp;\n"
    } else {
        ""
    };
    let source = disk(&format!("{SOURCE}{neighbor}"), eol);
    let expected = if !moved {
        SOURCE.to_owned()
    } else if column {
        SOURCE
            .lines()
            .map(|line| {
                if !line.starts_with('|') {
                    return line.to_owned();
                }
                let cells: Vec<_> = line.split('|').collect();
                format!("|{}|{}|{}|{}|", cells[1], cells[4], cells[2], cells[3])
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    } else {
        let mut lines: Vec<_> = SOURCE.lines().collect();
        lines[5..8].rotate_right(1);
        lines.join("\n") + "\n"
    };
    let expected = disk(&format!("{expected}{neighbor}"), eol);
    GRIPS.with(|flag| flag.set(true));
    with_doc(&source, |w| {
        let session = w.sessions()[0].clone();
        let (before, after, target) = if column {
            ([1, 0, 1, 4, 2], [1, 0, 2, 4, 3], if own { 1 } else { 3 })
        } else {
            ([1, 2, 0, 3, 3], [1, 3, 0, 4, 3], if own { 2 } else { 4 })
        };
        if drop == DropCase::ShiftOutside {
            let first = if column { 1 } else { 2 };
            click_grip(w, column, first, false);
            let single = if column {
                [1, 0, 1, 4, 1]
            } else {
                [1, 2, 0, 2, 3]
            };
            assert_eq!(coordinates(&session.state()), Some(single));
            click_grip(w, column, first + 1, true);
        } else {
            w.action(move |(_, gates)| {
                let session = gates[0].session();
                let state = session.state();
                let mut tr = state.tr();
                tr.set_selection(rectangle(&state, &json!(before)));
                session.dispatch(tr).unwrap();
            });
        }
        assert_eq!(coordinates(&session.state()), Some(before));
        let doc = session.state().doc().clone();
        let table = doc.child(0).node_size();
        let viewport = session
            .table_viewport(table)
            .or_else(|| session.node_rect(table))
            .expect("measured table");
        let first_cell = session
            .node_rect(cell_position(&doc, 1, 0, 0).unwrap() - 2)
            .unwrap();
        let point = |row, col| {
            let cell = session
                .node_rect(cell_position(&doc, 1, row, col).unwrap() - 2)
                .unwrap();
            if column {
                Point::new(cell.origin.x + cell.size.width * 0.5, first_cell.origin.y)
            } else {
                Point::new(viewport.origin.x, cell.origin.y + cell.size.height * 0.5)
            }
        };
        let target = if drop == DropCase::Header { 0 } else { target };
        let start = point(before[3], before[4]);
        let end = if column {
            point(0, target)
        } else {
            point(target, 0)
        };
        let content = *w.content.iter().find(|&&id| w.left(id)).unwrap();
        let mut mouse = MouseEvent::default();
        mouse.position = start;
        mouse.page_position = start;
        w.event(content, EventKind::MouseMove, EventPayload::Mouse(mouse));
        w.event(
            content,
            EventKind::PressDown,
            EventPayload::Press(PressEvent {
                position: start,
                page_position: start,
                clicks: 1,
                ..Default::default()
            }),
        );
        let pressed = coordinates(&session.state());
        if drop == DropCase::SelectionChanged {
            let at = w.position("邻");
            w.place(at, at);
        }
        session.drag_to(end);
        w.settle();
        session.end_drag();
        w.settle();
        let selected = coordinates(&session.state());
        let (status, depth) = w.action(|(v, g)| {
            (
                g[0].status.get_untracked().to_string(),
                v.inspect(|s, id| s.history_depth(s.view(id).unwrap().doc).unwrap()),
            )
        });
        let disk = w.save();
        eprintln!(
            "column={column} own={own} before={before:?} pressed={pressed:?} after={selected:?} depth={depth:?} status={status} disk={}",
            String::from_utf8_lossy(&disk)
        );
        assert_eq!(pressed, Some(before), "grip keeps the selected group");
        assert_eq!(disk, expected.as_bytes());
        if drop == DropCase::SelectionChanged {
            assert!(selected.is_none());
        } else {
            assert_eq!(selected, Some(if moved { after } else { before }));
        }
        if drop == DropCase::Header {
            assert!(status.contains("表头"), "{status}");
        }
        assert_eq!(depth.0, usize::from(moved));
        if !moved {
            return;
        }
        w.undo();
        assert_eq!(coordinates(&session.state()), Some(before));
        assert_eq!(w.save(), source.as_bytes());
        w.action(|(_, g)| g[0].shell_history(false).unwrap());
        assert_eq!(coordinates(&session.state()), Some(after));
        assert_eq!(w.save(), expected.as_bytes());
    });
    GRIPS.with(|flag| flag.set(false));
}

fn click_grip(w: &mut Mounted, column: bool, line: usize, extend: bool) {
    let session = w.sessions()[0].clone();
    let state = session.state();
    let table = state.doc().child(0).node_size();
    let (row, col) = if column { (0, line) } else { (line, 0) };
    let pos = cell_position(state.doc(), 1, row, col).unwrap() - 2;
    let cell = session.node_rect(pos).unwrap();
    let center = cell.origin + Point::new(cell.size.width * 0.5, cell.size.height * 0.5);
    let content = *w.content.iter().find(|&&id| w.left(id)).unwrap();
    // Make the content-to-page transform explicit in this offscreen workbench.
    let mut mouse = MouseEvent::default();
    mouse.position = center;
    mouse.page_position = center;
    w.event(content, EventKind::MouseMove, EventPayload::Mouse(mouse));
    let cell_in_page = session.page_node_rect(pos).unwrap();
    let hover = w
        .parents
        .keys()
        .copied()
        .find(|&id| {
            w.left(id)
                && w.core.listens(id, EventKind::MouseEnter)
                && w.core.measure(id).is_some_and(|m| {
                    (m.page.x - cell_in_page.origin.x).0.abs() <= 1.
                        && (m.page.y - cell_in_page.origin.y).0.abs() <= 1.
                        && (m.frame.size.width - cell_in_page.size.width).0.abs() <= 1.
                        && (m.frame.size.height - cell_in_page.size.height).0.abs() <= 1.
                })
        })
        .expect("measured table cell hover receiver");
    w.event(hover, EventKind::MouseEnter, EventPayload::Mouse(mouse));
    let grid = session
        .table_viewport(table)
        .or_else(|| session.node_rect(table))
        .unwrap();
    let at = if column {
        Point::new(center.x, cell.origin.y)
    } else {
        Point::new(grid.origin.x, center.y)
    };
    let mut down = PressEvent {
        position: at,
        page_position: at,
        clicks: 1,
        ..Default::default()
    };
    down.modifiers.shift = extend;
    w.event(content, EventKind::PressDown, EventPayload::Press(down));
    session.end_drag();
    w.settle();
}

#[test]
fn shift_grips_extend_the_same_table_rectangle_and_delete_clears_it() {
    with_doc(SOURCE, |w| {
        let session = w.sessions()[0].clone();
        click_grip(w, false, 2, false);
        assert_eq!(coordinates(&session.state()), Some([1, 2, 0, 2, 3]));
        click_grip(w, false, 3, true);
        assert_eq!(coordinates(&session.state()), Some([1, 2, 0, 3, 3]));
        w.key("delete");
        let raw = String::from_utf8(w.save()).unwrap();
        assert!(
            raw.contains("A1") && raw.contains("D4") && !raw.contains("B2") && !raw.contains("C3"),
            "{raw}"
        );
        w.undo();
        assert_eq!(w.save(), SOURCE.as_bytes());
        assert_eq!(coordinates(&session.state()), Some([1, 2, 0, 3, 3]));
    })
}

#[test]
fn quiet_group_order_survives_markdown_export_and_reopen() {
    use quiet_core::{
        editor::{
            core::Core,
            table_ops::{CellSel, CellSelKind},
        },
        markdown::{parse_file, write_file},
        model::BlockKind,
    };
    for column in [true, false] {
        let mut c = Core::new(parse_file(SOURCE, "fixture", None));
        let table = c
            .doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Table(_)))
            .unwrap()
            .id;
        let original = write_file(&c.doc, "", None);
        let (anchor, head, kind, boundary) = if column {
            ((0, 1), (0, 2), CellSelKind::Cols, 4)
        } else {
            ((2, 0), (3, 0), CellSelKind::Rows, 5)
        };
        c.select_cells(CellSel {
            table,
            anchor,
            head,
            kind,
        });
        assert!(c.table_move_selected(boundary));
        let raw = write_file(&c.doc, "", None);
        let reopened = parse_file(&raw, "fixture", None);
        let t = reopened
            .blocks
            .iter()
            .find_map(|b| {
                if let BlockKind::Table(t) = &b.kind {
                    Some(t)
                } else {
                    None
                }
            })
            .unwrap();
        let words: Vec<_> = if column {
            t.rows[0]
                .iter()
                .map(|c| c.blocks[0].text.text.as_str())
                .collect()
        } else {
            t.rows
                .iter()
                .map(|r| r[0].blocks[0].text.text.as_str())
                .collect()
        };
        assert_eq!(
            words,
            if column {
                vec!["HA", "HD", "HB", "HC"]
            } else {
                vec!["HA", "A1", "D1", "B1", "C1"]
            }
        );
        assert!(c.undo());
        assert_eq!(write_file(&c.doc, "", None), original);
    }
}

#[test]
fn selecting_move_command_moves_the_same_group_in_the_reverse_direction() {
    use nsh_base::rich_editor::tables::commands::{move_table_column, move_table_row};
    for column in [false, true] {
        with_doc(SOURCE, |w| {
            let (before, after) = if column {
                ([1, 0, 1, 4, 2], [1, 0, 0, 4, 1])
            } else {
                ([1, 2, 0, 3, 3], [1, 1, 0, 2, 3])
            };
            w.action(move |(_, gates)| {
                let session = gates[0].session();
                let state = session.state();
                let mut tr = state.tr();
                tr.set_selection(rectangle(&state, &json!(before)));
                session.dispatch(tr).unwrap();
                let table = state.doc().child(0).node_size();
                let command = if column {
                    move_table_column(Some(table), 2, 0, true)
                } else {
                    move_table_row(Some(table), 3, 1, true)
                };
                assert!(session.run(&command));
            });
            let state = w.sessions()[0].state();
            assert_eq!(coordinates(&state), Some(after));
            let bytes = w.save();
            let rows: Vec<_> = std::str::from_utf8(&bytes).unwrap().lines().collect();
            if column {
                assert_eq!(rows[2], "| HB | HC | HA | HD |");
                assert_eq!(rows[3], "|-----: | :---: | :----| --- |");
            } else {
                assert!(rows[4].starts_with("| B1 "));
                assert!(rows[5].starts_with("| C1 "));
                assert!(rows[6].starts_with("| A1 "));
            }
            w.undo();
            assert_eq!(coordinates(&w.sessions()[0].state()), Some(before));
            assert_eq!(w.save(), SOURCE.as_bytes());
        });
    }
}

#[test]
fn click_shift_and_drag_body_rows_preserves_the_neighbor_table() {
    for eol in ["\n", "\r\n", "mixed"] {
        attempt(false, eol, DropCase::ShiftOutside);
    }
}

#[test]
fn click_shift_and_drag_columns_preserves_the_neighbor_table() {
    for eol in ["\n", "\r\n", "mixed"] {
        attempt(true, eol, DropCase::ShiftOutside);
    }
}

#[test]
fn two_body_rows() {
    for eol in ["\n", "\r\n", "mixed"] {
        attempt(false, eol, DropCase::Outside);
    }
}
#[test]
fn two_columns_with_authored_delimiters() {
    for eol in ["\n", "\r\n", "mixed"] {
        attempt(true, eol, DropCase::Outside);
    }
}
#[test]
fn header_and_superseded_selection_preserve_document() {
    for case in [DropCase::Header, DropCase::SelectionChanged] {
        attempt(false, "\n", case);
    }
}
#[test]
fn dropping_inside_selection_keeps_clean() {
    for col in [false, true] {
        attempt(col, "\r\n", DropCase::Inside);
    }
}
