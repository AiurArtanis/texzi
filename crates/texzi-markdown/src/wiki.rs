//! Index authored Wiki text and headings. Resolving a target is a host operation.
use markdown::mdast::Node;
use std::{collections::HashMap, ops::Range};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WikiLink {
    pub source: Range<usize>,
    authored: String,
    // Relative to the inside of [[...]]. The GFM table reader consumes the
    // backslash escaping a cell pipe before handing the text to Quiet.
    target_end: usize,
    label_start: Option<usize>,
}

impl WikiLink {
    pub fn authored(&self) -> &str {
        &self.authored
    }

    fn inside(&self) -> &str {
        &self.authored[2..self.authored.len() - 2]
    }

    pub fn label(&self) -> &str {
        &self.inside()[self.label_start.unwrap_or(0)..]
    }

    pub fn label_source(&self) -> Range<usize> {
        self.source.start + 2 + self.label_start.unwrap_or(0)..self.source.end - 2
    }

    pub fn authored_target(&self) -> &str {
        &self.inside()[..self.target_end]
    }

    pub fn has_alias(&self) -> bool {
        self.label_start.is_some()
    }
}

/// The page of a target and the heading in it. Of nested headings the last one
/// counts, and a block mark (`#^id`) names no heading.
pub fn target_parts(target: &str) -> (&str, &str) {
    let target = target.split('|').next().unwrap_or_default();
    let (page, anchors) = target.split_once('#').unwrap_or((target, ""));
    let heading = anchors.rsplit('#').next().unwrap_or_default().trim();
    let heading = if heading.starts_with('^') {
        ""
    } else {
        heading
    };
    (page.trim(), heading)
}

#[derive(Default)]
pub struct WikiIndex {
    links: Vec<WikiLink>,
    headings: HashMap<String, usize>,
}

impl WikiIndex {
    /// Build lazily for the current editable revision. Callers with a matching
    /// Markdown AST can use from_ast to share the source parse.
    pub fn new(source: &str) -> Self {
        super::parse(source, super::QueryDialect::Wiki)
            .map(|root| Self::from_ast(source, &root))
            .unwrap_or_default()
    }

    pub fn from_ast(source: &str, root: &Node) -> Self {
        let mut index = Self::default();
        index.collect(source, root, false);
        index
    }

    pub fn links(&self) -> &[WikiLink] {
        &self.links
    }

    pub fn link_at(&self, byte: usize) -> Option<&WikiLink> {
        let index = self.links.partition_point(|hit| hit.source.end <= byte);
        self.links
            .get(index)
            .filter(|hit| hit.source.contains(&byte))
    }

    /// First actual heading, using Quiet's case and ASCII-space/dash rule.
    /// Returns a source byte within the heading's content.
    pub fn heading(&self, name: &str) -> Option<usize> {
        let key = name.trim().to_lowercase();
        self.headings.get(&key).copied()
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
                    // A generated slug can shadow a later literal heading.
                    if label.contains(' ') {
                        self.headings
                            .entry(label.replace(' ', "-"))
                            .or_insert(start);
                    }
                    self.headings.entry(label).or_insert(start);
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
mod tests {
    use super::target_parts;

    #[test]
    fn a_target_names_a_page_and_a_heading() {
        for (target, parts) in [
            ("Page", ("Page", "")),
            ("Page|别名", ("Page", "")),
            ("Page#Outer#Inner|a", ("Page", "Inner")),
            ("Page#^block", ("Page", "")),
            ("#Here", ("", "Here")),
            ("a/b/Page ", ("a/b/Page", "")),
        ] {
            assert_eq!(target_parts(target), parts, "{target}");
        }
    }
}
