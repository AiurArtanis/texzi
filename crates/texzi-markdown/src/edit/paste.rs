//! Markdown from elsewhere, written the way it is spelled.
//!
//! The bytes arrive at the caret as they would in a plain text view. Only what
//! keeps them in their place is added: the markers of the quotes and items
//! around the caret on every later line, and a blank line where a list, table
//! or other block would otherwise run into the text beside it.
use super::{
    Caret, Decline, Draft, Outcome, Place, Plan, Reply, cell, item, rows,
    rows::{Row, Step, StepKind},
    split,
    tree::{Document, Kind, Spot, advance, is_blank, line_end, line_start},
    trimmed,
};
use std::ops::Range;

/// What a paste brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// Characters, spelled for the place they come to. They are text there, or
    /// this is not the way to write them.
    Letters,
    /// Markdown as it came.
    Markdown,
    /// Rendered content, written as Markdown. Its markers are no text.
    Blocks,
}

pub(super) fn run(doc: &Document, caret: Caret, text: &str, what: What) -> Reply {
    if text.is_empty() || text.contains('\r') {
        return Err(Decline::NotMine);
    }
    let read = |text| Document::fragment(text).map_err(|_| Decline::NotMine);
    let payload = Payload {
        doc: read(text)?,
        what,
        fence: 0,
    };
    let Some(fence) = missing_fence(&payload) else {
        return place(doc, caret, &payload);
    };
    let complete = format!("{text}\n{fence}");
    let complete = || {
        let payload = Payload {
            doc: read(&complete)?,
            what,
            fence: fence.len(),
        };
        place(doc, caret, &payload)
    };
    if what == What::Blocks {
        // Code from rendered content is complete, wherever it was cut.
        return complete();
    }
    match place(doc, caret, &payload) {
        Err(Decline::NotMine) => complete(),
        reply => reply,
    }
}

fn place(doc: &Document, caret: Caret, payload: &Payload) -> Reply {
    let range = caret.range();
    match doc.spot(range.start).ok_or(Decline::NotMine)? {
        Spot::Blank(container) if caret.empty() => on_blank(doc, container, range.start, payload),
        Spot::Blank(_) => Err(Decline::NotMine),
        Spot::EmptyItem(item) if caret.empty() => {
            if let Some(items) = Items::of(payload) {
                return items.fill(doc, item);
            }
            let head = doc.head(item).ok_or(Decline::NotMine)?;
            let space = if doc.source[..head.body].ends_with([' ', '\t']) {
                ""
            } else {
                " "
            };
            within(doc, item, head.body..head.body, space, payload)
        }
        Spot::EmptyItem(_) => Err(Decline::NotMine),
        Spot::Leaf(leaf) => match doc.blocks[leaf].kind {
            Kind::Table => in_cell(doc, leaf, range, payload.doc.source),
            Kind::Paragraph | Kind::Heading { .. } => {
                if caret.empty()
                    && let Some(items) = Items::of(payload)
                    && let Some(item) = doc.blocks[leaf]
                        .parent
                        .filter(|&item| doc.first_paragraph(item) == Some(leaf))
                {
                    return items.beside(doc, leaf, item, range.start);
                }
                within(doc, leaf, range, "", payload)
            }
            // Beside other characters a rule is text.
            Kind::Rule if payload.what == What::Letters => within(doc, leaf, range, "", payload),
            _ if payload.fence > 0 => Err(Decline::NotMine),
            _ => verbatim(doc, leaf, range, payload.doc.source),
        },
    }
}

/// Whether the whole content of a mark goes, but not its delimiters.
pub(super) fn empties_mark(doc: &Document, range: &Range<usize>) -> bool {
    let middle = doc.source[range.clone()]
        .char_indices()
        .nth(1)
        .map_or(range.end, |(at, _)| range.start + at);
    let Some(Spot::Leaf(leaf)) = doc.spot(range.start) else {
        return false;
    };
    let marks = doc
        .inline_wrappers(leaf, range.start)
        .into_iter()
        .chain(doc.inline_wrappers(leaf, middle));
    marks.flatten().any(|(outer, inner)| {
        range.start <= inner.start
            && inner.end <= range.end
            && !(range.start <= outer.start && outer.end <= range.end)
    })
}

