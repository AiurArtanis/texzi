//! Formulas between dollar signs. GFM leaves `$` to the application: a pair is
//! a formula when it stands free on both sides and does not read as an amount.
use markdown::{ParseOptions, mdast::Node};
use std::ops::Range;

/// What stands for an object, such as a finished formula, in the text of a
/// line.
pub const OBJECT: char = '\u{fffc}';

/// One pair with its dollar signs, and what is between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub range: Range<usize>,
    pub body: Range<usize>,
}

/// The TeX that a body stands for. A command may be written with its backslash
/// doubled, as other editors export it.
pub fn tex(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find(r"\\") {
        let behind = &rest[at + 2..];
        let command = behind.starts_with(|ch: char| ch.is_ascii_alphabetic());
        out.push_str(&rest[..at + if command { 1 } else { 0 }]);
        if command {
            rest = behind;
        } else {
            // One backslash at a time: three of them may end in a doubled one.
            out.push('\\');
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    out
}

/// `$5` is an amount, `$5+x$` is not.
fn amount(body: &str) -> bool {
    body.starts_with(|ch: char| ch.is_ascii_digit())
        && !body.contains(['\\', '=', '+', '/', '×', '÷'])
}

/// The pair of a formula that a text starts with, by what is on either side
/// of it in the line.
pub fn starts_with(text: &str, before: Option<char>) -> Option<Pair> {
    let free = |ch: Option<char>| {
        ch.is_none_or(|ch| {
            ch.is_whitespace()
                || ch.is_ascii_punctuation()
                || "，。；：！？、（）【】《》“”‘’".contains(ch)
        })
    };
    if !free(before) {
        return None;
    }
    ["$$", "$"].into_iter().find_map(|sign| {
        let rest = text.strip_prefix(sign)?;
        let body = &rest[..rest.find(sign)?];
        let after = rest[body.len() + sign.len()..].chars().next();
        let read = !body.starts_with(['$', ' '])
            && !body.trim().is_empty()
            && !(sign == "$" && amount(body))
            && after != Some('$')
            && free(after);
        read.then(|| Pair {
            range: 0..body.len() + 2 * sign.len(),
            body: sign.len()..sign.len() + body.len(),
        })
    })
}

/// Whether a text has a finished formula outside of its code.
pub fn is_in(text: &str) -> bool {
    fn any(node: &Node, text: &str) -> bool {
        let Some(at) = node.position().map(|at| at.start.offset..at.end.offset) else {
            return false;
        };
        match node {
            // A block of its own runs to the end of the text if it is not closed.
            Node::Math(_) => text[at]
                .trim_end()
                .rsplit_once('\n')
                .is_some_and(|(_, last)| last.trim().starts_with("$$")),
            Node::InlineMath(_) => {
                starts_with(&text[at.start..], text[..at.start].chars().next_back()).is_some()
            }
            _ => node
                .children()
                .into_iter()
                .flatten()
                .any(|node| any(node, text)),
        }
    }
    let mut options = ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    text.contains('$')
        && markdown::to_mdast(text, &options).is_ok_and(|tree| {
            tree.children()
                .into_iter()
                .flatten()
                .any(|node| any(node, text))
        })
}

/// While a line is typed only blanks and Chinese punctuation set a pair free.
fn typed(text: &str, open: usize, close: usize, sign: &str) -> Option<Pair> {
    let free = |ch: Option<char>| {
        ch.is_none_or(|ch| ch.is_whitespace() || "，。；：！？、）】》”’".contains(ch))
    };
    let body = open + sign.len()..close;
    let range = open..close + sign.len();
    let inner = text.get(body.clone())?;
    let read = !inner.trim().is_empty()
        && !inner.starts_with('$')
        && !inner.ends_with('$')
        && !inner.contains(OBJECT)
        && !(sign == "$" && amount(inner))
        && !text[..open].ends_with('$')
        && free(text[..open].chars().next_back())
        && free(text[range.end..].chars().next());
    read.then_some(Pair { range, body })
}

/// The pair whose last sign was typed right before the caret.
pub fn closed(text: &str, caret: usize) -> Option<Pair> {
    ["$$", "$"].into_iter().find_map(|sign| {
        let front = text.get(..caret)?.strip_suffix(sign)?;
        typed(text, front.rfind(sign)?, front.len(), sign)
    })
}

/// The pair around the caret, on one line.
pub fn around(text: &str, caret: usize) -> Option<Pair> {
    let (front, behind) = (text.get(..caret)?, text.get(caret..)?);
    let front = &front[front.rfind('\n').map_or(0, |at| at + 1)..];
    let behind = &behind[..behind.find('\n').unwrap_or(behind.len())];
    ["$$", "$"].into_iter().find_map(|sign| {
        let open = caret - front.len() + front.rfind(sign)?;
        let close = caret + behind.find(sign)?;
        typed(text, open, close, sign)
    })
}

#[cfg(test)]
mod tests {
    use super::{Pair, around, closed, is_in, starts_with, tex};

    #[test]
    fn a_doubled_backslash_is_one_before_a_command() {
        for (body, expected) in [
            (r"\\frac{a}{b}", r"\frac{a}{b}"),
            (r"\frac{a}{b}", r"\frac{a}{b}"),
            (r"a \\ b", r"a \\ b"),
            (r"a \\\\ b", r"a \\\\ b"),
            (r"\\\times", r"\\times"),
            ("普通 x", "普通 x"),
        ] {
            assert_eq!(tex(body), expected);
        }
    }

    #[test]
    fn a_pair_in_a_file_stands_free_and_is_no_amount() {
        let pair = |range, body| Some(Pair { range, body });
        assert_eq!(starts_with("$x$", None), pair(0..3, 1..2));
        assert_eq!(starts_with("$$x$$，后", Some('（')), pair(0..5, 2..3));
        assert_eq!(starts_with("$5+x$ ", Some(' ')), pair(0..5, 1..4));
        for (text, before) in [
            ("$5 和 $6", None),
            ("$ x$", None),
            ("$$ $$", None),
            ("$x$y", None),
            ("$x$", Some('a')),
            ("$x$$", None),
            ("$x", None),
            ("x$", None),
        ] {
            assert_eq!(starts_with(text, before), None, "{text}");
        }
    }

    #[test]
    fn a_text_has_a_formula_only_outside_of_code_and_if_it_is_closed() {
        for text in [
            "$$\nx\n$$",
            "> $$x$$",
            "存储。$1{,}000 / 30 = 33$。",
            "```\na\n```\n$x$",
        ] {
            assert!(is_in(text), "{text}");
        }
        for text in ["$$\nx", "costs $5", "```\n$x$\n```", "`$x$`", "x"] {
            assert!(!is_in(text), "{text}");
        }
    }

    #[test]
    fn a_typed_pair_closes_at_the_caret_or_when_it_is_left() {
        let text = "前 $x$";
        assert_eq!(closed(text, text.len()).unwrap().body, 5..6);
        assert_eq!(closed("$$x$$", 5).unwrap().range, 0..5);
        // The pair is only complete with both signs.
        assert_eq!(closed("$$x$", 4), None);
        assert_eq!(closed("$5 和$", "$5 和$".len()), None);
        assert_eq!(closed("a$x$", 4), None);
        assert_eq!(around("$x$ 后", 2).unwrap().range, 0..3);
        assert_eq!(around("$x$ 后", 0), None);
        assert_eq!(around("$x\ny$", 1), None);
        assert_eq!(around("$\u{fffc}$", 1), None);
    }
}
