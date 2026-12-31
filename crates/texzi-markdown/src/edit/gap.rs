//! Lines without content between blocks, and what is typed there.
use super::{
    Caret, Decline, Draft, Outcome, Place, Plan, Reply, rows,
    rows::Row,
    tree::{Document, Kind, Spot, is_blank, line_end, line_start},
};
use std::ops::Range;

/// Which of some consecutive blank lines the ordinary display gives a row of
/// its own. The one beside a block only sets it apart. Of the others two make
/// one empty paragraph, as in every earlier version, and so does one left over
/// above a block. The end of a file often has a line end too many.
pub fn rows(lines: usize, above: bool, below: bool) -> Vec<usize> {
    let first = usize::from(above);
    let end = lines.saturating_sub(usize::from(below));
    let mut rows: Vec<_> = (first..end).step_by(2).collect();
    if above && below && lines == 2 {
        rows.push(0);
    } else if below && end > first && (end - first).is_multiple_of(2) {
        rows.push(end - 1);
    }
    rows
}

/// The blank lines around a caret, as far as they are in the same quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    /// What each line holds behind its quote markers.
    pub lines: Vec<Range<usize>>,
    /// The line with the caret.
    pub current: usize,
    /// The end of the line above and the start of the line below, if any.
    pub above: Option<usize>,
    pub below: Option<usize>,
    /// Between blocks of the document itself, not inside a quote or list.
    top: bool,
}

impl Gap {
    pub fn at(doc: &Document, at: usize) -> Option<Self> {
        let Some(Spot::Blank(container)) = doc.spot(at) else {
            return None;
        };
        let source = doc.source;
        let depth = quotes(source, line_start(source, at));
        let same = |line: usize| doc.blank_line(line) && quotes(source, line) == depth;
        let mut lines = vec![content(source, line_start(source, at))];
        let mut above = None;
        let mut line = line_start(source, at);
        while line > 0 {
            let before = line_start(source, line - 1);
            if !same(before) || !matches!(doc.spot(before), Some(Spot::Blank(_))) {
                above = (quotes(source, before) >= depth).then_some(line - 1);
                break;
            }
            lines.insert(0, content(source, before));
            line = before;
        }
        let current = lines.len() - 1;
        let mut below = None;
        let mut end = line_end(source, at);
        while end < source.len() {
            let next = end + 1;
            if !same(next) || !matches!(doc.spot(next), Some(Spot::Blank(_))) {
                below = (quotes(source, next) >= depth).then_some(next);
                break;
            }
            lines.push(content(source, next));
            end = line_end(source, next);
        }
        Some(Self {
            lines,
            current,
            above,
            below,
            top: doc.blocks[container].kind == Kind::Root,
        })
    }

    /// The lines a view shows. `kept` names the starts of those it already
    /// shows; without any it has the ordinary ones. The caret's line always
    /// has a row, so that each Enter adds one and each Backspace takes one.
    pub fn shown(&self, kept: &[usize]) -> Vec<usize> {
        let index = |at: &usize| self.lines.iter().position(|line| line.start == *at);
        let kept: Option<Vec<_>> = kept.iter().map(index).collect();
        let mut shown = kept
            .filter(|kept| !kept.is_empty())
            .unwrap_or_else(|| self.ordinary());
        shown.push(self.current);
        shown.sort_unstable();
        shown.dedup();
        shown
    }

    /// The rows this display starts with when the caret comes here.
    fn ordinary(&self) -> Vec<usize> {
        let (above, below) = (self.above.is_some(), self.below.is_some());
        if !self.top || above && below && self.lines.len() == 2 {
            // One of two lines is to spare: the one with the caret.
            return Vec::new();
        }
        rows(self.lines.len(), above, below)
    }

    fn start(&self) -> usize {
        self.lines[self.current].start
    }

    /// The lines that go with a row when it goes: the row itself and those
    /// without one between it and `other`, the text or row it joins.
    fn between(&self, source: &str, shown: &[usize]) -> Option<Range<usize>> {
        let end = self.lines[self.current].end;
        if let Some(&row) = shown.iter().rfind(|&&row| row < self.current) {
            return Some(self.lines[row].end..end);
        }
        let above = self.above?;
        let last = self.lines.len() - 1;
        if self.current == 0 || self.lines[0].is_empty() {
            return Some(above..end);
        }
        // An authored separator keeps its spaces. Take what Enter wrote behind it.
        let gone = last.min(2);
        Some(match self.lines.get(gone + 1) {
            Some(next) => line_start(source, self.lines[1].start)..line_start(source, next.start),
            None => match self.below {
                Some(below) => line_start(source, self.lines[1].start)..below,
                None => self.lines[0].end..self.lines[gone].end,
            },
        })
    }
}

