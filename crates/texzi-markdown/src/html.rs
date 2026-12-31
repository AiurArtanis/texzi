//! What another program copied as HTML, read as Markdown. Colours, sizes and
//! layout are left out. Tables and pictures have other ways into a document.
mod read;
mod write;

/// The content of a line, by its styles. A break in the HTML ends the line.
type Line = Vec<Run>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Run {
    text: String,
    style: Style,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Style {
    link: Option<String>,
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    /// Markdown that was typed into the other program stays as it is spelled.
    markdown: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Marker {
    Bullet,
    /// Without a number of its own an item counts on.
    Number(Option<u32>),
    Task(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Block {
    Paragraph(Line),
    Heading(u8, Line),
    Code {
        language: String,
        text: String,
    },
    Rule,
    Quote(Vec<Block>),
    /// Items next to each other make up a list.
    Item(Marker, Vec<Block>),
    Table(Vec<Block>),
    Picture,
}

/// The content of a clipboard's HTML.
#[derive(Debug)]
pub struct Clip {
    blocks: Vec<Block>,
    /// It is the listing of a code viewer, coloured line by line.
    listing: bool,
}

/// What the text of a clip runs through.
enum Piece<'a> {
    Line(&'a [Run]),
    Code(&'a str),
    Rule,
    Picture,
}

impl Clip {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Text that is no block of its own, such as a heading or a list.
    pub fn is_line(&self) -> bool {
        matches!(self.blocks.as_slice(), [Block::Paragraph(_)])
    }

    pub fn is_pictures(&self) -> bool {
        self.blocks.iter().all(|block| *block == Block::Picture)
    }

    /// Whether the HTML has nothing to add to the text beside it.
    pub fn restates(&self, text: &str) -> bool {
        let text = text.trim();
        if self.listing {
            let mut rest = text;
            return self.consume(&mut rest, &mut None) && rest.trim().is_empty();
        }
        let [Block::Paragraph(line)] = self.blocks.as_slice() else {
            return false;
        };
        let unstyled = |run: &Run| {
            let link = run.style.link.clone().filter(|link| link == text);
            let markdown = run.style.markdown;
            run.style
                == Style {
                    link,
                    markdown,
                    ..Style::default()
                }
        };
        line.iter().map(|run| run.text.as_str()).collect::<String>() == text
            && line.iter().all(unstyled)
    }

    /// Whether the text beside it goes on where the HTML ends. A program that
    /// cuts its HTML short would lose the rest.
    pub fn is_cut_short(&self, text: &str) -> bool {
        let mut rest = text;
        let mut link = None;
        if !self.consume(&mut rest, &mut link) || rest.len() == text.len() {
            return false;
        }
        let tail = rest.trim();
        // The text may repeat where the last link goes to.
        let repeats = |link: &str| {
            !link.is_empty()
                && (tail == link && rest.starts_with(char::is_whitespace)
                    || tail.strip_prefix('(').and_then(|t| t.strip_suffix(')')) == Some(link)
                    || tail.strip_prefix('<').and_then(|t| t.strip_suffix('>')) == Some(link))
        };
        !tail.is_empty() && !link.is_some_and(repeats)
    }

    /// Takes the clip's own characters off the front of `rest`. Blanks do not
    /// count. False where the two differ or cannot be compared.
    fn consume<'a>(&'a self, rest: &mut &str, link: &mut Option<&'a str>) -> bool {
        let whole = rest.len();
        pieces(&self.blocks).into_iter().all(|piece| {
            let mut take = |text: &str| {
                text.chars().filter(|ch| !ch.is_whitespace()).all(|ch| {
                    match rest.trim_start().strip_prefix(ch) {
                        Some(behind) => {
                            *rest = behind;
                            true
                        }
                        None => false,
                    }
                })
            };
            match piece {
                Piece::Picture => false,
                Piece::Code(text) => take(text),
                Piece::Line(line) => {
                    *link = line.last().and_then(|run| run.style.link.as_deref());
                    line.iter().all(|run| take(&run.text))
                }
                Piece::Rule => {
                    *link = None;
                    *rest = behind_rule(rest, rest.len() == whole);
                    true
                }
            }
        })
    }

    /// The clip in Markdown, with nested lists indented by `indent` blanks if
    /// that keeps them below their item. `None` if it has a table or a
    /// picture, or if Markdown cannot spell a line of it.
    pub fn markdown(&self, indent: usize) -> Option<String> {
        write::blocks(&self.blocks, indent)
    }
}

fn pieces(blocks: &[Block]) -> Vec<Piece<'_>> {
    blocks
        .iter()
        .flat_map(|block| match block {
            Block::Paragraph(line) | Block::Heading(_, line) => vec![Piece::Line(line)],
            Block::Code { text, .. } => vec![Piece::Code(text)],
            Block::Rule => vec![Piece::Rule],
            Block::Picture => vec![Piece::Picture],
            Block::Quote(inner) | Block::Item(_, inner) | Block::Table(inner) => pieces(inner),
        })
        .collect()
}

/// Text leaves a rule out or spells it in a line of its own.
fn behind_rule(rest: &str, at_start: bool) -> &str {
    let line = rest.trim_start();
    if !at_start && !rest[..rest.len() - line.len()].contains(['\r', '\n']) {
        return rest;
    }
    let end = line.find(['\r', '\n']).unwrap_or(line.len());
    let mut signs = line[..end].chars().filter(|ch| !matches!(ch, ' ' | '\t'));
    let sign = signs.next().filter(|ch| "-_*".contains(*ch));
    let is_rule = sign.is_some() && {
        let signs: Vec<_> = signs.collect();
        signs.len() >= 2 && signs.iter().all(|ch| Some(*ch) == sign)
    };
    if is_rule { &line[end..] } else { rest }
}

#[cfg(test)]
mod tests;
