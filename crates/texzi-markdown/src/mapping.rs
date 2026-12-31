//! Coordinates within a parser-identified block. Source ranges are logical
//! UTF-8 bytes; rendered ranges are UTF-16 offsets from the view adapter.
//! These coordinates belong to the snapshot used to construct the leaves.
use std::{borrow::Cow, ops::Range};

mod line;
mod shared;
pub use shared::SharedUnits;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub rich: Range<usize>,
    pub source: Range<usize>,
}

/// Translate absolute logical source bytes by the distance between anchors.
/// A span can precede either anchor; only arithmetic outside usize is invalid.
pub fn shifted_range(source: &Range<usize>, old: usize, new: usize) -> Option<Range<usize>> {
    if new >= old {
        let delta = new - old;
        Some(source.start.checked_add(delta)?..source.end.checked_add(delta)?)
    } else {
        let delta = old - new;
        Some(source.start.checked_sub(delta)?..source.end.checked_sub(delta)?)
    }
}

/// Parser-decoded text and the original bytes of each indivisible token.
pub struct DecodedLeaf {
    text: String,
    units: Vec<(Range<usize>, Range<usize>)>,
}

fn entity(raw: &str) -> Option<String> {
    // "&x&amp;" begins with two literal characters and ends with one entity.
    let body = raw.strip_prefix('&')?.strip_suffix(';')?;
    if let Some(number) = body.strip_prefix('#') {
        let (digits, radix, max) = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            (hex, 16, 6)
        } else {
            (number, 10, 7)
        };
        let valid = !digits.is_empty()
            && digits.len() <= max
            && digits.bytes().all(|b| {
                if radix == 16 {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                }
            });
        return valid.then(|| markdown::decode_numeric(digits, radix));
    }
    markdown::decode_named(body, true)
}

// A token owns all of its original bytes. An entity that expands to several
// scalars has only two exact source boundaries, not invented interior offsets.
fn decoded_atom(
    raw: &str,
    expected: &str,
    start: usize,
    code: bool,
    table_code_pipe: bool,
) -> Option<DecodedLeaf> {
    start.checked_add(raw.len())?;
    let mut units = Vec::new();
    let (mut a, mut b) = (0, 0);
    while a < raw.len() && b < expected.len() {
        let tail = &raw[a..];
        let (length, value): (usize, Cow<'_, str>) = if table_code_pipe && tail.starts_with("\\|") {
            // GFM removes a pipe's escape before interpreting a code span in
            // a table cell. This exception does not apply to ordinary code.
            (2, "|".into())
        } else if !code
            && tail.starts_with('\\')
            && tail.as_bytes().get(1).is_some_and(u8::is_ascii_punctuation)
        {
            (2, Cow::Borrowed(&tail[1..2]))
        } else if !code && tail.starts_with('&') {
            tail.as_bytes()
                .iter()
                .take(33)
                .position(|&b| b == b';')
                .and_then(|at| entity(&tail[..=at]).map(|v| (at + 1, Cow::Owned(v))))
                .unwrap_or_else(|| (1, "&".into()))
        } else if tail.starts_with("\r\n") && !expected[b..].starts_with("\r\n") {
            (2, "\n".into())
        } else {
            let len = tail.chars().next()?.len_utf8();
            (len, Cow::Borrowed(&tail[..len]))
        };
        if expected[b..].starts_with(value.as_ref()) {
            units.push((b..b + value.len(), start + a..start + a + length));
            b += value.len();
            a += length;
            continue;
        }
        // A single trailing space is discarded by mdast before a soft
        // line ending. The next LF still owns only its original byte.
        if !code && tail.starts_with(" \n") && expected[b..].starts_with('\n') {
            a += 1;
            continue;
        }
        // mdast removes quote/list continuation prefixes. Map each remaining
        // line independently; never attach those structural bytes to text.
        if a == 0 || raw[..a].ends_with('\n') {
            let line_end = tail.find('\n').unwrap_or(tail.len());
            let mut found = None;
            for (skip, _) in tail[..line_end].char_indices() {
                if !tail[..skip]
                    .bytes()
                    .all(|b| matches!(b, b' ' | b'\t' | b'>'))
                {
                    break;
                }
                let first = tail[skip..].chars().next()?;
                // An escape and an entity begin with a character of their own.
                let spelled = !code && matches!(first, '\\' | '&');
                if skip > 0 && (spelled || expected[b..].starts_with(first)) {
                    if let Some(rest) = decoded_atom(
                        &tail[skip..],
                        &expected[b..],
                        start + a + skip,
                        code,
                        table_code_pipe,
                    ) {
                        found = Some((skip, rest));
                        break;
                    }
                }
            }
            if let Some((_, rest)) = found {
                units.extend(
                    rest.units
                        .into_iter()
                        .map(|(r, s)| (b + r.start..b + r.end, s)),
                );
                return Some(DecodedLeaf {
                    text: expected.into(),
                    units,
                });
            }
        }
        return None;
    }
    // Behind the last line break there can be the prefix alone, if the next leaf
    // begins the line. A backtick that closes code is such a place as well.
    let prefix =
        raw[..a].ends_with('\n') && raw[a..].bytes().all(|b| matches!(b, b' ' | b'\t' | b'>'));
    (b == expected.len() && (a == raw.len() || prefix)).then(|| DecodedLeaf {
        text: expected.into(),
        units,
    })
}

