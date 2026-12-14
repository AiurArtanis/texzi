//! Test-only overlay for an archived baseline and candidate. See the adjacent driver.
use super::{Projection, list_items::ITEM_SOURCE_INPUT};
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::state::{TextSelection, TransactionOrigin},
};
use sha2::{Digest, Sha256};
use std::{cell::Cell, time::Instant};

#[derive(Default, Clone, Copy, serde::Serialize)]
pub(super) struct Work {
    pub full_calls: usize,
    pub full_bytes: usize,
    pub local_calls: usize,
    pub local_bytes: usize,
    pub map_builds: usize,
    pub map_input_bytes: usize,
    pub map_units_built: usize,
    pub shifted_followers: usize,
    pub shifted_units: usize,
    pub eager_unit_offsets: usize,
    pub materialized_unit_offsets: usize,
    pub candidate_source_clones: usize,
    pub candidate_clone_bytes: usize,
    pub paragraph_bytes: usize,
    pub assembled_source_bytes: usize,
}
thread_local! {
    static CURRENT: Cell<Option<Work>> = const { Cell::new(None) };
}
pub(super) fn count(update: impl FnOnce(&mut Work)) {
    if let Some(mut work) = CURRENT.get() {
        update(&mut work);
        CURRENT.set(Some(work));
    }
}

/// Keep the number of list owners explicit. A dense list at every paragraph
/// would turn the historical whole-source lookup into a very different load.
fn structured(budget: usize) -> String {
    assert!(budget >= 100_000);
    let mut text = String::with_capacity(budget);
    text.push_str("First alpha012Omega\n\n");
    for _ in 0..48 {
        text.push_str("+ 中文 __keep__\n  + nested\n");
    }
    text.push('\n');
    let segment = format!(
        "{}alpha012Omega\n\n| A | B |\n| --- | --- |\n{}\nA [ref][id] and [^note].\n\n~~~rs\n{}~~~\n\n",
        "English and 中文 words ".repeat(140),
        "| &amp; | [Cell][id] |\n".repeat(16),
        "fn main() { /* 原样 e\u{301} 👩‍💻 */ }\n".repeat(100),
    );
    let footer = "[id]: <./source.md> 'title'\n\n[^note]: footnote\n\n";
    let suffix = "Last alpha012Omega";
    while text.len() + segment.len() + footer.len() + suffix.len() <= budget {
        text.push_str(&segment);
    }
    text.push_str(footer);
    text.extend(std::iter::repeat_n('z', budget - text.len() - suffix.len()));
    text.push_str(suffix);
    assert_eq!(text.len(), budget);
    text
}

pub(crate) fn workload(shape: &str, budget: usize) -> String {
    if shape == "structured" {
        return structured(budget);
    }
    if shape == "containers" {
        let mut text = String::from("- first\n  - alpha012Omega\n  - second\n- next\n\n");
        let filler = "英文字段 ".repeat(26) + "spacer\n\n";
        let table = "| A | B |\n| :--- | ---: |\n| alpha012Omega |  |\n\n";
        let end = "\n\n> alpha012Omega\n> next";
        while text.len() + filler.len() < budget / 2 {
            text.push_str(&filler);
        }
        text.push_str(table);
        while text.len() + filler.len() + end.len() < budget {
            text.push_str(&filler);
        }
        text.extend(std::iter::repeat_n('z', budget - text.len() - end.len()));
        text.push_str(end);
        return text;
    }
    if shape == "fence" {
        let mut text = String::from("~~~rs\nalpha012Omega ");
        let line = "let 文本 = 42; // alpha012Omega\n";
        while text.len() + line.len() + 30 < budget {
            text.push_str(line);
        }
        let end = " alpha012Omega\n~~~";
        text.extend(std::iter::repeat_n('z', budget - text.len() - end.len()));
        text.push_str(end);
        return text;
    }
    let mut text = String::with_capacity(budget);
    let plain = "English and 中文 words ".repeat(22);
    let rich = concat!(
        "\n\n+ 中文 __keep__\n  + nested\n+ next\n\n",
        "| A | B |\n| --- | --- |\n| &amp; | [Cell][id] |\n\n",
        "A [ref][id] and [^note].\n\n",
        "~~~rs\nfn main() { /* 原样 */ }\n~~~\n\n"
    );
    let end = if shape == "mixed" {
        "[id]: <./source.md> 'title'\n\n[^note]: footnote\n\n"
    } else {
        ""
    };
    assert!(matches!(shape, "long" | "prose" | "mixed"));
    text.push_str("First alpha012Omega");
    while text.len() + plain.len() + rich.len() + end.len() + 48 <= budget {
        text.push_str(if shape == "long" { " " } else { "\n\n" });
        text.push_str(&plain);
        text.push_str("alpha012Omega");
        if shape == "mixed" {
            text.push_str(rich);
        }
    }
    if shape != "long" {
        text.push_str("\n\n");
        text.push_str(end);
    }
    let suffix = "Last alpha012Omega";
    text.extend(std::iter::repeat_n('z', budget - text.len() - suffix.len()));
    text.push_str(suffix);
    assert_eq!(text.len(), budget);
    text
}