/// Whether only quote markers and indentation are in front of a block.
pub(super) fn markers_only(prefix: &str) -> bool {
    prefix.bytes().all(|b| matches!(b, b' ' | b'\t' | b'>'))
}

/// Quote markers in front of a line's content.
fn quotes(source: &str, line: usize) -> usize {
    source[line..line_end(source, line)]
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'>'))
        .filter(|&b| b == b'>')
        .count()
}

/// Behind the last quote marker and the one space that belongs to it.
pub(super) fn content(source: &str, line: usize) -> Range<usize> {
    let end = line_end(source, line);
    let start = source[line..end].rfind('>').map_or(line, |at| {
        let at = line + at + 1;
        at + usize::from(source.as_bytes().get(at) == Some(&b' '))
    });
    start..end
}

/// The markers of the line at `line`, ready for text behind them.
fn prefix(source: &str, line: usize) -> String {
    let own = &source[line..content(source, line).start];
    if own.ends_with('>') {
        format!("{own} ")
    } else {
        own.to_owned()
    }
}

/// Enter where nothing follows in a quote leaves it: its lines without text
/// lose the marker. Anywhere else there is one more line.
pub(super) fn enter(doc: &Document, at: usize) -> Reply {
    let gap = Gap::at(doc, at).ok_or(Decline::NotMine)?;
    match doc.spot(at) {
        Some(Spot::Blank(quote))
            if gap.below.is_none() && doc.blocks[quote].kind == Kind::Quote =>
        {
            leave_quote(doc, quote, &gap)
        }
        _ => more(doc, at),
    }
}

fn leave_quote(doc: &Document, quote: usize, gap: &Gap) -> Reply {
    let source = doc.source;
    let mut draft = Draft::new(Place::Written { edit: 0, offset: 0 });
    for (i, line) in gap.lines.iter().enumerate() {
        let start = line_start(source, line.start);
        let mut from = doc.prefix_end(quote, start);
        if i == gap.current {
            let place = Place::Written { edit: i, offset: 0 };
            (draft.anchor, draft.head) = (place, place);
        } else {
            from = start + source[start..from].trim_end_matches([' ', '\t']).len();
        }
        draft.replace(from..line_end(source, start), "");
    }
    super::settle(doc, &rows::of(doc), [draft], None)
}

/// The first line of a quote has no text and nothing of the quote above it. It
/// loses the marker of this quote.
fn leave_quote_line(doc: &Document, quote: usize, at: usize) -> Reply {
    let line = line_start(doc.source, at);
    let mut draft = Draft::new(Place::Written { edit: 0, offset: 0 });
    draft.replace(doc.prefix_end(quote, line)..line_end(doc.source, line), "");
    super::settle(doc, &rows::of(doc), [draft], None)
}

/// Takes back the break between a text and a line that has none yet.
pub(super) fn close_line(doc: &Document, at: usize) -> Reply {
    let gap = Gap::at(doc, at).ok_or(Decline::NotMine)?;
    let above = gap
        .above
        .filter(|_| gap.current == 0)
        .ok_or(Decline::NotMine)?;
    Ok(Outcome::Edit(Plan {
        edits: vec![(above..line_end(doc.source, at), String::new())],
        caret: Caret::at(above),
    }))
}

/// One more line.
pub(super) fn more(doc: &Document, at: usize) -> Reply {
    Gap::at(doc, at).ok_or(Decline::NotMine)?;
    let line = line_start(doc.source, at);
    let end = line_end(doc.source, at);
    let text = format!("\n{}", prefix(doc.source, line));
    let caret = Caret::at(end + text.len());
    Ok(Outcome::Edit(Plan {
        edits: vec![(end..end, text)],
        caret,
    }))
}

