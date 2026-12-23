//! Read-only snapshots use the same schema, link display and separators as
//! rich Find. No document path is bound here, so parsing never probes images.
use super::{Node, Projection, manager};
use std::sync::atomic::AtomicBool;

pub(crate) fn comparison_text(markdown: &str) -> Option<String> {
    // Find intentionally skips non-text atoms. Doing that for Compare could
    // silently make two unrelated documents appear identical.
    fn representable(node: &Node) -> bool {
        if node.is_atom() {
            return node.is_text() || node.ty().name() == "hardBreak";
        }
        (0..node.child_count()).all(|index| representable(node.child(index)))
    }

    let source = markdown
        .strip_prefix('\u{feff}')
        .unwrap_or(markdown)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let projection = Projection::parse(manager().schema(), source).ok()?;
    if projection
        .blocks
        .iter()
        .any(|b| b.opaque || b.frontmatter.is_some())
        || !representable(&projection.doc)
    {
        return None;
    }
    let text = crate::rich_owner::rendered_text(&projection.doc, &AtomicBool::new(false)).ok()?;
    Some(text.rope().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_comparison_matches_rich_find_without_resolving_destinations() {
        let raw = "\u{feff}## **中😀**\r\n\r\n[a &amp; b](https://example.invalid/hidden)\\\r\n`*code*`\r\r- e\u{301}\r- 第二行";
        let expected = "中😀\na & b\n*code*\ne\u{301}\n第二行";
        assert_eq!(comparison_text(raw).as_deref(), Some(expected));
        assert_eq!(
            comparison_text("中😀\n\na & b\n`*code*`\n\ne\u{301}\n第二行").as_deref(),
            Some(expected)
        );
        assert_eq!(
            comparison_text("|A|B|\n|---|---|\n|**C**|D|").as_deref(),
            Some("A\tB\nC\tD")
        );
        // The current rich reader parses the leading strong mark as
        // the start of another paragraph, leaving a literal pipe.
        assert_eq!(
            comparison_text("A|B\n---|---\n**C**|D").as_deref(),
            Some("A\tB\nC|D")
        );
        assert_eq!(comparison_text(""), Some(String::new()));
    }

    #[test]
    fn standalone_comparison_returns_none_instead_of_dropping_nontext_content() {
        for raw in [
            "before\n\n![alt](img.png)\n\nafter",
            "<!--author-->",
            "---\ntitle: Private\n---\nBody",
        ] {
            assert_eq!(comparison_text(raw), None, "{raw}");
        }
    }
}
