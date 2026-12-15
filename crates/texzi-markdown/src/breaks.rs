//! Spell a break at an already mapped UTF-8 boundary. The caller supplies the
//! parser-owned block kind and verifies the complete result before committing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Break {
    Block,
    Hard,
}

impl Break {
    pub fn separator(self) -> &'static str {
        match self {
            Self::Block => "\n\n",
            Self::Hard => "\\\n",
        }
    }

    /// The original closing hashes or underline stay with the right half.
    /// Only duplicate the syntax needed to make the left/right halves headings.
    pub fn heading(self, raw: &str) -> Option<String> {
        let raw = raw.trim_end_matches(['\r', '\n']);
        if let Some((_, underline)) = raw.rsplit_once('\n') {
            let run = underline.trim_matches([' ', '\t']);
            if !run.is_empty() && (run.bytes().all(|c| c == b'=') || run.bytes().all(|c| c == b'-'))
            {
                return Some(match self {
                    Self::Block => format!("\n{underline}\n\n"),
                    Self::Hard => self.separator().to_owned(),
                });
            }
            return None;
        }
        if self == Self::Hard {
            return None;
        }
        let atx = raw.trim_start_matches(' ');
        let hashes = atx.bytes().take_while(|b| *b == b'#').count();
        if !(1..=6).contains(&hashes) || raw.len() - atx.len() > 3 {
            return None;
        }
        let body = atx[hashes..].trim_start_matches([' ', '\t']);
        if body.is_empty() || body.len() == atx.len() - hashes {
            return None;
        }
        Some(format!("\n\n{}", &raw[..raw.len() - body.len()]))
    }

    /// Repeat only explicit quote leaders. A lazy continuation or a list
    /// prefix is not evidence for the indentation of a new paragraph.
    pub fn quoted(self, line_before_caret: &str, depth: usize) -> Option<String> {
        if depth == 0 {
            return None;
        }
        let mut remaining = line_before_caret;
        for _ in 0..depth {
            let trimmed = remaining.trim_start_matches(' ');
            if remaining.len() - trimmed.len() > 3 {
                return None;
            }
            remaining = trimmed.strip_prefix('>')?;
            remaining = remaining.strip_prefix(' ').unwrap_or(remaining);
        }
        let prefix = &line_before_caret[..line_before_caret.len() - remaining.len()];
        Some(match self {
            Self::Hard => format!("\\\n{prefix}"),
            Self::Block => format!("\n{}\n{prefix}", prefix.trim_end_matches(' ')),
        })
    }

    /// Use the actual suffix of a parser-bound link, including titles, escapes,
    /// spacing and reference spelling. Do not infer a label-dependent target.
    pub fn link(self, suffix: &str) -> Option<String> {
        let dest = suffix.strip_prefix(']')?;
        if dest.contains(['\n', '\r'])
            || !(dest.starts_with('(') && dest.ends_with(')')
                || dest.starts_with('[') && dest.ends_with(']') && dest != "[]")
        {
            return None;
        }
        Some(format!("{suffix}{}[", self.separator()))
    }
}

#[cfg(test)]
mod tests {
    use super::Break::{Block, Hard};

    #[test]
    fn headings_preserve_author_spacing_and_do_not_continue_atx_as_prose() {
        assert_eq!(
            Block.heading("  ##\tTitle ###").as_deref(),
            Some("\n\n  ##\t")
        );
        assert_eq!(
            Block.heading("Title\n  ---   ").as_deref(),
            Some("\n  ---   \n\n")
        );
        assert_eq!(Hard.heading("Title\n===").as_deref(), Some("\\\n"));
        for invalid in ["# Title", "Title\n--- not a rule", "Title\n", "Title\n=-="] {
            assert_eq!(Hard.heading(invalid), None);
        }
        for invalid in ["#Title", "####### Title", "    # indented"] {
            assert_eq!(Block.heading(invalid), None);
        }
    }

    #[test]
    fn quote_and_link_candidates_need_explicit_source_evidence() {
        assert_eq!(Block.quoted(" > > ab", 2).as_deref(), Some("\n > >\n > > "));
        assert_eq!(Hard.quoted(">> ab", 2).as_deref(), Some("\\\n>> "));
        for lazy in ["no marker", "> one", "- > > nested"] {
            assert!(Hard.quoted(lazy, 2).is_none());
        }
        assert_eq!(Block.link("][ReF]").as_deref(), Some("][ReF]\n\n["));
        for unsupported in ["]", "][]", "](x\n'y')", ">"] {
            assert_eq!(Hard.link(unsupported), None);
        }
    }
}
