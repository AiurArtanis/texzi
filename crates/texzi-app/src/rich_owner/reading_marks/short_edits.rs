use super::*;
use crate::rich_projection::manager;
use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
use std::{hint::black_box, sync::Arc, time::Instant};

impl ModeGate {
    // The explicit short-document proofs already check Store, UTF-16 maps,
    // selections and history. Pair the exact gutter algorithms on that state.
    pub(crate) fn compare_short_rows(&self, revision: u64, local: bool) {
        self.with_visible_projection(revision, |p| {
            assert_eq!(p.paragraph_lines.get().is_some(), local);
            let mut ns = [0; 3];
            let run = |which: usize| {
                let start = Instant::now();
                let projection = black_box(p);
                let rows = match which {
                    0 => general_marks(projection).1,
                    1 => paragraph_rows(projection, None).unwrap(),
                    _ => marks(projection).1,
                };
                (rows, start.elapsed().as_nanos())
            };
            let mut reference = None;
            for which in [0, 1, 2].map(|i| (i + revision as usize) % 3) {
                let (rows, elapsed) = run(which);
                ns[which] = elapsed;
                if let Some(other) = &reference {
                    assert!(other == &rows, "gutter differs at revision {revision}");
                } else {
                    reference = Some(rows);
                }
            }
            let lines = p.paragraph_lines.get().unwrap();
            assert_eq!(lines.len(), p.blocks.len());
            let (count, live) = self.source_line_marks();
            assert_eq!(count, lines.iter().copied().max().unwrap_or(0));
            assert!(live == reference.unwrap());
            eprintln!(
                "SHORT_ROWS rev={revision} local={local} bytes={} rows={} payload={} old_ns={} linear_ns={} live_ns={}",
                p.source.len(), lines.len(), std::mem::size_of_val(&lines[..]), ns[0], ns[1], ns[2]
            );
        }).unwrap();
    }
}

#[test]
fn paragraph_line_identity_belongs_to_a_verified_local_edit() {
    let schema = manager().schema().clone();
    let raw = "ab\r\n\r\n中e\u{301}f\n\n\n\ntail\n\n";
    for text in ["X", "中", "𠀀", "🙂"] {
        let p = Projection::parse(&schema, raw.into()).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let mut tr = state.tr();
        let pos = p.rich_position(1).unwrap();
        tr.insert_text(text, Some(pos), Some(pos));
        let (next, applied) = state.apply_transaction(tr).unwrap();
        let edit = || {
            p.transaction_edits_with_projection(next.doc(), &applied)
                .unwrap()
                .1
                .unwrap()
        };
        assert!(edit().paragraph_lines.get().is_none(), "disabled gutter");
        let (_, before) = marks(&p);
        let new = edit();
        assert!(Arc::ptr_eq(
            p.paragraph_lines.get().unwrap(),
            new.paragraph_lines.get().unwrap()
        ));
        assert_eq!(Arc::strong_count(p.paragraph_lines.get().unwrap()), 2);
        let mut expected = raw.to_owned();
        expected.insert_str(1, text);
        assert_eq!(new.source, expected);
        let full = Projection::parse(&schema, expected).unwrap();
        assert_eq!(new.doc, full.doc);
        let after = marks(&new);
        assert_eq!(after, general_marks(&full));
        for (i, (old, row)) in before.iter().zip(&after.1).enumerate() {
            assert_eq!(old.line, row.line);
            assert_eq!(
                old.position
                    + if i == 0 {
                        0
                    } else {
                        text.encode_utf16().count() as u32
                    },
                row.position
            );
        }
    }
}

#[test]
fn peer_refresh_and_structural_steps_do_not_inherit_line_ordinals() {
    let schema = manager().schema().clone();
    let p = Projection::parse(&schema, "First paragraph\n\nSecond word".into()).unwrap();
    assert_eq!(marks(&p), general_marks(&p));
    assert!(p.paragraph_lines.get().is_some());
    let peer = p
        .follow_word_insert(&p.doc, "FirXst paragraph\n\nSecond word", 3)
        .unwrap();
    assert!(peer.paragraph_lines.get().is_none());
    assert_eq!(marks(&peer), general_marks(&peer));
    let state =
        EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
    let mut tr = state.tr();
    tr.split(p.rich_position(3).unwrap(), 1, None).unwrap();
    let (next, applied) = state.apply_transaction(tr).unwrap();
    let (edits, verified) = p
        .transaction_edits_with_projection(next.doc(), &applied)
        .unwrap();
    let mut raw = p.source.clone();
    for (span, text) in edits.into_iter().rev() {
        raw.replace_range(span, &text);
    }
    let full = Projection::parse(&schema, raw.clone()).unwrap();
    let split = verified.unwrap_or_else(|| Projection::parse_live(next.doc(), raw).unwrap());
    assert_eq!(split.doc, full.doc);
    assert!(split.paragraph_lines.get().is_none());
    assert_eq!(marks(&split), general_marks(&full));
    assert_eq!(marks(&split).1.len(), 3);
    assert_eq!(marks(&split).0, 5);
}

#[test]
fn unordered_anchors_or_non_paragraph_rows_use_the_general_gutter() {
    let schema = manager().schema().clone();
    for raw in [
        "# H\n\nbody",
        "a\n\n- b\n- c",
        "a\n\n---\n\nb",
        "one\n\ntwo\n\nthree",
    ] {
        let mut p = Projection::parse(&schema, raw.into()).unwrap();
        if raw.starts_with("one") {
            p.blocks[2].source = 0..3;
        }
        assert_eq!(marks(&p), general_marks(&p));
        assert!(p.paragraph_lines.get().is_none());
    }
}