pub(super) fn backspace(doc: &Document, at: usize, kept: &[usize]) -> Reply {
    let gap = Gap::at(doc, at).ok_or(Decline::NotMine)?;
    let source = doc.source;
    if gap.current == 0
        && gap.above.is_none()
        && let Some(Spot::Blank(quote)) = doc.spot(at)
        && doc.blocks[quote].kind == Kind::Quote
    {
        return leave_quote_line(doc, quote, at);
    }
    let shown = gap.shown(kept);
    let joins_row = shown[0] < gap.current;
    let mut range = gap.between(source, &shown).ok_or(Decline::NotMine)?;
    if !joins_row
        && let Some(above) = gap.above
        && gap.below.is_some()
        && gap.current + 1 == gap.lines.len()
    {
        // The last separator of two blocks stays.
        if gap.current == 0 {
            let caret = Caret::at(text_end(doc, above));
            return Ok(match between_items(doc, above..range.end) {
                Some(edit) => Outcome::Edit(Plan {
                    edits: vec![edit],
                    caret,
                }),
                None => Outcome::Select(caret),
            });
        }
        range = above..gap.lines[gap.current - 1].end;
    }
    let caret = match gap.above {
        Some(above) if !joins_row => text_end(doc, above),
        _ => range.start,
    };
    Ok(Outcome::Edit(Plan {
        edits: vec![(range, String::new())],
        caret: Caret::at(caret),
    }))
}

pub(super) fn delete(doc: &Document, at: usize, kept: &[usize]) -> Reply {
    let gap = Gap::at(doc, at).ok_or(Decline::NotMine)?;
    let source = doc.source;
    let end = line_end(source, at);
    if let Some(next) = gap.shown(kept).into_iter().find(|&row| row > gap.current) {
        return Ok(Outcome::Edit(Plan {
            edits: vec![(end..gap.lines[next].end, String::new())],
            caret: Caret::at(gap.start().min(end)),
        }));
    }
    let Some(below) = gap.below else {
        return Err(Decline::NotMine);
    };
    let text = text_start(doc, below);
    let from = line_start(source, at);
    let to = if gap.above.is_some() && gap.current == 0 {
        if gap.lines.len() == 1 {
            return Ok(match between_items(doc, from..below) {
                Some((range, _)) => Outcome::Edit(Plan {
                    caret: Caret::at(text - range.len()),
                    edits: vec![(range, String::new())],
                }),
                None => Outcome::Select(Caret::at(text)),
            });
        }
        // One separator stays between the two blocks.
        line_start(source, below - 1)
    } else {
        below
    };
    Ok(Outcome::Edit(Plan {
        edits: vec![(from..to, String::new())],
        caret: Caret::at(text - (to - from)),
    }))
}

/// Items need no line between them. The one that an item left behind when its
/// marker went can go too, if the list then still has the same items.
fn between_items(doc: &Document, range: Range<usize>) -> Option<(Range<usize>, String)> {
    (1..doc.blocks.len()).find(|&i| {
        matches!(doc.blocks[i].kind, Kind::List { .. })
            && doc.blocks[i].span.start < range.start
            && doc.last_line_end(i) > range.end
    })?;
    let edit = (range, String::new());
    let without = super::splice(doc.source, std::slice::from_ref(&edit));
    rows::holds(&without, &rows::of(doc), rows::readers_agree(doc)).then_some(edit)
}

/// Backspace at the start of a paragraph takes away the empty row above it.
pub(super) fn before(doc: &Document, leaf: usize, at: usize) -> Reply {
    let start = doc.region(leaf).first().ok_or(Decline::NotMine)?.start;
    let line = line_start(doc.source, start);
    if at > start || line == 0 {
        return Err(Decline::NotMine);
    }
    let (mut gap, rows) = ordinary(doc, line - 1)?;
    gap.current = *rows.last().ok_or(Decline::NotMine)?;
    let range = match gap.between(doc.source, &rows) {
        Some(range) => range,
        None => 0..line,
    };
    Ok(Outcome::Edit(Plan {
        caret: Caret::at(at - range.len()),
        edits: vec![(range, String::new())],
    }))
}

/// Delete at the end of a block takes away the empty row below it.
pub(super) fn behind(doc: &Document, leaf: usize, at: usize) -> Reply {
    let end = doc.region(leaf).last().ok_or(Decline::NotMine)?.end;
    let last = doc.last_line_end(leaf);
    if at < end && !is_blank(&doc.source[at..end]) || last == doc.source.len() {
        return Err(Decline::NotMine);
    }
    let (gap, rows) = ordinary(doc, last + 1)?;
    let row = *rows.first().ok_or(Decline::NotMine)?;
    let start = |i: usize| line_start(doc.source, gap.lines[i].start);
    let range = match (rows.get(1), gap.below) {
        (Some(&next), _) => start(row)..start(next),
        (None, Some(_)) if row == 0 => start(0)..start(1),
        (None, Some(below)) => start(row)..below,
        (None, None) => last..gap.lines[row].end,
    };
    Ok(Outcome::Edit(Plan {
        edits: vec![(range, String::new())],
        caret: Caret::at(at),
    }))
}

