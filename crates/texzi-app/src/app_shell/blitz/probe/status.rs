//! Additional evidence for a zero-area virtual Edit whose selection stays
//! pinned to the provider start. Never search the desktop or read a text
//! field. A status item can veto delivery, never issue a ticket by itself.
use super::*;

const SELECTION: &str = "status.editor.selection";
const OVERWRITE: &str = "status.editor.inputMode";

pub(super) struct Status {
    item: IUIAutomationElement,
    location: (u32, u32),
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

    fn read(
        client: &IUIAutomation,
        host: &IUIAutomationElement,
        leaf: &IUIAutomationElement,
        pid: i32,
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
            Some(Self { item, location })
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
    if unsafe { leaf.CurrentBoundingRectangle() }
        .is_ok_and(|rect| rect.right > rect.left && rect.bottom > rect.top)
    {
        return Some(None);
    }
    Status::read(client, host, leaf, pid).map(Some)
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
