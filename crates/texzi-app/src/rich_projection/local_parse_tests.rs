use super::{FOLLOWED, Projection, table_rows};
use crate::rich_projection::{list_items, manager};
use nsh_base::rich_editor::model::Schema;

impl Projection {
    /// Every followed change in every test must equal a complete import.
    pub(super) fn assert_like_a_complete_import(&self, before: &str) {
        // Long texts are compared in tests of their own.
        if self.source.len() > 60_000 {
            return;
        }
        let schema = self.doc.ty().schema();
        let calls = list_items::ITEM_SOURCE_INPUT.get();
        let full =
            Self::parse_notes(schema, self.source.clone(), Vec::new(), false, None, true).unwrap();
        list_items::ITEM_SOURCE_INPUT.set(calls);
        let context = || format!("{before:?} -> {:?}", self.source);
        assert!(
            self.doc == full.doc,
            "{}\nfollowed {}\ncomplete {}",
            context(),
            self.doc,
            full.doc
        );
        assert_eq!(self.blocks.len(), full.blocks.len(), "{}", context());
        for (a, b) in self.blocks.iter().zip(&full.blocks) {
            assert_eq!(
                (&a.source, a.opaque),
                (&b.source, b.opaque),
                "{}",
                context()
            );
            assert!(a.node == b.node, "{}", context());
            assert_eq!(a.list_empty_offsets, b.list_empty_offsets, "{}", context());
            assert_eq!(a.frontmatter.is_some(), b.frontmatter.is_some());
            // What is already known about the empty cells is what a look at the
            // new text finds.
            if let Some(known) = a.table_cells.get() {
                let parses = table_rows::TABLE_PARSES.get();
                let _ = table_rows::empty_positions(b, &full.source).count();
                table_rows::TABLE_PARSES.set(parses);
                if let Some(cells) = b.table_cells.get() {
                    assert_eq!(known, cells, "{}", context());
                }
            }
            let (a, b) = (&a.text_map, &b.text_map);
            assert_eq!(a.inline_start, b.inline_start, "{}", context());
            assert_eq!(a.units.len(), b.units.len(), "{}", context());
            assert!(
                a.units
                    .iter()
                    .zip(b.units.iter())
                    .all(|(a, b)| a.rich == b.rich && a.source == b.source),
                "{}",
                context()
            );
            let wiki = |map: &super::super::text_map::TextMap| -> Vec<_> {
                let hits = map.wiki.iter();
                hits.map(|hit| (hit.rich.clone(), hit.link.source.clone()))
                    .collect()
            };
            assert_eq!(wiki(a), wiki(b), "{}", context());
        }
    }
}

/// How many changes were followed while `run` ran, and the bytes read.
fn followed(run: impl FnOnce()) -> (usize, usize) {
    FOLLOWED.set((0, 0));
    run();
    FOLLOWED.replace((0, 0))
}

fn follow(schema: &Schema, from: &str, to: &str) -> (usize, usize) {
    let old = Projection::parse(schema, from.to_owned()).unwrap();
    followed(|| {
        old.follow(to.to_owned(), Vec::new(), None).unwrap();
    })
}

#[test]
fn an_edit_in_a_long_text_reads_only_its_neighbours() {
    let manager = manager();
    let schema = manager.schema();
    let paragraph = |i: usize| format!("第 {i} 段 **bold** 与 `code`\n\n");
    let long: String = (0..400).map(paragraph).collect();
    for at in [0, 200, 399] {
        let old = paragraph(at);
        for new in [
            old.replace("段", "段落"),
            old.replace("**bold**", "bold"),
            format!("- item\n- next\n\n{old}"),
            format!("{old}\n\n\n"),
            String::new(),
        ] {
            let changed = long.replacen(&old, &new, 1);
            let (count, bytes) = follow(schema, &long, &changed);
            assert_eq!(count, 1, "{at} {new:?}");
            assert!(bytes < 200, "{at} {new:?}: {bytes}");
        }
    }
}

