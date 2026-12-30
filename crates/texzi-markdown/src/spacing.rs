//! Spaces between Chinese characters and Latin letters or digits. Kana and
//! hangul, punctuation and symbols are left as they are, and so are the
//! addresses that are written out in the text.
use crate::{formula, inline};
use markdown::mdast::Node;
use std::ops::Range;

/// Unified ideographs, their extensions and the compatibility forms.
const HAN: [(u32, u32); 7] = [
    (0x3400, 0x4dbf),
    (0x4e00, 0x9fff),
    (0xf900, 0xfaff),
    (0x2_0000, 0x2_a6df),
    (0x2_a700, 0x2_ebef),
    (0x2_f800, 0x2_fa1f),
    (0x3_0000, 0x3_23af),
];

pub fn is_han(ch: char) -> bool {
    HAN.iter()
        .any(|&(first, last)| (first..=last).contains(&u32::from(ch)))
}

/// Whether a space belongs between two characters that touch.
pub fn wants_space(left: char, right: char) -> bool {
    (is_han(left) && right.is_ascii_alphanumeric())
        || (left.is_ascii_alphanumeric() && is_han(right))
}

/// Where a space goes, as the starts of the characters behind it. `joined`
/// names two characters, by their starts, that one piece holds together, such
/// as a code span or a link.
pub fn gaps(text: &str, joined: impl Fn(usize, usize) -> bool) -> Vec<usize> {
    let mut known: Option<Vec<Range<usize>>> = None;
    let behind = text.char_indices().skip(1);
    text.char_indices()
        .zip(behind)
        .filter(|&((left, a), (right, b))| {
            wants_space(a, b)
                && !joined(left, right)
                && !known
                    .get_or_insert_with(|| addresses(text))
                    .iter()
                    .any(|address| address.start <= left && right < address.end)
        })
        .map(|(_, (right, _))| right)
        .collect()
}

/// What is typed over a range of one line of Markdown, with the spaces that
/// belong in front of it and inside of it. `None` if it needs none. The text
/// behind it stays as it is.
pub fn typed(line: &str, over: Range<usize>, text: &str) -> Option<String> {
    let (front, behind) = (line.get(..over.start)?, line.get(over.end..)?);
    let first = text.chars().next()?;
    let inside = text
        .chars()
        .zip(text.chars().skip(1))
        .any(|(a, b)| wants_space(a, b));
    let touches = is_han(first) || first.is_ascii_alphanumeric();
    // Most keys are settled by the character in front. Behind markup it takes
    // a closer look.
    let settled = front.chars().next_back().is_none_or(|before| {
        before.is_alphanumeric() && !wants_space(before, first) || before.is_whitespace()
    });
    if !inside && (settled || !touches) || is_unfinished(front) {
        return None;
    }
    let before = shown_end(front);
    let next = behind.split(char::is_whitespace).next().unwrap_or_default();
    let shown = [before.as_str(), text, next].concat();
    let gaps: Vec<_> = gaps(&shown, |_, _| false)
        .into_iter()
        .filter_map(|gap| gap.checked_sub(before.len()))
        .filter(|gap| *gap < text.len())
        .collect();
    let line = [front, text, behind].concat();
    if gaps.is_empty() || is_in_piece(&line, over.start..over.start + text.len()) {
        return None;
    }
    let mut out = text.to_owned();
    for gap in gaps.into_iter().rev() {
        out.insert(gap, ' ');
    }
    Some(out)
}

/// Whether a link, a code span, a formula or a tag is still open. A space may
/// not belong into what it becomes.
fn is_unfinished(front: &str) -> bool {
    let open = |start: &str, end: &str| {
        front
            .rfind(start)
            .is_some_and(|at| !front[at + start.len()..].contains(end))
    };
    let signs = |sign: char| front.chars().filter(|ch| *ch == sign).count();
    let amounts = front
        .match_indices('$')
        .filter(|(at, _)| front[at + 1..].starts_with(|ch: char| ch.is_ascii_digit()))
        .count();
    let tag = front.rfind('<').is_some_and(|at| {
        let name = &front[at + 1..];
        !name.contains('>') && name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '/')
    });
    open("[[", "]]") || open("](", ")") || signs('`') % 2 == 1 || tag || {
        signs('$').saturating_sub(amounts) % 2 == 1
    }
}

