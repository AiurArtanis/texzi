//! From HTML to blocks and lines.
use super::{Block, Clip, Line, Marker, Run, Style, write::inline_markdown};
use html5ever::{parse_document, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Deeper markup is not read.
const DEPTH: usize = 256;

/// Elements whose content is no text of the document.
const UNREAD: [&str; 27] = [
    "area", "audio", "button", "canvas", "embed", "head", "iframe", "input", "link", "map", "math",
    "meta", "noscript", "object", "option", "script", "select", "source", "style", "svg",
    "template", "textarea", "title", "track", "video", "progress", "meter",
];

/// Elements that stand on lines of their own.
const SEPARATE: [&str; 30] = [
    "address",
    "article",
    "aside",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "header",
    "hgroup",
    "html",
    "legend",
    "main",
    "nav",
    "p",
    "section",
    "summary",
    "tbody",
    "td",
    "tfoot",
    "th",
    "tr",
];

impl Clip {
    /// `None` for HTML with the private data of this kind of editor, which has
    /// its own way in, and for markup that is nested too deep.
    pub fn read(html: &str) -> Option<Self> {
        // Windows puts a few lines of its own in front of the markup.
        let html = match html.find('<') {
            Some(start) if html.trim_start().starts_with("Version:") => &html[start..],
            _ => html,
        };
        let dom = parse_document(RcDom::default(), Default::default()).one(html);
        let mut open = vec![(dom.document.clone(), 0)];
        while let Some((node, depth)) = open.pop() {
            if depth > DEPTH || attribute(&node, "data-pm-slice").is_some() {
                return None;
            }
            let children = node.children.borrow();
            open.extend(children.iter().map(|child| (child.clone(), depth + 1)));
        }
        let body = find(&dom.document, "body").unwrap_or_else(|| dom.document.clone());
        let mut blocks = Reader::read(&body, &Style::default());
        let listing = is_listing(&body);
        if !listing {
            read_typed_markdown(&mut blocks);
        }
        Some(Self { blocks, listing })
    }
}

/// Unstyled text may be Markdown that was typed into the other program.
fn read_typed_markdown(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Paragraph(line) | Block::Heading(_, line) => {
                *line = std::mem::take(line)
                    .into_iter()
                    .flat_map(|run| {
                        if run.style == Style::default() {
                            inline_markdown(&run.text)
                        } else {
                            vec![run]
                        }
                    })
                    .collect();
            }
            Block::Quote(inner) | Block::Item(_, inner) | Block::Table(inner) => {
                read_typed_markdown(inner);
            }
            Block::Code { .. } | Block::Rule | Block::Picture => {}
        }
    }
}

fn name(node: &Handle) -> &str {
    match &node.data {
        NodeData::Element { name, .. } => &name.local,
        _ => "",
    }
}

fn attribute(node: &Handle, name: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    let attrs = attrs.borrow();
    let found = attrs.iter().find(|attr| &*attr.name.local == name)?;
    Some(found.value.trim().to_owned())
}

/// The value of a property in the element's own `style`.
fn css(node: &Handle, property: &str) -> Option<String> {
    let style = attribute(node, "style")?;
    style.split(';').rev().find_map(|part| {
        let (name, value) = part.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case(property)
            .then(|| value.trim().to_ascii_lowercase())
    })
}

fn find(node: &Handle, wanted: &str) -> Option<Handle> {
    if name(node) == wanted {
        return Some(node.clone());
    }
    let children = node.children.borrow();
    children.iter().find_map(|child| find(child, wanted))
}

/// A code viewer copies one preformatted element without naming it code.
fn is_listing(body: &Handle) -> bool {
    let children = body.children.borrow();
    let mut elements = children
        .iter()
        .filter(|child| matches!(child.data, NodeData::Element { .. }) && name(child) != "meta");
    let (Some(only), None) = (elements.next(), elements.next()) else {
        return false;
    };
    match name(only) {
        "pre" => !is_code(only),
        _ => css(only, "white-space").is_some_and(|value| value == "pre"),
    }
}

/// Blocks in the making, and the line that text goes into.
#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    line: Line,
}

impl Reader {
    fn read(node: &Handle, style: &Style) -> Vec<Block> {
        let mut reader = Self::default();
        reader.children(node, style);
        reader.end_line();
        reader.blocks
    }

