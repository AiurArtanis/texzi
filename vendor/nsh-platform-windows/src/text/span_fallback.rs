//! DirectWrite applies its fallback object to a whole layout. Resolve the explicit
//! stacks in a mixed-family paragraph on their own UTF-16 ranges, keeping one
//! layout for shaping, wrapping, hit testing and the shared line baseline.
use super::*;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_READING_DIRECTION, IDWriteNumberSubstitution, IDWriteTextAnalysisSource,
    IDWriteTextAnalysisSource_Impl,
};
use windows_core::OutRef;

static EMPTY_LOCALE: [u16; 1] = [0];

#[implement(IDWriteTextAnalysisSource)]
struct Analysis {
    text: Box<[u16]>,
    direction: DWRITE_READING_DIRECTION,
}

impl IDWriteTextAnalysisSource_Impl for Analysis_Impl {
    fn GetTextAtPosition(
        &self,
        position: u32,
        ptr: *mut *mut u16,
        len: *mut u32,
    ) -> windows::core::Result<()> {
        let rest = self.text.get(position as usize..).unwrap_or_default();
        // SAFETY: DirectWrite supplies both out pointers and reads our immutable
        // buffer only while it holds the analysis source.
        unsafe {
            *ptr = if rest.is_empty() {
                std::ptr::null_mut()
            } else {
                rest.as_ptr().cast_mut()
            };
            *len = rest.len() as u32;
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        ptr: *mut *mut u16,
        len: *mut u32,
    ) -> windows::core::Result<()> {
        let before = self.text.get(..position as usize).unwrap_or_default();
        // SAFETY: same out-parameter and buffer lifetime as GetTextAtPosition.
        unsafe {
            *ptr = if before.is_empty() {
                std::ptr::null_mut()
            } else {
                before.as_ptr().cast_mut()
            };
            *len = before.len() as u32;
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        self.direction
    }

    fn GetLocaleName(
        &self,
        position: u32,
        len: *mut u32,
        name: *mut *mut u16,
    ) -> windows::core::Result<()> {
        // SAFETY: the layout uses the empty locale; the terminator lives forever.
        unsafe {
            *len = (self.text.len() as u32).saturating_sub(position);
            *name = EMPTY_LOCALE.as_ptr().cast_mut();
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        len: *mut u32,
        substitution: OutRef<IDWriteNumberSubstitution>,
    ) -> windows::core::Result<()> {
        // SAFETY: a valid output supplied by the DirectWrite caller.
        unsafe { *len = (self.text.len() as u32).saturating_sub(position) };
        substitution.write(None)
    }
}

pub(super) fn source(text: &[u16], format: &IDWriteTextFormat) -> IDWriteTextAnalysisSource {
    Analysis {
        text: text.into(),
        // SAFETY: live paragraph format.
        direction: unsafe { format.GetReadingDirection() },
    }
    .into()
}

pub(super) fn apply(
    layout: &IDWriteTextLayout,
    source: &IDWriteTextAnalysisSource,
    fallback: &IDWriteFontFallback,
    collection: Option<&IDWriteFontCollection>,
    range: DWRITE_TEXT_RANGE,
    face: &Face,
    style: &ResolvedTextStyle,
) -> windows::core::Result<()> {
    let end = range.startPosition + range.length;
    let mut start = range.startPosition;
    // SAFETY: the mapped length is bounded by the remaining range; all objects
    // stay live through the calls and the returned font owns its family.
    unsafe {
        while start < end {
            let (mut length, mut mapped, mut scale) = (0, None, 1.0);
            fallback.MapCharacters(
                source,
                start,
                end - start,
                collection,
                &face.name,
                DWRITE_FONT_WEIGHT(i32::from(style.font_weight)),
                font_style(style.italic),
                DWRITE_FONT_STRETCH_NORMAL,
                &mut length,
                &mut mapped,
                &mut scale,
            )?;
            if length == 0 || length > end - start {
                break;
            }
            if let Some(font) = mapped {
                let family = font.GetFontFamily()?;
                let names = family.GetFamilyNames()?;
                let mut buf = vec![0; names.GetStringLength(0)? as usize + 1];
                names.GetString(0, &mut buf)?;
                let selected = super::range(start, start + length);
                layout.SetFontCollection(&family.GetFontCollection()?, selected)?;
                layout.SetFontFamilyName(PCWSTR(buf.as_ptr()), selected)?;
                if scale != 1.0 {
                    layout.SetFontSize((style.font_size.0 * scale).max(0.1), selected)?;
                }
            }
            start += length;
        }
    }
    Ok(())
}