#[test]
#[ignore = "opt-in isolated projection cost probe"]
fn measure_projection_work() {
    let shape = std::env::var("TEXZI_MEASURE_SHAPE").unwrap();
    let bytes = std::env::var("TEXZI_MEASURE_BYTES")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert!((10_000..=20_000_000).contains(&bytes));
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let mut expected = workload(&shape, bytes);
    assert_eq!(expected.len(), bytes);
    let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    let view = NativeView::fixture(&expected);
    let charge = || view.inspect(|store, _| store.history_charge());
    let gate = ModeGate::new(view.clone(), view.sibling().unwrap());
    let now = Instant::now();
    gate.to_rich();
    let open_us = now.elapsed().as_micros();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    let schema = session.state().schema().clone();
    let blocks = session.state().doc().child_count();
    eprintln!("PROFILE_OPEN shape={shape} bytes={bytes} blocks={blocks} open_us={open_us}");
    for (event, drop_bytes, add) in [
        ("insert", 0, "X"),
        ("replace", 3, "两字"),
        ("delete", 1, ""),
        ("asterisk", 0, "*"),
    ] {
        let points = expected
            .match_indices("alpha012Omega")
            .map(|(at, _)| at + 5)
            .collect::<Vec<_>>();
        // In this shape each edit consumes one marker. Anchor by its
        // container, never by the middle of the surviving marker list.
        let start = if shape == "containers" {
            let (needle, prefix) = match event {
                "insert" => ("  - alpha012Omega", "  - alp"),
                "replace" => ("| alpha012Omega |", "| alpha"),
                "delete" => ("> alpha012Omega", "> alp"),
                "asterisk" => ("| alpha两字Omega |", "| alpha"),
                _ => unreachable!(),
            };
            assert_eq!(expected.matches(needle).count(), 1);
            expected.find(needle).unwrap() + prefix.len()
        } else {
            match event {
                "insert" => points[0],
                "delete" => *points.last().unwrap(),
                _ => points[points.len() / 2],
            }
        };
        let end = start + drop_bytes;
        ITEM_SOURCE_INPUT.take();
        let before = gate.selection_view().snapshot().unwrap();
        let (a, h) = gate
            .with_visible_projection(before.revision, |p| {
                (
                    p.rich_position(start).unwrap(),
                    p.rich_position(end).unwrap(),
                )
            })
            .unwrap();
        let state = session.state();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), h, Some(a)));
        session.dispatch(select).unwrap();
        assert_eq!(
            gate.selection_view().snapshot().unwrap().selections.ranges,
            [(end, start)]
        );
        let mut tr = session.state().tr();
        tr.insert_text(add, None, None);
        tr.set_origin(TransactionOrigin::Input);
        super::take_translated_units();
        let seek_lists = ITEM_SOURCE_INPUT.take();
        let before_charge = charge();
        CURRENT.set(Some(Work::default()));
        let now = Instant::now();
        session.dispatch(tr).unwrap();
        let elapsed = now.elapsed().as_micros();
        let edit_lists = ITEM_SOURCE_INPUT.take();
        let mut work = CURRENT.take().unwrap();
        work.materialized_unit_offsets = super::take_translated_units();
        assert_eq!(gate.status.get(), "", "{event}");
        let after_charge = charge();
        let old = expected.clone();
        expected.replace_range(start..end, add);
        let snap = gate.selection_view().snapshot().unwrap();
        assert_eq!(snap.revision, before.revision + 1);
        assert_eq!(
            snap.selections.ranges,
            [(start + add.len(), start + add.len())]
        );
        assert!(view.current_body().unwrap().to_utf8() == expected.as_bytes());
        let full = Projection::parse(&schema, expected.clone()).unwrap();
        assert!(session.state().doc() == &full.doc);
        let head = full.rich_position(start + add.len()).unwrap();
        assert_eq!(session.state().selection().head(), head);
        drop(full);
        drop(snap);
        drop(before);
        drop(state);
        let check_lists = ITEM_SOURCE_INPUT.take();
        let now = Instant::now();
        gate.shell_history(true).unwrap();
        let undo = now.elapsed().as_micros();
        let undo_lists = ITEM_SOURCE_INPUT.take();
        let undo_charge = charge();
        assert!(view.current_body().unwrap().to_utf8() == old.as_bytes());
        gate.shell_history(false).unwrap();
        assert!(view.current_body().unwrap().to_utf8() == expected.as_bytes());
        let redo_lists = ITEM_SOURCE_INPUT.take();
        let lists = serde_json::json!({
            "seek": seek_lists, "dispatch": edit_lists, "oracle": check_lists,
            "undo": undo_lists, "redo": redo_lists,
        });
        eprintln!(
            "PROFILE_EVENT {}",
            serde_json::json!({"shape":shape,"bytes":bytes,"event":event,"from":start,"to":end,"inserted":add.len(),"old_bytes":old.len(),"new_bytes":expected.len(),"blocks":blocks,"dispatch_us":elapsed,"undo_us":undo,"work":work,"list_lookups":lists,
                "input_sha256":digest(&old),"output_sha256":digest(&expected),
                "history_charge":[before_charge,after_charge,undo_charge,charge()]})
        );
    }
}
