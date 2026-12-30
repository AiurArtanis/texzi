//! Spaces between Chinese characters and Latin letters or digits. Kana and
//! hangul, punctuation and symbols are left as they are, and so are the
//! addresses that are written out in the text.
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

/// Web addresses run to the next blank, mail addresses to the end of their
/// domain.
fn addresses(text: &str) -> Vec<Range<usize>> {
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
    use super::gaps;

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
    fn one_piece_stays_together() {
        let text = "在a中b里";
        let piece = "在".len().."在a中b".len();
        let found = gaps(text, |left, right| piece.start <= left && right < piece.end);
        assert_eq!(found, [piece.start, piece.end]);
    }
}
