//! Isolate one ordinary GFM body row for a pair of local imports. This
//! identifies source spans only. The adapter must prove row identity, both
//! grapheme seams, the target model and its complete coordinate mapping.
use super::{container_word, diacritic};
use std::ops::Range;

pub struct TableRow {
    /// The real header and alignment line, including the second LF.
    pub heading: Range<usize>,
    /// One physical body line, without its LF.
    pub line: Range<usize>,
}

impl TableRow {
    /// Coordinates in a single, already parsed table (normalized LF). Body
    /// indexes are one-based because the header occupies model row zero.
    pub fn for_insert(table: &str, index: usize, at: usize, text: &str) -> Option<Self> {
        if index == 0 || text.is_empty() || !container_word(text) {
            return None;
        }
        let left = table.get(..at)?;
        let right = table.get(at..)?;
        if !left
            .trim_end_matches(diacritic)
            .ends_with(char::is_alphanumeric)
            || !right.starts_with(char::is_alphanumeric)
        {
            return None;
        }
        let heading = 0..table.match_indices('\n').nth(1)?.0 + 1;
        let start = left.rfind('\n')? + 1;
        let end = right.find('\n').map_or(table.len(), |n| at + n);
        let line = start..end;
        // The two witnesses should be smaller together than one full import.
        // Never treat a header, a short/missing row or a virtual cell as data.
        if start < heading.end
            || (heading.len() + line.len()).checked_mul(2)? >= table.len()
            || left.matches('\n').count() != index.checked_add(1)?
        {
            return None;
        }
        let mut header = table[heading.clone()].lines();
        let titles = header.next()?;
        let delimiter = header.next()?;
        let row = &table[line.clone()];
        // Require actual outer pipes. No inserted text can change a block
        // opener, the column boundaries or the table's alignment. Keep escapes,
        // references, code, HTML, math, Wiki and inline objects on full import.
        let columns = titles.matches('|').count();
        if columns < 2
            || [titles, delimiter, row].iter().any(|s| {
                !s.starts_with('|') || !s.ends_with('|') || s.matches('|').count() != columns
            })
            || !table.bytes().all(|b| {
                !b.is_ascii()
                    || b.is_ascii_alphanumeric()
                    || matches!(b, b' ' | b'\n' | b'|' | b'*' | b'-' | b':')
            })
        {
            return None;
        }
        Some(Self { heading, line })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_physical_row_needs_real_edges_and_no_source_dependencies() {
        let header = "| A | B |\n| :-- | --: |\n";
        let row = "| 甲 | **bold** word |\n";
        let raw = format!("{header}{}", row.repeat(8));
        let at = raw.match_indices("word").nth(2).unwrap().0 + 2;
        let found = TableRow::for_insert(&raw, 3, at, "中").unwrap();
        assert_eq!(&raw[found.heading], header);
        assert_eq!(found.line.start, header.len() + 2 * row.len());
        assert_eq!(&raw[found.line], row.trim_end());
        for index in [0, 1, 2, 4, 8, usize::MAX] {
            assert!(TableRow::for_insert(&raw, index, at, "X").is_none());
        }
        for text in ["", " ", "a|b", "x\ny", "*", "\u{301}", "x\u{34f}"] {
            assert!(TableRow::for_insert(&raw, 3, at, text).is_none());
        }
        for other in [
            "[link][id]",
            "x &amp; y",
            "x\\|y",
            "$x$",
            "<b>text</b>",
            "%%",
            "\x60CODE\x60",
        ] {
            let neighbouring = raw.replacen("bold", other, 1);
            let at = neighbouring.match_indices("word").nth(2).unwrap().0 + 2;
            assert!(TableRow::for_insert(&neighbouring, 3, at, "X").is_none());
        }
        for line in [
            "甲 | **bold** word |",
            "| 甲 | **bold** word",
            "| 甲 | **bold** word | extra |",
        ] {
            let next = raw.replacen(row, &format!("{line}\n"), 1);
            let at = next.find("word").unwrap() + 2;
            assert!(TableRow::for_insert(&next, 1, at, "X").is_none());
        }
        let small = format!("{header}{row}");
        assert!(TableRow::for_insert(&small, 1, small.find("word").unwrap() + 1, "X").is_none());
    }
}