/// Remove only the indentation owned by the opening fence. Spaces beyond
/// that indentation are real code, even on lines with identical text.
fn indented_fence_atom(
    body: &str,
    value: &str,
    start: usize,
    indent: usize,
) -> Option<DecodedLeaf> {
    let mut lines = value.split_inclusive('\n');
    let mut units = Vec::new();
    let (mut source_at, mut visible_at) = (start, 0);
    for line in body.split_inclusive('\n') {
        // mdast's terminal LF can be followed by a physical line that contains
        // only the opening fence's indentation. That line owns no glyph.
        let expected = lines.next().unwrap_or_default();
        let skip = line.bytes().take(indent).take_while(|b| *b == b' ').count();
        let content = &line[skip..];
        if content != expected
            && content
                .strip_suffix("\r\n")
                .zip(expected.strip_suffix('\n'))
                .is_none_or(|(a, b)| a != b)
        {
            return None;
        }
        let atom = decoded_atom(content, expected, source_at + skip, true, false)?;
        units.extend(
            atom.units
                .into_iter()
                .map(|(range, source)| (visible_at + range.start..visible_at + range.end, source)),
        );
        visible_at += expected.len();
        source_at += line.len();
    }
    lines.next().is_none().then(|| DecodedLeaf {
        text: value.to_owned(),
        units,
    })
}

/// Exact source spelling of the first four Markdown columns of an
/// indented code line. A tab at column 0..=3 reaches the same stop.
/// Any further whitespace belongs to the literal code.
pub fn indented_code_prefix(line: &str) -> Option<&str> {
    let spaces = line.bytes().take(4).take_while(|b| *b == b' ').count();
    if spaces == 4 {
        Some(&line[..4])
    } else if line.as_bytes().get(spaces) == Some(&b'\t') {
        Some(&line[..spaces + 1])
    } else {
        None
    }
}

impl DecodedLeaf {
    pub fn prose(raw: &str, rendered: &str, source_start: usize) -> Option<Self> {
        decoded_atom(raw, rendered, source_start, false, false)
    }

    pub fn literal(raw: &str, source_start: usize) -> Option<Self> {
        decoded_atom(raw, raw, source_start, true, false)
    }

    /// Ranges in the rendered leaf (UTF-8), paired with absolute source bytes.
    pub fn into_byte_units(self) -> Vec<(Range<usize>, Range<usize>)> {
        self.units
    }

