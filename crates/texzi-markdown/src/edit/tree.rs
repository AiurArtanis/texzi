//! Block structure of one logical source, with the author's exact prefixes.
//!
//! Everything here is derived: byte ranges name the original text and are
//! recomputed after every edit. Lines end with LF because the Store owns the
//! physical line endings.
use markdown::{ParseOptions, mdast};
use std::ops::Range;

/// `Editor` also accepts the live, still empty child marker that the rich
/// reader shows while it is being typed. `Standard` is plain GFM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Editor,
    Standard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Root,
    Quote,
    List { ordered: bool },
    Item,
    Footnote,
    Paragraph,
    Heading { level: u8, setext: bool },
    Code { fenced: bool },
    Table,
    Math,
    Html,
    Rule,
    Definition,
    Frontmatter,
    Other,
}

impl Kind {
    pub fn is_container(self) -> bool {
        matches!(
            self,
            Self::Root | Self::Quote | Self::List { .. } | Self::Item | Self::Footnote
        )
    }
}

/// One authored list marker. Columns count from the physical line start and
/// expand tabs to the next multiple of four, as CommonMark does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Start of the physical line that holds the marker.
    pub line: usize,
    /// Start of the whitespace this item owns, after any quote markers or a
    /// parent marker on the same line.
    pub indent: usize,
    pub marker: Range<usize>,
    /// First byte after the padding and an optional task checkbox.
    pub body: usize,
    /// The state character between `[` and `]`.
    pub checkbox: Option<usize>,
    pub number: Option<u64>,
    pub marker_column: usize,
    pub content_column: usize,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: Kind,
    pub span: Range<usize>,
    pub parent: Option<usize>,
    pub item: Option<Item>,
    path: Vec<u32>,
}

pub struct Document<'a> {
    pub source: &'a str,
    pub blocks: Vec<Block>,
    root: mdast::Node,
}

/// Where a caret is, in terms of the structure it can edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// In the editable region of this leaf block.
    Leaf(usize),
    /// On the marker line of an item whose first line has no text.
    EmptyItem(usize),
    /// On a line without content. The block is its innermost container.
    Blank(usize),
}

pub fn options(dialect: Dialect, frontmatter: bool) -> ParseOptions {
    let mut options = ParseOptions::gfm();
    options.constructs.frontmatter = frontmatter;
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options.empty_child_marker = dialect == Dialect::Editor;
    options
}

