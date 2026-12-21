//! A literal pipe inside a paragraph is not a table. Exercise both the
//! mounted key binding and the large Store transaction without a GUI.
use super::*;
use crate::rich_projection::source_action_tests;
use crate::rich_projection::text_map::VERBATIM_UNITS;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};
use sha2::{Digest, Sha256};

#[test]
fn mounted_word_erase_preserves_authored_neighbors_and_history() {
    const SOURCE: &str = "中文 😀 | alphabet\n\nTail __keep__ &amp;\n";
    let byte = SOURCE.find("phabet").unwrap();
    let mut edited = SOURCE.to_owned();
    edited.insert(byte, 'K');
    let case = serde_json::json!({
        "id":"pipe-word-erase", "source":SOURCE, "caretByte":byte, "bom":true,
        "exactKeySequence":true,
        "steps":[
            {"text":"K","raw":edited,"ownUndo":true,"save":true},
            {"key":"backspace","raw":SOURCE,"ownUndo":true,"save":true}
        ],
        "final":SOURCE
    });
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_observed_case(
            &case,
            eol,
            nsh_core::platform::Os::Windows,
            Some(|_, gate, step, full| {
                // Inspect is 0. Save returns before the observer, excluding cold opens.
                if matches!(step, 1 | 2) {
                    let byte = SOURCE.find("phabet").unwrap() + usize::from(step == 1);
                    let snap = gate.selection_view().snapshot().unwrap();
                    assert_eq!(snap.selections.ranges, [(byte, byte)]);
                    eprintln!("PIPE_KEY step={step} byte={byte} full={full}");
                    assert_eq!(full, 0);
                }
            }),
        );
    }
}

#[test]
fn mounted_long_paragraph_deletes_one_grapheme_from_either_edge() {
    // Beyond Quiet's caret limit, the mounted key goes to the native rich
    // controller. Keep the target in one leaf, with both UTF-16 and byte
    // offsets differing from character counts along the way.
    let pad = "文𠀀abc".repeat(1_400);
    let tail = "\n\nTail __keep__ &amp;\n";
    for (left, cluster, right) in [
        ("中", "e\u{301}", pad.as_str()),
        (pad.as_str(), "👩🏽‍💻", "終"),
        ("ab", "🇨🇳", pad.as_str()),
        (pad.as_str(), "ש\u{5b8}", "לום"),
    ] {
        let source = format!("{left}{cluster}{right}{tail}");
        let expected = format!("{left}{right}{tail}");
        let pos = left.encode_utf16().count() + 1;
        for (key, byte) in [
            ("backspace", left.len() + cluster.len()),
            ("delete", left.len()),
        ] {
            let case = serde_json::json!({
                "id":"long-grapheme", "source":source, "caretByte":byte,
                "bom":true, "exactKeySequence":true,
                "steps":[{"key":key, "raw":expected, "selection":[pos,pos], "ownUndo":true}],
                "final":expected
            });
            crate::quiet_input_tests::run_case(&case, "\r\n");
        }
    }
}

fn short_document() -> String {
    let raw = format!("中文 English 😀 | 0123456789 {}\n\n", "x".repeat(24)).repeat(20_000);
    assert_eq!(
        format!("{:x}", Sha256::digest(raw.as_bytes())),
        "49094af107c5bd8078ec1c02f854ea840c3e5173bc8d7c8542c20fcc2fe3596c"
    );
    raw
}

