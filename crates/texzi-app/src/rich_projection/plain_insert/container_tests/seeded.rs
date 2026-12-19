//! A08: one live Store and rich owner per stream. Never feed the cold oracle
//! back to the session. All byte offsets are UTF-8, rich offsets are UTF-16.
use super::*;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};
use std::collections::BTreeMap;
use unicode_segmentation::UnicodeSegmentation;

const SEED: u32 = 0x1490_7002;
const TURNS: usize = 400;
const SAMPLES: &[(&str, &str)] = &[
    ("chinese", "前言\n\n甲中文编辑乙\n\n末段 __keep__\n"),
    ("grapheme", "甲e\u{301}文🙂a乙\n\n邻 &amp; 段"),
    ("empty-item", "+ 甲可编辑乙\n+ \n\n尾段\n"),
    ("footnote", "甲note乙 [^id]\n\n[^id]: 未改 __note__\n"),
    ("mixed-eol", "a\r\n\n甲混排乙\n\r\nx\r\n\r\nz\n"),
    ("quote", "> 甲abcd乙\n> 次行\n\n尾段\n"),
    ("nested", "- first\n  - 甲child乙\n  - sibling\n- tail"),
    ("table", "| A | B |\n| :--- | ---: |\n| 甲edit乙 |  |\n"),
    (
        "heading",
        "## 甲标题乙 ###\n\n保留 [ref][x]\n\n[x]: <a> 'title'\n",
    ),
    ("ordered", "09) 甲字母乙\r\n10) second\r\n\r\n正文\r\n"),
];

pub(super) fn check(gate: &ModeGate, raw: &str, expected: (usize, usize)) {
    let view = gate.selection_view();
    let snapshot = view.snapshot().unwrap();
    assert_eq!(view.current_body().unwrap().to_utf8(), raw.as_bytes());
    let source = raw.replace("\r\n", "\n");
    assert_eq!(snapshot.rope.to_string(), source);
    assert_eq!(snapshot.selections.ranges, [expected]);
    let state = gate.session().state();
    let cold = Projection::parse(state.schema(), source).unwrap();
    assert_eq!(state.doc(), &cold.doc);
    let selection = state.selection();
    assert_eq!(cold.rich_position(expected.0), Some(selection.anchor()));
    assert_eq!(cold.rich_position(expected.1), Some(selection.head()));
    gate.with_visible_projection(snapshot.revision, |live| compare(live, &cold))
        .expect("missing current projection");
}

fn draw(seed: &mut u32, size: usize) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as usize % size
}

struct ReplayPoint(&'static str, u32, usize);
impl Drop for ReplayPoint {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "A08_FAILURE name={} seed={:x} step={}",
                self.0, self.1, self.2
            );
        }
    }
}

