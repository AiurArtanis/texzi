//! Headings and their authored source offsets for the outline panel.
use markdown::mdast;
use std::ops::Range;

pub const MAX_BYTES: usize = 256 * 1024;
const MAX_ITEMS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineError {
    Limited,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub span: Range<usize>,
    pub content: usize,
    pub level: u8,
    pub parent: Option<usize>,
    pub depth: usize,
    pub branch: bool,
}

fn walk(root: &mdast::Node, mut visit: impl FnMut(&mdast::Node) -> bool) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if !visit(node) {
            break;
        }
        if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
}

fn heading_text(heading: &mdast::Heading, source: &str) -> (String, Option<usize>) {
    let mut title = String::new();
    let mut first = None;
    for child in &heading.children {
        walk(child, |node| {
            let (label, skip) = match node {
                mdast::Node::Text(node) => (node.value.as_str(), 0),
                mdast::Node::InlineCode(node) => {
                    let start = node.position.as_ref().map(|p| p.start.offset);
                    let skip = start
                        .and_then(|start| source.get(start..))
                        .map_or(0, |raw| raw.bytes().take_while(|&ch| ch == b'`').count());
                    (node.value.as_str(), skip)
                }
                mdast::Node::Image(node) => (node.alt.as_str(), 0),
                mdast::Node::Break(_) => (" ", 0),
                _ => return true,
            };
            if first.is_none() && !label.trim().is_empty() {
                first = node.position().map(|position| position.start.offset + skip);
            }
            title.push_str(label);
            true
        });
    }
    let caption = title
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (caption, first)
}

pub fn extract(source: &str) -> Result<(Vec<Entry>, bool), OutlineError> {
    if source.len() > MAX_BYTES {
        return Err(OutlineError::Limited);
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut truncated = false;
    let ast = super::parse(source, super::QueryDialect::Outline)
        .map_err(|_| OutlineError::Unavailable)?;
    let mut ancestors = Vec::<(u8, usize)>::new();
    walk(&ast, |node| {
        let mdast::Node::Heading(heading) = node else {
            return true;
        };
        let Some(pos) = &heading.position else {
            return true;
        };
        if entries.len() >= MAX_ITEMS {
            truncated = true;
            return false;
        }
        let (title, first) = heading_text(heading, source);
        while ancestors
            .last()
            .is_some_and(|(level, _)| *level >= heading.depth)
        {
            ancestors.pop();
        }
        let parent = ancestors.last().map(|(_, index)| *index);
        if let Some(index) = parent {
            entries[index].branch = true;
        }
        let span = pos.start.offset..pos.end.offset;
        let content = first.unwrap_or(span.start);
        ancestors.push((heading.depth, entries.len()));
        entries.push(Entry {
            title,
            span,
            content,
            level: heading.depth,
            parent,
            depth: ancestors.len() - 1,
            branch: false,
        });
        true
    });
    Ok((entries, truncated))
}
