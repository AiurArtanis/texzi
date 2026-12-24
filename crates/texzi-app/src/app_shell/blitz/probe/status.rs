//! Additional evidence for a zero-area virtual Edit whose selection stays
//! pinned to the provider start. Never search the desktop or read a text
//! field. A status item can veto delivery, never issue a ticket by itself.
use super::*;

const SELECTION: &str = "status.editor.selection";
const OVERWRITE: &str = "status.editor.inputMode";

pub(super) struct Status {
    item: IUIAutomationElement,
    location: (u32, u32),
    pub(super) zero_area: bool,
}

fn location(label: &str) -> Option<(u32, u32)> {
    fn number(s: &str) -> Option<u32> {
        (!s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    }
    // Entire label only. Trailing selection counts, multiple selections and
    // unrecognised locales cannot prove a single insertion point.
    for (prefix, sep, suffix) in [
        ("Ln ", ", Col ", ""),
        ("Line ", ", Column ", ""),
        ("行 ", "，列 ", ""),
        ("行 ", ", 列 ", ""),
        ("第 ", " 行，第 ", " 列"),
    ] {
        if let Some((line, column)) = label
            .strip_prefix(prefix)
            .and_then(|s| s.strip_suffix(suffix))
            .and_then(|s| s.split_once(sep))
        {
            return Some((number(line)?, number(column)?));
        }
    }
    None
}

impl Status {
    pub(super) fn same(&self, client: &IUIAutomation, other: &Self) -> bool {
        self.location == other.location &&
        // SAFETY: both references are retained by the original MTA.
        unsafe { client.CompareElements(&self.item, &other.item).is_ok_and(|x| x.as_bool()) }
    }

    // A location can corroborate placement, never the delivered text.
    pub(super) fn advanced(
        &self,
        client: &IUIAutomation,
        newer: &Self,
        columns: u32,
        matched: impl FnOnce(),
    ) -> Option<bool> {
        if !self.zero_area || !newer.zero_area
            // SAFETY: retained status identities in this MTA only.
            || !unsafe { client.CompareElements(&self.item, &newer.item) }.ok()?.as_bool()
        {
            return None;
        }
        matched();
        advance(self.location, newer.location, columns)
    }

    fn read(
        client: &IUIAutomation,
        host: &IUIAutomationElement,
        leaf: &IUIAutomationElement,
        pid: i32,
        zero_area: bool,
    ) -> Option<Self> {
        // SAFETY: only search below the already verified nearest native host.
        // Never cache Name on a subtree. Read only the exact non-editable
        // status item after its identity, role and visibility are verified.
        unsafe {
            let selector = |id: &str| {
                client.CreatePropertyCondition(
                    UIA_AutomationIdPropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(id),
                )
            };
            let filter = client
                .CreateOrCondition(&selector(SELECTION).ok()?, &selector(OVERWRITE).ok()?)
                .ok()?;
            // An unrelated search box or another editor cannot borrow the
            // window's selection label. Require the sole visible Edit to be
            // our original focused leaf, alongside exactly one status item.
            let edit = client
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(UIA_EditControlTypeId.0),
                )
                .ok()?;
            let filter = client.CreateOrCondition(&filter, &edit).ok()?;
            let items = host.FindAll(TreeScope_Descendants, &filter).ok()?;
            let count = items.Length().ok()?;
            if !(2..=16).contains(&count) {
                return None;
            }
            let mut matched = false;
            let mut status = None;
            for index in 0..count {
                let item = items.GetElement(index).ok()?;
                if item.CurrentControlType().ok()? == UIA_EditControlTypeId {
                    if item.CurrentIsOffscreen().ok()?.as_bool() {
                        continue;
                    }
                    if matched
                        || !client.CompareElements(&item, leaf).ok()?.as_bool()
                        || !item.CurrentHasKeyboardFocus().ok()?.as_bool()
                    {
                        return None;
                    }
                    matched = true;
                } else if status.replace(item).is_some() {
                    return None;
                }
            }
            if !matched {
                return None;
            }
            let item = status?;
            let bounds = item.CurrentBoundingRectangle().ok()?;
            let role = item.CurrentControlType().ok()?;
            if item.CurrentProcessId().ok()? != pid
                || item.CurrentAutomationId().ok()? != windows::core::BSTR::from(SELECTION)
                || ![
                    UIA_GroupControlTypeId,
                    UIA_ButtonControlTypeId,
                    UIA_PaneControlTypeId,
                    UIA_TextControlTypeId,
                    UIA_CustomControlTypeId,
                ]
                .contains(&role)
                || item.CurrentIsPassword().ok()?.as_bool()
                || item.CurrentIsOffscreen().ok()?.as_bool()
                || item.CurrentHasKeyboardFocus().ok()?.as_bool()
                || bounds.right <= bounds.left
                || bounds.bottom <= bounds.top
            {
                return None;
            }
            let label = item.CurrentName().ok()?;
            if label.len() > 64 {
                return None;
            }
            let location = location(&String::from_utf16(&label).ok()?)?;
            Some(Self {
                item,
                location,
                zero_area,
            })
        }
    }
}

