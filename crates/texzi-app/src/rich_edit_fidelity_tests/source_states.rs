use super::*;
use std::ops::Range;

fn change_source(pad: &mut Workpad, edits: Vec<(Range<usize>, String)>) {
    pad.owner(move |source, _, _| {
        let other = source.sibling_source().unwrap();
        let s = other.snapshot().unwrap();
        other
            .edit(
                s.revision,
                s.view_epoch,
                edits,
                nsh_base::editor::ExternalSelections {
                    primary: 0,
                    ranges: vec![(0, 0)],
                },
                nsh_base::editor::ExternalEditKind::Other,
            )
            .unwrap();
        other.notify();
    });
}

#[test]
fn e02_source_neighbor_edits_relocate_only_the_untouched_witness() {
    let mut pad = Workpad::new("前\n\n## H2\n\n末");
    pad.select(6, 6);
    pad.type_chars(" ");
    let before = pad.sample("generated tail and two neighbors");
    let end = before.raw.find('末').unwrap();
    change_source(
        &mut pad,
        vec![
            (0.."前".len(), "原来的前".into()),
            (end..end + "末".len(), "尾部".into()),
        ],
    );
    pad.select(10, 10);
    pad.type_chars("新");
    assert_eq!(
        pad.save_and_reopen(),
        "原来的前\n\n## H2 新\n\n尾部".as_bytes()
    );
}

#[test]
fn e02_conversion_changes_disk_eols_without_revoking_the_space() {
    for (old, new, eol) in [
        ("\n", "\r\n", texzi_document::Eol::CrLf),
        ("\r\n", "\n", texzi_document::Eol::Lf),
    ] {
        let mut pad = Workpad::new(&format!("## H2{old}{old}尾"));
        pad.select(3, 3);
        pad.type_chars(" ");
        pad.owner(move |source, _, _| assert!(source.convert_line_endings(eol).unwrap()));
        pad.select(4, 4);
        pad.type_chars("新");
        assert_eq!(
            pad.save_and_reopen(),
            format!("## H2 新{new}{new}尾").as_bytes()
        );
    }
}

#[test]
fn e02_source_insertions_on_the_entity_edges_retain_its_identity() {
    let mut pad = Workpad::new("## H2");
    pad.key("end");
    pad.type_chars(" ");
    change_source(&mut pad, vec![(5..5, "左".into()), (10..10, "右".into())]);
    pad.select(5, 5);
    pad.type_chars("新");
    assert_eq!(pad.save_and_reopen(), "## H2左 新右".as_bytes());
}

#[test]
fn e02_source_touching_the_entity_interior_revokes_its_identity() {
    let mut pad = Workpad::new("## H2");
    pad.key("end");
    pad.type_chars(" ");
    change_source(&mut pad, vec![(7..8, "6".into())]);
    change_source(&mut pad, vec![(7..8, "3".into())]);
    pad.key("end");
    pad.type_chars("新");
    assert_eq!(pad.save_and_reopen(), "## H2&#32;新".as_bytes());
}

#[test]
fn e02_source_replacement_can_write_an_authored_entity_at_the_same_offset() {
    let mut pad = Workpad::new("## H2");
    pad.key("end");
    pad.type_chars(" ");
    change_source(&mut pad, vec![(5..10, "&#32;作者".into())]);
    pad.select(4, 4);
    pad.type_chars("新");
    assert_eq!(pad.save_and_reopen(), "## H2&#32;新作者".as_bytes());
}

#[test]
fn e02_typing_before_a_generated_leading_space_makes_it_literal() {
    let mut pad = Workpad::new("## H2 标题");
    pad.select(1, 1);
    pad.type_chars(" ");
    assert_eq!(pad.sample("visible leading space").raw, "## &#32;H2 标题");
    pad.select(1, 1);
    pad.type_chars("前");
    let after = pad.sample("caret before the now-literal space");
    assert_eq!(
        (after.selection, after.source_selection),
        ((2, 2), vec![(6, 6)])
    );
    assert_eq!(pad.save_and_reopen(), "## 前 H2 标题".as_bytes());
    pad.owner(|_, _, gate| gate.shell_history(true).unwrap());
    assert_eq!(pad.save_and_reopen(), "## &#32;H2 标题".as_bytes());
}

#[test]
fn e02_typing_before_an_authored_leading_entity_keeps_its_spelling() {
    let mut pad = Workpad::new("## &#32;H2 标题");
    pad.select(1, 1);
    pad.type_chars("前");
    assert_eq!(pad.save_and_reopen(), "## 前&#32;H2 标题".as_bytes());
}