    fn children(&mut self, node: &Handle, style: &Style) {
        for child in node.children.borrow().iter() {
            self.node(child, style);
        }
    }

    fn separate(&mut self, block: Block) {
        self.end_line();
        self.blocks.push(block);
    }

    fn node(&mut self, node: &Handle, style: &Style) {
        match &node.data {
            NodeData::Text { contents } => return self.text(&contents.borrow(), style),
            NodeData::Element { .. } => {}
            _ => return,
        }
        let name = name(node);
        if name == "img" {
            if is_picture(node) {
                self.separate(Block::Picture);
            }
            return;
        }
        if UNREAD.contains(&name) || is_hidden(node) {
            return;
        }
        match name {
            "br" => self.end_line(),
            "hr" => self.separate(Block::Rule),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end_line();
                let level = name.as_bytes()[1] - b'0';
                self.heading(level, Self::read(node, style));
            }
            "ul" | "menu" => self.list(node, style, false),
            "ol" => self.list(node, style, true),
            "li" => self.separate(item(node, style, Marker::Bullet)),
            "blockquote" => {
                let inner = Self::read(node, style);
                if !inner.is_empty() {
                    self.separate(Block::Quote(inner));
                }
            }
            "pre" if is_code(node) => self.separate(Block::Code {
                language: language(node),
                text: verbatim(node),
            }),
            "pre" => {
                self.end_line();
                for line in verbatim(node).split('\n') {
                    self.text(line, style);
                    self.end_line();
                }
            }
            "table" => self.separate(Block::Table(Self::read(node, style))),
            // Raised and lowered text would read as part of its base.
            "sup" | "sub" => {
                self.push("(", style);
                self.children(node, style);
                self.push(")", style);
            }
            "p" if word_level(node).is_some() => self.word_item(node, style),
            _ if SEPARATE.contains(&name) => {
                self.end_line();
                let mut inner = Self::read(node, style);
                if pixels(node).is_some_and(|size| size >= 20.0) {
                    for block in &mut inner {
                        if let Block::Paragraph(line) = block {
                            *block = Block::Heading(1, std::mem::take(line));
                        }
                    }
                }
                self.blocks.append(&mut inner);
            }
            _ => self.children(node, &styled(node, name, style)),
        }
    }

    fn push(&mut self, text: &str, style: &Style) {
        match self.line.last_mut() {
            Some(run) if run.style == *style => run.text.push_str(text),
            _ if text.is_empty() => {}
            _ => self.line.push(Run {
                text: text.to_owned(),
                style: style.clone(),
            }),
        }
    }

    /// Blanks between words count once. Hard ones are plain blanks here.
    fn text(&mut self, text: &str, style: &Style) {
        let mut blank = self.line.last().is_none_or(|run| run.text.ends_with(' '));
        let mut words = String::with_capacity(text.len());
        for ch in text.chars() {
            if !ch.is_ascii_whitespace() {
                words.push(if ch == '\u{a0}' { ' ' } else { ch });
            } else if !blank {
                words.push(' ');
            }
            blank = ch.is_ascii_whitespace();
        }
        self.push(&words, style);
    }

    /// A line without words is no paragraph.
    fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        while let Some(last) = line.last_mut() {
            last.text.truncate(last.text.trim_end_matches(' ').len());
            if !last.text.is_empty() {
                break;
            }
            line.pop();
        }
        while let Some(first) = line.first_mut() {
            first.text = first.text.trim_start_matches(' ').to_owned();
            if !first.text.is_empty() {
                break;
            }
            line.remove(0);
        }
        if !line.is_empty() {
            self.blocks.push(Block::Paragraph(line));
        }
    }

    /// A Markdown heading is one line. What has no line of its own follows it.
    fn heading(&mut self, level: u8, inner: Vec<Block>) {
        let mut heading = Self::default();
        let mut others = Vec::new();
        for block in inner {
            if let Block::Paragraph(line) | Block::Heading(_, line) = block {
                if !heading.line.is_empty() {
                    heading.push(" ", &Style::default());
                }
                for run in line {
                    heading.push(&run.text, &run.style);
                }
            } else {
                others.push(block);
            }
        }
        if !heading.line.is_empty() {
            self.blocks.push(Block::Heading(level, heading.line));
        }
        self.blocks.append(&mut others);
    }

    fn list(&mut self, list: &Handle, style: &Style, ordered: bool) {
        self.end_line();
        // The first item does not count on from a list before this one.
        let start = attribute(list, "start").and_then(|start| start.parse().ok());
        let mut first = Some(start.unwrap_or(1));
        let mut items: Vec<Block> = Vec::new();
        for child in list.children.borrow().iter() {
            match name(child) {
                "" => {}
                "li" => {
                    let own = attribute(child, "value").and_then(|value| value.parse().ok());
                    let first = first.take();
                    let number = own.or(first);
                    let marker = if ordered {
                        Marker::Number(number)
                    } else {
                        Marker::Bullet
                    };
                    items.push(item(child, style, marker));
                }
                // A list right inside a list belongs to the item before it.
                "ul" | "ol" => {
                    let mut inner = Self::default();
                    inner.list(child, style, name(child) == "ol");
                    match items.last_mut() {
                        Some(Block::Item(_, blocks)) => blocks.append(&mut inner.blocks),
                        _ => items.append(&mut inner.blocks),
                    }
                }
                _ => {
                    let mut inner = Self::default();
                    inner.node(child, style);
                    inner.end_line();
                    items.append(&mut inner.blocks);
                }
            }
        }
        self.blocks.append(&mut items);
    }

    /// Word writes the items of a list as paragraphs with a level.
    fn word_item(&mut self, node: &Handle, style: &Style) {
        self.end_line();
        let sign = word_marker(node).unwrap_or_default();
        let marker = match sign.strip_suffix(['.', ')', '、', '）']) {
            Some(number) => Marker::Number(number.parse().ok()),
            None => Marker::Bullet,
        };
        let item = item(node, style, marker);
        let mut list = &mut self.blocks;
        for _ in 1..word_level(node).unwrap_or(1) {
            if !matches!(list.last(), Some(Block::Item(..))) {
                break;
            }
            let Some(Block::Item(_, inner)) = list.last_mut() else {
                unreachable!()
            };
            list = inner;
        }
        list.push(item);
    }
}