pub(super) fn guard(
    client: &IUIAutomation,
    host: &IUIAutomationElement,
    leaf: &IUIAutomationElement,
    pid: i32,
    at_start: bool,
) -> Option<Option<Status>> {
    if !at_start {
        return Some(None);
    }
    // SAFETY: bounds only. A regular visible input has its own editable area.
    let bounds = unsafe { leaf.CurrentBoundingRectangle() }.ok();
    if bounds.is_some_and(|rect| rect.right > rect.left && rect.bottom > rect.top) {
        return Some(None);
    }
    let zero_area = bounds.is_some_and(|r| r.right == r.left && r.bottom == r.top);
    Status::read(client, host, leaf, pid, zero_area).map(Some)
}

#[test]
fn hidden_proxy_selection_requires_a_complete_single_position_label() {
    for label in [
        "Ln 1, Col 3",
        "Line 1, Column 3",
        "行 1，列 3",
        "第 1 行，第 3 列",
    ] {
        assert_eq!(location(label), Some((1, 3)));
    }
    for label in [
        "Ln 1, Col 4 (1 selected)",
        "Ln 1, Col 3 (1 selected)",
        "2 selections",
        "行 1，列 3 (选中 1)",
        "Ln 1, Col 3 OVR",
        "Ln 0, Col 1",
        "Ln 1, Col 3\n",
        "",
    ] {
        assert_eq!(location(label), None);
    }
}

// The selection indicator counts Unicode scalar values, not UTF-16
// units, graphemes or terminal cells. Exclude tab stops and format controls.
pub(super) fn columns(text: &str) -> Option<u32> {
    use unicode_properties::{GeneralCategory::*, UnicodeGeneralCategory};
    if text.is_empty()
        || text.chars().any(|ch| {
            matches!(
                ch.general_category(),
                Control | Format | LineSeparator | ParagraphSeparator | PrivateUse | Unassigned
            )
        })
    {
        return None;
    }
    u32::try_from(text.chars().count()).ok()
}

#[test]
fn proxy_columns_count_scalars_independently_of_terminal_cell_width() {
    for (text, n) in [
        ("nihao", 5),
        ("你好", 2),
        ("左🧭", 2),
        ("e\u{301}", 2),
        ("甲🧭乙", 3),
    ] {
        assert_eq!(columns(text), Some(n));
        assert_eq!(advance((1, 3), (1, 3 + n), n), Some(true));
    }
    for text in [
        "",
        "\t",
        "a\r",
        "b\n",
        "\u{2028}",
        "\u{2029}",
        "a\u{200d}b",
        "\u{202e}",
        "\u{2069}",
        "\u{feff}",
    ] {
        assert_eq!(columns(text), None);
    }
}

fn advance((line, col): (u32, u32), now: (u32, u32), n: u32) -> Option<bool> {
    if now == (line, col) {
        return Some(false);
    }
    (n > 0 && now == (line, col.checked_add(n)?)).then_some(true)
}

fn right(old: [i32; 4], new: [i32; 4]) -> bool {
    new[0] > old[0] && old[1..] == new[1..] && old[2] > 0 && old[3] > 0
}

pub(super) fn stable_shift(old: [i32; 4], first: [i32; 4], second: [i32; 4]) -> bool {
    first == second && right(old, first)
}

#[test]
fn proxy_51573829418_needs_same_line_exact_columns_and_stable_physical_movement() {
    assert_eq!(advance((1, 3), (1, 8), 5), Some(true));
    assert_eq!(advance((1, 3), (1, 3), 5), Some(false));
    for changed in [(1, 2), (1, 7), (1, 9), (2, 8)] {
        assert_eq!(advance((1, 3), changed, 5), None)
    }
    assert_eq!(advance((1, u32::MAX), (1, 4), 5), None);
    let old = [100, 12, 1, 16];
    let after = [138, 12, 1, 16];
    assert!(stable_shift(old, after, after));
    for bad in [
        old,
        [80, 12, 1, 16],
        [138, 13, 1, 16],
        [138, 12, 2, 16],
        [138, 12, 1, 17],
    ] {
        assert!(!stable_shift(old, bad, bad));
        assert!(!stable_shift(old, after, bad));
    }
}

// Status updates and the system caret can arrive in either order. Neither
// original position is a sample of the new position. Once one complete
// sample arrives, regressions or any conflicting coordinates are terminal.
pub(super) fn sample(
    old: [i32; 4],
    first: &mut Option<[i32; 4]>,
    point: [i32; 4],
    advanced: bool,
) -> Option<bool> {
    if let Some(prev) = *first {
        return (advanced && stable_shift(old, prev, point)).then_some(true);
    }
    if point != old {
        if !right(old, point) {
            return None;
        }
        if advanced {
            *first = Some(point);
        }
    }
    Some(false)
}

#[test]
fn reads_two_complete_positions_after_async_status_or_caret_change() {
    let old = [45, 9, 1, 20];
    let new = [85, 9, 1, 20];
    for (early, label) in [(old, true), (new, false), (old, false)] {
        let mut first = None;
        assert_eq!(sample(old, &mut first, early, label), Some(false));
        assert_eq!(first, None);
        assert_eq!(sample(old, &mut first, new, true), Some(false));
        assert_eq!(sample(old, &mut first, new, true), Some(true));
        for (bad, changed) in [(old, true), (new, false), ([86, 9, 1, 20], true)] {
            assert_eq!(sample(old, &mut first, bad, changed), None);
        }
    }
    assert_eq!(sample(old, &mut None, [85, 10, 1, 20], false), None);
}
