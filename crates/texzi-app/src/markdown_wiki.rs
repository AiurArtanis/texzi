//! Authored wiki links in an editable Markdown document. All offsets are UTF-8
//! bytes in the source that produced the index. Only activation examines disk.
use markdown::{ParseOptions, mdast::Node};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WikiDestination {
    Current,
    File(PathBuf),
    ExternalPdf(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WikiError {
    UnsavedDocument,
    UnsupportedTarget,
    FileUnavailable,
}

#[path = "markdown_wiki/pdf.rs"]
mod pdf;
pub(crate) use pdf::{markdown_pdf_path, resolve_relative_pdf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WikiLink {
    pub source: Range<usize>,
    authored: String,
    // Relative to the inside of [[...]]. The GFM table reader consumes the
    // backslash escaping a cell pipe before handing the text to Quiet.
    target_end: usize,
    label_start: Option<usize>,
}

impl WikiLink {
    pub(crate) fn authored(&self) -> &str {
        &self.authored
    }

    fn inside(&self) -> &str {
        &self.authored[2..self.authored.len() - 2]
    }

    pub(crate) fn label(&self) -> &str {
        &self.inside()[self.label_start.unwrap_or(0)..]
    }

    pub(crate) fn label_source(&self) -> Range<usize> {
        self.source.start + 2 + self.label_start.unwrap_or(0)..self.source.end - 2
    }

    pub(crate) fn authored_target(&self) -> &str {
        &self.inside()[..self.target_end]
    }

    pub(crate) fn has_alias(&self) -> bool {
        self.label_start.is_some()
    }

    fn parts(&self) -> (&str, &str) {
        quiet_core::markdown::wiki_parts(&self.inside()[..self.target_end])
    }

    pub(crate) fn heading(&self) -> Option<&str> {
        let heading = self.parts().1;
        (!heading.is_empty()).then_some(heading)
    }

    /// Resolve only the authored path below the current document's directory.
    /// A similarly named file under a different root is never a substitute.
    pub(crate) fn destination(&self, current: Option<&Path>) -> Result<WikiDestination, WikiError> {
        let name = self.parts().0;
        if name.is_empty() {
            return Ok(WikiDestination::Current);
        }
        if pdf::has_pdf_extension(Path::new(name)) {
            // Wiki targets are authored filenames, not URL-encoded Markdown destinations.
            return resolve_relative_pdf(current, self.authored_target())
                .map(WikiDestination::ExternalPdf);
        }
        let name = name.strip_prefix("./").unwrap_or(name);
        if !name.split('/').all(local_page_name) {
            return Err(WikiError::UnsupportedTarget);
        }
        let current = current.ok_or(WikiError::UnsavedDocument)?;
        let dir = current.parent().ok_or(WikiError::UnsavedDocument)?;
        let mut name = name.to_owned();
        if !is_markdown(Path::new(&name)) {
            name.push_str(".md");
        }
        let candidate = dir.join(name);
        if candidate == current {
            return Ok(WikiDestination::Current);
        }
        let file = fs::canonicalize(candidate).map_err(|_| WikiError::FileUnavailable)?;
        let parent = fs::canonicalize(dir).map_err(|_| WikiError::FileUnavailable)?;
        if !file.starts_with(&parent) || !is_markdown(&file) || !file.is_file() {
            return Err(WikiError::UnsupportedTarget);
        }
        if fs::canonicalize(current).is_ok_and(|source| source == file) {
            Ok(WikiDestination::Current)
        } else {
            Ok(WikiDestination::File(file))
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

pub(crate) fn local_page_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return false;
    }
    // Windows resolves these to devices, even when the name has an extension.
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

#[derive(Default)]
pub(crate) struct WikiIndex {
    links: Vec<WikiLink>,
    headings: Vec<(String, usize)>,
}

impl WikiIndex {
    /// Build lazily for the current editable revision. Callers with a matching
    /// Markdown AST can use from_ast to share the source parse.
    pub(crate) fn new(source: &str) -> Self {
        let mut options = ParseOptions::gfm();
        options.constructs.frontmatter = true;
        options.constructs.math_flow = true;
        options.constructs.math_text = true;
        markdown::to_mdast(source, &options)
            .map(|root| Self::from_ast(source, &root))
            .unwrap_or_default()
    }

    pub(crate) fn from_ast(source: &str, root: &Node) -> Self {
        let mut index = Self::default();
        index.collect(source, root, false);
        index
    }

    pub(crate) fn links(&self) -> &[WikiLink] {
        &self.links
    }

    pub(crate) fn link_at(&self, byte: usize) -> Option<&WikiLink> {
        let index = self.links.partition_point(|hit| hit.source.end <= byte);
        self.links
            .get(index)
            .filter(|hit| hit.source.contains(&byte))
    }

    /// First actual heading, using Quiet's case and ASCII-space/dash rule.
    /// Returns a source byte within the heading's content.
    pub(crate) fn heading(&self, name: &str) -> Option<usize> {
        let key = name.trim().to_lowercase();
        self.headings.iter().find_map(|(label, byte)| {
            (label == &key || label.replace(' ', "-") == key).then_some(*byte)
        })
    }

    fn collect(&mut self, source: &str, node: &Node, in_cell: bool) {
        match node {
            Node::Text(text) => {
                if let Some(p) = &text.position
                    && let Some(raw) = source.get(p.start.offset..p.end.offset)
                {
                    self.collect_text(source, raw, p.start.offset, in_cell);
                }
                return;
            }
            Node::Link(_) | Node::LinkReference(_) | Node::FootnoteDefinition(_) => return,
            Node::Heading(_) => {
                let label = node.to_string().trim().to_lowercase();
                if !label.is_empty()
                    && let Some(start) = first_text_start(node)
                {
                    self.headings.push((label, start));
                }
            }
            _ => {}
        }
        if let Some(children) = node.children() {
            let in_cell = in_cell || matches!(node, Node::TableCell(_));
            for child in children {
                self.collect(source, child, in_cell);
            }
        }
    }

    fn collect_text(&mut self, source: &str, raw: &str, base: usize, in_cell: bool) {
        let mut from = 0;
        while let Some(offset) = raw[from..].find("[[") {
            let start = from + offset;
            from = start + 2;
            // The parser can start its Text span after the consumed escape.
            let prefix = &source.as_bytes()[..base + start];
            if prefix.last() == Some(&b'!')
                || prefix.iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
            {
                continue;
            }
            let Some(end) = raw[from..].find(['[', ']', '\n', '\r']) else {
                break;
            };
            let close = from + end;
            if !raw[close..].starts_with("]]") {
                // In "[[[Page]]", typing the first '[' immediately before a
                // link leaves its existing opener at the second byte.
                if raw.as_bytes()[close] == b'[' && close == from {
                    from = start + 1;
                }
                continue;
            }
            let inside = &raw[from..close];
            let label_pipe = inside.find('|');
            let mut target_end = label_pipe.unwrap_or(inside.len());
            if in_cell && label_pipe.is_some() && inside[..target_end].ends_with('\\') {
                target_end -= 1;
            }
            if inside[..target_end].trim().is_empty()
                || label_pipe == Some(inside.len().saturating_sub(1))
            {
                continue;
            }
            from = close + 2;
            self.links.push(WikiLink {
                source: base + start..base + from,
                authored: raw[start..from].to_owned(),
                target_end,
                label_start: label_pipe.map(|p| p + 1),
            });
        }
    }
}

fn first_text_start(node: &Node) -> Option<usize> {
    match node {
        Node::Text(_) | Node::InlineCode(_) | Node::InlineMath(_) => {
            node.position().map(|p| p.start.offset)
        }
        _ => node.children()?.iter().find_map(first_text_start),
    }
}

#[cfg(test)]
#[path = "markdown_wiki/tests.rs"]
mod tests;