pub(super) fn erase(doc: &Document, range: Range<usize>) -> Reply {
    let Some(Spot::Leaf(leaf)) = doc.spot(range.start) else {
        return Err(Decline::NotMine);
    };
    match doc.blocks[leaf].kind {
        Kind::Paragraph | Kind::Heading { .. } => {
            let nothing = Payload {
                doc: Document::fragment("").map_err(|_| Decline::NotMine)?,
                what: What::Markdown,
                fence: 0,
            };
            within(doc, leaf, range, "", &nothing)
        }
        Kind::Table => Err(Decline::NotMine),
        _ => verbatim(doc, leaf, range, ""),
    }
}

/// What is pasted.
struct Payload<'a> {
    doc: Document<'a>,
    what: What,
    /// Bytes of a fence that was added as a last line. The caret stays before
    /// it.
    fence: usize,
}

impl Payload<'_> {
    /// The place behind its own text in what is written. The lines of `text`
    /// have this prefix.
    fn end(&self, text: &str, prefix: &str) -> usize {
        let added = if self.fence > 0 {
            1 + prefix.len() + self.fence
        } else {
            0
        };
        text.len() - added
    }
}

/// The payload's rows, inside the containers of `path`.
fn rooted(doc: &Document, payload: &Document, path: &[Step]) -> Vec<Row> {
    let mut rows = rows::of(payload);
    for row in &mut rows {
        for step in &mut row.path {
            step.id += doc.blocks.len();
        }
        row.path.splice(0..0, path.iter().copied());
        row.block = 0;
    }
    rows
}

/// The payload with the containers' prefix on every line but the first.
/// `joined` means that text follows directly behind the last line.
fn lines(text: &str, prefix: &str, joined: bool) -> String {
    let empty = prefix.trim_end_matches([' ', '\t']);
    let mut body = String::with_capacity(text.len());
    let mut rest = text.split('\n').peekable();
    let mut first = true;
    while let Some(line) = rest.next() {
        if !first {
            body.push('\n');
            let last = rest.peek().is_none();
            body.push_str(if is_blank(line) && !(last && joined) {
                empty
            } else {
                prefix
            });
        }
        body.push_str(line);
        first = false;
    }
    body
}

/// A code block without its closing fence would take in what follows.
fn missing_fence(payload: &Payload) -> Option<String> {
    if payload.what == What::Letters {
        return None;
    }
    let payload = &payload.doc;
    let last = payload.leaves().last()?;
    let Kind::Code { fenced: true } = payload.blocks[last].kind else {
        return None;
    };
    let region = payload.region(last);
    let line = |range: &Range<usize>| payload.source[range.clone()].trim().to_owned();
    let open = line(region.first()?);
    let mark = open.chars().next()?;
    let fence: String = open.chars().take_while(|&ch| ch == mark).collect();
    let close = line(region.last()?);
    let closed =
        region.len() > 1 && close.len() >= fence.len() && close.chars().all(|ch| ch == mark);
    let line = line_start(payload.source, payload.blocks[last].span.start);
    (!closed).then(|| payload.continuation(last, line) + &fence)
}

/// Whether all rows are paragraphs in the containers of `path`. The text of a
/// heading goes on in one that is a heading as well, and blanks leave a rule what
/// it is.
fn are_text(rows: &[Row], path: &[Step], own: Kind) -> bool {
    rows.iter().all(|row| {
        let text = row.kind == Kind::Paragraph
            || row.kind == own && matches!(own, Kind::Heading { .. } | Kind::Rule);
        text && row.path.len() == path.len()
    })
}

fn first_accepted(
    doc: &Document,
    expected: &[Row],
    drafts: impl IntoIterator<Item = Draft>,
) -> Reply {
    let strict = rows::readers_agree(doc);
    for draft in drafts {
        if rows::holds(&super::splice(doc.source, &draft.edits), expected, strict) {
            return Ok(Outcome::Edit(draft.finish(doc.source)));
        }
    }
    Err(Decline::NotMine)
}