#[test]
#[ignore = "explicit #129 ten mounted edits, per-key history and cold file reads"]
fn short_first_mounted_edit_cycle() {
    const WORDS: [&str; 11] = ["", "X", "", "A", "AB", "ABC", "ABCD", "ABC", "AB", "A", ""];
    const BYTE: usize = 34;
    let raw = short_document();
    let mut steps = vec![];
    for (index, pair) in WORDS.windows(2).enumerate() {
        let mut step = if let Some(text) = pair[1].strip_prefix(pair[0]) {
            serde_json::json!({"text":text})
        } else {
            serde_json::json!({"key":"backspace"})
        };
        step["ownUndo"] = true.into();
        step["save"] = matches!(index + 1, 6 | 10).into();
        steps.push(step);
    }
    let case = serde_json::json!({
        "id":"pipe-word-cycle", "source":raw, "caretByte":BYTE,
        "steps":steps, "exactKeySequence":true, "final":raw
    });
    crate::quiet_input_tests::run_observed_case(
        &case,
        "\n",
        nsh_core::platform::Os::Windows,
        Some(|_, gate, step, full| {
            let Some(word) = WORDS.get(step) else { return };
            let view = gate.selection_view();
            let snap = view.snapshot().unwrap();
            let at = BYTE + word.len();
            assert_eq!(snap.selections.ranges, [(at, at)]);
            let mut expected = short_document();
            expected.insert_str(BYTE, word);
            assert!(view.current_body().unwrap().to_utf8() == expected.as_bytes());
            assert_eq!(snap.revision, step as u64);
            gate.compare_short_rows(snap.revision, step != 0);
            if let Some(next) = WORDS.get(step + 1) {
                gate.with_visible_projection(snap.revision, |p| {
                    let to = p.rich_position(at).unwrap();
                    let from = to - usize::from(next.len() < word.len());
                    source_action_tests::measure(p, from..to);
                })
                .unwrap();
            }
            eprintln!("PIPE_CYCLE step={step} byte={at} full={full}");
            assert_eq!(full, 0);
            // Separate history entries without a timer or remount. The common
            // replay checks both selection spaces, each Undo/Redo and cold opens.
            view.fence();
        }),
    );
}

#[test]
fn pipe_erase_does_not_widen_unverified_seams() {
    let schema = manager().schema().clone();
    for (line, removed, inserted) in [
        ("甲Kb | other", "K", ""),
        ("aK乙 | other", "K", ""),
        ("a中b | other", "中", ""),
        ("1Kb | other", "K", ""),
        ("aK1 | other", "K", ""),
        ("a1b | other", "1", ""),
        ("aK\u{301}b | other", "K", ""),
        ("aK | b", "K", ""),
        ("a | Kb", "K", ""),
        ("aKz | b", "K", "Y"),
        ("aKLz | b", "KL", ""),
        ("aKz | **bold**", "K", ""),
        ("aKz | [Jump][id]", "K", ""),
        ("aKz **strong** | b\n--- | ---\na | b", "K", ""),
    ] {
        let raw = draft(line);
        let at = raw.find(line).unwrap() + line.find(removed).unwrap();
        let p = Projection::parse(&schema, raw).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let from = p.rich_position(at).unwrap();
        let to = p.rich_position(at + removed.len()).unwrap();
        let mut tr = state.tr();
        tr.insert_text(inserted, Some(from), Some(to));
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(project(&p, tr.doc(), step).is_none(), "{line}: {removed}");
    }
}

#[test]
fn word_erase_reimports_the_entire_literal_line_and_shifts_only_the_suffix() {
    let schema = manager().schema().clone();
    for (line, letter) in [
        ("French | Straße 中", 'e'),
        ("apple | details", 't'),
        ("漢 | LongWord | More", 'W'),
    ] {
        let raw = draft(line);
        let at = raw.find(line).unwrap() + line.find(letter).unwrap();
        let mut expected = raw.clone();
        assert_eq!(expected.remove(at), letter);
        let p = Projection::parse(&schema, raw).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let from = p.rich_position(at).unwrap();
        let to = p.rich_position(at + 1).unwrap();
        let mut tr = state.tr();
        tr.delete(from, to).unwrap();
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        let (edit, local) = project(&p, tr.doc(), step).expect("isolated interior letter");
        assert_eq!(edit, (at..at + 1, String::new()));
        assert_eq!(local.rich_position(at), Some(from));
        compare(&local, &Projection::parse(&schema, expected).unwrap());
    }
}