    pub fn inline_code(
        raw: &str,
        rendered: &str,
        source_start: usize,
        table_cell: bool,
    ) -> Option<Self> {
        source_start.checked_add(raw.len())?;
        let run = raw.bytes().take_while(|b| *b == b'`').count();
        let body = raw.get(run..raw.len().checked_sub(run)?)?;
        // CommonMark strips one surrounding space if the code is not all
        // spaces. Its line endings become spaces inside an inline span.
        let normalized = body.replace("\r\n", " ").replace(['\n', '\r'], " ");
        let trim = normalized.starts_with(' ')
            && normalized.ends_with(' ')
            && normalized.trim_matches(' ').len() > 0;
        let decode = |body: &str, at: usize| {
            decoded_atom(body, rendered, at, true, table_cell).or_else(|| {
                let flattened = (!body.contains('\r')).then(|| body.replace('\n', " "))?;
                decoded_atom(&flattened, rendered, at, true, table_cell)
            })
        };
        // The parser keeps both ends if one of them is a line ending.
        trim.then(|| decode(body.get(1..body.len() - 1)?, source_start + run + 1))
            .flatten()
            .or_else(|| decode(body, source_start + run))
    }

    pub fn block_code(
        raw: &str,
        rendered: &str,
        source_start: usize,
        indent: usize,
    ) -> Option<Self> {
        source_start.checked_add(raw.len())?;
        let first = raw.split('\n').next()?;
        let trimmed = first.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let body_start = raw.find('\n')? + 1;
            let last_line = raw.rfind('\n').map_or(body_start, |at| at + 1);
            let closing = raw[last_line..].trim_start_matches([' ', '\t', '>']);
            let marker = trimmed.as_bytes()[0];
            let run = trimmed.bytes().take_while(|b| *b == marker).count();
            let closing_run = closing.bytes().take_while(|b| *b == marker).count();
            let closed = closing_run >= run && closing[closing_run..].trim().is_empty();
            let body_end = if closed {
                last_line.saturating_sub(1)
            } else {
                raw.len()
            };
            let body = raw.get(body_start..body_end.max(body_start))?;
            let at = source_start + body_start;
            let decode = |body: &str| {
                if indent != 0
                    && let Some(leaf) = indented_fence_atom(body, rendered, at, indent)
                {
                    return Some(leaf);
                }
                decoded_atom(body, rendered, at, true, false)
            };
            // An unterminated fence can own the final physical EOL in its
            // source span although mdast excludes it from the code value.
            // Keep earlier blank lines and trailing spaces as literal code.
            if !closed && let Some(line) = body.strip_suffix('\n') {
                let content = line.strip_suffix('\r').unwrap_or(line);
                return decode(content).or_else(|| decode(body));
            }
            decode(body.strip_suffix('\r').unwrap_or(body))
        } else {
            // Indented code owns only the content after each line's
            // indentation. Bind lines independently to retain indentation.
            let mut units = Vec::new();
            let (mut offset, mut visible) = (source_start, 0);
            for line in raw.split_inclusive('\n') {
                let body = match indented_code_prefix(line) {
                    Some(prefix) => &line[prefix.len()..],
                    // Short blank lines may not have all four columns.
                    None => line.trim_start_matches(' '),
                };
                let indent = line.len() - body.len();
                let remaining = rendered.get(visible..)?;
                let length = body.len().min(remaining.len());
                let atom = decoded_atom(
                    body.get(..length)?,
                    remaining.get(..length)?,
                    offset + indent,
                    true,
                    false,
                )?;
                units.extend(
                    atom.units
                        .into_iter()
                        .map(|(r, s)| (visible + r.start..visible + r.end, s)),
                );
                visible += length;
                offset += line.len();
                if visible == rendered.len() {
                    break;
                }
            }
            (visible == rendered.len()).then(|| Self {
                text: rendered.to_owned(),
                units,
            })
        }
    }
}

