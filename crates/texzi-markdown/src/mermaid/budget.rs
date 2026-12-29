//! Bound work on borrowed text. limu receives the exact authored body, including
//! line endings, blank lines and comments, so its source positions stay valid.
use super::Diagnostic;

pub(super) const MAX_STATEMENTS: usize = 128;
const MAX_SUBGRAPHS: usize = 16;

pub(super) fn preflight(body: &str) -> Result<&str, Diagnostic> {
    let mut statements = 0;
    let mut groups = 0;
    let mut header = None;
    // limu normalises lone CR as well as CRLF. An empty component costs nothing.
    for line in body.split(['\r', '\n']) {
        let s = line.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        // Directives can be embedded in apparent comments. Always inspect the
        // complete line and enforce physical limits before discounting it.
        if s.starts_with("---") || s.contains("%%{") || s.contains("@{") {
            return Err(Diagnostic::Unsafe);
        }
        if line.len() > 1024 || line.len() - s.len() > 64 {
            return Err(Diagnostic::TooLarge);
        }
        if s.is_empty() || s.starts_with("%%") {
            continue;
        }
        let first = *header.get_or_insert(s);
        let flowchart = first.starts_with("graph") || first.starts_with("flowchart");
        let outline = first.starts_with("mindmap");
        let quoted_labels = flowchart || first.starts_with("pie") || first.starts_with("C4");

        // A mindmap is an indented outline. In a flowchart a quoted label can
        // contain ';'. In a sequence message even a literal double quote can
        // be followed by a semicolon that really starts the next message.
        let mut quoted = false;
        for part in s.split(|c| {
            if quoted_labels && c == '"' {
                quoted = !quoted;
            }
            c == ';' && !quoted && !outline
        }) {
            let statement = part.trim_start();
            if statement.is_empty() {
                continue;
            }
            // Do not pass active CSS or author font metrics into limu layout.
            // Unknown paint properties are discarded from the typed scene.
            if let Some(css) = declarations(statement) {
                let css = css.to_ascii_lowercase();
                if [
                    "@import",
                    "javascript:",
                    "<script",
                    "<image",
                    "font-size",
                    "font-family",
                    "font-weight",
                    "font-style",
                    "/*",
                    "image-set",
                    "expression(",
                ]
                .iter()
                .any(|v| css.contains(v))
                    || css
                        .split("url")
                        .skip(1)
                        .any(|rest| rest.trim_start().starts_with('('))
                {
                    return Err(Diagnostic::Unsafe);
                }
            }
            statements += 1;
            if flowchart
                && statement.strip_prefix("subgraph").is_some_and(|rest| {
                    !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
            {
                groups += 1;
            }
            if statements > MAX_STATEMENTS || groups > MAX_SUBGRAPHS {
                return Err(Diagnostic::TooLarge);
            }
        }
    }
    if statements == 0 {
        return Err(Diagnostic::Invalid);
    }
    header.ok_or(Diagnostic::Invalid)
}

// A selector names a shape, not a CSS property or function. Only skip
// plain selectors; uncommon syntax still gets the full resource check.
fn declarations(statement: &str) -> Option<&str> {
    let call = statement.split(['(', ' ', '\t']).next()?;
    if ["updateElementStyle", "updateRelStyle"]
        .iter()
        .any(|s| call.eq_ignore_ascii_case(s))
    {
        return Some(statement);
    }
    let (kind, rest) = statement.split_once(char::is_whitespace)?;
    if ["classDef", "style", "linkStyle"]
        .iter()
        .any(|s| kind.eq_ignore_ascii_case(s))
    {
        let rest = rest.trim_start();
        if let Some((selector, declarations)) = rest.split_once(char::is_whitespace)
            && selector
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ','))
        {
            return Some(declarations);
        }
        return Some(rest);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic::*, preflight};

    #[test]
    fn configuration_and_physical_limits_apply_even_to_ignored_lines() {
        for line in [
            "%% ordinary %%{init: {}}%%",
            "%% @{x}",
            "  ---",
            "\u{feff}---",
        ] {
            assert_eq!(preflight(&format!("graph LR\r{line}\rA-->B")), Err(Unsafe));
        }
        for line in [
            " ".repeat(65),
            format!("%%{}", "a".repeat(1023)),
            "  ".repeat(512),
        ] {
            assert_eq!(preflight(&format!("graph LR\n{line}")), Err(TooLarge));
        }
        assert_eq!(preflight("\n%% only\n"), Err(Invalid));
        assert_eq!(
            preflight(&format!("mindmap\n  A{}", ";a".repeat(128))),
            Ok("mindmap")
        );
    }

    #[test]
    fn the_header_and_every_nonempty_statement_share_the_same_budget() {
        for separator in ["\n", "\r", "\r\n", ";", ";;"] {
            let mut body = format!("graph LR\n{}", format!("A-->B{separator}").repeat(127));
            assert!(preflight(&body).is_ok());
            body.push_str("A-->B");
            assert_eq!(preflight(&body), Err(TooLarge));
        }
        let groups = "subgraph X; A-->B; end;".repeat(16);
        assert!(preflight(&format!("graph LR;{groups}")).is_ok());
        assert_eq!(
            preflight(&format!("graph LR;{groups}subgraph Y")),
            Err(TooLarge)
        );
        assert_eq!(
            preflight(&format!("sequenceDiagram\n{}", "A->>B:\";".repeat(128))),
            Err(TooLarge)
        );
    }
}
