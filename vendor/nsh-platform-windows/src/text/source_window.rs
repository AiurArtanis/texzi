//! A paint-only window in a very long unbroken source row. A scalar boundary
//! alone says nothing about kerning, ligatures or contextual substitution.
//! Compare the actual native glyphs twice, first on the full row and then
//! on each requested slice. Never reuse the row text or a glyph layout.

use super::*;

struct Glyph {
    face: IDWriteFontFace,
    size: f32,
    index: u16,
    advance: f32,
    offset: DWRITE_GLYPH_OFFSET,
}

type Alphabet = FxHashMap<u16, Glyph>;

impl DWriteTextEngine {
    /// Only independent one-glyph clusters with one spelling per scalar can
    /// use the editor's per-scalar pen. Keep a bounded alphabet for this row.
    pub fn source_window(
        font: &nsh_core::canvas::CanvasFont,
        text: &str,
    ) -> Option<nsh_base::editor::EditorWindowCheck> {
        let engine = Self::default();
        let style = font.text_style();
        let mut alphabet = Alphabet::default();
        engine.check_glyphs(&style, text, |ch, run, i| {
            if let Some(glyph) = alphabet.get(&ch) {
                return matches_glyph(glyph, run, i).then_some(());
            }
            if alphabet.len() == 256 {
                return None;
            }
            alphabet.insert(
                ch,
                Glyph {
                    face: run.face.clone(),
                    size: run.size,
                    index: run.glyphs[i],
                    advance: run.advances[i],
                    offset: run.offsets[i],
                },
            );
            Some(())
        })?;
        Some(Rc::new(move |slice| {
            // The verification does not add any glyphs to the alphabet.
            engine
                .check_glyphs(&style, slice, |ch, run, i| {
                    let expected = alphabet.get(&ch)?;
                    matches_glyph(expected, run, i).then_some(())
                })
                .is_some()
        }))
    }

    fn check_glyphs(
        &self,
        style: &ResolvedTextStyle,
        text: &str,
        mut check: impl FnMut(u16, &RawRun, usize) -> Option<()>,
    ) -> Option<()> {
        let mut row = AttributedText::default();
        row.no_wrap = true;
        row.push(text, style.clone());
        let prepared = self.prepare(&row);
        if self.configure(&prepared, None) != 1 {
            return None;
        }
        let (recording, true) = Self::record_checked(prepared.layout.as_ref()?, &[]) else {
            return None;
        };
        let mut at = 0;
        for run in recording.runs {
            let n = run.glyphs.len();
            if run.bidi != 0
                || run.sign
                || run.advances.len() != n
                || run.offsets.len() != n
                || run.indices.len() != n
            {
                return None;
            }
            for i in 0..n {
                let ch = *prepared.text.get(at)?;
                if !matches!(ch, 0x20..=0x7e | 0x4e00..=0x9fff)
                    || run.indices[i] as usize != at
                    || !(run.advances[i] > 0.)
                    || run.glyphs[i] == 0
                {
                    return None;
                }
                check(ch, &run, i)?;
                at += 1;
            }
        }
        (at == prepared.text.len() && at != 0).then_some(())
    }
}

fn matches_glyph(glyph: &Glyph, run: &RawRun, i: usize) -> bool {
    glyph.face == run.face
        && glyph.size == run.size
        && glyph.index == run.glyphs[i]
        && glyph.advance == run.advances[i]
        && glyph.offset == run.offsets[i]
}