#[test]
fn a_change_in_a_table_row_reads_only_that_row() {
    let manager = manager();
    let schema = manager.schema();
    let row = |i: usize| format!("| 第 {i} 行 | **b** `x` |  |\n");
    let rows: String = (0..100).map(row).collect();
    let table = format!("above\n\n| A | B | C |\n| :- | - | -: |\n{rows}");
    for text in [
        table.clone(),
        format!("{table}\nbelow\n"),
        format!("{}  \n\n| D |\n| - |\n", table.trim_end()),
    ] {
        for at in [0, 50, 99] {
            let old = row(at);
            for new in [
                old.replace("行", "行行"),
                old.replace("行", ""),
                old.replace("**b**", "b"),
                old.replace("`x`", "`x\\|y`"),
                old.replace(" `x` |  |", " `x` |"),
                old.replace("|  |", "| 汉 |"),
                old.replace("|  |", "| <br> | more |"),
            ] {
                let changed = text.replacen(&old, &new, 1);
                let (count, bytes) = follow(schema, &text, &changed);
                assert_eq!(count, 1, "{at} {new:?}");
                assert!(bytes < 200, "{at} {new:?}: {bytes}");
            }
        }
        // The two lines at the top say how all the others are read, and a line
        // that is no longer a row can end the table.
        for (old, new) in [("| A |", "| AB |"), ("| :- |", "| - |"), (&row(50), "x\n")] {
            let (_, bytes) = follow(schema, &text, &text.replacen(old, new, 1));
            assert!(bytes == 0 || bytes > rows.len(), "{old:?}: {bytes}");
        }
    }
}

#[test]
fn a_change_that_reaches_further_is_read_further() {
    let manager = manager();
    let schema = manager.schema();
    let filler: String = (0..80).map(|i| format!("line {i}\n\n")).collect();
    let text = |middle: &str| format!("{filler}{middle}{filler}");
    for (from, to) in [
        // A setext heading, a lazy line, a joined list, an unclosed fence.
        ("a\n\nb\n\n", "a\n---\n\nb\n\n"),
        ("> a\n\nb\n\n", "> a\nb\n\n"),
        ("- a\n\nx\n\n- b\n\n", "- a\n\n- b\n\n"),
        ("- a\n\n- b\n\n", "- a\n\nx\n\n- b\n\n"),
        ("a\n\nb\n\n", "```\na\n\nb\n\n"),
        ("- a\n\n    b\n\n", "a\n\n    b\n\n"),
        ("1. a\n\nta\n4. b\n\n", "a\n\nta\n4. b\n\n"),
        ("a\n\nta\n4. b\n\n", "1. a\n\nta\n4. b\n\n"),
        (
            "- [ ] a\n- b\n- [x] c\n\n",
            "- [ ] a\n- b\n- [x] c\n\n- [ ] d\n\n",
        ),
    ] {
        follow(schema, &text(from), &text(to));
        follow(schema, from, to);
        follow(schema, from.trim_end(), to.trim_end());
    }
}

#[test]
fn names_that_other_blocks_use_stay_known() {
    let manager = manager();
    let schema = manager.schema();
    let filler: String = (0..80)
        .map(|i| format!("line {i} [a] and [b]\n\n"))
        .collect();
    let text = |middle: &str| {
        format!("[a]: /one\n\n{filler}{middle}{filler}[b]: /two \"T\"\n[a]: /three\n")
    };
    // References are resolved with the first definition, wherever it is.
    let (count, bytes) = follow(schema, &text("x\n\n"), &text("[a] x [b]\n\n"));
    assert_eq!(count, 1);
    assert!(bytes < 200, "{bytes}");
    // A change of a definition changes all references.
    let (count, _) = follow(schema, &text("x\n\n"), &text("[c]: /x\n\n"));
    assert_eq!(count, 0);
    let (count, _) = follow(
        schema,
        &text("x\n\n"),
        &text("x\n\n").replace("/one", "/two"),
    );
    assert_eq!(count, 0);
    let (count, _) = follow(schema, &text("> [c]: /x\n\n"), &text("> [c]: /x\n\ny\n\n"));
    assert_eq!(count, 0);
}

#[test]
fn properties_at_the_top_stay_what_they_are() {
    let manager = manager();
    let schema = manager.schema();
    let filler: String = (0..80).map(|i| format!("line {i}\n\n")).collect();
    let text = |body: &str| format!("---\ntitle: x\n---\n\n{body}\n\n{filler}");
    let (count, _) = follow(schema, &text("a"), &text("ab"));
    assert_eq!(count, 1);
    let (count, _) = follow(schema, &text("a"), &text("a").replace("title", "name"));
    assert_eq!(count, 0);
    // A rule in the middle is never the start of properties.
    let rule = format!("{filler}---\n\nkey: x\n---\n\n{filler}");
    let (count, _) = follow(schema, &rule, &rule.replace("key: x", "key: xy"));
    assert_eq!(count, 1);
    for (from, to) in [
        ("---\na: b\n", "---\na: b\n---\n"),
        ("--\na: b\n---\n", "---\na: b\n---\n"),
    ] {
        let (from, to) = (format!("{from}\n{filler}"), format!("{to}\n{filler}"));
        let (count, _) = follow(schema, &from, &to);
        assert_eq!(count, 0);
    }
}

