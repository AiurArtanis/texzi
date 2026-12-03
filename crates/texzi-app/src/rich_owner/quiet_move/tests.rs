use super::*;
use crate::editor_owner::NativeView;
use nsh_base::rich_editor::state::TextSelection;
use nsh_core::prelude::signal;
use std::{
    fs,
    path::PathBuf,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

struct File(PathBuf);
impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn with_file(
    original: &str,
    test: impl FnOnce(&RichOwner, &Rc<NativeView>, &File, &tokio::runtime::Runtime),
) {
    let runtime = nsh_core::element::Runtime::default();
    let _enter = runtime.enter();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _async = rt.enter();
    let file = File(std::env::temp_dir().join(format!(
            "texzi-quiet-move-{}-{}.md",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    fs::write(&file.0, original.as_bytes()).unwrap();
    let native = NativeView::open_file(&file.0).unwrap();
    let rich = RichOwner::new(native.sibling().unwrap(), signal(String::new())).unwrap();
    rich.activate().unwrap();
    test(&rich, &native, &file, &rt);
}

fn select(rich: &RichOwner, a: usize, h: usize) {
    let p = rich.projection.borrow();
    let state = rich.session.state();
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(
        state.doc(),
        p.rich_position(a).unwrap(),
        Some(p.rich_position(h).unwrap()),
    ));
    drop(p);
    rich.session.dispatch(tr).unwrap();
    assert!(rich.status.get().is_empty(), "{}", rich.status.get());
}

fn roundtrip(original: &str, expected: &str, a: &str, h: &str, down: bool) {
    with_file(original, |rich, source, file, rt| {
        let logical = |s: &str| {
            s.trim_start_matches('\u{feff}')
                .replace("\r\n", "\n")
                .replace('\r', "\n")
        };
        let initial = logical(original);
        let moved = logical(expected);
        // Keep both endpoints inside text so the reversed selection is unambiguous.
        select(
            rich,
            initial.find(a).unwrap() + 1,
            initial.find(h).unwrap() + 1,
        );
        let before = rich.native.snapshot().unwrap().selections.ranges;
        let old = rich.session.state().doc().clone();
        assert!(rich.can_move_quiet_blocks(down));
        assert!(rich.move_quiet_blocks(down).unwrap());
        let after = rich.native.snapshot().unwrap().selections.ranges;
        assert_eq!(
            after,
            vec![(moved.find(a).unwrap() + 1, moved.find(h).unwrap() + 1)]
        );
        let check = |bytes: &str| {
            rt.block_on(source.save_file(file.0.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&file.0).unwrap(), bytes.as_bytes());
            let reopened = NativeView::open_file(&file.0).unwrap();
            let p = Projection::parse(
                rich.session.state().schema(),
                reopened.snapshot().unwrap().rope.to_string(),
            )
            .unwrap();
            assert_eq!(p.doc, *rich.session.state().doc());
        };
        assert_eq!(
            source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
            (1, 0)
        );
        check(expected);
        rich.history(true);
        assert!(rich.status.get().is_empty(), "{}", rich.status.get());
        assert_eq!(rich.native.snapshot().unwrap().selections.ranges, before);
        assert_eq!(rich.session.state().doc(), &old);
        check(original);
        rich.history(false);
        assert_eq!(rich.native.snapshot().unwrap().selections.ranges, after);
        check(expected);
    });
}

#[test]
fn moves_reversed_block_range_between_opaque_table_and_code_with_mixed_eols() {
    let head = "\u{feff}<!--keep-->\r\n\r\n";
    let a = "## First  ##";
    let b = "Body &amp; **Bold**";
    let c = "~~~~rust \r\nfn x() {}\n\tline\r~~~~~";
    let tail = "\r\n\r\n| T | Q |\n| - | - |\r\n| x | y |\r\n";
    let original = format!("{head}{a}\r\n\n{b}\r\r{c}{tail}");
    let expected = format!("{head}{c}\r\r{a}\r\n\n{b}{tail}");
    roundtrip(&original, &expected, "Body", "First", true);
}

#[test]
fn moves_genuine_list_and_quote_siblings_without_rewriting_their_spelling() {
    roundtrip(
        "* Alpha &amp;\r\n* Beta **B**\n\nTAIL\r\n",
        "* Beta **B**\r\n* Alpha &amp;\n\nTAIL\r\n",
        "Beta",
        "Beta",
        false,
    );
    roundtrip(
        "> Alpha\r\n>\n> Beta\r\n\r\nTAIL",
        "> Beta\r\n>\n> Alpha\r\n\r\nTAIL",
        "Alpha",
        "Alpha",
        true,
    );
    roundtrip(
        "- Outer\r\n  + Alpha\n  + Beta\n\nTAIL",
        "- Outer\r\n  + Beta\n  + Alpha\n\nTAIL",
        "Beta",
        "Beta",
        false,
    );
}

#[test]
fn exact_raw_and_table_neighbors_can_swap_without_reformatting() {
    let table = "| a  | b |\r\n|:---|--:|\n| x |  y|";
    let original = format!("<!-- raw attr='x' -->\r\rAlpha\r\n\r\n{table}\n");
    let expected = format!("<!-- raw attr='x' -->\r\r{table}\r\n\r\nAlpha\n");
    roundtrip(&original, &expected, "Alpha", "Alpha", true);
    roundtrip(
        "<!-- raw attr='x' -->\r\rAlpha",
        "Alpha\r\r<!-- raw attr='x' -->",
        "Alpha",
        "Alpha",
        false,
    );
}

#[test]
fn shared_command_gate_preserves_read_only_mode_and_reorders_on_execute() {
    use crate::{
        rich_commands::{self, Outcome},
        rich_owner::ModeGate,
    };
    with_file("Alpha\r\n\nBeta", |_, source, _, _| {
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        let id = "texzi.markdown.moveBlockDown";
        let initial = source.snapshot().unwrap();
        assert!(rich_commands::availability(&gate, source, id, false).is_err());
        assert!(rich_commands::run(&gate, source, id, false).is_err());
        rich_commands::availability(&gate, source, id, true).unwrap();
        assert_eq!(source.snapshot().unwrap().revision, initial.revision);
        assert_eq!(
            rich_commands::run(&gate, source, id, true).unwrap(),
            Outcome::Applied { body_changed: true }
        );
        assert_eq!(source.snapshot().unwrap().rope.to_string(), "Beta\n\nAlpha");
    });
}

#[test]
fn stale_illegal_or_unavailable_moves_do_not_change_history() {
    with_file("A\r\n\r\nB\n\nC\n", |rich, source, _, _| {
        select(rich, 0, 0);
        assert!(!rich.can_move_quiet_blocks(false));
        assert!(!rich.move_quiet_blocks(false).unwrap());
        let s = rich.native.snapshot().unwrap();
        assert!(
            rich.native
                .transpose_source_blocks(s.revision, s.view_epoch + 1, 0..1, 3..4)
                .is_err()
        );
        assert!(
            rich.native
                .transpose_source_blocks(s.revision + 1, s.view_epoch, 0..1, 3..4)
                .is_err()
        );
        assert!(
            rich.native
                .transpose_source_blocks(s.revision, s.view_epoch, 0..4, 3..4)
                .is_err()
        );
        assert!(
            rich.native
                .transpose_source_blocks(s.revision, s.view_epoch, 3..4, 6..7)
                .is_err()
        );
        assert_eq!(
            source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
            (0, 0)
        );
    });
}

#[test]
fn identical_siblings_keep_distinct_identity_and_one_step_undo() {
    with_file("same\r\n\r\nsame", |rich, source, _, _| {
        select(rich, 1, 1);
        let origins = || {
            source.inspect(|s, v| {
                s.snapshot(s.view(v).unwrap().doc)
                    .unwrap()
                    .body
                    .origins()
                    .into_iter()
                    .map(|(range, origin)| {
                        (range, origin.map(|o| (o.source, o.raw, o.logical_len)))
                    })
                    .collect::<Vec<_>>()
            })
        };
        let original = origins();
        assert!(rich.move_quiet_blocks(true).unwrap());
        assert_eq!(
            rich.native.snapshot().unwrap().selections.ranges,
            vec![(7, 7)]
        );
        assert_ne!(origins(), original);
        rich.history(true);
        assert_eq!(
            rich.native.snapshot().unwrap().selections.ranges,
            vec![(1, 1)]
        );
        assert_eq!(origins(), original);
    });
}

#[test]
fn list_wrappers_and_table_cells_do_not_move_an_unselected_container() {
    with_file(
        "Start\n\n- Alpha\n- Beta\n\n| h | w |\n|---|---|\n| item | box |\n",
        |rich, source, _, _| {
            select(rich, 1, 1);
            assert!(!rich.can_move_quiet_blocks(true));
            assert!(!rich.move_quiet_blocks(true).unwrap());
            let at = source
                .snapshot()
                .unwrap()
                .rope
                .to_string()
                .find("item")
                .unwrap()
                + 1;
            select(rich, at, at);
            assert!(!rich.can_move_quiet_blocks(true));
            assert!(!rich.can_move_quiet_blocks(false));
            assert_eq!(
                source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
                (0, 0)
            );
        },
    );
}

#[test]
fn second_group_caret_tracks_neighbor_through_move_and_undo() {
    with_file("Alpha\r\n\r\nBeth\r\n\nGamma", |rich, other, _, _| {
        let other_start = other.snapshot().unwrap();
        other
            .select(
                other_start.revision,
                other_start.view_epoch,
                super::super::ExternalSelections {
                    primary: 0,
                    ranges: vec![(8, 8)],
                },
            )
            .unwrap();
        select(rich, 1, 1);
        assert!(rich.move_quiet_blocks(true).unwrap());
        assert_eq!(other.snapshot().unwrap().selections.ranges, vec![(1, 1)]);
        rich.history(true);
        assert_eq!(other.snapshot().unwrap().selections.ranges, vec![(8, 8)]);
        rich.history(false);
        let now = other.snapshot().unwrap();
        other.history(now.revision, now.view_epoch, true).unwrap();
        assert_eq!(other.snapshot().unwrap().selections.ranges, vec![(8, 8)]);
        assert_eq!(
            rich.native.snapshot().unwrap().selections.ranges,
            vec![(1, 1)]
        );
    });
}