fn on_blank(doc: &Document, container: usize, at: usize, payload: &Payload) -> Reply {
    let source = doc.source;
    let line = line_start(source, at);
    let end = line_end(source, at);
    let own = &source[line..at];
    let marker = &own[..own.rfind('>').map_or(0, |i| i + 1)];
    let prefix = if marker.is_empty() || own.len() > marker.len() {
        own.to_owned()
    } else {
        format!("{marker} ")
    };
    let mut expected = rows::of(doc);
    let index = expected
        .iter()
        .take_while(|row| doc.blocks[row.block].span.start < line)
        .count();
    let path = rows::path(doc, container);
    let new = rooted(doc, &payload.doc, &path);
    if payload.what == What::Letters && !are_text(&new, &path, Kind::Paragraph) {
        return Err(Decline::NotMine);
    }
    expected.splice(index..index, new);
    let separator = marker;
    let body = lines(payload.doc.source, &prefix, end > at);
    let start = if own.len() > marker.len() || marker.is_empty() {
        at
    } else {
        line
    };
    let lead = if start == line { prefix.as_str() } else { "" };
    let gaps = [(false, false), (true, false), (false, true), (true, true)];
    let drafts = gaps.into_iter().map(|(before, after)| {
        let mut draft = Draft::new(Place::Kept { at, after: true });
        if before {
            draft.replace(line..line, format!("{separator}\n"));
        }
        let text = format!("{lead}{body}");
        let caret = Place::Written {
            edit: draft.edits.len(),
            offset: payload.end(&text, &prefix),
        };
        draft.replace(start..at, text);
        if after {
            draft.replace(end..end, format!("\n{separator}"));
        }
        (draft.anchor, draft.head) = (caret, caret);
        draft
    });
    first_accepted(doc, &expected, drafts)
}

