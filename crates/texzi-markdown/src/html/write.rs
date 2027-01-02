//! From blocks and lines to Markdown. A line is only written the way Markdown
//! reads it back.
use super::{Block, Line, Marker, Run, Style};
use crate::{formula, inline, spacing, spelling};
use markdown::{ParseOptions, mdast};

/// Whether two blocks are items of one list. Bullets and numbers never are.
fn in_one_list(a: &Block, b: &Block) -> bool {
    let numbered = |block: &Block| match block {
        Block::Item(marker, _) => Some(matches!(marker, Marker::Number(_))),
        _ => None,
    };
    numbered(a).is_some() && numbered(a) == numbered(b)
}

fn is_item(block: &Block) -> bool {
    matches!(block, Block::Item(..))
}

/// Blocks with a blank line between them. Lists below an item go in by
/// `indent` blanks, or as few as they need.
pub(super) fn blocks(blocks: &[Block], indent: usize) -> Option<String> {
    let parts = blocks
        .chunk_by(in_one_list)
        .map(|part| self::part(part, indent));
    Some(parts.collect::<Option<Vec<_>>>()?.join("\n\n"))
}

/// One block, or the items of one list.
fn part(part: &[Block], indent: usize) -> Option<String> {
    match part {
        [Block::Item(..), ..] => list(part, indent),
        [Block::Paragraph(line)] => self::line(line, 0),
        [Block::Heading(level, line)] => self::line(line, *level),
        [Block::Code { language, text }] => {
            let fence = "`".repeat(longest(text).max(2) + 1);
            Some(format!("{fence}{language}\n{text}\n{fence}"))
        }
        [Block::Rule] => Some("---".to_owned()),
        [Block::Quote(inner)] => Some(indented(&blocks(inner, indent)?, "> ", "> ")),
        _ => None,
    }
}

/// The items stand close unless one has more than a text and lists below it.
fn list(items: &[Block], indent: usize) -> Option<String> {
    let mut count = 0;
    let mut wide = false;
    let mut parts = Vec::with_capacity(items.len());
    for block in items {
        let Block::Item(marker, inner) = block else {
            return None;
        };
        count = match marker {
            Marker::Number(own) => own.unwrap_or(count + 1),
            _ => 0,
        };
        wide |= inner.iter().skip(1).any(|block| !is_item(block));
        parts.push(item(*marker, count, inner, indent)?);
    }
    Some(parts.join(if wide { "\n\n" } else { "\n" }))
}

fn item(marker: Marker, count: u32, inner: &[Block], indent: usize) -> Option<String> {
    let sign = match marker {
        Marker::Number(_) => format!("{count}. "),
        Marker::Bullet | Marker::Task(_) => "- ".to_owned(),
    };
    let mut out = sign.clone();
    if let Marker::Task(done) = marker {
        out.push_str(if done { "[x] " } else { "[ ] " });
    }
    for (at, part) in inner.chunk_by(in_one_list).enumerate() {
        let is_list = is_item(&part[0]);
        let text = match part {
            // Three hyphens behind the first would be a rule of their own.
            [Block::Rule] if at == 0 => "***".to_owned(),
            _ => self::part(part, indent)?,
        };
        // The text of a line starts within three blanks of its item's.
        let width = if is_list { indent } else { 0 };
        let blanks = " ".repeat(width.clamp(sign.len(), sign.len() + 3));
        if at == 0 {
            out.push_str(&indented(&text, "", &" ".repeat(sign.len())));
        } else {
            out.push_str(if is_list && at == 1 { "\n" } else { "\n\n" });
            out.push_str(&indented(&text, &blanks, &blanks));
        }
    }
    Some(out.trim_end().to_owned())
}

