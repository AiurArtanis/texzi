//! limu 0.2.2 pairs tildes within comma-separated fields. With nested
//! arguments, only part of a type may have been converted to angle brackets.
//! Work on the placed member, never on the Markdown or generated XML.
use limu::scene::text::Span;

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.')
}

fn type_end(s: &str, level: usize, out: &mut String) -> Option<usize> {
    if level > 16 || !s.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None;
    }
    let mut rest = s.trim_start_matches(name_char);
    out.push_str(&s[..s.len() - rest.len()]);
    let starts_arg = |s: &str| {
        s.starts_with(['~', '<']) && s[1..].starts_with(|c: char| c.is_alphabetic() || c == '_')
    };
    if starts_arg(rest) {
        out.push('<');
        rest = &rest[1..];
        loop {
            let len = type_end(rest, level + 1, out)?;
            rest = &rest[len..];
            if rest.starts_with(['~', '>']) {
                out.push('>');
                rest = &rest[1..];
                break;
            }
            let next = rest.strip_prefix(',')?.trim_start();
            out.push_str(&rest[..rest.len() - next.len()]);
            rest = next;
        }
    }
    Some(s.len() - rest.len())
}

pub(super) fn restore(run: &mut Span, body: &str) {
    if run.icon.is_some() || !run.text.contains('~') {
        return;
    }
    let input = run.text.as_str();
    // Only consider an annotated type (including a method's normalized
    // return type). A package visibility '~' belongs to the member name.
    let mut fixed = String::new();
    let mut last = 0;
    for (colon, _) in input.match_indices(':') {
        let rest = input[colon + 1..].trim_start();
        let start = input.len() - rest.len();
        let mut replacement = String::new();
        let Some(len) = type_end(rest, 0, &mut replacement) else {
            continue;
        };
        let part = &rest[..len];
        let tail = rest[len..].trim_start();
        if !part.contains('~')
            || replacement.matches('<').count() < 2
            || !tail.is_empty() && !tail.starts_with([',', ')'])
            || body.contains(part) && part.contains(['<', '>'])
            || !body.contains(&part.replace(['<', '>'], "~"))
        {
            continue;
        }
        fixed.push_str(&input[last..start]);
        fixed.push_str(&replacement);
        last = start + len;
    }
    if last > 0 {
        fixed.push_str(&input[last..]);
        run.text = fixed;
    }
}