/// The blank lines around a line of the document itself, and their rows
/// while the caret is somewhere else.
fn ordinary(doc: &Document, at: usize) -> Result<(Gap, Vec<usize>), Decline> {
    let gap = Gap::at(doc, at)
        .filter(|gap| gap.top)
        .ok_or(Decline::NotMine)?;
    let rows = rows(gap.lines.len(), gap.above.is_some(), gap.below.is_some());
    Ok((gap, rows))
}

/// The end of the text of the block that ends on the line ending at `above`.
fn text_end(doc: &Document, above: usize) -> usize {
    let line = line_start(doc.source, above);
    let leaf = (1..doc.blocks.len()).rfind(|&i| {
        !doc.blocks[i].kind.is_container()
            && doc.blocks[i].span.start <= above
            && doc.last_line_end(i) >= line
    });
    leaf.filter(|&leaf| matches!(doc.blocks[leaf].kind, Kind::Heading { .. }))
        .and_then(|leaf| Some(doc.region(leaf).last()?.end))
        .unwrap_or(above)
}

/// Where the text of the block that begins on the line at `line` starts.
fn text_start(doc: &Document, line: usize) -> usize {
    let end = line_end(doc.source, line);
    match doc.spot(line) {
        Some(Spot::Leaf(leaf)) => doc.region(leaf).first().map(|line| line.start),
        Some(Spot::EmptyItem(item)) => doc.head(item).map(|head| head.body),
        _ => None,
    }
    .filter(|at| (line..=end).contains(at))
    .unwrap_or(line)
}

/// Text typed on a line without content becomes a block of its own.
pub(super) fn type_text(doc: &Document, at: usize, text: &str) -> Reply {
    let gap = Gap::at(doc, at).ok_or(Decline::NotMine)?;
    let source = doc.source;
    let line = line_start(source, at);
    let end = line_end(source, at);
    let at = at.max(gap.start());
    if is_blank(text) {
        return Ok(Outcome::Edit(Plan {
            edits: vec![(at..at, text.to_owned())],
            caret: Caret::at(at + text.len()),
        }));
    }
    let marker = prefix(source, line);
    // Four columns would turn the text into code.
    let own = source[gap.start().min(end)..at].trim_end_matches('\t');
    let own = &own[..own.len().min(3)];
    let rest = &source[at.min(end)..end];
    let container = match doc.spot(at) {
        Some(Spot::Blank(container)) => container,
        _ => return Err(Decline::NotMine),
    };
    let mut expected = rows::of(doc);
    let index = expected
        .iter()
        .take_while(|row| doc.blocks[row.block].span.start < line)
        .count();
    expected.insert(
        index,
        Row {
            kind: Kind::Paragraph,
            lines: vec!["x".into()],
            path: rows::path(doc, container),
            absorbed: false,
            block: 0,
        },
    );
    let strict = rows::readers_agree(doc);
    let separator = marker.trim_end_matches([' ', '\t']);
    let write = |before: bool, after: bool, text: &str| {
        let lead = if before {
            format!("{separator}\n")
        } else {
            String::new()
        };
        let tail = if after {
            format!("{rest}\n{separator}")
        } else {
            rest.to_owned()
        };
        (format!("{lead}{marker}{own}{text}"), tail)
    };
    let stands_alone = |before, after| {
        let (body, tail) = write(before, after, "x");
        let probe = super::splice(source, &[(line..end, format!("{body}{tail}"))]);
        rows::holds(&probe, &expected, strict)
    };
    let (before, after) = [(false, false), (true, false), (false, true), (true, true)]
        .into_iter()
        .find(|&(before, after)| stands_alone(before, after))
        .unwrap_or((
            gap.current == 0 && gap.above.is_some(),
            gap.current + 1 == gap.lines.len() && gap.below.is_some(),
        ));
    let (body, tail) = write(before, after, text);
    let caret = Place::Written {
        edit: 0,
        offset: body.len(),
    };
    let mut draft = Draft::new(caret);
    draft.replace(line..end, format!("{body}{tail}"));
    Ok(Outcome::Edit(draft.finish(source)))
}
