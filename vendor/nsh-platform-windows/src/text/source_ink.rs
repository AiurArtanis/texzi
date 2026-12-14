//! Foreground rasterization for document rows that opted in. Microsoft YaHei
//! Regular's grid fitting at 16 device pixels can fold the top strokes of Han
//! characters onto their first horizontal stroke. Keep DirectWrite's shaping
//! and the monitor's smoothing, and draw those clusters from the outline.

use std::{cell::RefCell, ops::Range};
use unicode_script::{Script, UnicodeScript};
use windows::Win32::Graphics::Direct2D::D2D1_UNIT_MODE_DIPS;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_SIMULATIONS_NONE, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GRID_FIT_MODE_DISABLED,
    DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME, IDWriteFontFace3,
};

use super::*;

pub(super) fn document_row(id: Option<&str>) -> bool {
    #[cfg(feature = "editor")]
    if let Some(number) =
        id.and_then(|id| id.strip_prefix(nsh_base::editor::DOCUMENT_ROW_NATIVE_PREFIX))
    {
        return !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    }
    let _ = id;
    false
}

fn device_scale(dpi_x: f32, dpi_y: f32, t: &Matrix3x2) -> Option<f32> {
    (dpi_y > 0.0 && dpi_x == dpi_y && t.M11 == t.M22 && t.M22 > 0.0 && t.M12 == 0.0 && t.M21 == 0.0)
        .then_some(dpi_y / 96.0 * t.M22)
}

fn affected_size(em: f32, device_scale: f32) -> bool {
    (em * device_scale).round() == 16.0
}

fn yahei_regular(face: &IDWriteFontFace) -> bool {
    let Ok(face) = face.cast::<IDWriteFontFace3>() else {
        return false;
    };
    // PostScript names identify the actual face, including when the requested
    // family was localized or missing. Do not change bold, simulated or UI faces.
    // SAFETY: live COM interfaces and sized local output buffers.
    unsafe {
        if face.GetSimulations() != DWRITE_FONT_SIMULATIONS_NONE
            || face.GetWeight() != DWRITE_FONT_WEIGHT_NORMAL
            || face.GetStyle() != DWRITE_FONT_STYLE_NORMAL
            || face.GetStretch() != DWRITE_FONT_STRETCH_NORMAL
        {
            return false;
        }
        let (mut strings, mut exists) = (None, BOOL(0));
        if face
            .GetInformationalStrings(
                DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME,
                &mut strings,
                &mut exists,
            )
            .is_err()
            || !exists.as_bool()
        {
            return false;
        }
        let Some(strings) = strings else { return false };
        let expected = "MicrosoftYaHei";
        let mut buf = [0u16; 15];
        strings.GetStringLength(0).ok() == Some(expected.len() as u32)
            && strings.GetString(0, &mut buf).is_ok()
            && buf[..expected.len()]
                .iter()
                .copied()
                .eq(expected.encode_utf16())
    }
}

fn eligible(run: &Run, scale: f32) -> bool {
    !run.sign
        && !run.font.color
        && run.layers.is_none()
        && affected_size(run.font.size, scale)
        && *run
            .font
            .yahei_regular
            .get_or_init(|| yahei_regular(&run.font.face.0))
}

/// Sorted ranges in the same original UTF-16 coordinates as the recorded
/// glyph-cluster starts (including a layout that DirectWrite trimmed).
fn han_ranges(text: &str) -> Vec<Range<u32>> {
    let mut ranges: Vec<Range<u32>> = Vec::new();
    let mut offset = 0;
    for ch in text.chars() {
        let end = offset + ch.len_utf16() as u32;
        if ch.script() == Script::Han {
            if let Some(last) = ranges.last_mut()
                && last.end == offset
            {
                last.end = end;
            } else {
                ranges.push(offset..end);
            }
        }
        offset = end;
    }
    ranges
}

fn contains(ranges: &[Range<u32>], offset: u32) -> bool {
    ranges
        .get(ranges.partition_point(|r| r.end <= offset))
        .is_some_and(|r| r.start <= offset)
}

/// The last monitor/target's settings, per device. A failed or unnecessary
/// clone is cached too. A different original COM object replaces the entry.
#[derive(Default)]
pub(super) struct ParamsCache(
    RefCell<Option<(IDWriteRenderingParams, Option<IDWriteRenderingParams>)>>,
);

