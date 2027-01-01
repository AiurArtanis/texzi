//! Structural Markdown editing on the source itself.
//!
//! Commands read one logical source (LF line endings) and answer with ordered
//! source edits. They never serialize a document: bytes outside the edits stay
//! as authored. Each command states the structure it intends; a candidate is
//! used only if an independent parse of the edited source has exactly that
//! structure, for this editor and for plain GFM readers.
use std::ops::Range;

mod boundary;
pub mod cell;
mod clip;
mod gap;
mod item;
mod paste;
mod rows;
mod span;
mod split;
#[cfg(test)]
mod tests;
pub mod tree;
mod verbatim;

pub use clip::{Clip, clip, has_line_alone, heading_at, heading_text};
pub use gap::{Gap, rows as blank_rows};
use paste::What;
use tree::{Dialect, Document, Kind, Spot};

/// A directed selection in UTF-8 byte offsets of the logical source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub anchor: usize,
    pub head: usize,
}

impl Caret {
    pub fn at(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn empty(self) -> bool {
        self.anchor == self.head
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings<'a> {
    /// The user's Tab width. New nesting uses at least this many columns and
    /// never fewer than Markdown needs for the parent marker.
    pub tab_width: usize,
    /// Starts of the blank lines that the view shows around the caret. Empty
    /// if it only shows what it always does.
    pub rows: &'a [usize],
    /// The caret's line has no text, but belongs to the paragraph around it. A
    /// soft break behind a text begins such a line.
    pub open_line: bool,
}

impl Default for Settings<'_> {
    fn default() -> Self {
        Self {
            tab_width: 2,
            rows: &[],
            open_line: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// A new paragraph or list item, or the exit from an empty item.
    Enter,
    /// A line break inside the current paragraph.
    SoftBreak,
    /// At a structural start only; characters are ordinary text edits.
    Backspace,
    /// At a structural end only.
    Delete,
    Indent,
    Outdent,
}

/// Ordered, disjoint edits of the original source and the caret after them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub edits: Vec<(Range<usize>, String)>,
    pub caret: Caret,
}

impl Plan {
    pub fn apply(&self, source: &str) -> String {
        splice(source, &self.edits)
    }

    /// This plan and another one for the text it leaves, as one.
    fn then(self, source: &str, next: Plan) -> Plan {
        #[derive(Clone)]
        enum Piece {
            Kept(Range<usize>),
            New(String),
        }
        let mut middle = Vec::new();
        let mut at = 0;
        for (range, text) in self.edits {
            middle.push(Piece::Kept(at..range.start));
            middle.push(Piece::New(text));
            at = range.end;
        }
        middle.push(Piece::Kept(at..source.len()));
        let slice = |wanted: Range<usize>| {
            let mut at = 0;
            let mut found = Vec::new();
            for piece in &middle {
                let len = match piece {
                    Piece::Kept(range) => range.len(),
                    Piece::New(text) => text.len(),
                };
                let (from, to) = (wanted.start.max(at), wanted.end.min(at + len));
                if from < to {
                    let (from, to) = (from - at, to - at);
                    found.push(match piece {
                        Piece::Kept(range) => Piece::Kept(range.start + from..range.start + to),
                        Piece::New(text) => Piece::New(text[from..to].to_owned()),
                    });
                }
                at += len;
            }
            found
        };
        let mut pieces = Vec::new();
        let mut at = 0;
        for (range, text) in next.edits {
            pieces.extend(slice(at..range.start));
            pieces.push(Piece::New(text));
            at = range.end;
        }
        pieces.extend(slice(at..usize::MAX));
        pieces.push(Piece::Kept(source.len()..source.len()));
        let mut edits = Vec::new();
        let (mut at, mut new) = (0, String::new());
        for piece in pieces {
            match piece {
                Piece::New(text) => new.push_str(&text),
                Piece::Kept(range) => {
                    if at < range.start || !new.is_empty() {
                        edits.push((at..range.start, std::mem::take(&mut new)));
                    }
                    at = range.end;
                }
            }
        }
        Plan {
            edits,
            caret: next.caret,
        }
    }

    /// Where the start of a line is afterwards, unless the line goes.
    pub fn line_after(&self, start: usize) -> Option<usize> {
        let mut at = start;
        for (range, text) in &self.edits {
            if range.start >= start {
                break;
            }
            if start <= range.end {
                return None;
            }
            at = at + text.len() - range.len();
        }
        Some(at)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Edit(Plan),
    /// The key selects a structure; the text is unchanged.
    Select(Caret),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decline {
    /// No structural rule applies here.
    NotMine,
    /// A rule applies, but this source has no edit that keeps the rest of the
    /// document intact. The text explains why and is shown to the user.
    Refused(&'static str),
}

pub type Reply = Result<Outcome, Decline>;

pub fn run(source: &str, caret: Caret, command: Command, settings: Settings) -> Reply {
    let range = caret.range();
    if source.get(range.clone()).is_none() {
        return Err(Decline::NotMine);
    }
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    match command {
        Command::Indent => {
            return item::indent(&doc, caret, settings)
                .map_err(|reason| span::object_or(&doc, &range, reason));
        }
        Command::Outdent => {
            return item::outdent(&doc, caret)
                .map_err(|reason| span::object_or(&doc, &range, reason));
        }
        Command::Backspace | Command::Delete if !caret.empty() => {
            return boundary::replace_blocks(&doc, range.clone(), None)
                .or_else(|reason| across(&doc, range, "", reason));
        }
        Command::Enter if !caret.empty() => {
            let gone = cleared(&doc, range)?;
            return followed(source, gone, |text, caret| {
                let settings = Settings {
                    rows: &[],
                    ..settings
                };
                run(text, caret, command, settings).or_else(|reason| {
                    let doc = Document::parse(text, Dialect::Editor).map_err(|_| reason)?;
                    split::heading(&doc, caret.head).map_err(|_| reason)
                })
            });
        }
        Command::SoftBreak if !caret.empty() => {
            if paste::empties_mark(&doc, &range) {
                return Err(Decline::NotMine);
            }
            let gone = paste::erase(&doc, range.clone()).or_else(|_| cleared(&doc, range))?;
            return followed(source, gone, |text, caret| {
                run(text, caret, command, Settings::default())
            });
        }
        Command::Enter | Command::Backspace
            if settings.open_line
                && let Ok(closed) = gap::close_line(&doc, range.start) =>
        {
            if command == Command::Backspace {
                return Ok(closed);
            }
            return followed(source, closed, |text, caret| {
                let settings = Settings {
                    rows: &[],
                    open_line: false,
                    ..settings
                };
                run(text, caret, command, settings)
            });
        }
        _ if !caret.empty() => return Err(Decline::NotMine),
        _ => {}
    }
    match (doc.spot(range.start).ok_or(Decline::NotMine)?, command) {
        (Spot::Leaf(leaf), Command::Enter) if doc.blocks[leaf].kind == Kind::Paragraph => {
            split::run(&doc, leaf, range.start)
        }
        // The rendered text divides the headings of the document itself.
        (Spot::Leaf(leaf), Command::Enter)
            if matches!(doc.blocks[leaf].kind, Kind::Heading { .. })
                && doc.blocks[leaf].parent != Some(0) =>
        {
            split::heading(&doc, range.start)
        }
        (Spot::Leaf(leaf), Command::SoftBreak)
            if matches!(
                doc.blocks[leaf].kind,
                Kind::Paragraph | Kind::Heading { .. } | Kind::Rule
            ) =>
        {
            split::soft_break(&doc, leaf, range.start)
        }
        (Spot::Leaf(leaf), Command::Enter) if doc.blocks[leaf].kind == Kind::Rule => {
            split::beside_rule(&doc, leaf, range.start)
        }
        (Spot::Leaf(leaf), Command::Backspace)
            if matches!(
                doc.blocks[leaf].kind,
                Kind::Paragraph | Kind::Heading { .. }
            ) =>
        {
            let reply = boundary::backspace(&doc, leaf, range.start);
            let free = reply == Err(Decline::NotMine);
            let reply = match reply {
                Err(_) if doc.blocks[leaf].kind == Kind::Paragraph => {
                    gap::before(&doc, leaf, range.start)
                }
                reply => reply,
            };
            match reply {
                Err(_) if free => span::join_behind_blanks(&doc, leaf, range.start, true),
                reply => reply,
            }
        }
        (Spot::Leaf(leaf), Command::Backspace) => boundary::backspace(&doc, leaf, range.start),
        (Spot::Leaf(leaf), Command::Delete)
            if matches!(
                doc.blocks[leaf].kind,
                Kind::Paragraph | Kind::Heading { .. }
            ) =>
        {
            let reply = gap::behind(&doc, leaf, range.start)
                .or_else(|_| boundary::delete(&doc, leaf, range.start));
            match reply {
                Err(Decline::NotMine) => span::join_behind_blanks(&doc, leaf, range.start, false),
                reply => reply,
            }
        }
        (Spot::Leaf(leaf), Command::Delete) => boundary::delete(&doc, leaf, range.start),
        (Spot::EmptyItem(item), Command::Enter) => item::leave_empty(&doc, item, true),
        (Spot::EmptyItem(item), Command::Backspace) => item::leave_empty(&doc, item, false),
        (Spot::Blank(_), Command::Enter) => gap::enter(&doc, range.start),
        (Spot::Blank(_), Command::SoftBreak) => gap::more(&doc, range.start),
        (Spot::Blank(_), Command::Backspace) => gap::backspace(&doc, range.start, settings.rows),
        (Spot::Blank(_), Command::Delete) => gap::delete(&doc, range.start, settings.rows),
        _ => Err(Decline::NotMine),
    }
}

/// Keys inside a block that is shown as it is written: code, HTML, a formula
/// or unknown syntax. `lines` are its lines without the markers around them.
pub fn run_verbatim(
    source: &str,
    lines: &[Range<usize>],
    caret: Caret,
    command: Command,
    settings: Settings,
) -> Reply {
    if source.get(caret.range()).is_none() {
        return Err(Decline::NotMine);
    }
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    if matches!(command, Command::Enter | Command::Indent | Command::Outdent)
        && doc.in_list_text(caret.head)
        && let Ok(reply) = run(source, caret, command, settings)
    {
        // A list that is only shown as it is written is still a list.
        return Ok(reply);
    }
    // And code in it is code. Its next line needs the markers of the item, which
    // the lines of the list do not tell.
    let own = match (doc.spot(caret.anchor), doc.spot(caret.head)) {
        (Some(Spot::Leaf(leaf)), Some(Spot::Leaf(other)))
            if leaf == other
                && command != Command::Delete
                && matches!(
                    doc.blocks[leaf].kind,
                    Kind::Code { .. } | Kind::Math | Kind::Html
                ) =>
        {
            Some(doc.region(leaf))
        }
        _ => None,
    };
    verbatim::run(&doc, own.as_deref().unwrap_or(lines), caret, command)
}

/// The content between the fences of such a block.
pub fn inside_fences(source: &str, lines: &[Range<usize>]) -> Range<usize> {
    verbatim::inside(source, lines)
}

/// A typed character that opens a code block, formula or comment, together
/// with what closes it again.
pub fn open_block(source: &str, at: usize, text: &str) -> Reply {
    if !source.is_char_boundary(at) {
        return Err(Decline::NotMine);
    }
    verbatim::open(source, at, text)
}

/// Text typed on a line without content.
pub fn type_on_blank(source: &str, at: usize, text: &str) -> Reply {
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    gap::type_text(&doc, at, text)
}

/// Text from elsewhere at the caret or over a selection. A single line goes on
/// in the line it lands in, whatever it would be alone.
pub fn paste(source: &str, caret: Caret, text: &str) -> Reply {
    insert(source, caret, text, What::Markdown)
}

/// The same for characters that were spelled so that they stay text. This is
/// not the way to write them if some of them would be a marker at this place.
pub fn paste_letters(source: &str, caret: Caret, text: &str) -> Reply {
    insert(source, caret, text, What::Letters)
}

/// The same for rendered content that was written as Markdown. Its markers are
/// no text, so a single heading or item gets a line of its own.
pub fn paste_blocks(source: &str, caret: Caret, markdown: &str) -> Reply {
    insert(source, caret, markdown, What::Blocks)
}

fn insert(source: &str, caret: Caret, text: &str, what: What) -> Reply {
    if source.get(caret.range()).is_none() {
        return Err(Decline::NotMine);
    }
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    match paste::run(&doc, caret, text, what) {
        Err(Decline::NotMine) if !caret.empty() => {
            let gone = across(&doc, caret.range(), "", Decline::NotMine)?;
            followed(source, gone, |source, caret| {
                insert(source, caret, text, what)
            })
        }
        reply => reply,
    }
}

/// A selection from one kind of container into another. The rendered text
/// joins what is in the same ones, so `otherwise` stands for that.
fn across(doc: &Document, range: Range<usize>, text: &str, otherwise: Decline) -> Reply {
    if otherwise != Decline::NotMine || text.contains('\n') {
        return Err(otherwise);
    }
    match span::alike(doc, &range) {
        Ok(true) => Err(otherwise),
        Ok(false) => span::replace(doc, range, text),
        Err(Decline::NotMine) => {
            let gone = span::beside_blank(doc, range)?;
            if text.is_empty() {
                return Ok(gone);
            }
            followed(doc.source, gone, |source, caret| {
                type_over(source, caret, text)
            })
        }
        Err(reason) => Err(reason),
    }
}

/// Deletes a selection over several blocks, whatever its ends are.
fn cleared(doc: &Document, range: Range<usize>) -> Reply {
    match span::replace(doc, range.clone(), "") {
        Err(Decline::NotMine) => span::beside_blank(doc, range),
        reply => reply,
    }
}

/// One plan for an edit and what the next command makes of its result.
fn followed(source: &str, first: Outcome, next: impl FnOnce(&str, Caret) -> Reply) -> Reply {
    let Outcome::Edit(first) = first else {
        return Err(Decline::NotMine);
    };
    let text = first.apply(source);
    match next(&text, first.caret)? {
        Outcome::Edit(next) => Ok(Outcome::Edit(first.then(source, next))),
        Outcome::Select(_) => Err(Decline::NotMine),
    }
}

/// Removes selected text of one block, as it is spelled.
pub fn erase(source: &str, range: Range<usize>) -> Reply {
    if range.is_empty() || source.get(range.clone()).is_none() {
        return Err(Decline::NotMine);
    }
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    paste::erase(&doc, range)
}

/// Backspace at the start of a text or Delete at its end: it becomes one with
/// the text beside it, whatever holds that. Only a quote opens first. For a
/// caret where neither a rule of [`run`] nor one of the rendered text applies.
pub fn join(source: &str, at: usize, backward: bool) -> Reply {
    if !source.is_char_boundary(at) {
        return Err(Decline::NotMine);
    }
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    match doc.spot(at) {
        Some(Spot::Leaf(leaf)) if backward => match boundary::open_quote(&doc, leaf, at) {
            Err(Decline::NotMine) => span::join(&doc, leaf, at, backward),
            reply => reply,
        },
        Some(Spot::Leaf(leaf)) => span::join(&doc, leaf, at, backward),
        _ => Err(Decline::NotMine),
    }
}

/// Removes a selection over several blocks and joins the text at its ends.
pub fn erase_across(source: &str, range: Range<usize>) -> Reply {
    if source.get(range.clone()).is_none() {
        return Err(Decline::NotMine);
    }
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    span::whole_items(&doc, &range).or_else(|_| cleared(&doc, range))
}

/// Text typed over a list that is selected as an object, markers included, or
/// over a selection from one kind of container into another.
pub fn type_over(source: &str, caret: Caret, text: &str) -> Reply {
    let doc = Document::parse(source, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    if caret.empty() {
        // What was selected left a line without text, or text around.
        return gap::type_text(&doc, caret.head, text).or_else(|_| {
            Ok(Outcome::Edit(Plan {
                edits: vec![(caret.range(), text.to_owned())],
                caret: Caret::at(caret.head + text.len()),
            }))
        });
    }
    boundary::replace_blocks(&doc, caret.range(), Some(text))
        .or_else(|reason| across(&doc, caret.range(), text, reason))
}

/// Whether the range is a complete list with its markers, rather than a
/// stretch of text.
pub fn covers_blocks(source: &str, range: Range<usize>) -> bool {
    Document::parse(source, Dialect::Editor)
        .is_ok_and(|doc| boundary::covered(&doc, &range).is_some())
}

fn splice(source: &str, edits: &[(Range<usize>, String)]) -> String {
    let mut text = String::with_capacity(source.len() + 16);
    let mut at = 0;
    for (range, new) in edits {
        text.push_str(&source[at..range.start]);
        text.push_str(new);
        at = range.end;
    }
    text.push_str(&source[at..]);
    text
}

/// Where a caret lands once a draft is applied.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// An original position. `after` puts it behind text inserted there.
    Kept { at: usize, after: bool },
    /// Inside the replacement of the numbered edit.
    Written { edit: usize, offset: usize },
}

/// One candidate edit. Edits are added in source order.
#[derive(Clone, Debug)]
struct Draft {
    edits: Vec<(Range<usize>, String)>,
    anchor: Place,
    head: Place,
}

impl Draft {
    fn new(place: Place) -> Self {
        Self {
            edits: Vec::new(),
            anchor: place,
            head: place,
        }
    }

    fn replace(&mut self, range: Range<usize>, text: impl Into<String>) {
        debug_assert!(self.edits.last().is_none_or(|(r, _)| r.end <= range.start));
        self.edits.push((range, text.into()));
    }

    fn resolve(&self, place: Place) -> usize {
        match place {
            Place::Written { edit, offset } => self.edits[..edit]
                .iter()
                .fold(self.edits[edit].0.start + offset, |at, (range, text)| {
                    at + text.len() - range.len()
                }),
            Place::Kept { at, after } => {
                let mut shift = 0isize;
                for (range, text) in &self.edits {
                    if at < range.start || at == range.start && !range.is_empty() && !after {
                        break;
                    }
                    if range.is_empty() && at == range.start {
                        if after {
                            shift += text.len() as isize;
                        }
                        continue;
                    }
                    if at < range.end {
                        // The position was replaced; its text now starts here.
                        return (range.start as isize + shift) as usize
                            + if after { text.len() } else { 0 };
                    }
                    shift += text.len() as isize - range.len() as isize;
                }
                (at as isize + shift) as usize
            }
        }
    }

    fn finish(self, source: &str) -> Plan {
        let caret = Caret {
            anchor: self.resolve(self.anchor),
            head: self.resolve(self.head),
        };
        let edits = trimmed(source, joined(self.edits));
        Plan { edits, caret }
    }
}

/// Names only the bytes that change. The Store keeps the authored line ending
/// and history origin of everything else.
fn trimmed(source: &str, edits: Vec<(Range<usize>, String)>) -> Vec<(Range<usize>, String)> {
    let edits = edits.into_iter().filter_map(|(range, text)| {
        let old = &source[range.clone()];
        let head = common(old.chars(), text.chars());
        let tail = common(old[head..].chars().rev(), text[head..].chars().rev());
        (head + tail < old.len().max(text.len())).then(|| {
            (
                range.start + head..range.end - tail,
                text[head..text.len() - tail].to_owned(),
            )
        })
    });
    edits.collect()
}

/// Edits that touch are one edit, so no byte position is named twice.
fn joined(edits: Vec<(Range<usize>, String)>) -> Vec<(Range<usize>, String)> {
    let mut joined: Vec<(Range<usize>, String)> = Vec::with_capacity(edits.len());
    for (range, text) in edits {
        match joined.last_mut() {
            Some((last, before)) if last.end == range.start => {
                last.end = range.end;
                before.push_str(&text);
            }
            _ => joined.push((range, text)),
        }
    }
    joined
}

fn common(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b)
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum()
}

/// The first draft whose edited source has the intended structure. Without a
/// reason, another handler may still know a way.
fn settle(
    doc: &Document,
    expected: &[rows::Row],
    drafts: impl IntoIterator<Item = Draft>,
    reason: Option<&'static str>,
) -> Reply {
    let strict = rows::readers_agree(doc);
    for draft in drafts {
        if draft.edits.is_empty() {
            continue;
        }
        if rows::holds(&splice(doc.source, &draft.edits), expected, strict) {
            return Ok(Outcome::Edit(draft.finish(doc.source)));
        }
    }
    Err(reason.map_or(Decline::NotMine, Decline::Refused))
}