/// What a reader sees last in the front part of a line, for its last word.
fn shown_end(front: &str) -> String {
    fn show(node: &Node, out: &mut String) {
        match node {
            Node::Text(text) => out.push_str(&text.value),
            Node::InlineCode(code) => out.push_str(&code.value),
            // The label or the target of a link between notes.
            _ if node.children().is_some() => {
                node.children()
                    .into_iter()
                    .flatten()
                    .for_each(|node| show(node, out));
            }
            Node::Html(html) if html.value.starts_with('<') => {}
            _ => out.push(formula::OBJECT),
        }
    }
    if front.ends_with(char::is_whitespace) {
        return " ".to_owned();
    }
    let front = front
        .strip_suffix("]]")
        .filter(|inside| inside.contains("[["))
        .unwrap_or(front);
    let mut out = String::new();
    if let Ok(tree) = markdown::to_mdast(front, &inline::options()) {
        show(&tree, &mut out);
    }
    out
}

/// Whether one piece of the line, such as a link or a code span, holds the
/// range and more on both sides.
fn is_in_piece(line: &str, range: Range<usize>) -> bool {
    fn holds(node: &Node, range: &Range<usize>) -> bool {
        let around = node
            .position()
            .is_some_and(|at| at.start.offset < range.start && range.end < at.end.offset);
        let piece = matches!(
            node,
            Node::Link(_)
                | Node::LinkReference(_)
                | Node::Image(_)
                | Node::ImageReference(_)
                | Node::FootnoteReference(_)
                | Node::InlineCode(_)
                | Node::InlineMath(_)
                | Node::Html(_)
        );
        around && piece
            || node
                .children()
                .into_iter()
                .flatten()
                .any(|node| holds(node, range))
    }
    markdown::to_mdast(line, &inline::options()).is_ok_and(|tree| holds(&tree, &range))
}

/// Web addresses run to the next blank, mail addresses to the end of their
/// domain.
pub(crate) fn addresses(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let raw = word.trim_end();
        let web = web_address(raw).unwrap_or(raw.len());
        found.extend(mail_addresses(&raw[..web]).map(|mail| at + mail.start..at + mail.end));
        if web < raw.len() {
            found.push(at + web..at + raw.len());
        }
        at += word.len();
    }
    found
}

fn web_address(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let starts = |rest: &[u8], name: &str| {
        rest.len() > name.len() && rest[..name.len()].eq_ignore_ascii_case(name.as_bytes())
    };
    (0..bytes.len()).find(|&at| {
        let inside = at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
        if inside || !bytes[at].is_ascii_alphabetic() {
            return false;
        }
        let rest = &bytes[at..];
        let scheme = rest
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(byte))
            .count();
        starts(rest, "www.") || starts(rest, "mailto:") || starts(&rest[scheme..], "://")
    })
}

fn mail_addresses(raw: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let run = |text: &mut dyn Iterator<Item = u8>, marks: &[u8]| {
        text.take_while(|byte| byte.is_ascii_alphanumeric() || marks.contains(byte))
            .count()
    };
    raw.match_indices('@').filter_map(move |(at, _)| {
        let name = run(&mut raw[..at].bytes().rev(), b"._%+-");
        let host = &raw[at + 1..];
        let host = &host[..run(&mut host.bytes(), b".-")];
        let end = host.rmatch_indices('.').find_map(|(dot, _)| {
            let last = run(&mut host[dot + 1..].bytes(), b"");
            let letters = host[dot + 1..]
                .bytes()
                .take_while(u8::is_ascii_alphabetic)
                .count();
            (dot > 0 && last > 0 && letters >= 2).then_some(dot + 1 + letters)
        })?;
        (name > 0).then(|| at - name..at + 1 + end)
    })
}