/// A small generator, so that a failure can be repeated from its number.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % sides as u64) as usize
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len())]
    }
}

const PIECES: &[&str] = &[
    "text",
    "ta",
    "甲乙 *丙* 丁",
    "a `b` c",
    "line\nnext",
    "end  \nnext",
    "    code",
    "\tcode",
    "# H",
    "## 标题 ##",
    "Title\n===",
    "Sub\n---",
    "---",
    "***",
    "- a",
    "- a\n- b",
    "- a\n\n- b",
    "- a\n  - b\n    - c",
    "- [ ] t",
    "- [x] t\n- u",
    "- ",
    "-",
    "* s",
    "+ p",
    "1. a",
    "1. a\n2. b",
    "4. d",
    "3) e",
    "1. a\n   - b",
    "- a\n\n  more",
    "  - i",
    "> q",
    "> q\nlazy",
    "> - a\n> - b",
    "> > n",
    ">",
    "```\nx\n```",
    "```",
    "~~~rs\nlet a;\n~~~",
    "$$\nx\n$$",
    "$$",
    "$x$ y",
    "| a | b |\n| - | - |\n| c | d |",
    "| a |",
    "| - |",
    "<div>\nx\n</div>",
    "<b>i</b>",
    "<!-- c -->",
    "<!--",
    "-->",
    "[[Page|label]]",
    "![[p.png]]",
    "![alt](p.png)",
    "<https://a.b>",
    "\\# h",
    "&amp; x",
    "[a]: /u",
    "[a] r",
    "[b][a]",
    "::: note",
    ":::",
    "",
    "",
    " ",
    "  ",
];

fn document(dice: &mut Dice, pieces: usize) -> String {
    let mut text = String::new();
    for _ in 0..pieces {
        text.push_str(dice.pick(PIECES));
        text.push_str(dice.pick(&["\n", "\n\n", "\n\n", "\n\n", "\n\n\n", "\n \n", ""]));
    }
    text
}

