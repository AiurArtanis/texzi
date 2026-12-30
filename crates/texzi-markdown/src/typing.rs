//! What typed signs turn into: the leader of a line once a blank follows it,
//! and a pair of delimiters once its last sign is there.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leader {
    Bullet,
    Task,
    Ordered(u32),
    /// Levels one to six. More number signs are text.
    Heading(u8),
    Quote,
}

/// The sign that a Chinese input method writes in place of an ASCII one.
fn narrow(ch: char) -> char {
    match ch {
        '＃' => '#',
        '－' => '-',
        '＋' => '+',
        '＊' => '*',
        '＞' | '》' => '>',
        '｜' => '|',
        '．' | '。' => '.',
        '【' | '［' => '[',
        '】' | '］' => ']',
        _ => ch,
    }
}

/// The leader that is all of `text`: a line up to the blank that was typed.
pub fn leader(text: &str) -> Option<Leader> {
    let signs: String = text.chars().map(narrow).collect();
    Some(match signs.as_str() {
        "-" | "*" | "+" | "——" => Leader::Bullet,
        "[]" | "[ ]" => Leader::Task,
        ">" | "|" => Leader::Quote,
        _ if signs.bytes().all(|byte| byte == b'#') => Leader::Heading(
            u8::try_from(signs.len())
                .ok()
                .filter(|n| (1..=6).contains(n))?,
        ),
        _ => {
            let number = signs.strip_suffix('.')?;
            let digits = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
            Leader::Ordered(digits.then(|| number.parse().ok())??)
        }
    })
}

/// How Markdown writes a leader that was typed in another way. A bar stays,
/// since it starts a table row.
pub fn spelled(text: &str) -> Option<String> {
    let markdown = match leader(text)? {
        Leader::Bullet => text
            .chars()
            .map(narrow)
            .next()
            .filter(|&ch| ch != '—')
            .unwrap_or('-')
            .into(),
        Leader::Task => "- [ ]".into(),
        Leader::Ordered(_) => text.chars().map(narrow).collect(),
        Leader::Heading(level) => "#".repeat(level.into()),
        Leader::Quote if text.contains(['|', '｜']) => return None,
        Leader::Quote => ">".into(),
    };
    (markdown != text).then_some(markdown)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Underline,
    Code,
}

/// Text between two equal delimiters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    /// Where the opening delimiter starts.
    pub open: usize,
    /// The length of either delimiter.
    pub width: usize,
    pub styles: &'static [Style],
}

impl Pair {
    /// The text between the delimiters, if the closing one ends at `end`.
    pub fn inner(&self, end: usize) -> Range<usize> {
        self.open + self.width..end - self.width
    }
}

fn styles(sign: char, width: usize) -> Option<&'static [Style]> {
    use Style::*;
    Some(match (sign, width) {
        ('*' | '_', 3) => &[Bold, Italic],
        ('*' | '_', 2) => &[Bold],
        ('*' | '_', 1) => &[Italic],
        ('~', 2) => &[Strike],
        ('~', 1) => &[Underline],
        ('`', 1) => &[Code],
        _ => return None,
    })
}

/// The pair that ends with `before`, the text up to the caret with the sign
/// that was just typed. `next` is the character behind the caret. `takes`
/// refuses a pair around code, or around text that has its styles already.
pub fn pair(before: &str, next: Option<char>, takes: impl Fn(&Pair) -> bool) -> Option<Pair> {
    let sign = before.chars().next_back()?;
    let free = |ch: Option<char>| {
        ch.is_none_or(|ch| ch.is_whitespace() || "，。；：！？、）】》”’".contains(ch))
    };
    (1..=3).rev().find_map(|width| {
        let styles = styles(sign, width)?;
        let end = before.len().checked_sub(width)?;
        // Behind a short sign this may be inside a longer character.
        let mark = before.get(end..)?;
        if !mark.chars().all(|ch| ch == sign) {
            return None;
        }
        let open = before[..end].rfind(mark)?;
        let inner = &before[open + width..end];
        let left = before[..open].chars().next_back();
        // An underscore or a single tilde inside a word is text.
        let alone = sign == '_' || (sign == '~' && width == 1);
        let closes = !inner.is_empty()
            && !inner.starts_with(|ch: char| ch.is_whitespace() || ch == sign)
            && !inner.ends_with(sign)
            && left != Some(sign)
            && (!alone || free(left) && free(next));
        let pair = Pair {
            open,
            width,
            styles,
        };
        (closes && takes(&pair)).then_some(pair)
    })
}

#[cfg(test)]
mod tests {
    use super::{Leader, Style, leader, pair, spelled};

    #[test]
    fn a_line_leader_is_known_in_either_width() {
        for (text, expected, markdown) in [
            ("-", Leader::Bullet, None),
            ("＋", Leader::Bullet, Some("+")),
            ("——", Leader::Bullet, Some("-")),
            ("[]", Leader::Task, Some("- [ ]")),
            ("【】", Leader::Task, Some("- [ ]")),
            ("12.", Leader::Ordered(12), None),
            ("3。", Leader::Ordered(3), Some("3.")),
            ("######", Leader::Heading(6), None),
            ("＃＃", Leader::Heading(2), Some("##")),
            (">", Leader::Quote, None),
            ("》", Leader::Quote, Some(">")),
            ("|", Leader::Quote, None),
            ("｜", Leader::Quote, None),
        ] {
            assert_eq!(leader(text), Some(expected), "{text}");
            assert_eq!(spelled(text).as_deref(), markdown, "{text}");
        }
        for text in [
            "",
            "#######",
            "x",
            "1",
            ".",
            "a.",
            "- a",
            "99999999999.",
            "--",
        ] {
            assert_eq!(leader(text), None, "{text}");
        }
    }

    #[test]
    fn a_pair_needs_equal_ends_and_text_that_touches_the_first() {
        let find = |text: &str, next| pair(text, next, |_| true).map(|p| (p.open, p.width));
        assert_eq!(find("a **b**", None), Some((2, 2)));
        assert_eq!(find("a *b*", None), Some((2, 1)));
        assert_eq!(find("***b***", None), Some((0, 3)));
        assert_eq!(find("**犬*", None), None);
        assert_eq!(find("**犬**", None), Some((0, 2)));
        assert_eq!(find("*𠮷*", None), Some((0, 1)));
        assert_eq!(find("**b*", None), None);
        assert_eq!(find("** b**", None), None);
        assert_eq!(find("****", None), None);
        assert_eq!(find("~~b~~", Some('c')), Some((0, 2)));
        assert_eq!(find("`b`", Some('c')), Some((0, 1)));
        // Inside a word these are text.
        assert_eq!(find("a_b_", None), None);
        assert_eq!(find("_b_", Some('c')), None);
        assert_eq!(find("（中，_b_", Some('。')), Some(("（中，".len(), 1)));
        assert_eq!(find("~b~", Some('c')), None);
        // What is code or styled already takes no more of it.
        assert_eq!(pair("**b**", None, |p| p.styles != [Style::Bold]), None);
    }
}