// Compare every unit directly. Repeated position lookup at all one million
// boundaries would also traverse the whole block list on every lookup.
pub(super) fn check_large(gate: &ModeGate, cold: &Projection, caret: usize, depth: (usize, usize)) {
    let view = gate.selection_view();
    let snapshot = view.snapshot().unwrap();
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    assert_eq!(snapshot.selections.ranges, [(caret, caret)]);
    let history = view.inspect(|s, id| s.history_depth(s.view(id).unwrap().doc).unwrap());
    assert_eq!(history, depth);
    let body = view.current_body().unwrap();
    assert!(body.to_utf8() == cold.source.as_bytes());
    // Even repeated adjacent letters cannot hide replacement of authored
    // text. All original byte ranges must still form a contiguous partition.
    let mut retained = 0;
    let mut owned = Vec::new();
    for (range, origin) in body.origins() {
        if let Some(origin) = origin {
            assert_eq!(origin.raw.start, retained);
            assert_eq!(origin.raw.len(), range.len());
            assert!(origin.source[origin.raw.clone()] == cold.source[range]);
            retained = origin.raw.end;
        } else {
            owned.push(range);
        }
    }
    assert_eq!(retained, 1_180_000);
    if cold.source.len() == retained {
        assert!(owned.is_empty());
    } else {
        assert_eq!(owned, [caret - 1..caret]);
    }
    assert!(snapshot.rope == cold.source.as_str());
    let state = gate.session().state();
    assert!(state.doc() == &cold.doc);
    let head = state.selection().head();
    assert_eq!(state.selection().anchor(), head);
    assert_eq!(cold.rich_position(caret), Some(head));
    gate.with_visible_projection(snapshot.revision, |live| {
        assert!(live.source == cold.source && live.doc == cold.doc);
        assert_eq!(live.blocks.len(), cold.blocks.len());
        for (index, (a, b)) in live.blocks.iter().zip(&cold.blocks).enumerate() {
            assert_eq!((&a.source, a.opaque), (&b.source, b.opaque), "{index}");
            assert!(a.text_map.units[..] == b.text_map.units[..], "map {index}");
        }
        assert_eq!(live.rich_position(caret), Some(head));
        assert_eq!(live.source_position(head), Some(caret));
    })
    .unwrap();
}

#[test]
#[ignore = "explicit #129 short-first two-key proof with cold projections"]
fn short_first_insert_and_backspace_import_only_the_changed_paragraph() {
    // scripts/windows_performance_fixtures.py, short-first-rich, steps 1–2.
    let imports = insert_and_erase(short_document(), 34, 20_001);
    assert_eq!(imports, [(Some(58), 0), (Some(57), 0)]);
}

#[test]
#[ignore = "explicit #129 short-middle/last with cold projection and full history"]
fn short_middle_and_last_import_only_the_changed_paragraph() {
    for at in [589_997, 1_179_997] {
        let imports = insert_and_erase(short_document(), at, 20_001);
        assert_eq!(imports, [(Some(58), 0), (Some(57), 0)]);
    }
}

#[test]
#[ignore = "explicit #129 single paragraph, full source/UTF-16 map and history at three sites"]
fn single_paragraph_preserves_the_full_map_on_insert_and_erase() {
    let raw = short_document().replace('\n', " ");
    assert_eq!(
        format!("{:x}", Sha256::digest(raw.as_bytes())),
        "dbbaccd9600076c81b18e396c2c131b264ee9eac73cd112fffe13e7760f3e76a"
    );
    for at in [34, 589_997, 1_179_997] {
        let imports = insert_and_erase(raw.clone(), at, 1);
        // The whole-line block planner still refuses both edits. A distinct
        // verbatim proof can avoid importing that block or the full document.
        assert_eq!(imports, [(None, 0), (None, 0)]);
    }
}

fn check_single_map(cold: &Projection, direct: usize) {
    use texzi_markdown::mapping::{DecodedLeaf, bind_text};

    // Use the general decoder independently of TextMap::build. Two authored
    // trailing spaces are in the Store, outside the rendered text span.
    let visible = cold.source.strip_suffix("  ").unwrap();
    let node = cold.doc.child(0);
    assert_eq!(node.ty().name(), "paragraph");
    assert_eq!(node.child_count(), 1);
    assert!(node.child(0).text() == Some(visible));
    let leaf = DecodedLeaf::prose(visible, visible, 0).unwrap();
    let reference = bind_text(&[(1, visible)], vec![leaf]).unwrap();
    let map = &cold.blocks[0].text_map;
    assert_eq!(map.inline_start, visible.chars().count());
    assert!(map.units[..] == reference[..]);
    assert_eq!(map.units.last().unwrap().source.end, visible.len());
    assert_eq!(direct, reference.len());
    drop(reference);
    // Inspect the old intermediate's actual payload outside dispatch. Count
    // initialized range pairs only, not allocator capacity or peak memory.
    let pairs = DecodedLeaf::prose(visible, visible, 0)
        .unwrap()
        .into_byte_units();
    assert_eq!(pairs.len(), direct);
    eprintln!(
        "SINGLE_COLD bytes={} legacy_pairs={} legacy_payload={} direct={direct} final={}",
        cold.source.len(),
        pairs.len(),
        std::mem::size_of_val(&pairs[..]),
        map.units.len()
    );
}