fn edited(dice: &mut Dice, text: &str) -> String {
    let boundary = |mut at: usize| {
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let at = boundary(dice.roll(text.len() + 1));
    let end = match dice.roll(3) {
        0 => at,
        1 => boundary((at + 1 + dice.roll(3)).min(text.len())).max(at),
        _ => boundary((at + dice.roll(30)).min(text.len())).max(at),
    };
    let new = match dice.roll(4) {
        0 => String::new(),
        1 => dice
            .pick(&["x", " ", "\n", "\n\n", "- ", "#", "`", "|", "\\", "汉"])
            .to_owned(),
        2 => dice.pick(PIECES).to_owned(),
        _ => document(dice, 2),
    };
    format!("{}{new}{}", &text[..at], &text[end..])
}

/// Rows with the ones behind [`PLAIN_CELLS`] are not read on their own.
const CELLS: &[&str] = &[
    "",
    "",
    " ",
    "a",
    "a  b",
    "**b** c",
    "*i*",
    "~~s~~",
    "`x\\|y`",
    "`` ` ``",
    "汉字",
    "甲\\|乙",
    "\\\\",
    "$x$ y",
    "<br>",
    "<b>i</b>",
    "&amp; x",
    "\\# h",
    "- a",
    "<https://a.b>",
    "https://a.b/c",
    "![i](p.png)",
    "[l](/u)",
    "[a]",
    "[[W|v]]",
    "*",
    "`",
    "\\",
    "\t",
];

const PLAIN_CELLS: usize = 21;

/// A table with every way to write a row, between other blocks.
fn table(dice: &mut Dice) -> String {
    let columns = 1 + dice.roll(4);
    let plain = dice.roll(3) > 0;
    let choice = &CELLS[..if plain { PLAIN_CELLS } else { CELLS.len() }];
    let mut text = dice
        .pick(&["", "", "text\n\n", "text\n", "- a\n\n"])
        .to_owned();
    for line in 0..8 + dice.roll(16) {
        let cells = match dice.roll(6) {
            0 if line > 1 => 1 + dice.roll(5),
            _ => columns,
        };
        let cells: Vec<_> = (0..cells)
            .map(|_| match line {
                1 => dice.pick(&["-", ":-", "-:", ":-:"]),
                _ => dice.pick(choice),
            })
            .collect();
        let cells = cells.join(dice.pick(&[" | ", " | ", "|"]));
        text.push_str(&match dice.roll(if plain { 60 } else { 12 }) {
            0 => cells,
            1 => format!("| {cells}"),
            2 => format!("  | {cells} |"),
            3 => format!("|{cells}|"),
            4 => format!("| {cells} |  "),
            _ => format!("| {cells} |"),
        });
        text.push('\n');
    }
    text.truncate(text.len() - dice.roll(2));
    text.push_str(dice.pick(&[
        "",
        "",
        "\n\nbelow",
        "\n\n\n",
        "\nbelow",
        "\n\n> q\n",
        "\n\n[a]: /u\n",
    ]));
    text
}

/// Follows chains of edits inside of tables, with the empty cells known. Tells
/// how many of the steps read less than half of the text, and how many there
/// were.
fn table_chains(seeds: std::ops::Range<u64>) -> (usize, usize) {
    let manager = manager();
    let (mut short, mut total) = (0, 0);
    for seed in seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x1290_2260);
        let text = table(&mut dice);
        let mut current = Projection::parse(manager.schema(), text).unwrap();
        for _ in 0..8 {
            for block in &current.blocks {
                let _ = table_rows::empty_positions(block, &current.source).count();
            }
            let boundary = |mut at: usize| {
                while !current.source.is_char_boundary(at) {
                    at -= 1;
                }
                at
            };
            let length = current.source.len();
            let at = boundary(dice.roll(length + 1));
            let end = match dice.roll(3) {
                0 => boundary((at + 1 + dice.roll(4)).min(length)).max(at),
                _ => at,
            };
            let new = match dice.roll(8) {
                0 => "",
                1 | 2 => dice.pick(CELLS),
                _ => dice.pick(&[
                    "x", "x", " ", "汉", "|", " | ", "\\", "\\|", "`", "*", "**", "$", "<", "&",
                    "[", "]", "-", "\t", "\n",
                ]),
            };
            let text = format!("{}{new}{}", &current.source[..at], &current.source[end..]);
            let (count, bytes) = followed(|| {
                current = current.follow(text, Vec::new(), None).unwrap();
            });
            for block in current.blocks.iter().filter(|block| !block.opaque) {
                current.block_links(block);
            }
            short += usize::from(count == 1 && bytes * 2 < current.source.len());
            total += 1;
        }
    }
    (short, total)
}

#[test]
fn generated_edits_in_tables_agree_with_a_complete_import() {
    let (short, total) = table_chains(0..160);
    // A step often breaks the table, or changes a line that needs more to be
    // read than itself.
    assert!(short * 6 > total, "{short} of {total}");
}

/// Follows a chain of edits in many generated documents. Each step compares
/// itself with a complete import.
fn chains(seeds: std::ops::Range<u64>) -> (usize, usize) {
    let manager = manager();
    let mut total = 0;
    let (count, _) = followed(|| {
        for seed in seeds {
            let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x1490_7001);
            let pieces = 4 + dice.roll(24);
            let text = document(&mut dice, pieces);
            let mut current = Projection::parse(manager.schema(), text).unwrap();
            for _ in 0..6 {
                let text = edited(&mut dice, &current.source);
                current = current.follow(text, Vec::new(), None).unwrap();
                // Each block compares its links with those of the whole text.
                for block in current.blocks.iter().filter(|block| !block.opaque) {
                    current.block_links(block);
                }
                total += 1;
            }
        }
    });
    (count, total)
}

#[test]
fn generated_edits_agree_with_a_complete_import() {
    let (count, total) = chains(0..400);
    // Most of them are read locally, or the comparison would prove nothing.
    assert!(count * 2 > total, "{count} of {total}");
}

#[test]
#[ignore = "a longer run of the same comparison"]
fn many_generated_edits_agree_with_a_complete_import() {
    for (name, chains) in [("text", chains as fn(_) -> _), ("tables", table_chains)] {
        let workers: Vec<_> = (0..12u64)
            .map(|i| std::thread::spawn(move || chains(1_000 + i * 4_000..1_000 + (i + 1) * 4_000)))
            .collect();
        let (count, total) = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
        eprintln!("{name}: followed {count} of {total}");
    }
}
