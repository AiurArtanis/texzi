//! Keep a Latin base and its diacritics in one face when system fallback
//! would send a combining mark to a different font. Never rewrite text.
use super::*;

pub(super) fn apply(
    engine: &DWriteTextEngine,
    layout: &IDWriteTextLayout,
    format: &IDWriteTextFormat,
    text: &[u16],
    t: &AttributedText,
    pieces: &[Piece],
) {
    // U+0300..036F starts with CC/CD in UTF-8. Avoid segmenting other text.
    let bytes = t.text.as_bytes();
    if !bytes.contains(&0xcc) && !bytes.contains(&0xcd) {
        return;
    }
    // SAFETY: the layout owns a live DirectWrite format.
    if unsafe { format.GetReadingDirection() } != DWRITE_READING_DIRECTION_LEFT_TO_RIGHT {
        return;
    }
    let Some(collection) = engine.system.as_ref() else {
        return;
    };
    let mut source = None;
    let mut at = 0u32;
    for cluster in nsh_base::text_graphemes(&t.text) {
        let from = at;
        at += cluster.encode_utf16().count() as u32;
        let mut chars = cluster.chars();
        let Some(base) = chars.next() else { continue };
        if !base.is_ascii_alphabetic()
            || from + 1 == at
            || !chars.all(|c| matches!(c, '\u{0300}'..='\u{036f}'))
        {
            continue;
        }
        let Some(&(start, _, dest)) = pieces.iter().find(|&&(s, e, _)| s <= from && at <= e) else {
            continue;
        };
        let index = span_at(&t.spans, from);
        let Some(first) = t.spans.get(index) else {
            continue;
        };
        let style = &first.style;
        let last = span_at(&t.spans, at - 1);
        if first.start > from
            || t.spans[last].end < at
            || t.spans[index..=last].iter().any(|s| s.style != *style)
        {
            continue;
        }
        let face = engine.face(style);
        if face.custom
            || !face
                .name
                .to_string_lossy()
                .eq_ignore_ascii_case(&engine.ui_family)
        {
            continue;
        }
        let Some(primary) = find_matching_font(
            collection,
            &engine.ui_family,
            style.font_weight,
            style.italic,
        ) else {
            continue;
        };
        // SAFETY: all COM objects remain alive and the complete cluster is
        // inside one original piece. Do not alter font size or collection.
        unsafe {
            let covers =
                |f: &IDWriteFont, c: char| f.HasCharacter(c as u32).ok().map(|v| v.as_bool());
            if covers(&primary, base) != Some(true) {
                continue;
            }
            let Some(missing) = cluster
                .chars()
                .position(|c| covers(&primary, c) == Some(false))
            else {
                continue;
            };
            let Some(fallback) = face
                .fallback
                .clone()
                .or_else(|| engine.factory.GetSystemFontFallback().ok())
            else {
                continue;
            };
            let a = dest + (from - start);
            let analysis = source.get_or_insert_with(|| span_fallback::source(text, format));
            let (mut count, mut font, mut scale) = (0, None, 1.);
            if fallback
                .MapCharacters(
                    &*analysis,
                    a + missing as u32,
                    1,
                    Some(collection),
                    &face.name,
                    DWRITE_FONT_WEIGHT(i32::from(style.font_weight)),
                    font_style(style.italic),
                    DWRITE_FONT_STRETCH_NORMAL,
                    &mut count,
                    &mut font,
                    &mut scale,
                )
                .is_err()
                || count != 1
                || scale != 1.
            {
                continue;
            }
            let Some(name) = font.as_ref().and_then(win32_family_name) else {
                continue;
            };
            let Some(candidate) =
                find_matching_font(collection, &name, style.font_weight, style.italic)
            else {
                continue;
            };
            if cluster.chars().all(|c| covers(&candidate, c) == Some(true)) {
                let _ = layout
                    .SetFontFamilyName(&HSTRING::from(name.as_str()), range(a, a + (at - from)));
            }
        }
    }
}