fn item(node: &Handle, style: &Style, marker: Marker) -> Block {
    let marker = checkbox(node).map_or(marker, Marker::Task);
    Block::Item(marker, Reader::read(node, style))
}

/// The state of an item's own check box.
fn checkbox(item: &Handle) -> Option<bool> {
    fn input(node: &Handle) -> Option<bool> {
        node.children
            .borrow()
            .iter()
            .find_map(|child| match name(child) {
                "ul" | "ol" => None,
                "input" => attribute(child, "type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox"))
                    .then(|| attribute(child, "checked").is_some()),
                _ => input(child),
            })
    }
    match attribute(item, "data-list").as_deref() {
        Some("done") => Some(true),
        Some("check" | "undone" | "todo") => Some(false),
        _ => match attribute(item, "data-checked").as_deref() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => input(item),
        },
    }
}

fn word_level(node: &Handle) -> Option<usize> {
    css(node, "mso-list")?
        .split_whitespace()
        .find_map(|word| word.strip_prefix("level")?.parse().ok())
}

/// The sign in front of Word's item, which is not part of its text.
fn word_marker(node: &Handle) -> Option<String> {
    if is_word_marker(node) {
        return Some(verbatim(node).trim().to_owned());
    }
    node.children.borrow().iter().find_map(word_marker)
}

fn is_word_marker(node: &Handle) -> bool {
    css(node, "mso-list").is_some_and(|value| value == "ignore")
}

fn is_hidden(node: &Handle) -> bool {
    css(node, "display").is_some_and(|value| value.starts_with("none"))
        || css(node, "visibility").is_some_and(|value| value == "hidden")
        || is_word_marker(node)
}

fn is_picture(node: &Handle) -> bool {
    attribute(node, "src").is_some_and(|source| {
        let source = source.to_ascii_lowercase();
        ["http://", "https://", "data:image/", "file://"]
            .iter()
            .any(|scheme| source.starts_with(scheme))
    })
}

