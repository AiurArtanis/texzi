//! Source ownership for cross-block paste and paired inline HTML edits.
use crate::change::SourceEdit;
use std::{collections::HashMap, ops::Range};

/// Between the selected blocks only layout may be replaced implicitly.
/// Zero-width spans represent projected empty blocks. A hidden reference
/// definition or any other authored syntax in a gap is outside the selection.
pub fn has_only_layout_between<'a>(
    source: &str,
    blocks: impl IntoIterator<Item = &'a Range<usize>>,
) -> bool {
    let mut previous_end = None;
    for span in blocks {
        if source.get(span.clone()).is_none() {
            return false;
        }
        if let Some(end) = previous_end
            && !source.get(end..span.start).is_some_and(|gap| {
                gap.bytes()
                    .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            })
        {
            return false;
        }
        previous_end = Some(span.end);
    }
    true
}

/// Try the smallest source interval between the two sets of mapped edges
/// first. A caller must reparse each candidate against its requested tree.
/// The fragment writer supplies LF; preserve the selected span's convention.
pub fn paste_candidates<'a>(
    source: &'a str,
    starts: &[usize],
    ends: &[usize],
    fragment: &'a str,
) -> impl Iterator<Item = (SourceEdit, String)> + 'a {
    let mut ranges = Vec::new();
    for &start in starts {
        ranges.extend(
            ends.iter()
                .copied()
                .filter(|&end| end >= start)
                .map(|end| start..end),
        );
    }
    ranges.sort_by_key(|range| range.len());
    ranges.into_iter().filter_map(move |range| {
        let old = source.get(range.clone())?;
        let replacement = if old.contains("\r\n") {
            fragment.replace('\n', "\r\n")
        } else {
            fragment.to_owned()
        };
        let mut candidate = source.to_owned();
        candidate.replace_range(range.clone(), &replacement);
        Some(((range, replacement), candidate))
    })
}

/// Inspect only the authored HTML atoms of one cell paragraph in order.
/// Each flag says whether the edit removes that atom. Pairing is local to
/// this call; unmatched endpoints in adjacent cells cannot form a pair.
pub fn splits_html_pair<'a>(atoms: impl IntoIterator<Item = (&'a str, bool)>) -> bool {
    let mut openings: HashMap<String, Vec<bool>> = HashMap::new();
    for (raw, selected) in atoms {
        let Some((name, closing)) = tag(raw) else {
            continue;
        };
        if closing {
            if let Some(open_selected) = openings.get_mut(&name).and_then(Vec::pop)
                && open_selected != selected
            {
                return true;
            }
        } else {
            openings.entry(name).or_default().push(selected);
        }
    }
    false
}

// The input is already an mdast HTML token. Comments, declarations, void
// elements and self-closing tags have no paired endpoint to protect.
fn tag(raw: &str) -> Option<(String, bool)> {
    let body = raw.strip_prefix('<')?.strip_suffix('>')?.trim_end();
    let closing = body.starts_with('/');
    let body = body.strip_prefix('/').unwrap_or(body);
    if !body.as_bytes().first()?.is_ascii_alphabetic() || body.ends_with('/') {
        return None;
    }
    let end = body
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(body.len());
    let name = body[..end].to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    ) {
        return None;
    }
    Some((name, closing))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_blocks_do_not_claim_definitions_or_invisible_source() {
        let blocks = [0..1, 3..3, 6..7];
        assert!(has_only_layout_between("A\r\n \t\nB", &blocks));
        assert!(!has_only_layout_between("A\r\nX\t\nB", &blocks));
        let source = "A\n\n[hidden]: ./原.md\n\nB";
        let last = source.rfind('B').unwrap();
        assert!(!has_only_layout_between(
            source,
            &[0..1, 3..3, last..last + 1]
        ));
        assert!(!has_only_layout_between("甲乙", &[0..2, 3..6]));
        assert!(!has_only_layout_between("abc", &[0..2, 1..3]));
    }

    #[test]
    fn candidates_keep_both_authored_edges_and_try_the_shortest_first() {
        let source = "a**X\r\nY**b\n__尾__";
        let edits: Vec<_> =
            paste_candidates(source, &[1, 3, usize::MAX], &[7, 9], "中\n文").collect();
        assert_eq!(edits.len(), 4);
        assert_eq!(edits[0].0, (3..7, "中\r\n文".to_owned()));
        assert_eq!(edits[0].1, "a**中\r\n文**b\n__尾__");
        assert_eq!(edits[3].0, (1..9, "中\r\n文".to_owned()));
        assert_eq!(
            paste_candidates("ab", &[1], &[1], "X\nY").next().unwrap().1,
            "aX\nYb"
        );
    }

    #[test]
    fn nested_tags_pair_inside_one_cell_and_void_or_unpaired_atoms_stay_editable() {
        let nested = [
            ("<EM>", false),
            ("<em id='a'>", true),
            ("</Em>", true),
            ("</em>", false),
        ];
        assert!(!splits_html_pair(nested));
        let mut partial = nested;
        partial[2].1 = false;
        assert!(splits_html_pair(partial));
        assert!(!splits_html_pair([
            ("<em>", true),
            ("<br>", false),
            ("<i/>", true)
        ]));
        assert!(!splits_html_pair([
            ("<!-- note -->", true),
            ("</EM>", false)
        ]));
    }
}