/// Where the line of a position starts. A byte inside of a character is on the
/// line of that character, and one behind the text on the last line.
pub fn line_start(source: &str, at: usize) -> usize {
    let at = source.floor_char_boundary(at);
    source[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Where the line of a position ends, before its line feed.
pub fn line_end(source: &str, at: usize) -> usize {
    let at = source.floor_char_boundary(at);
    source[at..].find('\n').map_or(source.len(), |i| at + i)
}

pub(crate) fn is_blank(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t'))
}

fn space(byte: Option<&u8>) -> bool {
    matches!(byte, Some(b' ' | b'\t'))
}

/// The column of `at` on its physical line.
pub(crate) fn column(source: &str, at: usize) -> usize {
    advance(0, &source[line_start(source, at)..at])
}

pub(crate) fn advance(from: usize, text: &str) -> usize {
    text.chars().fold(from, |column, ch| match ch {
        '\t' => column + 4 - column % 4,
        _ => column + 1,
    })
}

impl<'a> Document<'a> {
    pub fn parse(source: &'a str, dialect: Dialect) -> Result<Self, String> {
        Self::read(source, options(dialect, true))
    }

    /// Complete top-level blocks from the middle of a document.
    pub fn fragment(source: &'a str) -> Result<Self, String> {
        Self::read(source, options(Dialect::Editor, false))
    }

    fn read(source: &'a str, options: ParseOptions) -> Result<Self, String> {
        let root = markdown::to_mdast(source, &options).map_err(|error| error.to_string())?;
        let mut document = Self {
            source,
            blocks: Vec::new(),
            root: mdast::Node::Root(mdast::Root {
                children: Vec::new(),
                position: None,
            }),
        };
        document.blocks.push(Block {
            kind: Kind::Root,
            span: 0..source.len(),
            parent: None,
            item: None,
            path: Vec::new(),
        });
        if let Some(children) = root.children() {
            for (i, child) in children.iter().enumerate() {
                document.collect(child, 0, false, vec![i as u32]);
            }
        }
        document.root = root;
        Ok(document)
    }

    fn collect(&mut self, node: &mdast::Node, parent: usize, ordered: bool, path: Vec<u32>) {
        let Some(position) = node.position() else {
            return;
        };
        let span = position.start.offset..position.end.offset;
        let raw = &self.source[span.clone()];
        let kind = match node {
            mdast::Node::Blockquote(_) => Kind::Quote,
            mdast::Node::List(list) => Kind::List {
                ordered: list.ordered,
            },
            mdast::Node::ListItem(_) => Kind::Item,
            mdast::Node::FootnoteDefinition(_) => Kind::Footnote,
            mdast::Node::Paragraph(_) => Kind::Paragraph,
            mdast::Node::Heading(heading) => Kind::Heading {
                level: heading.depth,
                setext: !raw.trim_start_matches([' ', '\t']).starts_with('#'),
            },
            mdast::Node::Code(_) => Kind::Code {
                // An indented block starts with its indentation.
                fenced: raw.starts_with(['`', '~']),
            },
            mdast::Node::Table(_) => Kind::Table,
            mdast::Node::Math(_) => Kind::Math,
            mdast::Node::Html(_) => Kind::Html,
            mdast::Node::ThematicBreak(_) => Kind::Rule,
            mdast::Node::Definition(_) => Kind::Definition,
            mdast::Node::Yaml(_) | mdast::Node::Toml(_) => Kind::Frontmatter,
            _ => Kind::Other,
        };
        let item = match node {
            mdast::Node::ListItem(item) => {
                self.item(parent, span.start, ordered, item.checked.is_some())
            }
            _ => None,
        };
        let index = self.blocks.len();
        self.blocks.push(Block {
            kind,
            span,
            parent: Some(parent),
            item,
            path: path.clone(),
        });
        if kind.is_container()
            && let Some(children) = node.children()
        {
            for (i, child) in children.iter().enumerate() {
                let mut path = path.clone();
                path.push(i as u32);
                self.collect(child, index, kind == Kind::List { ordered: true }, path);
            }
        }
    }

    fn item(&self, list: usize, at: usize, ordered: bool, task: bool) -> Option<Item> {
        let source = self.source.as_bytes();
        let mut marker = at;
        while space(source.get(marker)) {
            marker += 1;
        }
        let mut end = marker;
        let number = if ordered {
            while source.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            let number = self.source.get(marker..end)?.parse().ok()?;
            if !matches!(source.get(end), Some(b'.' | b')')) {
                return None;
            }
            Some(number)
        } else {
            matches!(source.get(end), Some(b'-' | b'+' | b'*')).then_some(())?;
            None
        };
        end += 1;
        let line = line_start(self.source, marker);
        // A quote marker or a parent marker can precede this item on its line.
        let mut indent = marker;
        while indent > line && space(source.get(indent - 1)) {
            indent -= 1;
        }
        if let Some(outer) = self
            .ancestors(list)
            .filter_map(|i| self.blocks[i].item.as_ref())
            .find(|outer| outer.line == line)
        {
            indent = indent.max(outer.body);
        } else if indent > line {
            // One space after `>` belongs to the quote.
            indent = (indent + usize::from(source.get(indent) == Some(&b' '))).min(marker);
        }
        let mut body = end;
        while space(source.get(body)) {
            body += 1;
        }
        let marker_column = column(self.source, marker);
        let after = column(self.source, end);
        let text = column(self.source, body);
        let empty = matches!(source.get(body), None | Some(b'\n'));
        let content_column = if empty || text - after > 4 || text == after {
            after + 1
        } else {
            text
        };
        let mut checkbox = None;
        if matches!(self.source.get(body..body + 3), Some("[ ]" | "[x]" | "[X]"))
            && (task
                || is_blank(&self.source[body + 3..line_end(self.source, body)])
                    && space(source.get(body + 3)))
        {
            checkbox = Some(body + 1);
            body += 3;
            while space(source.get(body)) {
                body += 1;
            }
        }
        Some(Item {
            line,
            indent,
            marker: marker..end,
            body,
            checkbox,
            number,
            marker_column,
            content_column,
        })
    }

    /// From the block itself outwards, ending at the root.
    pub fn ancestors(&self, block: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(block), |&i| self.blocks[i].parent)
    }

    pub fn children(&self, block: usize) -> impl Iterator<Item = usize> + '_ {
        (block + 1..self.blocks.len()).filter(move |&i| self.blocks[i].parent == Some(block))
    }

    pub fn within(&self, block: usize, ancestor: usize) -> bool {
        self.ancestors(block).any(|i| i == ancestor)
    }

    /// The innermost item that contains this block.
    pub fn item_of(&self, block: usize) -> Option<usize> {
        self.ancestors(block)
            .find(|&i| self.blocks[i].kind == Kind::Item)
    }

    pub fn head(&self, item: usize) -> Option<&Item> {
        self.blocks[item].item.as_ref()
    }

    /// The paragraph on the marker's own line.
    pub fn first_paragraph(&self, item: usize) -> Option<usize> {
        let head = self.head(item)?;
        let first = self.children(item).next()?;
        (self.blocks[first].kind == Kind::Paragraph
            && self.blocks[first].span.start <= line_end(self.source, head.marker.end)
            && !self.is_literal_checkbox(item, first))
        .then_some(first)
    }

    /// GFM reads `- [ ] ` as the text `[ ]`. It is still an empty task here.
    fn is_literal_checkbox(&self, item: usize, paragraph: usize) -> bool {
        self.head(item).is_some_and(|head| {
            head.checkbox
                .is_some_and(|at| at > self.blocks[paragraph].span.start)
                && is_blank(&self.source[head.body..line_end(self.source, head.body)])
        })
    }

    pub fn is_empty_item(&self, item: usize) -> bool {
        self.head(item)
            .is_some_and(|head| is_blank(&self.source[head.body..line_end(self.source, head.body)]))
            && self.first_paragraph(item).is_none()
    }

    /// Leaves in source order.
    pub fn leaves(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.blocks.len()).filter(|&i| {
            let block = &self.blocks[i];
            !block.kind.is_container()
                && !(block.kind == Kind::Paragraph
                    && block.parent.is_some_and(|p| {
                        self.blocks[p].kind == Kind::Item && self.is_literal_checkbox(p, i)
                    }))
        })
    }

    /// The end of the last physical line this block writes on, without its LF.
    pub fn last_line_end(&self, block: usize) -> usize {
        let mut end = self.blocks[block].span.end;
        let start = self.blocks[block].span.start;
        if let Some(end) = self.open_fence_end(block) {
            return end;
        }
        // Parser spans of containers may include trailing line endings.
        while end > start && self.source.as_bytes()[end - 1] == b'\n' {
            end -= 1;
        }
        let mut end = line_end(self.source, end);
        if let Some(head) = self.head(block) {
            end = end.max(line_end(self.source, head.marker.end));
        }
        for child in self.children(block) {
            end = end.max(self.last_line_end(child));
        }
        // A container never owns trailing blank lines.
        while end > start {
            let line = line_start(self.source, end);
            if line <= start || !self.blank_line(line) {
                break;
            }
            end = line - 1;
        }
        end
    }

    /// Where code ends that no second fence closes, if lines without text are
    /// at its end. They are code as well, as far as they have the markers of
    /// what holds it. The last line of a closed one has its fence.
    fn open_fence_end(&self, block: usize) -> Option<usize> {
        let code = &self.blocks[block];
        if code.kind != (Kind::Code { fenced: true }) {
            return None;
        }
        let (start, end) = (code.span.start, code.span.end);
        // The parser can stop in front of the last line or behind it.
        let above = self.source[..end].ends_with('\n').then(|| end - 1);
        [Some(end), above].into_iter().flatten().find_map(|at| {
            let line = line_start(self.source, at)..line_end(self.source, at);
            if line.start <= start || !self.blank_line(line.start) {
                return None;
            }
            let markers = self.continuation(block, line_start(self.source, start));
            let own = self.source[line.clone()].strip_prefix(markers.as_str())?;
            is_blank(own).then_some(line.end)
        })
    }

    /// End of the outer containers' prefix on the physical line at `line`,
    /// for a line inside `block`. Missing markers of a lazy line are skipped.
    pub fn prefix_end(&self, block: usize, line: usize) -> usize {
        let mut containers: Vec<_> = self.ancestors(block).skip(1).collect();
        containers.reverse();
        containers
            .into_iter()
            .fold(line, |at, container| self.prefix_of(container, line, at))
    }

    /// Where the prefix of one container ends on the line at `line`. Those of
    /// the containers around it end at `at`.
    pub(crate) fn prefix_of(&self, container: usize, line: usize, mut at: usize) -> usize {
        let source = self.source.as_bytes();
        let container = &self.blocks[container];
        match container.kind {
            Kind::Quote => {
                let mut next = at;
                while space(source.get(next)) {
                    next += 1;
                }
                if source.get(next) == Some(&b'>') {
                    at = next + 1;
                    if source.get(at) == Some(&b' ') {
                        at += 1;
                    }
                }
            }
            Kind::Item => {
                if let Some(head) = &container.item {
                    if head.line == line {
                        at = head.body;
                    } else {
                        while column(self.source, at) < head.content_column && space(source.get(at))
                        {
                            at += 1;
                        }
                    }
                }
            }
            Kind::Footnote if container.span.start >= line => {
                // `[^id]: ` opens the definition's first line.
                if let Some(colon) = self.source[container.span.start..].find("]:") {
                    at = container.span.start + colon + 2;
                    while space(source.get(at)) {
                        at += 1;
                    }
                }
            }
            Kind::Footnote => {
                while column(self.source, at) < 4 && space(source.get(at)) {
                    at += 1;
                }
            }
            _ => {}
        }
        at
    }

    /// The prefix a new physical line needs to stay in every container of
    /// `block`. Quote markers keep the spelling of the line at `line`.
    pub fn continuation(&self, block: usize, line: usize) -> String {
        let source = self.source.as_bytes();
        let mut containers: Vec<_> = self.ancestors(block).skip(1).collect();
        containers.reverse();
        let mut at = line;
        let mut prefix = String::new();
        for index in containers {
            let container = &self.blocks[index];
            match container.kind {
                Kind::Quote => {
                    let mut next = at;
                    while space(source.get(next)) {
                        next += 1;
                    }
                    if source.get(next) == Some(&b'>') {
                        let end = next + 1 + usize::from(source.get(next + 1) == Some(&b' '));
                        prefix.push_str(&self.source[at..end]);
                        at = end;
                    } else {
                        prefix.push_str("> ");
                    }
                }
                Kind::Item => {
                    let Some(head) = &container.item else {
                        continue;
                    };
                    let target = head.content_column;
                    if head.line == line {
                        // An outer item may already own part of this indentation.
                        let from = at.max(head.indent).min(head.marker.start);
                        prefix.push_str(&self.source[from..head.marker.start]);
                        let column = advance(0, &prefix);
                        prefix.push_str(&" ".repeat(target.saturating_sub(column)));
                        at = head.body;
                    } else {
                        let from = at;
                        while column(self.source, at) < target && space(source.get(at)) {
                            at += 1;
                        }
                        prefix.push_str(&self.source[from..at]);
                        let column = advance(0, &prefix);
                        prefix.push_str(&" ".repeat(target.saturating_sub(column)));
                    }
                }
                Kind::Footnote => prefix.push_str("    "),
                _ => {}
            }
        }
        prefix
    }

    /// Content ranges of a leaf, one per physical line. Container prefixes
    /// and the marker of an ATX heading are outside; trailing spaces are not.
    pub fn region(&self, block: usize) -> Vec<Range<usize>> {
        let leaf = &self.blocks[block];
        let verbatim = matches!(leaf.kind, Kind::Code { .. } | Kind::Math | Kind::Html);
        let last = self.last_line_end(block);
        let mut lines = Vec::new();
        let mut at = line_start(self.source, leaf.span.start);
        loop {
            let end = line_end(self.source, at);
            let mut start = self.prefix_end(block, at).min(end);
            if !verbatim {
                while start < end && space(self.source.as_bytes().get(start)) {
                    start += 1;
                }
            }
            if at <= leaf.span.start {
                start = start.max(leaf.span.start);
                if let Kind::Heading { setext: false, .. } = leaf.kind {
                    while self.source.as_bytes().get(start) == Some(&b'#') {
                        start += 1;
                    }
                    while start < end && space(self.source.as_bytes().get(start)) {
                        start += 1;
                    }
                }
            }
            lines.push(start..end);
            if end >= last {
                break;
            }
            at = end + 1;
        }
        if let Kind::Heading { setext: true, .. } = leaf.kind {
            // The underline is block syntax, not text.
            lines.pop();
        }
        lines
    }

    /// Where the text of a leaf ends, before the closing hashes of a heading.
    pub(crate) fn text_end(&self, leaf: usize) -> Option<usize> {
        let children = self.node(leaf)?.children()?;
        Some(children.last()?.position()?.end.offset)
    }

    /// Whether the physical line at `line` has no content besides quote markers.
    pub fn blank_line(&self, line: usize) -> bool {
        let text = &self.source[line..line_end(self.source, line)];
        text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'>'))
    }

    pub fn spot(&self, at: usize) -> Option<Spot> {
        let line = line_start(self.source, at);
        let end = line_end(self.source, at);
        // Markers are nested outwards on one line; the innermost is last.
        if let Some(item) = (0..self.blocks.len())
            .rev()
            .find(|&i| self.head(i).is_some_and(|head| head.line == line))
            && self.is_empty_item(item)
        {
            return Some(Spot::EmptyItem(item));
        }
        for leaf in self.leaves() {
            let first = line_start(self.source, self.blocks[leaf].span.start);
            if first <= line && end <= self.last_line_end(leaf) {
                return Some(Spot::Leaf(leaf));
            }
        }
        if !self.blank_line(line) {
            return None;
        }
        // Quote markers on the blank line say which quote it belongs to.
        let depth = self.source[line..end]
            .bytes()
            .filter(|&b| b == b'>')
            .count();
        let mut container = 0;
        let mut quotes = 0;
        while quotes < depth {
            let next = self.children(container).find(|&i| {
                self.blocks[i].kind.is_container()
                    && self.blocks[i].span.start <= end
                    && self.blocks[i].span.end >= line
            })?;
            quotes += usize::from(self.blocks[next].kind == Kind::Quote);
            container = next;
        }
        Some(Spot::Blank(container))
    }

    /// Whether the position is in the text of an item, or in an empty one.
    pub(crate) fn in_list_text(&self, at: usize) -> bool {
        match self.spot(at) {
            Some(Spot::EmptyItem(_)) => true,
            Some(Spot::Leaf(leaf)) => {
                self.blocks[leaf].kind == Kind::Paragraph && self.item_of(leaf).is_some()
            }
            _ => false,
        }
    }

    /// Marks around `at`, outermost first, as the byte ranges of the whole
    /// node and of its content. `None` if `at` is inside something that two
    /// paragraphs cannot share, such as a link target or raw HTML.
    pub fn inline_wrappers(
        &self,
        leaf: usize,
        at: usize,
    ) -> Option<Vec<(Range<usize>, Range<usize>)>> {
        if self.in_wiki_reference(at) {
            return None;
        }
        let mut node = self.node(leaf)?;
        let mut wrappers = Vec::new();
        'descend: while let Some(children) = node.children() {
            let html: Vec<_> = children
                .iter()
                .filter(|child| matches!(child, mdast::Node::Html(_)))
                .filter_map(|child| child.position())
                .collect();
            if let (Some(first), Some(last)) = (html.first(), html.last())
                && at > first.start.offset
                && at < last.end.offset
            {
                return None;
            }
            for child in children {
                let Some(position) = child.position() else {
                    continue;
                };
                let outer = position.start.offset..position.end.offset;
                if at <= outer.start || at >= outer.end {
                    continue;
                }
                let inner = match child {
                    mdast::Node::Text(_) => break 'descend,
                    mdast::Node::Strong(_) | mdast::Node::Emphasis(_) | mdast::Node::Delete(_) => {
                        let content = child.children()?;
                        content.first()?.position()?.start.offset
                            ..content.last()?.position()?.end.offset
                    }
                    mdast::Node::InlineCode(_) => {
                        let ticks = self.source[outer.clone()]
                            .bytes()
                            .take_while(|&b| b == b'`')
                            .count();
                        let (start, end) = (outer.start + ticks, outer.end - ticks);
                        // One space at each end belongs to the delimiters.
                        let raw = &self.source[start..end];
                        let padded =
                            raw.starts_with(' ') && raw.ends_with(' ') && !raw.trim().is_empty();
                        start + usize::from(padded)..end - usize::from(padded)
                    }
                    mdast::Node::Break(_) => break 'descend,
                    // A bare address is ordinary text to divide.
                    mdast::Node::Link(link)
                        if self.source[outer.clone()].ends_with(link.url.as_str()) =>
                    {
                        break 'descend;
                    }
                    _ => return None,
                };
                wrappers.push((outer, inner));
                node = child;
                continue 'descend;
            }
            break;
        }
        Some(wrappers)
    }

    /// `[[target|label]]` is one reference. The parser sees plain text.
    fn in_wiki_reference(&self, at: usize) -> bool {
        let line = line_start(self.source, at);
        let before = &self.source[line..at];
        let after = &self.source[at..line_end(self.source, at)];
        before
            .rfind("[[")
            .is_some_and(|open| !before[open..].contains("]]"))
            && after
                .find("]]")
                .is_some_and(|close| !after[..close].contains("[["))
    }

    /// The parsed node of a block, for language-specific readers.
    pub(crate) fn node(&self, block: usize) -> Option<&mdast::Node> {
        let mut node = &self.root;
        for &i in &self.blocks[block].path {
            node = node.children()?.get(i as usize)?;
        }
        Some(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Document<'_> {
        Document::parse(source, Dialect::Editor).unwrap()
    }

    #[test]
    fn item_columns_follow_tab_stops_quotes_and_a_parent_on_the_same_line() {
        for (source, item, indent, marker, body, columns) in [
            ("1. A\n\t1. B", 1, "\t", "1.", "B", (4, 7)),
            ("- A\n  - B", 1, "  ", "-", "B", (2, 4)),
            ("> - A\n>   - B", 1, "  ", "-", "B", (4, 6)),
            ("> - A", 0, "", "-", "A", (2, 4)),
            ("- - x", 1, "", "-", "x", (2, 4)),
            ("10) A", 0, "", "10)", "A", (0, 4)),
            ("-     code", 0, "", "-", "code", (0, 2)),
            ("- [x] done", 0, "", "-", "done", (0, 2)),
            ("- [ ] ", 0, "", "-", "", (0, 2)),
            ("- ", 0, "", "-", "", (0, 2)),
        ] {
            let doc = parse(source);
            let head = doc
                .blocks
                .iter()
                .filter_map(|b| b.item.as_ref())
                .nth(item)
                .unwrap_or_else(|| panic!("{source:?}"));
            assert_eq!(
                &source[head.indent..head.marker.start],
                indent,
                "{source:?}"
            );
            assert_eq!(&source[head.marker.clone()], marker, "{source:?}");
            assert!(source[head.body..].starts_with(body), "{source:?}");
            assert_eq!(
                (head.marker_column, head.content_column),
                columns,
                "{source:?}"
            );
        }
    }

    #[test]
    fn an_unclosed_fence_has_the_empty_lines_at_the_end_of_the_text() {
        for (source, lines) in [
            ("```\n", vec![0..3, 4..4]),
            ("```\nAB\n", vec![0..3, 4..6, 7..7]),
            (
                "P\n\n~~~\nAB\n  \n\n",
                vec![3..6, 7..9, 10..12, 13..13, 14..14],
            ),
            ("```\nAB", vec![0..3, 4..6]),
            ("```\n  AB\n  ", vec![0..3, 4..8, 9..11]),
            // In a quote or an item the markers say how far it goes.
            ("> ```\n> AB\n> ", vec![2..5, 8..10, 13..13]),
            ("> ```\n> AB\n> \n\nP", vec![2..5, 8..10, 13..13]),
            ("> ```\n> AB\n> \n> ", vec![2..5, 8..10, 13..13, 16..16]),
            ("> ```\n> ", vec![2..5, 8..8]),
            ("- ```\n  AB\n  ", vec![2..5, 8..10, 13..13]),
            ("> - ```\n>   AB\n>   ", vec![4..7, 12..14, 19..19]),
            ("- ```\n  AB\n\n", vec![2..5, 8..10]),
            // A closed one ends with its fence.
            ("```\nAB\n```\n\n", vec![0..3, 4..6, 7..10]),
            ("> ```\n> AB\n> ```\n> \n", vec![2..5, 8..10, 13..16]),
        ] {
            let doc = Document::parse(source, Dialect::Editor).unwrap();
            let is_code = |&leaf: &usize| matches!(doc.blocks[leaf].kind, Kind::Code { .. });
            let code = doc.leaves().find(is_code).unwrap();
            assert_eq!(doc.region(code), lines, "{source:?}");
            let at = lines.last().unwrap().start;
            assert_eq!(doc.spot(at), Some(Spot::Leaf(code)), "{source:?}");
        }
    }

    #[test]
    fn regions_exclude_container_prefixes_but_keep_trailing_spaces() {
        for (source, kind, expected) in [
            ("A  \nB", Kind::Paragraph, vec!["A  ", "B"]),
            ("> A\n> B ", Kind::Paragraph, vec!["A", "B "]),
            ("> A\nlazy", Kind::Paragraph, vec!["A", "lazy"]),
            ("- A\n  B", Kind::Paragraph, vec!["A", "B"]),
            ("1. A\n\n\ttwo", Kind::Paragraph, vec!["A"]),
            (
                "##  T ##",
                Kind::Heading {
                    level: 2,
                    setext: false,
                },
                vec!["T ##"],
            ),
            (
                "T\nU\n===",
                Kind::Heading {
                    level: 1,
                    setext: true,
                },
                vec!["T", "U"],
            ),
            (
                "> ```rs\n>  x\n> ```",
                Kind::Code { fenced: true },
                vec!["```rs", " x", "```"],
            ),
        ] {
            let doc = parse(source);
            let leaf = doc.leaves().find(|&i| doc.blocks[i].kind == kind).unwrap();
            let actual: Vec<_> = doc.region(leaf).into_iter().map(|r| &source[r]).collect();
            assert_eq!(actual, expected, "{source:?}");
        }
    }

    #[test]
    fn continuation_prefix_keeps_authored_quote_spelling_and_item_columns() {
        for (source, needle, expected) in [
            ("> A", "A", "> "),
            (">A", "A", ">"),
            ("> > A", "A", "> > "),
            ("- A", "A", "  "),
            ("12. A", "A", "    "),
            ("> 1. A", "A", ">    "),
            ("1. A\n\t1. B", "B", "\t   "),
            ("- > A", "A", "  > "),
        ] {
            let doc = parse(source);
            let at = source.find(needle).unwrap();
            let Some(Spot::Leaf(leaf)) = doc.spot(at) else {
                panic!("{source:?}");
            };
            assert_eq!(
                doc.continuation(leaf, line_start(source, at)),
                expected,
                "{source:?}"
            );
        }
    }

    #[test]
    fn spots_tell_text_empty_items_and_blank_lines_apart() {
        let source = "1. A\n2. \n\nP\n\n> q\n>\n> r";
        let doc = parse(source);
        let kind = |at: usize| match doc.spot(at) {
            Some(Spot::Leaf(i)) => format!("{:?}", doc.blocks[i].kind),
            Some(Spot::EmptyItem(_)) => "empty".into(),
            Some(Spot::Blank(i)) => format!("blank in {:?}", doc.blocks[i].kind),
            None => "none".into(),
        };
        assert_eq!(kind(4), "Paragraph");
        assert_eq!(kind(8), "empty");
        assert_eq!(kind(9), "blank in Root");
        assert_eq!(kind(source.find('P').unwrap()), "Paragraph");
        assert_eq!(kind(source.find(">\n").unwrap() + 1), "blank in Quote");
        let task = parse("- [ ] ");
        assert!(matches!(task.spot(6), Some(Spot::EmptyItem(_))));
    }
}