/// Puts `first` in front of the first line and `others` in front of the rest.
/// Blank lines get no blanks at their end.
fn indented(text: &str, first: &str, others: &str) -> String {
    let lines = text.split('\n').enumerate().map(|(at, line)| {
        let front = if at == 0 { first } else { others };
        format!("{front}{line}").trim_end().to_owned()
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn longest(text: &str) -> usize {
    text.split(|ch| ch != '`').map(str::len).max().unwrap_or(0)
}

/// How much of the punctuation in plain text gets a backslash.
#[derive(Clone, Copy)]
enum Escape {
    Nothing,
    Syntax,
    Everything,
}

/// A paragraph, or a heading of a level from one, in the plainest spelling
/// that reads back as the same line.
fn line(line: &[Run], level: u8) -> Option<String> {
    let lines = [line.to_vec(), punctuation_outside(line)];
    lines.iter().find_map(|line| {
        let wanted = meant(line)?;
        [Escape::Nothing, Escape::Syntax, Escape::Everything]
            .into_iter()
            .map(|escape| spelled(line, level, escape))
            .find(|text| read_back(text, level).as_ref() == Some(&wanted))
    })
}

/// The marks of a style, the outermost first.
#[derive(Clone, PartialEq, Eq)]
enum Mark {
    Link(String),
    Paired(&'static str),
    Underline,
}

fn marks(style: &Style) -> Vec<Mark> {
    let paired = [
        (style.bold, Mark::Paired("**")),
        (style.italic, Mark::Paired("*")),
        (style.strike, Mark::Paired("~~")),
        (style.underline, Mark::Underline),
    ];
    let link = style.link.clone().map(Mark::Link);
    let paired = paired.into_iter().filter(|(on, _)| *on);
    link.into_iter()
        .chain(paired.map(|(_, mark)| mark))
        .collect()
}

impl Mark {
    fn open(&self) -> &str {
        match self {
            Self::Link(_) => "[",
            Self::Paired(sign) => sign,
            Self::Underline => "<u>",
        }
    }

    fn close(&self) -> String {
        match self {
            Self::Link(target) => format!("]({})", destination(target)),
            Self::Paired(sign) => (*sign).to_owned(),
            Self::Underline => "</u>".to_owned(),
        }
    }
}

/// A link that only shows where it goes to.
fn is_address(run: &Run) -> bool {
    let link = Some(run.text.clone());
    run.style
        == Style {
            link,
            ..Style::default()
        }
        && !run
            .text
            .contains(|ch: char| ch.is_whitespace() || "<>\\".contains(ch))
}

fn destination(target: &str) -> String {
    let plain = |ch: char| !ch.is_whitespace() && !ch.is_control() && !"()<>\\".contains(ch);
    if target.chars().all(plain) {
        return target.to_owned();
    }
    let mut out = String::from("<");
    for ch in target.chars() {
        if matches!(ch, '<' | '>' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out + ">"
}

fn code_span(text: &str) -> String {
    let sign = "`".repeat(longest(text) + 1);
    let edge = |ch: Option<char>| ch.is_some_and(|ch| ch == '`' || ch == ' ');
    let pad = edge(text.chars().next()) || edge(text.chars().next_back());
    let pad = if pad { " " } else { "" };
    format!("{sign}{pad}{text}{pad}{sign}")
}

fn spelled(line: &[Run], level: u8, escape: Escape) -> String {
    let front = if level == 0 {
        String::new()
    } else {
        "#".repeat(level.into()) + " "
    };
    let mut out = front.clone();
    let mut open: Vec<Mark> = Vec::new();
    // Marks touch the text they are for, so blanks go outside.
    let close = |out: &mut String, marks: std::vec::Drain<'_, Mark>| {
        let blanks = out.split_off(out.trim_end_matches(' ').len());
        marks.rev().for_each(|mark| out.push_str(&mark.close()));
        out.push_str(&blanks);
    };
    for run in line {
        let blank = run.text.trim_matches(' ').is_empty();
        let wanted = if blank {
            open.clone()
        } else {
            marks(&run.style)
        };
        let kept = open.iter().take_while(|mark| wanted.contains(mark)).count();
        if kept < open.len() {
            close(&mut out, open.drain(kept..));
        }
        let mut text = run.text.as_str();
        if kept == 0 && is_address(run) {
            out.push_str(&format!("<{text}>"));
            continue;
        }
        let fresh: Vec<_> = wanted.into_iter().filter(|m| !open.contains(m)).collect();
        if !fresh.is_empty() {
            let words = text.trim_start_matches(' ');
            out.push_str(&text[..text.len() - words.len()]);
            text = words;
        }
        for mark in fresh {
            out.push_str(mark.open());
            open.push(mark);
        }
        let at_start = level == 0 && out.is_empty();
        match escape {
            _ if run.style.code && !blank => out.push_str(&code_span(text)),
            _ if run.style.markdown => out.push_str(text),
            Escape::Nothing => out.push_str(text),
            Escape::Syntax => out.push_str(&escaped(text, at_start)),
            Escape::Everything => out.push_str(&spelling::inline_spellings(text)[1]),
        }
    }
    close(&mut out, open.drain(..));
    out
}

/// Backslashes in front of what Markdown would read as syntax.
fn escaped(text: &str, at_start: bool) -> String {
    let addresses = spacing::addresses(text);
    let word = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);
    // Behind the digits or the sign that would start a block.
    let leader = at_start
        .then(|| {
            let digits = text.bytes().take_while(u8::is_ascii_digit).count();
            match text.as_bytes().get(digits)? {
                b'.' | b')' if digits > 0 => Some(digits),
                b'#' | b'>' | b'+' | b'-' | b'=' if digits == 0 => Some(0),
                _ => None,
            }
        })
        .flatten();
    let mut out = String::with_capacity(text.len());
    for (at, ch) in text.char_indices() {
        let syntax = match ch {
            '\\' | '`' | '*' | '[' | ']' | '<' | '~' | '$' => true,
            '_' => !(word(text[..at].chars().next_back()) && word(text[at + 1..].chars().next())),
            '&' => text[at + 1..].split_once(';').is_some_and(|(name, _)| {
                name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')
            }),
            _ => false,
        };
        let in_address = addresses.iter().any(|address| address.contains(&at));
        if (syntax && !in_address) || leader == Some(at) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Emphasis cannot end between a sign and a letter, as in `**注意：**后文`. Its
/// outer signs are then written without it.
fn punctuation_outside(line: &[Run]) -> Line {
    let sign = |ch: char| !ch.is_alphanumeric() && !ch.is_whitespace();
    let emphasis = |style: &Style| style.bold || style.italic || style.strike;
    let mut out = Line::new();
    for (at, run) in line.iter().enumerate() {
        let next = line.get(at + 1);
        let ends = |other: Option<&Run>| other.is_none_or(|other| !emphasis(&other.style));
        let code = run.style.code || run.style.markdown || run.style.link.is_some();
        if !emphasis(&run.style) || code {
            out.push(run.clone());
            continue;
        }
        let mut text = run.text.as_str();
        let plain = |text: &str| Run {
            text: text.to_owned(),
            style: Style::default(),
        };
        if ends(at.checked_sub(1).and_then(|at| line.get(at))) {
            let words = text.trim_start_matches(sign);
            out.push(plain(&text[..text.len() - words.len()]));
            text = words;
        }
        let words = if ends(next) {
            text.trim_end_matches(sign)
        } else {
            text
        };
        out.push(Run {
            text: words.to_owned(),
            style: run.style.clone(),
        });
        out.push(plain(&text[words.len()..]));
    }
    joined(out)
}

/// One run for neighbours of one style, and none for no text. A blank has the
/// style of the text before it.
fn joined(line: Line) -> Line {
    let mut out: Line = Vec::with_capacity(line.len());
    for run in line {
        match out.last_mut() {
            _ if run.text.is_empty() => {}
            Some(last) if last.style == run.style => last.text.push_str(&run.text),
            _ => out.push(run),
        }
    }
    out
}

/// What a line says, for comparing. Marks do not reach over blanks at the
/// ends of their text.
fn told(line: Line) -> Line {
    let mut out = Line::new();
    for run in line {
        if run.style.code {
            out.push(run);
            continue;
        }
        let front = run.text.len() - run.text.trim_start_matches(' ').len();
        let end = run.text.trim_end_matches(' ').len().max(front);
        for (part, blank) in [
            (0..front, true),
            (front..end, false),
            (end..run.text.len(), true),
        ] {
            out.push(Run {
                text: run.text[part].to_owned(),
                style: if blank {
                    Style::default()
                } else {
                    run.style.clone()
                },
            });
        }
    }
    joined(out)
}

/// The line that is meant, with typed Markdown read.
fn meant(line: &[Run]) -> Option<Line> {
    let mut out = Line::new();
    for run in line {
        if run.style.markdown {
            let tree = markdown::to_mdast(&run.text, &typed_only()).ok()?;
            let mdast::Node::Paragraph(paragraph) = tree.children()?.first()? else {
                return None;
            };
            let style = Style {
                markdown: false,
                ..run.style.clone()
            };
            collect(&paragraph.children, &style, &run.text, &mut out)?;
        } else {
            out.push(run.clone());
        }
    }
    Some(told(joined(out)))
}

fn read_back(text: &str, level: u8) -> Option<Line> {
    let mut options = ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    let tree = markdown::to_mdast(text, &options).ok()?;
    let children = match tree.children()?.as_slice() {
        [mdast::Node::Paragraph(paragraph)] if level == 0 => &paragraph.children,
        [mdast::Node::Heading(heading)] if heading.depth == level => &heading.children,
        _ => return None,
    };
    let mut line = Line::new();
    collect(children, &Style::default(), text, &mut line)?;
    Some(told(joined(line)))
}

/// The runs of inline nodes. `None` for what no line of a clip can hold.
fn collect(nodes: &[mdast::Node], style: &Style, source: &str, out: &mut Line) -> Option<()> {
    let mut style = style.clone();
    for node in nodes {
        let at = node.position()?;
        let raw = source.get(at.start.offset..at.end.offset)?;
        let mut inner = style.clone();
        let (text, children) = match node {
            mdast::Node::Text(text) => (text.value.as_str(), None),
            mdast::Node::InlineCode(code) => {
                inner.code = true;
                (code.value.as_str(), None)
            }
            mdast::Node::Strong(_) => {
                inner.bold = true;
                ("", node.children())
            }
            mdast::Node::Emphasis(_) => {
                inner.italic = true;
                ("", node.children())
            }
            mdast::Node::Delete(_) => {
                inner.strike = true;
                ("", node.children())
            }
            // A bare address is text that happens to be a link.
            mdast::Node::Link(_) if !raw.starts_with(['[', '<']) => (raw, None),
            mdast::Node::Link(link) => {
                inner.link = Some(link.url.clone());
                ("", node.children())
            }
            mdast::Node::InlineMath(_) => {
                let before = source[..at.start.offset].chars().next_back();
                inner.markdown = formula::starts_with(&source[at.start.offset..], before).is_some();
                (raw, None)
            }
            mdast::Node::Html(html) if html.value == "<u>" && !style.underline => {
                style.underline = true;
                continue;
            }
            mdast::Node::Html(html) if html.value == "</u>" && style.underline => {
                style.underline = false;
                continue;
            }
            _ => return None,
        };
        match children {
            Some(children) => collect(children, &inner, source, out)?,
            None => out.push(Run {
                text: text.to_owned(),
                style: inner,
            }),
        }
    }
    Some(())
}

/// The rules for Markdown that was typed as text. Tags, entities and pictures
/// are what they look like.
fn typed_only() -> ParseOptions {
    let mut options = inline::options();
    let rules = &mut options.constructs;
    rules.autolink = false;
    rules.character_reference = false;
    rules.html_text = false;
    rules.label_start_image = false;
    options
}

/// Plain text with the Markdown in it set apart.
pub(super) fn inline_markdown(text: &str) -> Line {
    let plain = |text: &str| Run {
        text: text.to_owned(),
        style: Style::default(),
    };
    let whole = || vec![plain(text)];
    if !text.contains(['*', '_', '~', '`', '[', '$', '\\']) {
        return whole();
    }
    let Ok(tree) = markdown::to_mdast(text, &typed_only()) else {
        return whole();
    };
    let Some([mdast::Node::Paragraph(paragraph)]) = tree.children().map(Vec::as_slice) else {
        return whole();
    };
    let mut out = Line::new();
    let mut end = 0;
    for node in &paragraph.children {
        let Some(at) = node.position() else {
            return whole();
        };
        let (from, to) = (at.start.offset, at.end.offset);
        // Blanks at the ends of a paragraph are not in the tree. Nor is the
        // backslash of an escape that a text starts with.
        out.push(plain(text[end..from].trim_end_matches('\\')));
        end = to;
        out.push(match node {
            mdast::Node::Text(text) => plain(&text.value),
            mdast::Node::InlineMath(_)
                if formula::starts_with(&text[from..], text[..from].chars().next_back())
                    .is_none() =>
            {
                plain(&text[from..to])
            }
            _ => Run {
                text: text[from..to].to_owned(),
                style: Style {
                    markdown: true,
                    ..Style::default()
                },
            },
        });
    }
    out.push(plain(&text[end..]));
    joined(out)
}