/// Bind a single parser text span to one verbatim prose run. The caller
/// supplies its view start, including the opening node. No source bytes
/// outside the parser's span (e.g. trailing spaces) acquire a text position.
/// Any possible decoding or split needs the general decoder and `bind_text`.
pub fn bind_verbatim_prose(
    source: &str,
    span: Range<usize>,
    parsed: &str,
    (rich, visible): (usize, &str),
) -> Option<Vec<Unit>> {
    let raw = source.get(span.clone())?;
    if raw.is_empty()
        || raw != parsed
        || parsed != visible
        // A parser span can start immediately after an escape marker.
        || source[..span.start].ends_with('\\')
        || raw.bytes().any(|b| matches!(b, b'\\' | b'&' | b'\r' | b'\n'))
    {
        return None;
    }
    // UTF-8 byte length bounds the number of UTF-16 code units. Build only
    // the final units, without an intermediate pair of ranges per scalar.
    rich.checked_add(raw.len())?;
    let mut units = Vec::with_capacity(raw.chars().count());
    units.extend(verbatim_units(raw, span.start, rich));
    Some(units)
}

fn verbatim_units(text: &str, byte: usize, mut rich: usize) -> impl Iterator<Item = Unit> + '_ {
    text.char_indices().map(move |(offset, ch)| {
        let start = byte + offset;
        let end = rich + ch.len_utf16();
        let unit = Unit {
            rich: rich..end,
            source: start..start + ch.len_utf8(),
        };
        rich = end;
        unit
    })
}

