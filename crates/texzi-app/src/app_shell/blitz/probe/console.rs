//! Geometry only. Never fetch the prompt, its name, or the preceding character.
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    System::{Com::SAFEARRAY, Ole::*, Variant::VT_R8},
    UI::{
        Accessibility::*,
        WindowsAndMessaging::{GetClientRect, GetForegroundWindow},
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cell {
    bounds: [f64; 4],
    // A provider's NotSupported is distinct from both false and a failed call.
    pub unknown: [bool; 2],
}

pub(super) fn safety(mapped: bool, values: [Option<Option<bool>>; 2]) -> Option<[bool; 2]> {
    let mut unknown = [false; 2];
    for (slot, value) in unknown.iter_mut().zip(values) {
        match value? {
            Some(false) => {}
            None if mapped => *slot = true,
            _ => return None,
        }
    }
    Some(unknown)
}

pub(super) fn only_document(
    client: &IUIAutomation,
    root: &IUIAutomationElement,
    leaf: &IUIAutomationElement,
) -> Option<()> {
    // SAFETY: bounded to the already matched console root on this apartment.
    unsafe {
        let filter = client
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &UIA_DocumentControlTypeId.0.into(),
            )
            .ok()?;
        let docs = root.FindAll(TreeScope_Descendants, &filter).ok()?;
        (docs.Length().ok()? == 1
            && client
                .CompareElements(leaf, &docs.GetElement(0).ok()?)
                .ok()?
                .as_bool())
        .then_some(())
    }
}

struct Rectangles(*mut SAFEARRAY);
impl Drop for Rectangles {
    fn drop(&mut self) {
        // SAFETY: owns the non-null array returned by UIA.
        unsafe {
            let _ = SafeArrayDestroy(self.0);
        }
    }
}

fn inside([x, y, w, h]: [f64; 4], [left, top, right, bottom]: [f64; 4]) -> bool {
    [x, y, w, h].into_iter().all(f64::is_finite)
        && w > 0.
        && h > 0.
        && x >= left
        && y >= top
        && x + w < right
        && y + h <= bottom
}

pub(super) fn visible(
    hwnd: usize,
    caret: &IUIAutomationTextRange,
    unknown: [bool; 2],
) -> Option<Cell> {
    let hwnd = HWND(hwnd as _);
    let start = TextPatternRangeEndpoint_Start;
    let end = TextPatternRangeEndpoint_End;
    // SAFETY: use a private clone, never move the live selection. A collapsed
    // range can return no rectangles. Require exactly one adjacent cell
    // ending at the observed point, with room inside the same client on its right.
    unsafe {
        if GetForegroundWindow() != hwnd {
            return None;
        }
        let cell = caret.Clone().ok()?;
        if cell
            .MoveEndpointByUnit(start, TextUnit_Character, -1)
            .ok()?
            != -1
            || cell.CompareEndpoints(start, caret, start).ok()? >= 0
            || cell.CompareEndpoints(end, caret, start).ok()? != 0
        {
            return None;
        }
        let ptr = cell.GetBoundingRectangles().ok()?;
        if ptr.is_null() {
            return None;
        }
        let array = Rectangles(ptr);
        if SafeArrayGetDim(array.0) != 1
            || SafeArrayGetElemsize(array.0) != 8
            || SafeArrayGetVartype(array.0).ok()? != VT_R8
        {
            return None;
        }
        let first = SafeArrayGetLBound(array.0, 1).ok()?;
        if SafeArrayGetUBound(array.0, 1).ok()?.checked_sub(first) != Some(3) {
            return None;
        }
        let mut bounds = [0f64; 4];
        for (i, v) in bounds.iter_mut().enumerate() {
            SafeArrayGetElement(array.0, &(first + i as i32), (v as *mut f64).cast()).ok()?;
        }
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        let mut origin = POINT::default();
        if !ClientToScreen(hwnd, &mut origin).as_bool() || GetForegroundWindow() != hwnd {
            return None;
        }
        let (x, y) = (origin.x as f64, origin.y as f64);
        inside(
            bounds,
            [x, y, x + client.right as f64, y + client.bottom as f64],
        )
        .then_some(Cell { bounds, unknown })
    }
}

// A first sample may still show the original caret, but never another row.
pub(super) fn receipt_start(old: Option<Cell>, new: Option<Cell>) -> bool {
    old == new || same_line(old, new)
}

// Additional veto only. The caller still needs an exact text receipt.
pub(super) fn same_line(old: Option<Cell>, new: Option<Cell>) -> bool {
    match (old, new) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let [x, y, w, h] = a.bounds;
            let [nx, ny, nw, nh] = b.bounds;
            a.unknown == b.unknown && y == ny && h == nh && nx + nw > x + w
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn console_51534377908_unsupported_is_neither_false_nor_error() {
        let unsupported = Some(None);
        let clear = Some(Some(false));
        assert_eq!(safety(true, [unsupported; 2]), Some([true, true]));
        assert_eq!(safety(false, [unsupported; 2]), None);
        assert_eq!(safety(false, [clear; 2]), Some([false, false]));
        for i in 0..2 {
            for bad in [None, Some(Some(true))] {
                let mut values = [unsupported; 2];
                values[i] = bad;
                assert_eq!(safety(true, values), None);
            }
        }
    }
    #[test]
    fn console_adjacent_cell_must_fit_and_stay_on_the_same_line() {
        let viewport = [-100., 10., 100., 80.];
        let cell = |bounds| {
            Some(Cell {
                bounds,
                unknown: [true; 2],
            })
        };
        let a = [-20., 10., 8., 16.];
        assert!(inside(a, viewport));
        for b in [
            [-101., 10., 8., 16.],
            [92., 10., 8., 16.],
            [0., 9., 8., 16.],
            [0., 70., 8., 16.],
            [0., 10., 0., 16.],
            [0., 10., 8., f64::NAN],
        ] {
            assert!(!inside(b, viewport));
        }
        assert!(same_line(cell(a), cell([20., 10., 8., 16.])));
        assert!(receipt_start(cell(a), cell(a)));
        assert!(!receipt_start(cell(a), cell([20., 26., 8., 16.])));
        assert!(!same_line(cell(a), cell(a)));
        assert!(!same_line(cell(a), None));
        assert!(!same_line(cell(a), cell([20., 26., 8., 16.])));
    }
}
