//! The original whole-node search is an oracle, never a second edit path.
use super::{Block, Projection, Range, manager, source_action_target};
use std::{hint::black_box, time::Instant};

fn original<'a>(
    blocks: impl Iterator<Item = &'a Block>,
    range: Range<usize>,
) -> Option<(usize, &'a Block)> {
    let mut base = 0;
    blocks.enumerate().find_map(|(index, block)| {
        let end = base + block.node.node_size();
        let exact = block.has_source_action()
            && block.frontmatter.is_none()
            && range.start == base
            && range.end == end;
        base = end;
        exact.then_some((index, block))
    })
}

#[test]
fn every_model_boundary_matches_the_full_source_action_search() {
    let m = manager();
    for raw in [
        "---\ntitle: note\n---\n\n😀ab\n\n<custom>raw</custom>\n\n末",
        "$$\r\nx + y\r\n$$\r\n\r\nword\n\n\n\n<custom>end</custom>",
        "<custom>only</custom>",
    ] {
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        let end = p.doc.content().size();
        let mut hits = 0;
        for from in 0..=end {
            for to in from..=end {
                let expected = original(p.blocks.iter(), from..to).map(|(i, _)| i);
                let actual = source_action_target(p.blocks.iter(), from..to).map(|(i, _)| i);
                assert_eq!(actual, expected, "range={from}..{to} raw={raw:?}");
                hits += usize::from(actual.is_some());
            }
        }
        assert!(hits > 0);
    }
}

// Only called by explicit long-document tests. Count visits outside the paired
// measurements and alternate which search sees the projection first.
pub(super) fn measure(p: &Projection, range: Range<usize>) {
    let mut old = 0;
    let mut new = 0;
    let before = original(p.blocks.iter().inspect(|_| old += 1), range.clone());
    let after = source_action_target(p.blocks.iter().inspect(|_| new += 1), range.clone());
    assert!(before.is_none() && after.is_none());
    assert_eq!(old, p.blocks.len());
    let expected = if range.is_empty() {
        0
    } else {
        p.doc.resolve(range.start).unwrap().index(0) + 1
    };
    assert_eq!(new, expected);
    for reverse in [false, true] {
        let mut ns = [0; 2];
        for current in [reverse, !reverse] {
            let start = Instant::now();
            let blocks = black_box(&p.blocks).iter();
            let span = black_box(range.clone());
            let target = if current {
                source_action_target(blocks, span)
            } else {
                original(blocks, span)
            };
            let _ = black_box(target);
            ns[usize::from(current)] = start.elapsed().as_nanos();
        }
        eprintln!(
            "SOURCE_LOOKUP range={range:?} visits={old}/{new} reverse={reverse} ns={}/{}",
            ns[0], ns[1]
        );
    }
}