/// Bind parser-owned leaves to view leaves in document order. Each view
/// leaf supplies its starting UTF-16 position, including gaps for nodes.
/// An entity split across view leaves grants no interior offset.
pub fn bind_text(
    leaves: &[(usize, impl AsRef<str>)],
    decoded: Vec<DecodedLeaf>,
) -> Option<Vec<Unit>> {
    if !leaves
        .iter()
        .flat_map(|(_, t)| t.as_ref().bytes())
        .eq(decoded.iter().flat_map(|a| a.text.bytes()))
    {
        return None;
    }
    // Bind in order rather than allocating another document-sized list of
    // byte ranges. A parser leaf can span several independently styled runs.
    let mut units = Vec::with_capacity(decoded.iter().map(|atom| atom.units.len()).sum());
    let mut decoded_byte = 0;
    let mut source_units = decoded
        .into_iter()
        .flat_map(|atom| {
            let base = decoded_byte;
            decoded_byte += atom.text.len();
            atom.units
                .into_iter()
                .map(move |(r, source)| (base + r.start..base + r.end, source))
        })
        .peekable();
    let mut before = 0;
    for (at, text) in leaves {
        let text = text.as_ref();
        let end = before + text.len();
        let mut byte = 0;
        let mut rich = *at;
        // Text leaves and decoded units both follow visible byte order.
        // Visit each unit once and count UTF-16 only over new bytes.
        while source_units.peek().is_some_and(|(r, _)| r.start < end) {
            let (r, source) = source_units.next().unwrap();
            if r.end > end {
                // An entity spanning leaves has no exact per-leaf mapping.
                continue;
            }
            let start = r.start - before;
            let stop = r.end - before;
            if start != byte {
                rich += text[byte..start].encode_utf16().count();
            }
            let rich_start = rich;
            rich += if stop == start + 1 {
                1 // One complete UTF-8 byte is an ASCII scalar.
            } else {
                text[start..stop].encode_utf16().count()
            };
            units.push(Unit {
                rich: rich_start..rich,
                source,
            });
            byte = stop;
        }
        before = end;
    }
    Some(units)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmapped {
    /// Source markup, a view gap, or a coordinate outside this block.
    NoOwnedBoundary,
    /// Inside one scalar, source spelling, or inline object.
    InsideUnit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Position {
    /// A text edge with exactly one matching offset in the other domain.
    Exact(usize),
    /// Object-only edge, synthetic caret, or distinct spellings at one view
    /// boundary. Editing requires the owning object or verified source intent.
    BoundaryOnly(Vec<usize>),
    Unmappable(Unmapped),
}

impl Position {
    /// Actual edges for the caller's source witnesses. These are candidates,
    /// never nearest positions or permission to edit by choosing the first.
    pub fn into_candidates(self) -> Vec<usize> {
        match self {
            Self::Exact(value) => vec![value],
            Self::BoundaryOnly(values) => values,
            Self::Unmappable(_) => Vec::new(),
        }
    }

    /// A unique destination for a caret, including an object's outer edge.
    /// Equal-looking text and distinct destinations are never tie breakers.
    pub fn sole_boundary(&self) -> Option<usize> {
        match self {
            Self::Exact(value) => Some(*value),
            Self::BoundaryOnly(values) if values.len() == 1 => Some(values[0]),
            _ => None,
        }
    }
}

/// Both runs are in document order in each coordinate space. Objects are
/// separate so text and adjacent objects can supply distinct boundary
/// witnesses without sorting, coalescing, or changing their provenance.
pub struct UnitEdges<'a> {
    text: &'a [Unit],
    objects: &'a [Unit],
}

impl<'a> UnitEdges<'a> {
    pub fn new(text: &'a [Unit], objects: &'a [Unit]) -> Self {
        Self { text, objects }
    }

    /// Rendered UTF-16 offset to logical source byte(s).
    pub fn to_source(&self, rich: usize) -> Position {
        self.resolve(rich, |unit| (&unit.rich, &unit.source))
    }

    /// Logical source byte to rendered UTF-16 offset(s).
    pub fn to_rich(&self, source: usize) -> Position {
        self.resolve(source, |unit| (&unit.source, &unit.rich))
    }

    fn resolve(&self, at: usize, axes: fn(&Unit) -> (&Range<usize>, &Range<usize>)) -> Position {
        let mut first = None;
        let mut additional = Vec::new();
        let mut text_edge = false;
        let mut reason = Unmapped::NoOwnedBoundary;
        for (run, is_text) in [(self.text, true), (self.objects, false)] {
            let i = run.partition_point(|unit| axes(unit).0.end < at);
            for unit in &run[i..] {
                let (from, to) = axes(unit);
                if from.start > at {
                    break;
                }
                if from.start < at && at < from.end {
                    reason = Unmapped::InsideUnit;
                }
                for (edge, destination) in [(from.start, to.start), (from.end, to.end)] {
                    if edge != at {
                        continue;
                    }
                    text_edge |= is_text && !from.is_empty() && !to.is_empty();
                    if let Some(value) = first {
                        if value != destination && !additional.contains(&destination) {
                            additional.push(destination);
                        }
                    } else {
                        first = Some(destination);
                    }
                }
            }
        }
        match first {
            None => Position::Unmappable(reason),
            Some(value) if text_edge && additional.is_empty() => Position::Exact(value),
            Some(value) => {
                additional.insert(0, value);
                Position::BoundaryOnly(additional)
            }
        }
    }

    /// Rendered unit under the offset. Used with both edges for whole-object
    /// operations, and never to invent an offset inside its source spelling.
    pub fn unit_at(&self, rich: usize) -> Option<&'a Unit> {
        [self.text, self.objects].into_iter().find_map(|run| {
            let i = run.partition_point(|unit| unit.rich.end <= rich);
            run.get(i).filter(|unit| unit.rich.contains(&rich))
        })
    }

    /// Rendered envelope of complete units contained in a source span.
    /// This query does not claim structural bytes between the units.
    pub fn covered_rich_span(&self, source: &Range<usize>) -> Option<Range<usize>> {
        let mut first = usize::MAX;
        let mut end = 0;
        for run in [self.text, self.objects] {
            let i = run.partition_point(|unit| unit.source.end <= source.start);
            for unit in run[i..]
                .iter()
                .take_while(|unit| unit.source.start < source.end)
            {
                if unit.source.start >= source.start && unit.source.end <= source.end {
                    first = first.min(unit.rich.start);
                    end = end.max(unit.rich.end);
                }
            }
        }
        (first < end).then_some(first..end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prose_matches_decoded_units_at_every_scalar() {
        for text in ["été 中𠀀 e\u{301} 👩‍💻", "same | same", "a\tb", "字。"] {
            let prefix = "甲\n\n";
            let source = format!("{prefix}{text}  \r\n");
            let span = prefix.len()..prefix.len() + text.len();
            let decoded = DecodedLeaf::prose(text, text, span.start).unwrap();
            let reference = bind_text(&[(7, text)], vec![decoded]).unwrap();
            let units = bind_verbatim_prose(&source, span, text, (7, text)).unwrap();
            assert_eq!(units, reference);
        }
    }

    #[test]
    fn a_wrapped_line_can_begin_with_an_escape_or_an_entity() {
        for (raw, rendered, second) in [
            ("A\n> \\-B", "A\n-B", 4..6),
            ("甲\n  \\#乙", "甲\n#乙", 6..8),
            ("A\n> > &lt;B", "A\n<B", 6..10),
            ("A\n \t\\\\B", "A\n\\B", 4..6),
        ] {
            let leaf = DecodedLeaf::prose(raw, rendered, 0);
            let units = leaf.unwrap_or_else(|| panic!("{raw:?}")).into_byte_units();
            assert_eq!(units.len(), rendered.chars().count(), "{raw:?}");
            // What is in front of the line belongs to no character.
            assert!(units[1].1.end < units[2].1.start, "{raw:?}");
            assert_eq!(units[2].1, second, "{raw:?}");
        }
        // The line belongs to the next leaf, or to the end of the code.
        for leaf in [
            DecodedLeaf::prose("A\n> ", "A\n", 0),
            DecodedLeaf::inline_code("`A\n  `", "A\n", 0, false),
            DecodedLeaf::inline_code("` \n`", " \n", 0, false),
        ] {
            assert_eq!(leaf.unwrap().into_byte_units().len(), 2);
        }
        assert!(DecodedLeaf::prose("A\nB", "A\n", 0).is_none());
        assert!(DecodedLeaf::prose("A  ", "A", 0).is_none());
        // Code has neither, and a character that is not there has no place.
        assert!(DecodedLeaf::prose("A\n> \\-B", "A\n+B", 0).is_none());
        assert!(decoded_atom("A\n> \\-B", "A\n-B", 0, true, false).is_none());
    }

    #[test]
    fn verbatim_prose_never_guesses_at_decoding_or_view_identity() {
        for raw in ["", "\\*", "&amp;", "raw &", "a\r\nb", "a\nb"] {
            assert!(bind_verbatim_prose(raw, 0..raw.len(), raw, (1, raw)).is_none());
        }
        assert!(bind_verbatim_prose("\\*", 1..2, "*", (1, "*")).is_none());
        assert!(bind_verbatim_prose("A", 0..1, "B", (1, "B")).is_none());
        assert!(bind_verbatim_prose("A", 0..1, "A", (1, "B")).is_none());
        assert!(bind_verbatim_prose("字", 1..3, "字", (1, "字")).is_none());
        assert!(bind_verbatim_prose("A", 0..1, "A", (usize::MAX, "A")).is_none());
    }

    #[test]
    fn indented_code_maps_literal_whitespace_after_the_fourth_column() {
        for prefix in ["\t", " \t", "  \t", "   \t", "    "] {
            let raw = format!("{prefix}\t字\n    x");
            assert_eq!(indented_code_prefix(&raw), Some(prefix));
            let leaf = DecodedLeaf::block_code(&raw, "\t字\nx", 10, 0).unwrap();
            let at = 10 + prefix.len();
            assert_eq!(
                leaf.into_byte_units(),
                [
                    (0..1, at..at + 1),
                    (1..4, at + 1..at + 4),
                    (4..5, at + 4..at + 5),
                    (5..6, at + 9..at + 10),
                ]
            );
        }
        assert_eq!(indented_code_prefix("   x\t"), None);
        assert_eq!(indented_code_prefix("   "), None);
    }

    #[test]
    fn entity_spelling_scalar_and_surrogate_interiors_do_not_map() {
        let raw = "A&x&amp;&#x1F600;&NotEqualTilde;Z";
        let visible = "A&x&😀≂\u{338}Z";
        let leaf = DecodedLeaf::prose(raw, visible, 10).unwrap();
        let units = bind_text(&[(1, visible)], vec![leaf]).unwrap();
        let edges = UnitEdges::new(&units, &[]);
        // &x is literal; the following &amp; occupies source 13..18.
        assert_eq!(edges.to_source(3), Position::Exact(12));
        assert_eq!(edges.to_source(4), Position::Exact(13));
        assert_eq!(edges.to_source(5), Position::Exact(18));
        assert_eq!(
            edges.to_rich(14),
            Position::Unmappable(Unmapped::InsideUnit)
        );
        // The surrogate pair and the two scalar HTML entity each own one spelling.
        assert_eq!(
            edges.to_source(6),
            Position::Unmappable(Unmapped::InsideUnit)
        );
        assert_eq!(edges.to_source(7), Position::Exact(27));
        assert_eq!(
            edges.to_source(8),
            Position::Unmappable(Unmapped::InsideUnit)
        );
        assert_eq!(edges.to_source(9), Position::Exact(42));
        assert_eq!(edges.to_rich(42), Position::Exact(9));
        assert_eq!(
            edges.to_rich(9),
            Position::Unmappable(Unmapped::NoOwnedBoundary)
        );
    }

    #[test]
    fn streaming_binding_keeps_leaf_gaps_and_skips_a_split_multi_scalar_entity() {
        let first = DecodedLeaf::prose("a\\*中😀&NotEqualTilde;", "a*中😀≂\u{338}", 10).unwrap();
        let second = DecodedLeaf::prose("e\u{301}\r\nZ", "e\u{301}\nZ", 50).unwrap();
        // The entity straddles two view leaves. Neither half owns a source
        // edge. The second leaf still counts the unbound combining scalar.
        let runs = [(1, "a*"), (8, "中😀≂"), (14, "\u{338}e\u{301}\nZ")];
        let units = bind_text(&runs, vec![first, second]).unwrap();
        let pairs: Vec<_> = units.into_iter().map(|u| (u.rich, u.source)).collect();
        assert_eq!(
            pairs,
            [
                (1..2, 10..11),
                (2..3, 11..13),
                (8..9, 13..16),
                (9..11, 16..20),
                (15..16, 50..51),
                (16..17, 51..53),
                (17..18, 53..55),
                (18..19, 55..56),
            ]
        );
        assert!(
            bind_text(
                &[(1, "wrong")],
                vec![DecodedLeaf::literal("other", 0).unwrap()]
            )
            .is_none()
        );
    }

    #[test]
    fn repeated_marked_text_uses_its_own_span_and_preserves_selection_direction() {
        // aa**aa**aa: the same visible pair belongs to three distinct spans.
        let decoded = [0, 4, 8].map(|pos| DecodedLeaf::prose("aa", "aa", pos).unwrap());
        let units = bind_text(&[(1, "aa"), (3, "aa"), (5, "aa")], decoded.into()).unwrap();
        let edges = UnitEdges::new(&units, &[]);
        assert_eq!(edges.to_source(3), Position::BoundaryOnly(vec![2, 4]));
        assert_eq!(edges.to_source(5), Position::BoundaryOnly(vec![6, 8]));
        assert_eq!(edges.to_source(3).sole_boundary(), None);
        let backward = [9, 1].map(|source| edges.to_rich(source).sole_boundary().unwrap());
        assert_eq!(backward, [6, 2]);
        assert_eq!(
            backward.map(|rich| edges.to_source(rich)),
            [Position::Exact(9), Position::Exact(1)]
        );
        assert_eq!(
            edges.to_rich(3),
            Position::Unmappable(Unmapped::NoOwnedBoundary)
        );
    }

    #[test]
    fn only_whole_objects_have_source_witnesses_and_adjacent_edges_stay_distinct() {
        let objects = [
            Unit {
                rich: 2..3,
                source: 3..15,
            },
            Unit {
                rich: 3..4,
                source: 18..25,
            },
        ];
        let edges = UnitEdges::new(&[], &objects);
        assert_eq!(edges.to_source(2), Position::BoundaryOnly(vec![3]));
        assert_eq!(edges.to_source(3), Position::BoundaryOnly(vec![15, 18]));
        assert_eq!(edges.to_rich(18), Position::BoundaryOnly(vec![3]));
        assert_eq!(edges.to_rich(9), Position::Unmappable(Unmapped::InsideUnit));
        assert_eq!(edges.covered_rich_span(&(4..15)), None);
        assert_eq!(edges.unit_at(3), Some(&objects[1]));
        // One authored byte can border two distinct rendered blocks.
        let text = [
            Unit {
                rich: 1..2,
                source: 0..1,
            },
            Unit {
                rich: 5..6,
                source: 1..2,
            },
        ];
        let mapping = UnitEdges::new(&text, &[]).to_rich(1);
        assert_eq!(mapping, Position::BoundaryOnly(vec![2, 5]));
        assert_eq!(mapping.sole_boundary(), None);
    }

    #[test]
    fn unterminated_fence_maps_body_without_claiming_its_final_line_ending() {
        for eol in ["\n", "\r\n"] {
            let opening = format!("~~~~rust{eol}");
            let body = format!("汉  {eol}~~~{eol}");
            let raw = format!("{opening}{body}{eol}");
            let at = 17 + opening.len();
            let units = DecodedLeaf::block_code(&raw, "汉  \n~~~\n", 17, 0)
                .unwrap()
                .into_byte_units();
            assert_eq!(units[0], (0..3, at..at + 3));
            assert_eq!(units.last().unwrap().1.end, at + body.len());
            assert!(DecodedLeaf::block_code(&raw, "汉  \n~~~", 17, 0).is_none());
            let indented = format!("{opening}  a {eol}  b{eol}");
            let units = DecodedLeaf::block_code(&indented, "a \nb", 17, 2)
                .unwrap()
                .into_byte_units();
            assert_eq!(units[0].1.start, at + 2);
            assert_eq!(units.last().unwrap().1.end, 17 + indented.len() - eol.len());
            let closed = format!("{indented}~~~~");
            assert!(DecodedLeaf::block_code(&closed, "a \nb", 17, 2).is_some());
            assert!(DecodedLeaf::block_code(&closed, "a\nb", 17, 2).is_none());
        }
    }

    #[test]
    fn table_pipe_and_ordinary_code_have_distinct_authored_boundaries() {
        let raw = r#"`a\|b`"#;
        let table = DecodedLeaf::inline_code(raw, "a|b", 0, true).unwrap();
        let plain = DecodedLeaf::inline_code(raw, r"a\|b", 0, false).unwrap();
        assert_eq!(table.into_byte_units()[1], (1..2, 2..4));
        assert_eq!(plain.into_byte_units()[1], (1..2, 2..3));
        assert_eq!(
            DecodedLeaf::prose(r"\*", "*", 6).unwrap().into_byte_units(),
            vec![(0..1, 6..8)]
        );
        assert!(DecodedLeaf::prose("&amp;", "amp;", 0).is_none());
    }
}