#[test]
fn four_thousand_edits_match_cold_projection_and_store_history() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let mut totals = [0usize; 3];
    for (index, &(name, original)) in SAMPLES.iter().enumerate() {
        let source = NativeView::fixture(original);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let mut seed = SEED + index as u32;
        let start_seed = seed;
        let mut raw = original.to_owned();
        let physical = raw.find('甲').unwrap() + '甲'.len_utf8();
        let logical = raw[..physical].replace("\r\n", "\n").len();
        let mut fallback = BTreeMap::new();
        let mut hits = 0;
        let mut full_calls = 0;
        let mut local_bytes = 0;
        let mut operations = [0; 3];
        for step in 0..TURNS {
            let _point = ReplayPoint(name, start_seed, step);
            let word = raw[physical..].split_once('乙').unwrap().0;
            let points: Vec<_> = word
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain([word.len()])
                .collect();
            // Maintain a bounded variable-length interior. Never cross a
            // grapheme boundary, even when the base and accent use two scalars.
            let op = match points.len() - 1 {
                0..=1 => 0,
                12.. => 2,
                _ => draw(&mut seed, 3),
            };
            operations[op] += 1;
            let consume = usize::from(op != 0);
            let at = draw(&mut seed, points.len() - consume);
            let (lo, hi) = (points[at], points[at + consume]);
            let values = ["中", "简", "R", "e\u{301}", "🧭", "語"];
            let mut text = if op == 2 {
                ""
            } else {
                values[draw(&mut seed, values.len())]
            };
            if text == &word[lo..hi] {
                text = "异";
            }
            let range = logical + lo..logical + hi;
            let (anchor, head) = if draw(&mut seed, 2) == 0 {
                (range.start, range.end)
            } else {
                (range.end, range.start)
            };
            let caret = range.start + text.len();
            let mut next = raw.clone();
            next.replace_range(physical + lo..physical + hi, text);
            let view = gate.selection_view();
            let session = gate.session();
            let rev = view.snapshot().unwrap().revision;
            let state = session.state();
            let (a, h) = gate
                .with_visible_projection(rev, |p| {
                    (
                        p.rich_position(anchor).unwrap(),
                        p.rich_position(head).unwrap(),
                    )
                })
                .unwrap();
            let mut select = state.tr();
            select.set_selection(TextSelection::create(state.doc(), a, Some(h)));
            session.dispatch(select).unwrap();
            assert_eq!(view.snapshot().unwrap().selections.ranges, [(anchor, head)]);
            view.fence();
            let state = session.state();
            let mut tr = state.tr();
            tr.insert_text(text, None, None);
            tr.set_origin(TransactionOrigin::Input);

            // Replay the exact ReplaceStep against the old immutable projection
            // to classify the candidate. Only count a hit when the live dispatch
            // also performs zero full imports. Probe and oracle are outside it.
            let result = gate
                .with_visible_projection(rev, |p| {
                    let replace = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
                    if let Some((edit, local)) = project(p, tr.doc(), replace) {
                        assert_eq!(edit, (range.clone(), text.to_owned()));
                        assert_eq!(local.source, next.replace("\r\n", "\n"));
                        return Ok(local.source.len());
                    }
                    let block = p
                        .blocks
                        .iter()
                        .find(|b| b.source.contains(&range.start))
                        .unwrap();
                    let kind = match block.node.ty().name() {
                        "paragraph" => BlockKind::Paragraph,
                        "orderedList" | "bulletList" => BlockKind::List,
                        "blockquote" => BlockKind::Quote,
                        "table" => BlockKind::Table,
                        other => return Err(format!("block:{other}")),
                    };
                    Err(
                        match BlockEdit::plan(
                            kind,
                            &p.source,
                            block.source.clone(),
                            range.clone(),
                            text,
                        ) {
                            Err(reason) => format!("plan:{reason:?}"),
                            Ok(_) => "map-or-import".to_owned(),
                        },
                    )
                })
                .unwrap();
            let start = FULL_PARSE_COUNT.get();
            session.dispatch(tr).unwrap();
            let calls = FULL_PARSE_COUNT.get() - start;
            assert_eq!(
                view.snapshot().unwrap().revision,
                rev + 1,
                "{name} seed={start_seed:x} step={step}: {}",
                gate.status.get()
            );
            full_calls += calls;
            match result {
                Ok(bytes) => {
                    assert_eq!(calls, 0, "{name} step={step}");
                    hits += 1;
                    local_bytes += bytes;
                }
                Err(reason) => {
                    assert!(calls > 0, "{name} step={step} {reason}");
                    *fallback.entry(reason).or_insert(0usize) += 1;
                }
            }
            view.fence();
            check(&gate, &next, (caret, caret));
            gate.shell_history(true).unwrap();
            check(&gate, &raw, (anchor, head));
            gate.shell_history(false).unwrap();
            check(&gate, &next, (caret, caret));
            raw = next;
        }
        assert_eq!(hits + fallback.values().sum::<usize>(), TURNS);
        eprintln!(
            "A08_STREAM name={name} seed={start_seed:x} steps={TURNS} insert_replace_delete={operations:?} hits={hits} full_calls={full_calls} local_source_bytes={local_bytes} fallback={fallback:?}"
        );
        totals[0] += TURNS;
        totals[1] += hits;
        totals[2] += full_calls;
    }
    eprintln!(
        "A08_TOTAL steps={} hits={} full_calls={}",
        totals[0], totals[1], totals[2]
    );
    assert_eq!(totals[0], 4000);
    assert!(totals[1] > 0 && totals[2] > 0);
}