impl ParamsCache {
    fn unfitted(&self, original: &IDWriteRenderingParams) -> Option<IDWriteRenderingParams> {
        let mut slot = self.0.borrow_mut();
        if let Some((key, value)) = &*slot
            && key == original
        {
            return value.clone();
        }
        let value = Self::with_grid_disabled(original);
        *slot = Some((original.clone(), value.clone()));
        value
    }

    fn with_grid_disabled(original: &IDWriteRenderingParams) -> Option<IDWriteRenderingParams> {
        let params = original.cast::<IDWriteRenderingParams2>().ok()?;
        // SAFETY: getters read the current target's immutable parameters.
        unsafe {
            if params.GetRenderingMode() != DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC
                || params.GetGridFitMode() != DWRITE_GRID_FIT_MODE_DEFAULT
            {
                return None;
            }
            crate::gfx::dwrite()
                .CreateCustomRenderingParams(
                    params.GetGamma(),
                    params.GetEnhancedContrast(),
                    params.GetGrayscaleEnhancedContrast(),
                    params.GetClearTypeLevel(),
                    params.GetPixelGeometry(),
                    params.GetRenderingMode(),
                    DWRITE_GRID_FIT_MODE_DISABLED,
                )
                .ok()
                .map(Into::into)
        }
    }
}

pub(super) struct Foreground<'a> {
    original: IDWriteRenderingParams,
    unfitted: IDWriteRenderingParams,
    scale: f32,
    ranges: &'a [Range<u32>],
}

impl<'a> Foreground<'a> {
    pub(super) fn for_row(
        painter: &Painter<'_>,
        state: &ViewState,
        drawn: &'a DrawnText,
        layout: &WinLayout,
    ) -> Option<Self> {
        if !document_row(state.props.native_id.as_deref()) {
            return None;
        }
        // Read the actual drawing context. Cached layers or a transformed view
        // need not have the same pixel grid as the surrounding window.
        let mut transform = Matrix3x2::default();
        let (mut dpi_x, mut dpi_y) = (0.0, 0.0);
        // SAFETY: the context is live for the pass; all out parameters are local.
        unsafe {
            if painter.dc.GetUnitMode() != D2D1_UNIT_MODE_DIPS {
                return None;
            }
            painter.dc.GetTransform(&mut transform);
            painter.dc.GetDpi(&mut dpi_x, &mut dpi_y);
        }
        let scale = device_scale(dpi_x, dpi_y, &transform)?;
        if !layout.runs.iter().any(|run| eligible(run, scale)) {
            return None;
        }
        let ranges = drawn
            .han_ranges
            .get_or_init(|| han_ranges(drawn.text.text.as_str()));
        if ranges.is_empty() {
            return None;
        }
        let original = unsafe { painter.dc.GetTextRenderingParams() }.ok()?;
        let unfitted = painter.res.source_params.unfitted(&original)?;
        Some(Self {
            original,
            unfitted,
            scale,
            ranges,
        })
    }

    pub(super) fn for_run(&self, run: &Run) -> Option<&Self> {
        eligible(run, self.scale).then_some(self)
    }

    pub(super) fn draw_span(
        &self,
        dc: &ID2D1DeviceContext,
        run: &Run,
        span: Range<usize>,
        draw: impl Fn(Range<usize>, f32),
    ) {
        let mut first = span.start;
        let mut displacement = 0.0;
        while first < span.end {
            let unfitted = contains(self.ranges, run.indices[first]);
            let mut end = first + 1;
            while end < span.end && contains(self.ranges, run.indices[end]) == unfitted {
                end += 1;
            }
            if unfitted {
                self.draw(dc, || draw(first..end, displacement));
            } else {
                draw(first..end, displacement);
            }
            displacement += run.advances[first..end].iter().sum::<f32>();
            first = end;
        }
    }

    pub(super) fn draw(&self, dc: &ID2D1DeviceContext, draw: impl FnOnce()) {
        struct Restore<'a>(&'a ID2D1DeviceContext, &'a IDWriteRenderingParams);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                // SAFETY: the original parameters and the target outlive this guard.
                unsafe {
                    self.0.SetTextRenderingParams(self.1);
                }
            }
        }
        let _restore = Restore(dc, &self.original);
        // SAFETY: the target retains the new parameters for the glyph draw.
        unsafe {
            dc.SetTextRenderingParams(&self.unfitted);
        }
        draw();
    }
}

#[cfg(test)]
mod tests;