fn pixels(node: &Handle) -> Option<f32> {
    let size = css(node, "font-size")?;
    if let Some(points) = size.strip_suffix("pt") {
        return points.trim().parse().ok().map(|size: f32| size * 4.0 / 3.0);
    }
    size.strip_suffix("px")?.trim().parse().ok()
}

fn styled(node: &Handle, name: &str, style: &Style) -> Style {
    let mut style = style.clone();
    match name {
        "b" | "strong" => style.bold = true,
        "i" | "em" | "cite" | "dfn" | "var" => style.italic = true,
        "s" | "strike" | "del" => style.strike = true,
        "u" | "ins" => style.underline = true,
        "code" | "kbd" | "samp" | "tt" => style.code = true,
        "a" => {
            let link = attribute(node, "href").filter(|target| {
                let target = target.to_ascii_lowercase();
                ["http://", "https://", "mailto:", "ftp://"]
                    .iter()
                    .any(|scheme| target.starts_with(scheme))
            });
            style.link = link.or(style.link);
        }
        _ => {}
    }
    if let Some(weight) = css(node, "font-weight") {
        style.bold = match weight.as_str() {
            "bold" | "bolder" => true,
            "normal" | "lighter" => false,
            _ => weight
                .parse::<u32>()
                .map_or(style.bold, |weight| weight >= 700),
        };
    }
    if let Some(slant) = css(node, "font-style") {
        style.italic = slant.starts_with("italic") || slant.starts_with("oblique");
    }
    for property in ["text-decoration", "text-decoration-line"] {
        if let Some(lines) = css(node, property) {
            style.underline |= lines.contains("underline");
            style.strike |= lines.contains("line-through");
        }
    }
    // A link has its line already.
    style.underline &= style.link.is_none();
    style
}

/// Text with the line ends and blanks it has in the HTML.
fn verbatim(node: &Handle) -> String {
    fn collect(node: &Handle, text: &mut String) {
        match &node.data {
            NodeData::Text { contents } => {
                text.push_str(&contents.borrow().replace('\u{a0}', " "));
            }
            NodeData::Element { .. } if name(node) == "br" => text.push('\n'),
            NodeData::Element { .. } if UNREAD.contains(&name(node)) => {}
            NodeData::Element { .. } => {
                let line = matches!(name(node), "div" | "p" | "li" | "tr");
                if line && !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                for child in node.children.borrow().iter() {
                    collect(child, text);
                }
            }
            _ => {}
        }
    }
    let mut text = String::new();
    collect(node, &mut text);
    let text = text.replace("\r\n", "\n");
    text.strip_suffix('\n').unwrap_or(&text).to_owned()
}

fn is_code(pre: &Handle) -> bool {
    !language(pre).is_empty() || find(pre, "code").is_some()
}

/// The language that the element, its code or what is around it names.
fn language(pre: &Handle) -> String {
    let parent = pre.parent.take();
    let around = parent.as_ref().and_then(std::rc::Weak::upgrade);
    pre.parent.set(parent);
    let inside = pre.children.borrow();
    let named = |node: &Handle| {
        for key in ["data-lark-language", "data-lang", "data-language"] {
            if let Some(name) = attribute(node, key).filter(|name| !name.is_empty()) {
                return Some(name);
            }
        }
        let classes = attribute(node, "class")?;
        let classes: Vec<_> = classes.split_whitespace().collect();
        let after = |prefix| {
            let found = classes.iter().find_map(|class| class.strip_prefix(prefix));
            found.filter(|name| !name.is_empty()).map(str::to_owned)
        };
        let marked = ["language-", "lang-", "highlight-source-"]
            .into_iter()
            .find_map(after);
        let beside = || {
            let mut others = classes.iter().filter(|class| !class.starts_with("hljs"));
            others
                .next()
                .filter(|_| classes.contains(&"hljs"))
                .map(|class| (*class).to_owned())
        };
        marked.or_else(beside)
    };
    let code = inside.iter().filter(|child| name(child) == "code");
    let found = std::iter::once(pre)
        .chain(code)
        .chain(&around)
        .find_map(named);
    found
        .filter(|name| !name.contains(|ch: char| ch.is_whitespace() || ch == '`'))
        .unwrap_or_default()
}