#[cfg(test)]
mod tests {
    use super::{gaps, typed};

    fn spaced(text: &str) -> String {
        let mut out = text.to_owned();
        for at in gaps(text, |_, _| false).into_iter().rev() {
            out.insert(at, ' ');
        }
        out
    }

    #[test]
    fn a_space_goes_between_chinese_and_latin_text_only() {
        for (text, expected) in [
            ("我用Rust写了2个工具", "我用 Rust 写了 2 个工具"),
            ("版本v1.2发布", "版本 v1.2 发布"),
            ("𠀀a豈b", "𠀀 a 豈 b"),
            // Blanks, punctuation and symbols already part them.
            ("中 a，b。中", "中 a，b。中"),
            ("（a）中", "（a）中"),
            ("50%的", "50%的"),
            // Other scripts have their own habits.
            ("かなabc한글abc", "かなabc한글abc"),
            ("", ""),
        ] {
            assert_eq!(spaced(text), expected);
            assert_eq!(spaced(expected), expected, "once is enough");
        }
    }

    #[test]
    fn addresses_are_not_split() {
        for (text, expected) in [
            (
                "见https://例子.cn/路径a中 b中",
                "见 https://例子.cn/路径a中 b 中",
            ),
            ("看WWW.a.cn/文章b", "看 WWW.a.cn/文章b"),
            ("写给mailto:李a@b.cn吧", "写给 mailto:李a@b.cn吧"),
            ("写给a.b@c-d.com吧", "写给 a.b@c-d.com 吧"),
            // Neither a scheme inside a word nor a lone sign is an address.
            ("中_www.a中", "中_www.a 中"),
            ("a@中b", "a@中 b"),
        ] {
            assert_eq!(spaced(text), expected);
        }
    }

    #[test]
    fn typed_text_gets_its_spaces_as_it_goes_in() {
        for (line, text, expected) in [
            ("中|", "A", "中 A"),
            ("- 用|。", "A", "- 用 A。"),
            ("A|文", "中", "A 中文"),
            ("|中", "A", "A中"),
            ("中 |", "A", "中 A"),
            ("", "用Rust写", "用 Rust 写"),
            // What was there before is not touched.
            ("错A 中|", "A", "错A 中 A"),
            // The mark or the code is between the two, not part of them.
            ("**A中|文**", "B", "**A中 B文**"),
            ("**A中**|", "B", "**A中** B"),
            ("`code`|", "中", "`code` 中"),
            ("&#20013;|", "A", "&#20013; A"),
            ("[[页面]]|", "A", "[[页面]] A"),
            // One piece stays together, finished or not.
            ("[a|z](<x> 'T')", "中", "[a中z](<x> 'T')"),
            ("`a|z`", "中", "`a中z`"),
            ("`a|", "中", "`a中"),
            ("[[a|", "中", "[[a中"),
            ("[a](./中|", "b", "[a](./中b"),
            ("$a|$", "中", "$a中$"),
            ("<b title=中|>", "a", "<b title=中a>"),
            ("https://abc/a|z", "中", "https://abc/a中z"),
            ("花了 $5 买中|", "A", "花了 $5 买中 A"),
        ] {
            let at = line.find('|').unwrap_or(0);
            let line = line.replacen('|', "", 1);
            let written = typed(&line, at..at, text).unwrap_or_else(|| text.to_owned());
            assert_eq!([&line[..at], &written, &line[at..]].concat(), expected);
        }
        let over = "中".len().."中旧字".len();
        assert_eq!(typed("中旧字外", over, "A").as_deref(), Some(" A"));
    }

    #[test]
    fn one_piece_stays_together() {
        let text = "在a中b里";
        let piece = "在".len().."在a中b".len();
        let found = gaps(text, |left, right| piece.start <= left && right < piece.end);
        assert_eq!(found, [piece.start, piece.end]);
    }
}
