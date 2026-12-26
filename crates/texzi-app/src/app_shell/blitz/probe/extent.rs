//! Supplementary receipt for edit providers whose cloned caret follows typing.
//! UIA character units need not be UTF-16 offsets. Never request surrounding text.
use super::{
    Caret, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End as END,
    TextPatternRangeEndpoint_Start as START, TextUnit_Character,
};

const LIMIT: i32 = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    left: i32,
    right: i32,
}

impl Extent {
    pub(super) fn measure(point: &Caret, pattern: &IUIAutomationTextPattern) -> Option<Self> {
        // SAFETY: move only private clones on the provider's MTA. A count
        // that stops short of either real boundary is not a measurement.
        unsafe {
            let bounds = pattern.DocumentRange().ok()?;
            let probe = point.range.Clone().ok()?;
            if probe.CompareEndpoints(START, &probe, END) != Ok(0) {
                return None;
            }
            let left = probe
                .MoveEndpointByUnit(START, TextUnit_Character, -LIMIT)
                .ok()?
                .checked_neg()?;
            let right = probe
                .MoveEndpointByUnit(END, TextUnit_Character, LIMIT)
                .ok()?;
            ((0..LIMIT).contains(&left)
                && (0..LIMIT).contains(&right)
                && (left == 0) == point.at_start
                && probe.CompareEndpoints(START, &bounds, START) == Ok(0)
                && probe.CompareEndpoints(END, &bounds, END) == Ok(0))
            .then_some(Self { left, right })
        }
    }

    pub(super) fn advance(self, after: Self, expected: &str) -> Option<i32> {
        let units = i32::try_from(expected.chars().count()).ok()?;
        (units > 0 && self.left.checked_add(units) == Some(after.left) && self.right == after.right)
            .then_some(units)
    }

    // The original anchor must have tracked the new collapsed point
    // exactly. Only search the proven growth interval; the caller still
    // requires the complete case-sensitive match at both endpoints.
    pub(super) fn span(
        self,
        original: &Caret,
        after: &Caret,
        pattern: &IUIAutomationTextPattern,
        expected: &str,
        mark: &impl Fn(u8),
    ) -> Option<IUIAutomationTextRange> {
        // SAFETY: both anchors are on this same bound provider. No Select.
        unsafe {
            for side in [START, END] {
                if original.range.CompareEndpoints(side, &after.range, side) != Ok(0) {
                    return None;
                }
            }
            mark(100);
            let live = Self::measure(after, pattern)?;
            mark(if self.right == live.right { 102 } else { 101 });
            let units = self.advance(live, expected)?;
            mark(103);
            let span = after.range.Clone().ok()?;
            mark(104);
            if span.MoveEndpointByUnit(START, TextUnit_Character, -units) != Ok(-units)
                || span.CompareEndpoints(END, &after.range, END) != Ok(0)
            {
                return None;
            }
            mark(105);
            let left = span.Clone().ok()?;
            mark(106);
            if left.MoveEndpointByUnit(START, TextUnit_Character, -LIMIT) != Ok(-self.left)
                || left.CompareEndpoints(START, &pattern.DocumentRange().ok()?, START) != Ok(0)
            {
                return None;
            }
            mark(107);
            if !after.matches(pattern) {
                return None;
            }
            mark(108);
            Some(span)
        }
    }
}

#[test]
fn only_the_full_insert_can_grow_the_left_side_without_consuming_the_right() {
    let before = Extent { left: 2, right: 2 };
    let moved = |left, right, text| before.advance(Extent { left, right }, text);
    assert_eq!(moved(7, 2, "nihao"), Some(5));
    assert_eq!(moved(4, 2, "你好"), Some(2));
    assert_eq!(moved(2, 2, "nihao"), None);
    assert_eq!(moved(6, 2, "nihao"), None);
    assert_eq!(moved(12, 2, "nihao"), None);
    assert_eq!(moved(7, 1, "nihao"), None);
    let repeat = Extent { left: 5, right: 5 };
    assert_eq!(repeat.advance(Extent { left: 10, right: 0 }, "nihao"), None);
}