fn insert_and_erase(raw: String, at: usize, blocks: usize) -> Vec<(Option<usize>, usize)> {
    assert_eq!(raw.get(at - 1..at + 1), Some("xx"));
    let mut inserted = raw.clone();
    inserted.insert(at, 'X');
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture(&raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let view = gate.selection_view();
    let session = gate.session();
    let state = session.state();
    let before = VERBATIM_UNITS.get();
    let original = Projection::parse(state.schema(), raw).unwrap();
    let middle = VERBATIM_UNITS.get();
    let typed = Projection::parse(state.schema(), inserted).unwrap();
    assert_eq!(original.blocks.len(), blocks);
    assert_eq!(typed.blocks.len(), blocks);
    if blocks == 1 {
        check_single_map(&original, middle - before);
        check_single_map(&typed, VERBATIM_UNITS.get() - middle);
    }
    let pos = original.rich_position(at).unwrap();
    let mut select = state.tr();
    select.set_selection(TextSelection::create(state.doc(), pos, Some(pos)));
    session.dispatch(select).unwrap();
    drop(state);
    check_large(&gate, &original, at, (0, 0));
    if blocks > 1 {
        gate.compare_short_rows(view.snapshot().unwrap().revision, false);
    }
    let mut imports = Vec::new();
    for (range, text, expected, caret, depth) in [
        (at..at, "X", &typed, at + 1, (1, 0)),
        (at..at + 1, "", &original, at, (2, 0)),
    ] {
        view.fence();
        let rev = view.snapshot().unwrap().revision;
        let state = session.state();
        let mut tr = state.tr();
        if text.is_empty() {
            // Same edit as Controller::delete_by_key at this ASCII seam.
            let head = state.selection().cursor().unwrap().pos;
            tr.delete(head - 1, head).unwrap();
        } else {
            tr.insert_text(text, None, None);
            tr.set_origin(TransactionOrigin::Input);
        }
        tr.scroll_into_view();
        let plan = gate
            .with_visible_projection(rev, |p| {
                let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
                assert_eq!(p.source_position(step.from), Some(range.start));
                assert_eq!(p.source_position(step.to), Some(range.end));
                if blocks > 1 {
                    source_action_tests::measure(p, step.from..step.to);
                }
                let block = &p.blocks[state.doc().resolve(step.from).unwrap().index(0)];
                BlockEdit::plan(
                    BlockKind::Paragraph,
                    &p.source,
                    block.source.clone(),
                    range.clone(),
                    text,
                )
                .map(|x| x.replacement().len())
            })
            .unwrap();
        let start = FULL_PARSE_COUNT.get();
        let bound = VERBATIM_UNITS.get();
        session.dispatch(tr).unwrap();
        let full = FULL_PARSE_COUNT.get() - start;
        let direct = VERBATIM_UNITS.get() - bound;
        assert_eq!(view.snapshot().unwrap().revision, rev + 1);
        if blocks == 1 {
            // Inspect before the independent full-slice oracle requests a dense array.
            let checkpoints = gate
                .with_visible_projection(rev + 1, |live| {
                    live.blocks[0].text_map.units.sparse_checkpoints()
                })
                .flatten()
                .expect("point queries must retain only the sparse index");
            eprintln!(
                "SINGLE_INDEX pairs={checkpoints} payload={}",
                checkpoints * std::mem::size_of::<(usize, usize)>()
            );
        }
        check_large(&gate, expected, caret, depth);
        if blocks > 1 {
            gate.compare_short_rows(rev + 1, true);
        }
        eprintln!(
            "PIPE_EDIT range={range:?} input={text:?} planned={plan:?} full={full} depth={depth:?}"
        );
        if blocks == 1 {
            let units = expected.blocks[0].text_map.units.len();
            eprintln!("SINGLE_MAP direct={direct} final={units}");
            assert_eq!(direct, 0, "reconstructed the complete text map");
        }
        imports.push((plan.ok(), full));
    }
    view.fence();
    for (undo, expected, caret, depth) in [
        (true, &typed, at + 1, (1, 1)),
        (true, &original, at, (0, 2)),
        (false, &typed, at + 1, (1, 1)),
        (false, &original, at, (2, 0)),
    ] {
        gate.shell_history(undo).unwrap();
        check_large(&gate, expected, caret, depth);
        if blocks > 1 {
            gate.compare_short_rows(view.snapshot().unwrap().revision, false);
        }
    }
    eprintln!("PIPE_PROOF complete bytes, maps, model, selection and history");
    imports
}