/// Into the text of a paragraph, a heading or an item without text.
fn within(doc: &Document, leaf: usize, range: Range<usize>, lead: &str, whole: &Payload) -> Reply {
    let payload = &whole.doc;
    let source = doc.source;
    let empty_item = doc.blocks[leaf].kind == Kind::Item;
    // Everything of this block, without its containers' prefixes, as a
    // document of its own: that is what a plain text view would read.
    let region = if empty_item {
        vec![range.clone()]
    } else {
        doc.region(leaf)
    };
    let (from, to) = (region.first(), region.last());
    let (Some(from), Some(to)) = (from, to) else {
        return Err(Decline::NotMine);
    };
    let mut first = from.start.min(range.start);
    if let Kind::Heading { setext, .. } = doc.blocks[leaf].kind {
        // So is the line below a heading.
        if setext && range.end > to.end && whole.what != What::Letters {
            return Err(Decline::NotMine);
        }
        // The hashes and the underline belong to it as well.
        first = doc.prefix_end(leaf, line_start(source, first)).min(first);
    }
    let last = doc.last_line_end(leaf).max(to.end);
    if range.end > last {
        return Err(Decline::NotMine);
    }
    let mut prefix = doc.continuation(leaf, line_start(source, range.start));
    if let Some(head) = doc.head(leaf) {
        // Inside the item, not beside it.
        let column = head.content_column.saturating_sub(advance(0, &prefix));
        prefix.push_str(&" ".repeat(column));
    }
    let empty = prefix.trim_end_matches([' ', '\t']);
    let bare = |part: Range<usize>| {
        let mut text = String::new();
        let mut at = part.start;
        while at < part.end {
            let end = line_end(source, at).min(part.end);
            text.push_str(&source[at..end]);
            if end < part.end {
                text.push('\n');
            }
            at = end + 1;
            if at < part.end {
                at = doc.prefix_end(leaf, at).min(part.end);
            }
        }
        text
    };
    let (before, after) = (bare(first..range.start), bare(range.end..last));
    let text_before = !is_blank(&source[from.start.min(range.start)..range.start]);
    let text_after = !is_blank(after.lines().next().unwrap_or_default());
    let new = rows::of(payload);
    let paragraph = |row: Option<&Row>| {
        row.is_none_or(|row| row.kind == Kind::Paragraph && row.path.is_empty() && !row.absorbed)
    };
    // One line of text continues the line it lands in.
    let letters = whole.what == What::Letters;
    let inline = letters || whole.what == What::Markdown && !payload.source.contains('\n');
    let front =
        text_before && !inline && !paragraph(new.first()) && !payload.source.starts_with('\n');
    let back = text_after && !inline && !paragraph(new.last()) && !payload.source.ends_with('\n');
    let mut expected = rows::of(doc);
    let index = expected
        .iter()
        .position(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let path = expected[index].path.clone();
    let fence = missing_fence(whole).filter(|_| text_after && !inline);
    let mut plain = before;
    if front {
        plain.push_str("\n\n");
    }
    plain.push_str(payload.source);
    if let Some(fence) = &fence {
        plain.push('\n');
        plain.push_str(fence);
    }
    if back {
        plain.push_str("\n\n");
    }
    plain.push_str(&after);
    let plain = Document::fragment(&plain).map_err(|_| Decline::NotMine)?;
    let mut merged = rooted(doc, &plain, &path);
    if letters && !are_text(&merged, &path, doc.blocks[leaf].kind) {
        return Err(Decline::NotMine);
    }
    if merged.is_empty() {
        let blanks = letters && empty_item && !payload.source.contains('\n');
        if !payload.source.is_empty() && !blanks {
            return Err(Decline::NotMine);
        }
        // An item without its text is still an item, and with blanks as well.
        let item = doc.blocks[leaf]
            .parent
            .filter(|&item| doc.first_paragraph(item) == Some(leaf))
            .or_else(|| empty_item.then_some(leaf));
        merged.extend(item.map(|item| Row {
            kind: Kind::Item,
            lines: Vec::new(),
            path: path.clone(),
            absorbed: expected[index].absorbed,
            block: item,
        }));
    }
    expected.splice(index..=index, merged);
    let body = lines(payload.source, &prefix, text_after && !back);
    let open_end = missing_fence(whole).filter(|_| fence.is_none() && !inline);
    let attempts = [
        (front, back, false),
        (front, back, true),
        (true, back, false),
        (front, true, false),
        (true, true, false),
    ];
    let drafts = attempts
        .into_iter()
        .take(if payload.source.is_empty() || letters {
            1
        } else {
            5
        })
        .filter(|&(front, _, close)| (!close || open_end.is_some()) && (!front || text_before))
        .map(|(front, back, close)| {
            let mut text = lead.to_owned();
            if front {
                text.push_str(&format!("\n{empty}\n{prefix}"));
            }
            text.push_str(&body);
            let caret = Place::Written {
                edit: 0,
                offset: whole.end(&text, &prefix),
            };
            if let Some(fence) = fence.as_ref().or(open_end.as_ref().filter(|_| close)) {
                text.push_str(&format!("\n{prefix}{fence}"));
            }
            if back {
                text.push_str(&format!("\n{empty}\n"));
                if text_after {
                    text.push_str(&prefix);
                }
            }
            let mut draft = Draft::new(caret);
            draft.replace(range.clone(), text);
            draft
        });
    first_accepted(doc, &expected, drafts)
}

/// Into a block whose text is not Markdown, such as code.
fn verbatim(doc: &Document, leaf: usize, range: Range<usize>, text: &str) -> Reply {
    let region = doc.region(leaf);
    let line = |at: usize| {
        region
            .iter()
            .position(|line| line.start <= at && at <= line.end)
    };
    let (Some(first), Some(last)) = (line(range.start), line(range.end)) else {
        return Err(Decline::NotMine);
    };
    let mut expected = rows::of(doc);
    let row = expected
        .iter_mut()
        .find(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    // An indented fence takes as much indentation off each of its lines.
    let margin = match doc.blocks[leaf].kind {
        Kind::Code { fenced: true } if first > 0 => {
            let line = line_start(doc.source, region[0].start);
            let fence = &doc.source[doc.prefix_end(leaf, line).min(region[0].end)..region[0].end];
            fence.len() - fence.trim_start_matches(' ').len()
        }
        _ => 0,
    };
    let before = &doc.source[region[first].start..range.start];
    let mut new: Vec<_> = text.split('\n').map(str::to_owned).collect();
    for (i, line) in new.iter_mut().enumerate() {
        let owed = match i {
            0 if is_blank(before) && line.starts_with([' ', '\t']) => {
                margin.saturating_sub(advance(0, before))
            }
            0 => 0,
            _ if line.is_empty() => 0,
            _ => margin,
        };
        line.insert_str(0, &" ".repeat(owed));
    }
    let text = new.join("\n");
    new[0].insert_str(0, before);
    if let Some(line) = new.last_mut() {
        line.push_str(&doc.source[range.end..region[last].end]);
    }
    row.lines.splice(first..=last, new);
    let prefix = doc.continuation(leaf, line_start(doc.source, range.start));
    let body = lines(&text, &prefix, range.end < region[last].end);
    let mut draft = Draft::new(Place::Written {
        edit: 0,
        offset: body.len(),
    });
    draft.replace(range, body);
    first_accepted(doc, &expected, [draft])
}

/// Into one table cell. A bar would end the cell, so it is written escaped.
fn in_cell(doc: &Document, leaf: usize, range: Range<usize>, text: &str) -> Reply {
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() || text.contains('\n') || doc.source[range.clone()].contains('\n') {
        return Err(Decline::NotMine);
    }
    let region = doc.region(leaf);
    let line = region
        .iter()
        .position(|line| line.start <= range.start && range.end <= line.end)
        .ok_or(Decline::NotMine)?;
    let [head, marks] = region.get(..2).ok_or(Decline::NotMine)? else {
        return Err(Decline::NotMine);
    };
    let lines = cell::Lines {
        head: head.clone(),
        marks: marks.clone(),
        row: region[line].clone(),
    };
    let plan = cell::write(doc.source, &lines, range, text).ok_or(Decline::NotMine)?;
    let mut expected = rows::of(doc);
    let row = expected
        .iter_mut()
        .find(|row| row.block == leaf)
        .ok_or(Decline::NotMine)?;
    let at = lines.row.start;
    for (range, text) in plan.edits.iter().rev() {
        row.lines[line].replace_range(range.start - at..range.end - at, text);
    }
    if !rows::holds(&plan.apply(doc.source), &expected, rows::readers_agree(doc)) {
        return Err(Decline::NotMine);
    }
    Ok(Outcome::Edit(Plan {
        edits: trimmed(doc.source, plan.edits),
        ..plan
    }))
}

/// A payload that consists of list items only.
struct Items<'a, 'b> {
    payload: &'a Document<'b>,
    items: Vec<usize>,
}

impl<'a, 'b> Items<'a, 'b> {
    fn of(payload: &'a Payload<'b>) -> Option<Self> {
        if payload.what == What::Letters {
            return None;
        }
        let payload = &payload.doc;
        let mut items = Vec::new();
        for block in payload.children(0) {
            if !matches!(payload.blocks[block].kind, Kind::List { .. }) {
                return None;
            }
            items.extend(payload.children(block));
        }
        (!items.is_empty() && items.iter().all(|&item| payload.head(item).is_some()))
            .then_some(Self { payload, items })
    }

    /// The items as siblings that follow `item`, one text for each. `from`
    /// skips items that found another place.
    fn siblings(&self, doc: &Document, item: usize, from: usize) -> Option<Vec<String>> {
        let head = doc.head(item)?;
        let prefix = item::line_prefix(doc, item);
        let outer = doc.continuation(item, head.line);
        let mut marker = item::following_marker(doc, item)?;
        let mut texts = Vec::new();
        for &new in &self.items[from..] {
            let own = self.payload.head(new)?;
            let padding = self.payload.source.get(own.marker.end..own.body)?;
            let opening = format!(
                "{prefix}{marker}{}",
                if padding.is_empty() { " " } else { "" }
            );
            let task = own.checkbox.map_or(own.body, |at| at - 1);
            let gap = self.payload.source.get(own.marker.end..task)?;
            let gap = if gap.is_empty() { "" } else { gap };
            let column = advance(advance(0, &opening), gap);
            let mut text = format!(
                "{opening}{}",
                &self.payload.source[own.marker.end..self.end(new, own.line)]
            );
            text.push_str(&self.below(
                new,
                &" ".repeat(column.saturating_sub(advance(0, &outer))),
                &outer,
            )?);
            texts.push(text);
            if let Some(next) = next_number(&marker) {
                marker = next;
            }
        }
        Some(texts)
    }

    fn end(&self, item: usize, line: usize) -> usize {
        line_end(self.payload.source, line).min(self.payload.last_line_end(item))
    }

    /// The lines of an item below its marker, moved to another column.
    fn below(&self, item: usize, indent: &str, outer: &str) -> Option<String> {
        let source = self.payload.source;
        let head = self.payload.head(item)?;
        let last = self.payload.last_line_end(item);
        let mut text = String::new();
        let mut line = line_end(source, head.line) + 1;
        while line < last {
            let end = line_end(source, line);
            text.push('\n');
            if is_blank(&source[line..end]) {
                text.push_str(outer.trim_end_matches([' ', '\t']));
            } else {
                // A lazy line has less indentation than the item asks for.
                let mut at = line;
                while at < end
                    && advance(0, &source[line..at]) < head.content_column
                    && matches!(source.as_bytes()[at], b' ' | b'\t')
                {
                    at += 1;
                }
                let over = advance(0, &source[line..at]).saturating_sub(head.content_column);
                text.push_str(outer);
                text.push_str(indent);
                text.push_str(&" ".repeat(over));
                text.push_str(&source[at..end]);
            }
            line = end + 1;
        }
        Some(text)
    }

    /// The rows of the items from `from` on, as children of `item`'s list.
    fn rows(&self, doc: &Document, item: usize, from: usize) -> Vec<Row> {
        let path = rows::path(doc, item);
        let Some((own, outer)) = path.split_last() else {
            return Vec::new();
        };
        let mut rows = rooted(doc, self.payload, outer);
        rows.retain(|row| {
            row.path
                .get(outer.len())
                .is_some_and(|step| self.items[from..].contains(&(step.id - doc.blocks.len())))
        });
        for row in &mut rows {
            if let (
                StepKind::Item { ordered, .. },
                Step {
                    kind: StepKind::Item { ordered: of, .. },
                    ..
                },
            ) = (&mut row.path[outer.len()].kind, own)
            {
                *ordered = *of;
            }
            row.absorbed = false;
        }
        rows
    }

    /// Into an item that has no text yet: the first item takes its place.
    fn fill(&self, doc: &Document, item: usize) -> Reply {
        let head = doc.head(item).ok_or(Decline::NotMine)?;
        let first = self.payload.head(self.items[0]).ok_or(Decline::NotMine)?;
        let mut expected = rows::of(doc);
        let index = expected
            .iter()
            .position(|row| row.block == item)
            .ok_or(Decline::NotMine)?;
        let end = expected
            .iter()
            .rposition(|row| doc.within(row.block, item))
            .map_or(index, |i| i.max(index))
            + 1;
        let own = *expected[index].path.last().ok_or(Decline::NotMine)?;
        let depth = expected[index].path.len() - 1;
        expected.splice(end..end, self.rows(doc, item, 1));
        let mut filled = self.rows(doc, item, 0);
        let mine = filled
            .iter()
            .take_while(|row| row.path[depth].id == doc.blocks.len() + self.items[0])
            .count();
        filled.truncate(mine);
        let task = head.checkbox.is_some() || first.checkbox.is_none();
        for row in &mut filled {
            row.path[depth] = Step {
                id: own.id,
                kind: if task { own.kind } else { row.path[depth].kind },
            };
        }
        expected.splice(index..=index, filled);
        // The marker stays; a check box of the new item replaces none.
        let from = if task {
            first.body
        } else {
            first.checkbox.map_or(first.body, |at| at - 1)
        };
        let source = self.payload.source;
        let space = if doc.source[..head.body].ends_with([' ', '\t']) {
            ""
        } else {
            " "
        };
        let outer = doc.continuation(item, head.line);
        let column = head.content_column.max(
            advance(0, &format!("{}{space}", &doc.source[head.line..head.body]))
                * usize::from(head.checkbox.is_none()),
        );
        let indent = " ".repeat(column.saturating_sub(advance(0, &outer)));
        let mut text = format!(
            "{space}{}",
            &source[from..self.end(self.items[0], first.line)]
        );
        text.push_str(
            &self
                .below(self.items[0], &indent, &outer)
                .ok_or(Decline::NotMine)?,
        );
        let rest = self.siblings(doc, item, 1).ok_or(Decline::NotMine)?;
        let caret = Place::Written {
            edit: usize::from(!rest.is_empty() && doc.last_line_end(item) > head.body),
            offset: 0,
        };
        let mut draft = Draft::new(caret);
        let line = head.body..line_end(doc.source, head.body);
        let below: String = rest.iter().map(|text| format!("\n{text}")).collect();
        let last = doc.last_line_end(item);
        let caret = if last <= line.end {
            text.push_str(&below);
            let offset = text.len();
            draft.replace(line, text);
            Place::Written { edit: 0, offset }
        } else {
            let offset = text.len();
            draft.replace(line, text);
            if below.is_empty() {
                Place::Written { edit: 0, offset }
            } else {
                let offset = below.len();
                draft.replace(last..last, below);
                Place::Written { edit: 1, offset }
            }
        };
        (draft.anchor, draft.head) = (caret, caret);
        first_accepted(doc, &expected, [draft])
    }

    /// Next to the text of an item: siblings of it, in the list's own style.
    fn beside(&self, doc: &Document, leaf: usize, item: usize, at: usize) -> Reply {
        let region = doc.region(leaf);
        let start = region.first().ok_or(Decline::NotMine)?.start;
        let text_end = region.last().ok_or(Decline::NotMine)?.end;
        let new = self
            .siblings(doc, item, 0)
            .ok_or(Decline::NotMine)?
            .join("\n");
        let mut expected = rows::of(doc);
        if is_blank(&doc.source[at.min(text_end)..text_end]) {
            let last = doc.last_line_end(item);
            let end = expected
                .iter()
                .rposition(|row| doc.within(row.block, item))
                .ok_or(Decline::NotMine)?
                + 1;
            expected.splice(end..end, self.rows(doc, item, 0));
            let mut draft = Draft::new(Place::Written {
                edit: 0,
                offset: new.len() + 1,
            });
            draft.replace(last..last, format!("\n{new}"));
            return first_accepted(doc, &expected, [draft]);
        }
        if at <= start {
            let line = doc.head(item).ok_or(Decline::NotMine)?.line;
            let index = expected
                .iter()
                .position(|row| doc.within(row.block, item))
                .ok_or(Decline::NotMine)?;
            // The first marker of a list can share its line with others.
            if rows::path(doc, item).len() > 1
                && doc.source[line..start].contains(['-', '*', '+', '.', ')'])
                && doc.head(item).is_some_and(|head| {
                    !is_blank(doc.source[line..head.marker.start].trim_matches('>'))
                })
            {
                return Err(Decline::NotMine);
            }
            expected.splice(index..index, self.rows(doc, item, 0));
            let mut draft = Draft::new(Place::Written {
                edit: 0,
                offset: new.len(),
            });
            draft.replace(line..line, format!("{new}\n"));
            return first_accepted(doc, &expected, [draft]);
        }
        // In the middle: Enter divides the item, then the new ones go between.
        let Outcome::Edit(plan) = split::run(doc, leaf, at)? else {
            return Err(Decline::NotMine);
        };
        let divided = plan.apply(doc.source);
        let half = Document::parse(&divided, super::tree::Dialect::Editor)
            .map_err(|_| Decline::NotMine)?;
        let Some(Spot::Leaf(right)) = half.spot(plan.caret.head) else {
            return Err(Decline::NotMine);
        };
        let line = line_start(&divided, half.blocks[right].span.start);
        let mut expected = rows::of(&half);
        let index = expected
            .iter()
            .position(|row| row.block == right)
            .ok_or(Decline::NotMine)?;
        let right_item = half.blocks[right].parent.ok_or(Decline::NotMine)?;
        expected.splice(index..index, self.rows(&half, right_item, 0));
        let mut draft = Draft::new(Place::Written {
            edit: 0,
            offset: new.len(),
        });
        draft.replace(line..line, format!("{new}\n"));
        let Outcome::Edit(insert) = first_accepted(&half, &expected, [draft])? else {
            return Err(Decline::NotMine);
        };
        merged(doc.source, &plan, &insert).ok_or(Decline::NotMine)
    }
}

/// One plan for an edit and a later insertion into its result.
fn merged(source: &str, first: &Plan, then: &Plan) -> Option<Outcome> {
    let [(at, text)] = then.edits.as_slice() else {
        return None;
    };
    let mut shift = 0isize;
    let mut edits = first.edits.clone();
    for (range, new) in &mut edits {
        let start = range.start.checked_add_signed(shift)?;
        if (start..=start + new.len()).contains(&at.start) && at.is_empty() {
            new.insert_str(at.start - start, text);
            let plan = Plan {
                edits,
                caret: then.caret,
            };
            debug_assert!(plan.apply(source).len() >= source.len());
            return Some(Outcome::Edit(plan));
        }
        shift += new.len() as isize - range.len() as isize;
    }
    None
}

/// The marker one item further on.
fn next_number(marker: &str) -> Option<String> {
    let (number, delimiter) = marker.split_at(marker.len() - 1);
    Some(format!("{}{delimiter}", number.parse::<u32>().ok()? + 1))
}
