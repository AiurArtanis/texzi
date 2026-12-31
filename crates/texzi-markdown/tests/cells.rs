//! One cell of a table takes any text without a line break, and the parser
//! finds the other cells as they were. Every small row, range and text is
//! tried, and the result is read by the parser alone.
use markdown::{ParseOptions, mdast::Node};
use std::ops::Range;
use texzi_markdown::edit::cell::{self, Lines, bars, erased, escape_bars, write};

/// The source of each cell, row by row, and what is not in the table.
fn cells(source: &str) -> Option<Vec<Vec<String>>> {
    let tree = markdown::to_mdast(source, &ParseOptions::gfm()).unwrap();
    let [Node::Table(table)] = tree.children()?.as_slice() else {
        return None;
    };
    let rows = table.children.iter().map(|row| {
        let cells = row.children().unwrap().iter().map(|cell| {
            let place = cell.position().unwrap();
            let raw = &source[place.start.offset..place.end.offset];
            raw.trim_matches(['|', ' ', '\t']).to_owned()
        });
        cells.collect()
    });
    Some(rows.collect())
}

fn lines(source: &str, row: usize) -> Lines {
    let mut at = 0;
    let all: Vec<Range<usize>> = source
        .split('\n')
        .map(|line| {
            at += line.len() + 1;
            at - line.len() - 1..at - 1
        })
        .collect();
    Lines {
        head: all[0].clone(),
        marks: all[1].clone(),
        row: all[row].clone(),
    }
}

/// Whether a bar in the text of the cell would lose what makes it text, or get
/// it twice. No spelling helps there, so this is the only thing to refuse.
fn frees_a_bar(row: &str, from: usize, to: usize, text: &str) -> bool {
    let slashes = |text: &str| text.bytes().rev().take_while(|&b| b == b'\\').count();
    let run = row[to..].bytes().take_while(|&b| b == b'\\').count();
    let bar = to + run;
    let front = format!("{}{}", &row[..from], escape_bars(&row[..from], text));
    row[bar..].starts_with('|')
        && !bars(row).contains(&bar)
        && (slashes(&front) + run).is_multiple_of(2)
}

/// Which cell of a row a byte is in, if it is in one of two.
fn column(row: &str, at: usize) -> Option<usize> {
    let bars = bars(row);
    let first = bars.first().copied().unwrap_or(row.len());
    let open = !bars.is_empty() && row[..first].trim().is_empty();
    let before = bars.iter().filter(|&&bar| bar < at).count();
    before.checked_sub(usize::from(open)).filter(|&i| i < 2)
}

#[test]
fn no_text_in_a_cell_moves_another_one() {
    const PARTS: [&str; 9] = ["", "a", "\\", "\\\\", "\\|", "a\\", " a ", "`\\|`", "\\|\\"];
    const TEXTS: [&str; 10] = ["", "x", "\\", "\\\\", "|", "\\|", "x\\", "- ", "# ", "|\\"];
    let mut rows = Vec::new();
    for a in PARTS {
        for b in PARTS {
            for (open, close) in [("|", "|"), ("|", ""), ("", "|"), ("", "")] {
                rows.push(format!("{open}{a}|{b}{close}"));
            }
        }
    }
    let (mut written, mut refused) = (0, 0);
    for row in rows {
        for (above, below) in [("H|K\n-|-\n", "\nc|d"), ("", "\n-|-\nc|d")] {
            let source = format!("{above}{row}{below}");
            let place = if above.is_empty() { 0 } else { 2 };
            // Two cells, with the backslashes where they are said to be.
            let Some(before) = cells(&source).filter(|rows| rows[0].len() == 2) else {
                continue;
            };
            let line = if place == 0 { 0 } else { 1 };
            if before.len() != line + 2 || bars(&row).is_empty() {
                continue;
            }
            let lines = lines(&source, place);
            for from in 0..=row.len() {
                for to in from..=row.len() {
                    if bars(&row).iter().any(|bar| (from..to).contains(bar)) {
                        continue;
                    }
                    let own = column(&row, from);
                    for text in TEXTS {
                        let start = lines.row.start;
                        let range = start + from..start + to;
                        let plan = write(&source, &lines, range, text);
                        let Some(own) = own else {
                            // In front of the first bar or behind the last one.
                            assert_eq!(plan, None, "{row:?} {from}..{to} {text:?}");
                            continue;
                        };
                        let frees = frees_a_bar(&row, from, to, text);
                        assert_eq!(plan.is_none(), frees, "{row:?} {from}..{to} {text:?}");
                        let Some(plan) = plan else {
                            refused += 1;
                            continue;
                        };
                        written += 1;
                        let after = plan.apply(&source);
                        let say = format!("{row:?} {from}..{to} {text:?} -> {after:?}");
                        let now = cells(&after).unwrap_or_else(|| panic!("no table: {say}"));
                        assert_eq!(now.len(), before.len(), "{say}");
                        for (r, (now, before)) in now.iter().zip(&before).enumerate() {
                            for column in 0..2 {
                                if (r, column) != (line, own) {
                                    assert_eq!(now.get(column), before.get(column), "{say}");
                                }
                            }
                        }
                        // The caret is right behind the text.
                        let body = escape_bars(&row[..from], text);
                        assert!(after[..plan.caret.head].ends_with(&body), "{say}");
                        assert!(plan.caret.empty(), "{say}");
                    }
                }
            }
        }
    }
    println!("{written} written, {refused} refused");
    assert!(written > 50_000 && refused > 0);
}

#[test]
fn a_deletion_takes_an_escaped_bar_as_one_character() {
    let source = "|a\\|b\\\\|c|";
    let bar = source.find("\\|").unwrap() + 1;
    let (slash, bar, both) = (bar - 1..bar, bar..bar + 1, bar - 1..bar + 1);
    assert_eq!(erased(source, bar.clone(), bar.end), both);
    assert_eq!(erased(source, slash.clone(), slash.start), both);
    // Between the two each key takes its own side.
    assert_eq!(erased(source, slash.clone(), slash.end), slash);
    assert_eq!(erased(source, bar.clone(), bar.start), bar);
    // Two backslashes are one that is text, and leave the bar alone.
    let at = source.find("\\\\").unwrap() + 1;
    assert_eq!(erased(source, at..at + 1, at), at..at + 1);
    assert_eq!(erased(source, 1..2, 2), 1..2);
    assert_eq!(erased("甲", 0..3, 3), 0..3);
}

#[test]
fn the_line_of_alignments_is_no_cell() {
    let source = "|a|b|\n|-|-|\n|c|d|";
    assert_eq!(write(source, &lines(source, 1), 7..8, "x"), None);
    assert_eq!(cell::write(source, &lines(source, 2), 13..16, "x"), None);
}
