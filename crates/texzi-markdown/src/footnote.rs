//! How a footnote names itself: `[^id]` where it is used, `[^id]:` where its
//! text starts.

/// The name of the reference that a text starts with, and its length.
pub fn reference(text: &str) -> Option<(&str, usize)> {
    let name = text.strip_prefix("[^")?;
    let name = &name[..name.find(']')?];
    let plain = |ch: char| !ch.is_whitespace() && !matches!(ch, '[' | '^' | '\\');
    (!name.is_empty() && name.chars().all(plain)).then(|| (name, "[^]".len() + name.len()))
}

/// The name of the definition that a text starts with.
pub fn definition(text: &str) -> Option<&str> {
    let (name, length) = reference(text)?;
    text[length..].starts_with(':').then_some(name)
}

#[cfg(test)]
mod tests {
    use super::{definition, reference};

    #[test]
    fn a_name_has_no_blanks_brackets_or_escapes() {
        assert_eq!(reference("[^注1] 后文"), Some(("注1", 7)));
        assert_eq!(reference("[^a]: 正文"), Some(("a", 4)));
        for text in [
            "[^]", "[^a b]", "[^a[b]", "[^a^b]", "[^a\\]b]", "[^a", " [^a]",
        ] {
            assert_eq!(reference(text), None, "{text}");
        }
        assert_eq!(definition("[^a]: 正文"), Some("a"));
        assert_eq!(definition("[^a] : 正文"), None);
        assert_eq!(definition("[^a]"), None);
    }
}
