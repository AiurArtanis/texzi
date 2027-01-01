//! One place shown as its own source: the leaf at the caret, or the blank
//! line it is on. Every other block keeps its ordinary display, and leaving
//! puts back the exact earlier nodes. Text in focus maps one to one to bytes.
use super::{
    Block, Projection, equations, table_header, table_rows, text_map::TextMap, text_map::Unit,
};
use crate::editor_owner::Rewritten;
use nsh_base::rich_editor::model::{Fragment, Mark, Node};
use std::ops::{Range, RangeInclusive};
use texzi_markdown::edit::{
    Gap, cell,
    tree::{Document, Kind, Spot, line_end, line_start},
};

/// A paragraph without any markup reads the same as its source. Beyond this
/// many UTF-16 units it stays in the ordinary display, where a key is one local
/// edit and the text is laid out in parts (#129).
const LONG_PLAIN_TEXT: usize = 1 << 16;

#[cfg(test)]
thread_local! {
    /// How many bytes were read to find places.
    pub(crate) static PLACE_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn fragment(text: &str) -> Option<Document<'_>> {
    #[cfg(test)]
    PLACE_BYTES.set(PLACE_BYTES.get() + text.len());
    Document::fragment(text).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// The text of one leaf, one range per physical line, without the
    /// prefixes of its containers. `Kind::Item` is an item without text.
    Leaf {
        kind: Kind,
        lines: Vec<Range<usize>>,
    },
    /// A table row with its bars. The header row comes with the line that
    /// gives the alignments.
    Row { lines: Vec<Range<usize>> },
    /// One line without content.
    Blank { line: Range<usize> },
}

/// What the user opened as source beyond the text at the caret, by where it
/// starts. A byte means nothing without the text that it counts, so this is a
/// part of the projection, and the next one finds the thing in its own source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Opened {
    #[default]
    Nothing,
    /// A table row, with its bars.
    Row(usize),
    /// An image that has its paragraph for itself.
    Image(usize),
}

impl Opened {
    /// The same thing after edits. Its line went along with the text around it,
    /// or the user of this view wrote in it. It is closed where that is not
    /// certain: another row can read the same, or come to the same byte.
    pub(super) fn followed(self, old: &str, new: &str, by: &Rewritten) -> Self {
        let (Self::Row(start) | Self::Image(start)) = self else {
            return self;
        };
        if !old.is_char_boundary(start) {
            return Self::Nothing;
        }
        let (top, line) = (line_start(old, start), start..line_end(old, start));
        // It begins its line behind the same markers.
        let leads = |&at: &usize| {
            new.is_char_boundary(at) && new[line_start(new, at)..at] == old[top..start]
        };
        let whole = |at: &Range<usize>| line_end(new, at.start) == at.end;
        let moved = by.followed(&line, old, new);
        let moved = moved.filter(|(at, _)| whole(at));
        let moved = moved.map(|(at, _)| at.start).filter(leads);
        match moved.or_else(|| by.written_in(&line, top).filter(leads)) {
            Some(at) if matches!(self, Self::Row(_)) => Self::Row(at),
            Some(at) => Self::Image(at),
            None => Self::Nothing,
        }
    }
}

pub(crate) struct Focus {
    pub(crate) place: Place,
    /// The container and block markers in front of the first line. They are
    /// drawn beside the text, so that it does not move.
    pub(crate) prefix: Range<usize>,
    /// Where the shown text starts and ends in the displayed document.
    pub(crate) text: Range<usize>,
    /// Markup inside that text, as positions in the displayed document.
    pub(crate) syntax: Vec<Range<usize>>,
    pub(crate) outside: Outside,
    /// The blank lines around the caret that have a row, by their starts.
    pub(crate) rows: Vec<usize>,
    at: usize,
    shown: usize,
    blocks: Vec<Block>,
    doc: Node,
    /// What the ordinary display answered from memory.
    known: Known,
}

/// Indexes over all blocks of a display, made on demand. Both displays keep
/// theirs while a place is shown.
#[derive(Default)]
struct Known {
    opaque_free: std::cell::OnceCell<()>,
    paragraph_lines: std::cell::OnceCell<std::sync::Arc<[u32]>>,
    handle_siblings: super::block_handles::HandleSiblings,
    resources: std::cell::OnceCell<Result<Vec<super::ResourceTarget>, String>>,
}

/// Which positions the ordinary display has as well. The shown text itself
/// has no counterpart there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Outside {
    /// Up to here both displays agree.
    pub(crate) before: usize,
    /// From here on they differ by a constant.
    pub(crate) shown: usize,
    pub(crate) plain: usize,
}

impl Outside {
    const SAME: Self = Self {
        before: usize::MAX,
        shown: usize::MAX,
        plain: usize::MAX,
    };

    fn shown(&self, pos: usize) -> Option<usize> {
        match pos.checked_sub(self.plain) {
            Some(after) => Some(self.shown + after),
            None => (pos <= self.before).then_some(pos),
        }
    }

    pub(crate) fn plain(&self, pos: usize) -> Option<usize> {
        if pos <= self.before {
            Some(pos)
        } else {
            Some(pos.checked_sub(self.shown)? + self.plain)
        }
    }
}

/// What replaces a run of blocks.
struct Display {
    place: Place,
    prefix: Range<usize>,
    /// Relative to the first replacing block.
    text: Range<usize>,
    syntax: Vec<Range<usize>>,
    /// Relative as well; `None` if no node changes.
    outside: Option<Outside>,
    rows: Vec<usize>,
    at: usize,
    replaced: usize,
    blocks: Vec<Block>,
}

impl Place {
    /// Source bytes this place stands for. A caret in here keeps it.
    pub(crate) fn extent(&self) -> Range<usize> {
        match self {
            Self::Leaf { lines, .. } | Self::Row { lines } => {
                lines.first().map_or(0, |line| line.start)..lines.last().map_or(0, |line| line.end)
            }
            Self::Blank { line } => line.clone(),
        }
    }
}

impl Projection {
    pub(crate) fn focused(&self) -> Option<&Focus> {
        self.focus.as_deref()
    }

    /// The document without any focus: what an ordinary import displays.
    pub(crate) fn plain_doc(&self) -> &Node {
        self.focus.as_ref().map_or(&self.doc, |focus| &focus.doc)
    }

    /// The blocks of the ordinary display.
    pub(super) fn plain_blocks(&self) -> Vec<&Block> {
        let Some(focus) = self.focused() else {
            return self.blocks.iter().collect();
        };
        let (before, shown) = self.blocks.split_at(focus.at);
        let behind = &shown[focus.shown..];
        before.iter().chain(&focus.blocks).chain(behind).collect()
    }

    /// Whether a selection stays in the place that is already shown.
    pub(crate) fn holds_focus(&self, anchor: usize, head: usize) -> bool {
        self.focused().is_some_and(|focus| {
            let extent = focus.place.extent();
            let stays = |at| extent.start <= at && at <= extent.end;
            match &focus.place {
                Place::Leaf {
                    kind: Kind::Table, ..
                } => false,
                _ => stays(anchor) && stays(head),
            }
        })
    }

    /// Where the markup ends that touches a position in the shown text, on the
    /// side away from the text.
    pub(crate) fn beyond_markup(&self, at: usize, end: bool) -> Option<usize> {
        let focus = self.focused()?;
        let rich = self.rich_position(at)?;
        let beyond = focus.syntax.iter().find_map(|range| match end {
            true => (range.start == rich).then_some(range.end),
            false => (range.end == rich).then_some(range.start),
        })?;
        self.source_position(beyond)
    }

    /// The blank lines with a row around a position on one of them.
    pub(crate) fn rows_around(&self, at: usize) -> Vec<usize> {
        if let Some(focus) = self.focused()
            && !focus.rows.is_empty()
        {
            return focus.rows.clone();
        }
        let Some(row) = self
            .blocks
            .iter()
            .position(|block| block.source == (at..at))
        else {
            return Vec::new();
        };
        let empty = |block: &&Block| block.source.is_empty();
        let above = self.blocks[..row].iter().rev().take_while(empty).count();
        self.blocks[row - above..]
            .iter()
            .take_while(empty)
            .map(|block| block.source.start)
            .collect()
    }

    /// The characters that the ordinary display shows for a part of the source.
    pub(crate) fn text_of(&self, source: &Range<usize>) -> String {
        let blocks = self.plain_blocks().into_iter();
        let blocks = blocks.filter(|b| b.source.start < source.end && source.start < b.source.end);
        let shown = blocks.filter_map(|block| {
            let rich = block.text_map.rich_span_of_source(source)?;
            let (from, to) = (rich.start - 1, rich.end - 1);
            Some(block.node.text_between(from, to, None, None))
        });
        shown.collect()
    }

    /// Whether the blocks with a part of the source show all that is written in
    /// them, as unknown syntax or as text without any markup.
    pub(crate) fn shows_as_written(&self, source: &Range<usize>) -> bool {
        let blocks = self.plain_blocks().into_iter();
        let mut blocks =
            blocks.filter(|b| b.source.start < source.end && source.start < b.source.end);
        blocks.all(|block| {
            let shown = block.node.text_content();
            let written = self.source.get(block.source.clone()).unwrap_or_default();
            let text = block.node.ty().name() == "paragraph";
            let lines = shown.lines().map(str::trim);
            block.opaque || text && lines.eq(written.lines().map(str::trim))
        })
    }

    /// Whether a position is in a block that is displayed as unknown syntax.
    pub(crate) fn is_opaque_at(&self, at: usize) -> bool {
        self.blocks
            .iter()
            .any(|block| block.opaque && block.source.start <= at && at <= block.source.end)
    }

    /// The code between the fences of the block that is shown as source: the
    /// position in front of that block, and bytes of its text.
    pub(crate) fn code_in_focus(&self) -> Option<(usize, Range<usize>)> {
        let focus = self.focused()?;
        let Place::Leaf {
            kind: Kind::Code { fenced: true },
            ..
        } = focus.place
        else {
            return None;
        };
        let text = self
            .doc
            .resolve(focus.text.start)
            .ok()?
            .parent()
            .text_content();
        let mut lines = Vec::new();
        let mut at = 0;
        for line in text.split('\n') {
            lines.push(at..at + line.len());
            at += line.len() + 1;
        }
        let inside = texzi_markdown::edit::inside_fences(&text, &lines);
        Some((focus.text.start - 1, inside))
    }

    /// Whether a displayed code block has fences that are not shown.
    pub(crate) fn hides_fences(&self, code: &Node) -> bool {
        let mut base = 0;
        for block in &self.blocks {
            let at = if block.node.ptr_eq(code) {
                Some(base)
            } else {
                let mut found = None;
                if !block.opaque && !block.node.is_textblock() {
                    block.node.descendants(&mut |node, at, _, _| {
                        if node.ptr_eq(code) {
                            found = Some(base + at + 1);
                        }
                        found.is_none()
                    });
                }
                found
            };
            base += block.node.node_size();
            let Some(at) = at else { continue };
            if block.opaque
                || self
                    .focused()
                    .is_some_and(|focus| focus.text.start == at + 1)
            {
                return false;
            }
            let fence = |line: &str| {
                let line = line.trim_start_matches([' ', '\t', '>']);
                line.contains("```") || line.contains("~~~")
            };
            // Indented code always has text; its first line follows no fence.
            let line = if block.node.ptr_eq(code) {
                line_start(&self.source, block.source.start)
            } else {
                let Some(first) = self.source_position(at + 1) else {
                    return true;
                };
                match line_start(&self.source, first).checked_sub(1) {
                    Some(end) => line_start(&self.source, end),
                    None => return false,
                }
            };
            return fence(&self.source[line..line_end(&self.source, line)]);
        }
        false
    }

    /// Whether a position is an empty row directly beside a line with text.
    pub(crate) fn crowded_row(&self, at: usize) -> bool {
        let blank = |line: &str| line.trim_matches([' ', '\t']).is_empty();
        self.blocks.iter().any(|block| block.source == (at..at))
            && (self.source[..line_start(&self.source, at)]
                .strip_suffix('\n')
                .is_some_and(|above| !blank(&above[line_start(above, above.len())..]))
                || self.source[line_end(&self.source, at)..]
                    .strip_prefix('\n')
                    .is_some_and(|below| !blank(&below[..line_end(below, 0)])))
    }

    /// Reads the ordinary display while a place stays shown.
    pub(crate) fn plainly<T>(&mut self, read: impl FnOnce(&Self) -> T) -> T {
        let Some(mut focus) = self.focus.take() else {
            return read(self);
        };
        let ordinary = std::mem::take(&mut focus.blocks);
        let count = ordinary.len();
        let shown = self
            .blocks
            .splice(focus.at..focus.at + focus.shown, ordinary)
            .collect::<Vec<_>>();
        std::mem::swap(&mut self.doc, &mut focus.doc);
        let known = std::mem::take(&mut focus.known);
        let known = self.recall(known);
        let result = read(self);
        focus.blocks = self
            .blocks
            .splice(focus.at..focus.at + count, shown)
            .collect();
        std::mem::swap(&mut self.doc, &mut focus.doc);
        focus.known = self.recall(known);
        self.focus = Some(focus);
        result
    }

    /// Where text of the ordinary display is in the shown document. In the
    /// shown place itself the two meet by their bytes, without the markup
    /// around the text.
    pub(crate) fn shown_ranges(&mut self, plain: &[Range<usize>]) -> Vec<Option<Range<usize>>> {
        let Some(outside) = self.focused().map(|focus| focus.outside) else {
            return plain.iter().cloned().map(Some).collect();
        };
        let place = outside.before..=outside.plain;
        let bytes = self.plainly(|p| p.text_bytes(plain, &place));
        let shown = |pos, byte: Option<usize>| {
            byte.and_then(|byte| self.nearest_rich_position(byte))
                .or_else(|| outside.shown(pos))
        };
        let ranges = plain.iter().zip(bytes);
        ranges
            .map(|(range, (start, end))| Some(shown(range.start, start)?..shown(range.end, end)?))
            .collect()
    }

    /// Where text of the shown document is in the ordinary display.
    pub(crate) fn plain_ranges(&mut self, shown: &[Range<usize>]) -> Vec<Option<Range<usize>>> {
        let Some(outside) = self.focused().map(|focus| focus.outside) else {
            return shown.iter().cloned().map(Some).collect();
        };
        let bytes = self.text_bytes(shown, &(outside.before..=outside.shown));
        self.plainly(|p| {
            let plain = |pos, byte: Option<usize>| {
                byte.and_then(|byte| p.nearest_rich_position(byte))
                    .or_else(|| outside.plain(pos))
            };
            let ranges = shown.iter().zip(bytes);
            ranges
                .map(|(range, (start, end))| {
                    Some(plain(range.start, start)?..plain(range.end, end)?)
                })
                .collect()
        })
    }

    /// The bytes of the ends that are in a place.
    fn text_bytes(
        &self,
        ranges: &[Range<usize>],
        place: &RangeInclusive<usize>,
    ) -> Vec<(Option<usize>, Option<usize>)> {
        let start = |pos| self.source_position(pos);
        let end = |range: &Range<usize>| {
            let text = (!range.is_empty()).then(|| self.source_end(range.end));
            text.flatten().or_else(|| start(range.end))
        };
        let ranges = ranges.iter().map(|range| {
            (
                place
                    .contains(&range.start)
                    .then(|| start(range.start))
                    .flatten(),
                place.contains(&range.end).then(|| end(range)).flatten(),
            )
        });
        ranges.collect()
    }

    /// The same for the starts of blocks. No block starts in the shown text.
    pub(crate) fn shown_block(&self, plain: usize) -> Option<usize> {
        match self.focused() {
            Some(focus) => focus.outside.shown(plain),
            None => Some(plain),
        }
    }

    pub(crate) fn plain_block(&self, shown: usize) -> Option<usize> {
        match self.focused() {
            Some(focus) => focus.outside.plain(shown),
            None => Some(shown),
        }
    }

    /// Restores the ordinary display.
    pub(crate) fn unfocus(&mut self) -> bool {
        let Some(focus) = self.focus.take() else {
            return false;
        };
        self.blocks
            .splice(focus.at..focus.at + focus.shown, focus.blocks);
        self.doc = focus.doc;
        self.recall(focus.known);
        true
    }

    /// Shows the leaf or blank line that holds this selection as source.
    /// False if this place has no such display; nothing changes then.
    /// `rows` names the blank lines that a view shows around the caret.
    /// An image that has its paragraph for itself is an object, and shows its
    /// source only when it was opened.
    pub(crate) fn show_source_at(&mut self, anchor: usize, head: usize, rows: &[usize]) -> bool {
        self.unfocus();
        let (low, high) = (anchor.min(head), anchor.max(head));
        let display = self.leaf_display(low, high).or_else(|| {
            // A selection keeps the row at its end that only this display has.
            let at = [head, anchor]
                .into_iter()
                .find(|&at| low == high || self.rich_position(at).is_none())?;
            self.blank_display(at, rows)
        });
        self.show(display)
    }

    /// Shows a table row with its bars, in one cell over all columns. False
    /// if the selection is not in the row that begins at `start`.
    pub(crate) fn show_row_at(&mut self, anchor: usize, head: usize, start: usize) -> bool {
        self.unfocus();
        let (low, high) = (anchor.min(head), anchor.max(head));
        let display = self
            .table_row_at(low)
            .filter(|(_, lines)| {
                lines.first().is_some_and(|line| line.start == start)
                    && lines.last().is_some_and(|line| high <= line.end)
            })
            .and_then(|(at, lines)| self.row_display(at, lines));
        self.show(display)
    }

    /// The block and the lines of the table row at a position.
    pub(crate) fn table_row_at(&self, at: usize) -> Option<(usize, Vec<Range<usize>>)> {
        let source = self.source.as_str();
        let end = line_end(source, source.get(..at)?.len());
        let index = self
            .blocks
            .partition_point(|block| block.source.start <= end)
            .checked_sub(1)?;
        let block = &self.blocks[index];
        if block.opaque || block.frontmatter.is_some() || block.source.is_empty() {
            return None;
        }
        let start = line_start(source, block.source.start);
        let raw = source.get(start..line_end(source, block.source.end))?;
        let doc = fragment(raw)?;
        let Spot::Leaf(leaf) = doc.spot(at.checked_sub(start)?)? else {
            return None;
        };
        if !matches!(doc.blocks[leaf].kind, Kind::Table) {
            return None;
        }
        let lines: Vec<_> = doc
            .region(leaf)
            .into_iter()
            .map(|line| start + line.start..start + line.end)
            .collect();
        let line = lines.iter().position(|line| at <= line.end)?;
        let row = if line < 2 { 0..2 } else { line..line + 1 };
        Some((index, lines.get(row)?.to_vec()))
    }

    /// What decides how the row of a table at a position is read.
    pub(crate) fn row_lines(&self, at: usize) -> Option<cell::Lines> {
        let source = self.source.as_str();
        let end = line_end(source, source.get(..at)?.len());
        let index = self
            .blocks
            .partition_point(|block| block.source.start <= end)
            .checked_sub(1)?;
        let block = &self.blocks[index];
        let start = line_start(source, block.source.start);
        if !block.opaque && block.node.ty().name() == "table" {
            let start = start + table_header::prefix_len(source.get(start..)?).unwrap_or(0);
            let head = start..line_end(source, start);
            let marks = source.get(head.end + 1..)?;
            let marks = head.end + 1..head.end + 1 + line_end(marks, 0);
            let row = line_start(source, at)..end;
            return Some(cell::Lines { head, marks, row });
        }
        let doc = fragment(source.get(start..line_end(source, block.source.end))?)?;
        let Spot::Leaf(leaf) = doc.spot(at.checked_sub(start)?)? else {
            return None;
        };
        if doc.blocks[leaf].kind != Kind::Table {
            return None;
        }
        let lines = doc.region(leaf).into_iter();
        let mut lines = lines.map(|line| start + line.start..start + line.end);
        let (head, marks) = (lines.next()?, lines.next()?);
        let row = [head.clone(), marks.clone()].into_iter().chain(lines);
        let row = row.into_iter().find(|line| at <= line.end)?;
        Some(cell::Lines { head, marks, row })
    }

    /// A caret on a blank line that the ordinary display has no place for, or
    /// has fewer rows around than this view showed so far.
    pub(crate) fn show_blank_line_at(&mut self, at: usize, rows: &[usize]) -> bool {
        self.unfocus();
        if self.rich_position(at).is_some()
            && rows.iter().all(|&row| self.rich_position(row).is_some())
        {
            return false;
        }
        let display = self.blank_display(at, rows);
        self.show(display)
    }

    fn show(&mut self, display: Option<Display>) -> bool {
        let Some(display) = display else {
            return false;
        };
        let base: usize = self.blocks[..display.at]
            .iter()
            .map(|block| block.node.node_size())
            .sum();
        let shown = display.blocks.len();
        let blocks: Vec<_> = self
            .blocks
            .splice(display.at..display.at + display.replaced, display.blocks)
            .collect();
        let content = Fragment::from(
            self.blocks
                .iter()
                .map(|block| block.node.clone())
                .collect::<Vec<_>>(),
        );
        let shown_doc = self.doc.copy(content);
        let doc = std::mem::replace(&mut self.doc, shown_doc);
        let moved = |range: Range<usize>| base + range.start..base + range.end;
        let known = self.recall(Known::default());
        self.focus = Some(Box::new(Focus {
            place: display.place,
            prefix: display.prefix,
            text: moved(display.text),
            syntax: display.syntax.into_iter().map(moved).collect(),
            outside: display.outside.map_or(Outside::SAME, |outside| Outside {
                before: base + outside.before,
                shown: base + outside.shown,
                plain: base + outside.plain,
            }),
            rows: display.rows,
            at: display.at,
            shown,
            blocks,
            doc,
            known,
        }));
        true
    }

    /// Exchanges what is known of the current display for that of another.
    fn recall(&mut self, known: Known) -> Known {
        use std::mem::replace;
        Known {
            opaque_free: replace(&mut self.opaque_free, known.opaque_free),
            paragraph_lines: replace(&mut self.paragraph_lines, known.paragraph_lines),
            handle_siblings: replace(&mut self.handle_siblings, known.handle_siblings),
            resources: replace(&mut self.resources, known.resources),
        }
    }

    fn leaf_display(&self, low: usize, high: usize) -> Option<Display> {
        let source = self.source.as_str();
        let line = line_start(source, low);
        let end = line_end(source, low);
        let behind = self
            .blocks
            .partition_point(|block| block.source.start <= end);
        // A blank line can have a row, which has no source of its own.
        let real = |block: &Block| !block.source.is_empty();
        let at = self.blocks[..behind].iter().rposition(real)?;
        let block = &self.blocks[at];
        if block.frontmatter.is_some() || line < line_start(source, block.source.start) {
            return None;
        }
        if at + 1 < behind || high > line_end(source, block.source.end) {
            return self.open_code_display(at, low, high);
        }
        if block.opaque {
            return self.raw_display(at, high);
        }
        let start = line_start(source, block.source.start);
        if block.node.ty().name() == "table" {
            // A table without a heading has a comment in front that says so.
            let start = start + table_header::prefix_len(source.get(start..)?).unwrap_or(0);
            if line < start {
                return None;
            }
            return self.cell_display(at, start, line..end, low, high);
        }
        if block.node.ty().name() == "paragraph"
            && is_long_plain_text(source, start..end, &block.node)
        {
            return None;
        }
        let doc = fragment(source.get(start..line_end(source, block.source.end))?)?;
        let spot = doc.spot(low - start)?;
        if doc.spot(high - start) != Some(spot) {
            return None;
        }
        let absolute = |range: Range<usize>| start + range.start..start + range.end;
        let (kind, lines): (_, Vec<_>) = match spot {
            Spot::Leaf(leaf) => {
                let kind = doc.blocks[leaf].kind;
                let mut lines: Vec<_> = doc.region(leaf).into_iter().map(absolute).collect();
                if matches!(kind, Kind::Heading { setext: true, .. })
                    && lines.last().is_none_or(|line| high > line.end)
                {
                    // Dashes below a text underline it, until more follows.
                    let end = doc.last_line_end(leaf);
                    let line = doc.prefix_end(leaf, line_start(doc.source, end))..end;
                    lines.push(absolute(line));
                    let shown = displayed(&doc, leaf, &block.node)?;
                    return self.whole_display(at, Kind::Paragraph, lines, shown);
                }
                (kind, lines)
            }
            Spot::EmptyItem(item) => {
                let body = doc.head(item)?.body;
                let line = body..line_end(doc.source, body);
                (Kind::Item, vec![absolute(line)])
            }
            Spot::Blank(_) => return None,
        };
        // `#` or `-` alone is text until a space or a letter follows.
        if let Some((marked, line)) = lone_marker(&doc, spot, low - start, high - start) {
            let shown = displayed(&doc, marked, &block.node)?;
            return self.whole_display(at, Kind::Paragraph, vec![absolute(line)], shown);
        }
        match kind {
            Kind::Heading { .. } => {
                let Spot::Leaf(leaf) = spot else { return None };
                let shown = displayed(&doc, leaf, &block.node);
                self.spelled_display(at, kind, lines, shown.map(|shown| shown.0 + 1))
            }
            Kind::Paragraph | Kind::Item => self.spelled_display(at, kind, lines, None),
            Kind::Rule if low == high => {
                let Spot::Leaf(leaf) = spot else { return None };
                let shown = displayed(&doc, leaf, &block.node)?;
                self.whole_display(at, kind, lines, shown)
            }
            Kind::Table => {
                let line = lines.iter().find(|line| line.end >= low)?;
                let cell = cell_at(source, line.clone(), low, high)?;
                self.spelled_display(at, kind, vec![cell], None)
            }
            Kind::Code { .. } => {
                let Spot::Leaf(leaf) = spot else { return None };
                let (front, _) = displayed(&doc, leaf, &block.node)?;
                self.spelled_display(at, kind, lines, Some(front + 1))
            }
            _ => None,
        }
    }

    /// Code at the end of a block that no second fence closes, with the caret in
    /// a line without text. The line is a part of the code, though the block as
    /// it is rendered ends above it, and may leave it a row below.
    fn open_code_display(&self, at: usize, low: usize, high: usize) -> Option<Display> {
        let source = self.source.as_str();
        let block = &self.blocks[at];
        let start = line_start(source, block.source.start);
        let last = below_open_code(source, block).filter(|&last| high <= last)?;
        let doc = fragment(source.get(start..last)?)?;
        let spot = doc.spot(low.checked_sub(start)?)?;
        let Spot::Leaf(leaf) = spot else { return None };
        let kind = doc.blocks[leaf].kind;
        if doc.spot(high - start) != Some(spot) || !matches!(kind, Kind::Code { .. }) {
            return None;
        }
        let lines = doc.region(leaf).into_iter();
        let lines: Vec<_> = lines
            .map(|line| start + line.start..start + line.end)
            .collect();
        let end = lines.last()?.end;
        let mut display = if block.opaque {
            // The source of the whole block, and these lines.
            let lines = physical_lines(source, block.source.start..end)?;
            self.spelled_display(at, Kind::Html, lines, Some(1))?
        } else {
            let (front, _) = displayed(&doc, leaf, &block.node)?;
            self.spelled_display(at, kind, lines, Some(front + 1))?
        };
        let rows = self.blocks[at + 1..].iter();
        let rows = rows.take_while(|row| row.source.is_empty() && row.source.start <= end);
        let sizes: Vec<_> = rows.map(|row| row.node.node_size()).collect();
        if !sizes.is_empty() {
            display.replaced += sizes.len();
            let outside = display.outside.as_mut()?;
            outside.shown = display.blocks.first()?.node.node_size();
            outside.plain = block.node.node_size() + sizes.iter().sum::<usize>();
        }
        Some(display)
    }

    /// One cell of a table that is a block of its own. Its row is read with the
    /// two lines at the top alone, because no other row has a say in it.
    fn cell_display(
        &self,
        at: usize,
        start: usize,
        row: Range<usize>,
        low: usize,
        high: usize,
    ) -> Option<Display> {
        let source = self.source.as_str();
        let top = start..line_end(source, (line_end(source, start) + 1).min(source.len()));
        let mut text = source.get(top.clone())?.to_owned();
        let mut own = row.start - start;
        if row.start > top.end {
            text.push('\n');
            own = text.len();
            text.push_str(source.get(row.clone())?);
        }
        let doc = fragment(&text)?;
        let place = own + low - row.start;
        let Spot::Leaf(leaf) = doc.spot(place)? else {
            return None;
        };
        if !matches!(doc.blocks[leaf].kind, Kind::Table) {
            return None;
        }
        let lines = doc.region(leaf);
        let line = lines.iter().find(|line| line.end >= place)?;
        let line = row.start + line.start.checked_sub(own)?..row.start + line.end - own;
        let cell = cell_at(source, line, low, high)?;
        self.spelled_display(at, Kind::Table, vec![cell], None)
    }

    /// A block that is displayed as source anyway becomes editable. It leaves
    /// out the blanks at its end, which show as soon as the caret is behind them.
    fn raw_display(&self, at: usize, high: usize) -> Option<Display> {
        let block = &self.blocks[at];
        let raw = self.source.get(block.source.clone())?;
        if block.node.ty().name() != "codeBlock" || block.node.text_content() != raw {
            return None;
        }
        if high > block.source.end {
            let end = line_end(&self.source, block.source.end);
            let lines = physical_lines(&self.source, block.source.start..end)?;
            return self.spelled_display(at, Kind::Html, lines, Some(1));
        }
        let lines = physical_lines(&self.source, block.source.clone())?;
        Some(Display {
            place: Place::Leaf {
                kind: Kind::Html,
                lines,
            },
            prefix: block.source.start..block.source.start,
            text: 1..1 + block.node.content().size(),
            syntax: Vec::new(),
            outside: None,
            rows: Vec::new(),
            at,
            replaced: 0,
            blocks: Vec::new(),
        })
    }

    /// A complete block, `front` positions into the one at `at`, as one
    /// paragraph with its source.
    fn whole_display(
        &self,
        at: usize,
        kind: Kind,
        lines: Vec<Range<usize>>,
        (front, path): (usize, Vec<usize>),
    ) -> Option<Display> {
        let source = self.source.as_str();
        let block = &self.blocks[at];
        let start = lines.first()?.start;
        let old = path.iter().fold(&block.node, |node, &i| node.child(i));
        let size = old.node_size();
        let paragraph = self
            .doc
            .ty()
            .schema()
            .node("paragraph", None, Fragment::empty(), vec![])
            .ok()?;
        let (leaf, text_map, syntax) =
            spelled(source, &lines, &paragraph, front + 1, &TextMap::default())?;
        let (text, added) = (leaf.content().size(), leaf.node_size());
        let (prefix, block) = if path.is_empty() {
            let whole = Block {
                node: leaf,
                text_map,
                ..blank(block)
            };
            (start..start, whole)
        } else {
            let node = with_leaf(&block.node, &path, leaf);
            let old = front..front + size;
            let inner = respelled(source, block, node, old, added, &text_map, false);
            (line_start(source, start)..start, inner)
        };
        Some(Display {
            place: Place::Leaf { kind, lines },
            prefix,
            text: front + 1..front + 1 + text,
            syntax,
            outside: Some(Outside {
                before: front,
                shown: front + added,
                plain: front + size,
            }),
            rows: Vec::new(),
            at,
            replaced: 1,
            blocks: vec![block],
        })
    }

    /// The leaf with these lines, spelled out in its ordinary place.
    fn spelled_display(
        &self,
        at: usize,
        kind: Kind,
        lines: Vec<Range<usize>>,
        position: Option<usize>,
    ) -> Option<Display> {
        let source = self.source.as_str();
        let block = &self.blocks[at];
        let (first, last) = (lines.first()?.clone(), lines.last()?.clone());
        // Find the displayed leaf by what it shows of these lines.
        let within = |unit: &&Unit| unit.source.start >= first.start && unit.source.end <= last.end;
        let position = position
            .or_else(|| {
                let unit = block.text_map.units.iter().find(within)?;
                Some(unit.rich.start)
            })
            .or_else(|| {
                let base: usize = self.blocks[..at]
                    .iter()
                    .map(|block| block.node.node_size())
                    .sum();
                (first.start..=last.end)
                    .filter(|&byte| source.is_char_boundary(byte))
                    .find_map(|byte| self.rich_position(byte))
                    .and_then(|found| found.checked_sub(base))
            })?;
        let (start, path) = textblock(&block.node, position)?;
        let old = path.iter().fold(&block.node, |node, &i| node.child(i));
        let size = old.content().size();
        // An image or equation alone is an object with its own controls.
        let opened =
            matches!(self.opened, Opened::Image(at) if (first.start..=last.end).contains(&at));
        if old.child_count() == 1
            && matches!(old.child(0).ty().name(), "image" | equations::NODE)
            && !(opened && old.child(0).ty().name() == "image")
        {
            return None;
        }
        if matches!(kind, Kind::Paragraph)
            && lines.len() == 1
            && is_long_plain_text(source, first.clone(), old)
        {
            return None;
        }
        let owned = |unit: &Unit| unit.rich.start >= start && unit.rich.end <= start + size;
        let units = &block.text_map.units;
        if units
            .iter()
            .any(|unit| owned(unit) && !within(&unit) && !unit.source.is_empty())
        {
            return None;
        }
        let (leaf, spelling, syntax) = spelled(source, &lines, old, start, &block.text_map)?;
        let added = leaf.content().size();
        let table = matches!(kind, Kind::Table);
        let node = with_leaf(&block.node, &path, leaf);
        Some(Display {
            place: Place::Leaf { kind, lines },
            prefix: line_start(source, first.start)..first.start,
            text: start..start + added,
            syntax,
            outside: Some(Outside {
                before: start,
                shown: start + added,
                plain: start + size,
            }),
            rows: Vec::new(),
            at,
            replaced: 1,
            blocks: vec![respelled(
                source,
                block,
                node,
                start..start + size,
                added,
                &spelling,
                table,
            )],
        })
    }

    /// The row with these lines as one cell of text.
    fn row_display(&self, at: usize, lines: Vec<Range<usize>>) -> Option<Display> {
        let source = self.source.as_str();
        let block = &self.blocks[at];
        let first = lines.first()?.clone();
        let base: usize = self.blocks[..at]
            .iter()
            .map(|block| block.node.node_size())
            .sum();
        let within =
            |unit: &&Unit| unit.source.start >= first.start && unit.source.end <= first.end;
        let position = match block.text_map.units.iter().find(within) {
            Some(unit) => unit.rich.start,
            None => (first.start..=first.end)
                .filter(|&byte| source.is_char_boundary(byte))
                .find_map(|byte| self.rich_position(byte))?
                .checked_sub(base)?,
        };
        let (text, path) = textblock(&block.node, position)?;
        let (row_path, cell) = path.split_at(path.len().checked_sub(2)?);
        let row = row_path.iter().fold(&block.node, |node, &i| node.child(i));
        if row.ty().name() != "tableRow" {
            return None;
        }
        let cells = row.content();
        let start = text.checked_sub(2)?
            - cells
                .iter()
                .take(cell[0])
                .map(Node::node_size)
                .sum::<usize>();
        let schema = self.doc.ty().schema();
        let empty = schema
            .node("paragraph", None, Fragment::empty(), vec![])
            .ok()?;
        let (paragraph, spelling, _) =
            spelled(source, &lines, &empty, start + 2, &TextMap::default())?;
        let shown = start + 2..start + 2 + paragraph.content().size();
        let model = row.maybe_child(0)?;
        let mut attrs = model.attrs().clone();
        attrs.insert("colspan".into(), row.child_count().into());
        attrs.insert("colwidth".into(), serde_json::Value::Null);
        let cell = schema
            .node(
                model.ty().name(),
                Some(attrs),
                Fragment::from(vec![paragraph]),
                vec![],
            )
            .ok()?;
        let (size, added) = (cells.size(), cell.node_size());
        let node = with_leaf(&block.node, row_path, row.copy(Fragment::from(vec![cell])));
        let syntax = bars(source, &lines, &spelling);
        let place = Place::Row { lines };
        Some(Display {
            place,
            prefix: first.start..first.start,
            text: shown,
            syntax,
            outside: Some(Outside {
                before: start,
                shown: start + added,
                plain: start + size,
            }),
            rows: Vec::new(),
            at,
            replaced: 1,
            blocks: vec![respelled(
                source,
                block,
                node,
                start..start + size,
                added,
                &spelling,
                true,
            )],
        })
    }

    fn blank_display(&self, at: usize, rows: &[usize]) -> Option<Display> {
        let source = self.source.as_str();
        let line = line_start(source, at)..line_end(source, at);
        if !source[line.clone()]
            .trim_matches([' ', '\t', '>'])
            .is_empty()
        {
            return None;
        }
        // Only the blocks around the line decide; parse no more than those.
        // The ordinary rows of blank lines are among them, without a source.
        let mut after = self
            .blocks
            .partition_point(|block| block.source.end < line.start);
        while self
            .blocks
            .get(after)
            .is_some_and(|block| block.source.is_empty())
        {
            after += 1;
        }
        let owner = self
            .blocks
            .get(after)
            .filter(|block| block.source.start <= line.end);
        if owner.is_some_and(|block| block.opaque || block.frontmatter.is_some()) {
            return None;
        }
        let from = match owner {
            Some(block) => line_start(source, block.source.start),
            None => self.blocks[..after]
                .iter()
                .rev()
                .find(|block| !block.source.is_empty())
                .map_or(0, |block| line_start(source, block.source.start)),
        };
        let to = match owner {
            Some(block) => line_end(source, block.source.end),
            None => self
                .blocks
                .get(after)
                .map_or(source.len(), |block| line_end(source, block.source.end)),
        };
        let doc = fragment(source.get(from..to)?)?;
        let gap = Gap::at(&doc, at - from)?;
        let first = self.blocks[..after]
            .iter()
            .rposition(|block| !block.source.is_empty())
            .map_or(0, |i| i + 1);
        let near = |rows: &mut dyn Iterator<Item = usize>| -> Vec<usize> {
            rows.filter_map(|row| row.checked_sub(from)).collect()
        };
        let mut shown = near(&mut rows.iter().copied());
        if shown.is_empty()
            || shown
                .iter()
                .any(|&at| gap.lines.iter().all(|l| l.start != at))
        {
            shown = near(
                &mut self.blocks[first..after]
                    .iter()
                    .map(|block| block.source.start),
            );
        }
        let shown = if shown.is_empty() {
            vec![gap.current]
        } else {
            gap.shown(&shown)
        };
        let lines: Vec<_> = shown
            .iter()
            .map(|&i| from + gap.lines[i].start..from + gap.lines[i].end)
            .collect();
        let current = shown.iter().position(|&i| i == gap.current)?;
        let place = Place::Blank {
            line: lines[current].clone(),
        };
        let prefix = line.start..lines[current].start;
        if let Some(owner) = owner {
            // A quote without text has one row, which no source stands for.
            let bare = match doc.spot(at - from) {
                Some(Spot::Blank(quote)) if doc.children(quote).next().is_none() => {
                    displayed(&doc, quote, &owner.node).map(|(front, _)| front + 2)
                }
                _ => None,
            };
            let lines = (&lines[..], current);
            return self.inner_blank(after, owner, place, prefix, lines, &gap, from, bare);
        }
        let blocks: Vec<_> = lines
            .iter()
            .map(|line| self.line_block(line))
            .collect::<Option<_>>()?;
        let start: usize = blocks[..current]
            .iter()
            .map(|block| block.node.node_size())
            .sum();
        let text = start + 1..start + 1 + blocks[current].node.content().size();
        let size =
            |blocks: &[Block]| -> usize { blocks.iter().map(|block| block.node.node_size()).sum() };
        Some(Display {
            place,
            prefix,
            text,
            syntax: Vec::new(),
            outside: Some(Outside {
                before: 0,
                shown: size(&blocks),
                plain: size(&self.blocks[first..after]),
            }),
            rows: lines.iter().map(|line| line.start).collect(),
            at: first,
            replaced: after - first,
            blocks,
        })
    }

    /// A blank line that separates items of a list, or blocks of a quote.
    #[allow(clippy::too_many_arguments)]
    fn inner_blank(
        &self,
        at: usize,
        block: &Block,
        place: Place,
        prefix: Range<usize>,
        (lines, current): (&[Range<usize>], usize),
        gap: &Gap,
        from: usize,
        bare: Option<usize>,
    ) -> Option<Display> {
        let top = |range: Range<usize>, blocks, replaced, outside| Display {
            place: place.clone(),
            prefix: prefix.clone(),
            text: range,
            syntax: Vec::new(),
            outside,
            rows: lines.iter().map(|line| line.start).collect(),
            at,
            replaced,
            blocks,
        };
        let units = &block.text_map.units[..];
        let below = gap.below.map(|below| from + below);
        // What the display has on both sides of the line. An empty item has a
        // position, but no text.
        let empties = block.list_empty_offsets.as_deref().unwrap_or_default();
        let places = || {
            let empties = empties.iter().map(|&(rich, byte)| {
                let at = block.source.start + byte;
                (at..at, rich)
            });
            units
                .iter()
                .map(|unit| (unit.source.clone(), unit.rich.start))
                .chain(empties)
        };
        let next = places()
            .filter(|(source, _)| below.is_some_and(|below| source.start >= below))
            .min_by_key(|(source, _)| source.start)
            .map(|(_, rich)| rich);
        let last = places()
            .filter(|(source, _)| source.end <= lines[0].start)
            .max_by_key(|(source, _)| source.end)
            .map(|(_, rich)| rich);
        let paragraphs: Vec<_> = lines
            .iter()
            .map(|line| self.line_block(line))
            .collect::<Option<_>>()?;
        // A quote may have a row for this line in the ordinary display.
        let base: usize = self.blocks[..at]
            .iter()
            .map(|block| block.node.node_size())
            .sum();
        let line = lines[current].clone();
        if lines.len() == 1
            && let Some(found) = self.rich_position(line.start)
            && let Some((start, path)) = textblock(&block.node, found.checked_sub(base)?)
            && path
                .iter()
                .fold(&block.node, |node, &i| node.child(i))
                .content()
                .size()
                == 0
        {
            return Some(top(start..start, Vec::new(), 0, None));
        }
        let depth = quote_depth(&self.source, line_start(&self.source, line.start));
        let parted = match next {
            _ if let Some(start) = bare => {
                // It stays as the row of the first line, or makes way for it.
                let first = lines[0].start == from + gap.lines[0].start;
                behind(&block.node, start, depth).map(|parting| match first {
                    true => Parting {
                        index: parting.index - 1,
                        start: start - 1,
                        ..parting
                    },
                    false => parting,
                })
            }
            Some(next) => last
                .and_then(|last| parting(&block.node, last, next))
                .or_else(|| {
                    let (start, mut path) = child_at(&block.node, next, depth)?;
                    let index = path.pop()?;
                    Some(Parting { path, index, start })
                }),
            None => behind(&block.node, last?, depth),
        };
        let Parting { path, index, start } = parted?;
        let container = path.iter().fold(&block.node, |node, &i| node.child(i));
        let list = is_list(container);
        // Behind the last text the ordinary display can have an empty row.
        let gone = if next.is_none() || bare.is_some() {
            index..container.child_count()
        } else {
            index..index
        };
        let taken: usize = gone.clone().map(|i| container.child(i).node_size()).sum();
        if list && path.is_empty() {
            // The display divides the list; the source is one list or two.
            let head = divided(&self.source, block, start, index, true)?;
            let tail = divided(&self.source, block, start, index, false)?;
            let before = head.node.node_size()
                + paragraphs[..current]
                    .iter()
                    .map(|block| block.node.node_size())
                    .sum::<usize>();
            let size = paragraphs[current].node.content().size();
            let mut blocks = vec![head];
            blocks.extend(paragraphs);
            let shown: usize = blocks.iter().map(|block| block.node.node_size()).sum();
            blocks.push(tail);
            let outside = Outside {
                before: start,
                shown: shown + 1,
                plain: start,
            };
            return Some(top(before + 1..before + 1 + size, blocks, 1, Some(outside)));
        }
        let mut content: Vec<_> = paragraphs.iter().map(|block| block.node.clone()).collect();
        let (path, first) = if list {
            // Inside of another block the two parts are neighbours there.
            content.insert(0, part(container, index, true)?);
            content.push(part(container, index, false)?);
            (path, start + 1)
        } else {
            let mut path = path;
            path.push(index);
            (path, start)
        };
        let gone = if list { 1 } else { gone.len() };
        let node = with_siblings(&block.node, &path, &content, gone)?;
        let added = node.node_size() + taken - block.node.node_size();
        let mut before = first;
        let mut spelled = Vec::new();
        for (i, block) in paragraphs.iter().enumerate() {
            spelled.extend(block.text_map.units.iter().map(|unit| Unit {
                rich: unit.rich.start + before..unit.rich.end + before,
                source: unit.source.clone(),
            }));
            if i < current {
                before += block.node.node_size();
            }
        }
        let shift = |unit: &Unit| {
            let by = if unit.rich.start >= start { added } else { 0 };
            Unit {
                rich: unit.rich.start + by..unit.rich.end + by,
                source: unit.source.clone(),
            }
        };
        let split = block.text_map.inline_start;
        let kept = |unit: &&Unit| taken == 0 || unit.rich.start < start;
        let mut text: Vec<_> = units[..split].iter().filter(kept).map(shift).collect();
        let place = text.partition_point(|unit| unit.rich.start < start);
        text.splice(place..place, spelled);
        let inline_start = text.len();
        text.extend(units[split..].iter().map(shift));
        let size = paragraphs[current].node.content().size();
        let empties: Vec<_> = empties
            .iter()
            .map(|&(rich, byte)| (if rich >= start { rich + added } else { rich }, byte))
            .collect();
        let replaced = Block {
            node,
            text_map: TextMap {
                units: text.into(),
                inline_start,
                wiki: Vec::new(),
            },
            list_empty_offsets: (!empties.is_empty()).then(|| empties.into()),
            source: block.source.clone(),
            ..blank(block)
        };
        let outside = Outside {
            before: start,
            shown: start + added,
            plain: start + taken,
        };
        Some(top(
            before + 1..before + 1 + size,
            vec![replaced],
            1,
            Some(outside),
        ))
    }

    /// A line without content as a paragraph with its own spaces.
    fn line_block(&self, line: &Range<usize>) -> Option<Block> {
        let mut block = super::empty_block(self.doc.ty().schema(), line.start).ok()?;
        let (node, text_map, _) = spelled(
            &self.source,
            std::slice::from_ref(line),
            &block.node,
            1,
            &TextMap::default(),
        )?;
        block.node = node;
        block.text_map = text_map;
        block.source = line.clone();
        Some(block)
    }
}

/// The position in front of a block in `node`, and the child path to it. A
/// block without text has nothing else to go by than its place among those of
/// its kind.
fn displayed(doc: &Document, block: usize, node: &Node) -> Option<(usize, Vec<usize>)> {
    fn collect(
        node: &Node,
        front: usize,
        path: &mut Vec<usize>,
        alike: &dyn Fn(&Node) -> bool,
        found: &mut Vec<(usize, Vec<usize>)>,
    ) {
        if alike(node) {
            found.push((front, path.clone()));
        }
        if node.is_textblock() {
            return;
        }
        let mut at = front + 1;
        for (i, child) in node.content().iter().enumerate() {
            path.push(i);
            collect(child, at, path, alike, found);
            path.pop();
            at += child.node_size();
        }
    }
    let name = |kind| match kind {
        Kind::Code { .. } => Some("codeBlock"),
        Kind::Heading { .. } => Some("heading"),
        Kind::Quote => Some("blockquote"),
        Kind::Rule => Some("horizontalRule"),
        Kind::List { .. } => Some("list"),
        _ => None,
    };
    let own = name(doc.blocks[block].kind)?;
    let alike: Vec<_> = (0..doc.blocks.len())
        .filter(|&i| name(doc.blocks[i].kind) == Some(own))
        .collect();
    let mut shown = Vec::new();
    let same = |node: &Node| match own {
        "list" => is_list(node),
        name => node.ty().name() == name,
    };
    collect(node, 0, &mut Vec::new(), &same, &mut shown);
    let index = alike.iter().position(|&i| i == block)?;
    (alike.len() == shown.len()).then(|| shown.swap_remove(index))
}

/// The derived parts of a block that a changed copy must compute again.
fn blank(block: &Block) -> Block {
    Block {
        source: block.source.clone(),
        node: block.node.clone(),
        opaque: false,
        frontmatter: None,
        text_map: TextMap::default(),
        list_item_offsets: Default::default(),
        list_empty_offsets: None,
        table_cells: Default::default(),
        links: Default::default(),
    }
}

fn is_list(node: &Node) -> bool {
    matches!(node.ty().name(), "bulletList" | "orderedList" | "taskList")
}

/// The items in front of the one at `index`, or the list from there on.
fn part(list: &Node, index: usize, head: bool) -> Option<Node> {
    if index == 0 || index >= list.child_count() {
        return None;
    }
    let children: Vec<_> = if head {
        0..index
    } else {
        index..list.child_count()
    }
    .map(|i| list.child(i).clone())
    .collect();
    if head || list.attrs().get("start").and_then(|v| v.as_u64()).is_none() {
        return Some(list.copy(Fragment::from(children)));
    }
    let mut attrs = list.attrs().clone();
    let start = attrs["start"].as_u64()?;
    attrs.insert("start".into(), (start + index as u64).into());
    list.ty()
        .schema()
        .node(
            list.ty().name(),
            Some(attrs),
            Fragment::from(children),
            list.marks().to_vec(),
        )
        .ok()
}

/// The items before or behind a position of a list, as a block of their own. It
/// has their complete lines, also where they begin or end with markup.
fn divided(raw: &str, block: &Block, at: usize, index: usize, head: bool) -> Option<Block> {
    let node = part(&block.node, index, head)?;
    let shift = if head { 0 } else { at - 1 };
    let mine = |unit: &&Unit| (unit.rich.start < at) == head;
    let moved = |unit: &Unit| Unit {
        rich: unit.rich.start - shift..unit.rich.end - shift,
        source: unit.source.clone(),
    };
    let split = block.text_map.inline_start;
    let units = &block.text_map.units[..];
    let mut text: Vec<_> = units[..split].iter().filter(mine).map(moved).collect();
    let inline_start = text.len();
    text.extend(units[split..].iter().filter(mine).map(moved));
    let empties = block.list_empty_offsets.as_deref().unwrap_or_default();
    let empties = empties.iter().filter(|(pos, _)| (*pos < at) == head);
    let empties: Vec<_> = empties
        .map(|&(pos, byte)| (pos - shift, block.source.start + byte))
        .collect();
    let places = text.iter().map(|unit| unit.source.clone());
    let places = places.chain(empties.iter().map(|&(_, byte)| byte..byte));
    let source = if head {
        let end = line_end(raw, places.map(|place| place.end).max()?);
        block.source.start..end.min(block.source.end)
    } else {
        let start = line_start(raw, places.map(|place| place.start).min()?);
        start.max(block.source.start)..block.source.end
    };
    let empties = empties
        .into_iter()
        .map(|(pos, byte)| (pos, byte - source.start));
    let empties = empties.collect::<Vec<_>>();
    Some(Block {
        node,
        source,
        text_map: TextMap {
            units: text.into(),
            inline_start,
            wiki: Vec::new(),
        },
        list_empty_offsets: (!empties.is_empty()).then(|| empties.into()),
        ..blank(block)
    })
}

/// The leaf's lines as text. Bytes keep the marks that the ordinary display
/// gives them; bytes that only spell markup are reported as syntax.
fn spelled(
    source: &str,
    lines: &[Range<usize>],
    old: &Node,
    start: usize,
    map: &TextMap,
) -> Option<(Node, TextMap, Vec<Range<usize>>)> {
    struct Shown<'a> {
        source: Range<usize>,
        marks: &'a [Mark],
        /// An escape or entity: more bytes than it shows.
        spelling: bool,
    }
    let known = &map.units[..map.inline_start];
    let mut shown: Vec<Shown> = Vec::new();
    let mut offset = start;
    for child in old.content().iter() {
        let end = offset + child.node_size();
        if child.is_text() {
            let from = known.partition_point(|unit| unit.rich.start < offset);
            for unit in known[from..].iter().take_while(|unit| unit.rich.end <= end) {
                let raw = source.get(unit.source.clone())?;
                let spelling = !raw.starts_with('\n') && raw.chars().nth(1).is_some();
                match shown.last_mut() {
                    Some(last)
                        if last.source.end == unit.source.start
                            && last.spelling == spelling
                            && last.marks == child.marks() =>
                    {
                        last.source.end = unit.source.end;
                    }
                    _ => shown.push(Shown {
                        source: unit.source.clone(),
                        marks: child.marks(),
                        spelling,
                    }),
                }
            }
        }
        offset = end;
    }
    shown.sort_by_key(|shown| shown.source.start);
    let schema = old.ty().schema();
    let mut nodes = Vec::new();
    let mut run = String::new();
    let mut marks: &[Mark] = &[];
    let mut units = Vec::new();
    let mut syntax: Vec<Range<usize>> = Vec::new();
    let mut rich = start;
    let mut put = |ch: char, bytes: Range<usize>| {
        let i = shown.partition_point(|shown| shown.source.end <= bytes.start);
        let hit = shown
            .get(i)
            .filter(|shown| shown.source.start <= bytes.start);
        let now = hit.map_or(&[][..], |hit| hit.marks);
        if now != marks && !run.is_empty() {
            nodes.push(schema.text(&run, marks.to_vec()));
            run.clear();
        }
        marks = now;
        run.push(ch);
        let end = rich + ch.len_utf16();
        if hit.is_none_or(|hit| hit.spelling) {
            match syntax.last_mut() {
                Some(last) if last.end == rich => last.end = end,
                _ => syntax.push(rich..end),
            }
        }
        units.push(Unit {
            rich: rich..end,
            source: bytes,
        });
        rich = end;
    };
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            put('\n', lines[i - 1].end..line.start);
        }
        for (at, ch) in source.get(line.clone())?.char_indices() {
            let at = line.start + at;
            put(ch, at..at + ch.len_utf8());
        }
    }
    if !run.is_empty() {
        nodes.push(schema.text(&run, marks.to_vec()));
    }
    if units.is_empty() {
        let at = lines.first()?.start;
        units.push(Unit {
            rich: start..start,
            source: at..at,
        });
    }
    // Spaces and line ends are not markup.
    let text: Vec<_> = nodes
        .iter()
        .flat_map(|node| node.text().unwrap_or_default().chars())
        .collect();
    if map.inline_start == 0 && map.units.is_empty() {
        syntax.clear();
    } else {
        let mut at = start;
        let mut blank = Vec::new();
        for ch in text {
            if ch.is_whitespace() {
                blank.push(at);
            }
            at += ch.len_utf16();
        }
        syntax.retain_mut(|range| {
            while range.start < range.end && blank.binary_search(&range.start).is_ok() {
                range.start += 1;
            }
            while range.start < range.end && blank.binary_search(&(range.end - 1)).is_ok() {
                range.end -= 1;
            }
            range.start < range.end
        });
    }
    let inline_start = units.len();
    Some((
        old.copy(Fragment::from(nodes)),
        TextMap {
            units: units.into(),
            inline_start,
            wiki: Vec::new(),
        },
        syntax,
    ))
}

/// Text of one line that is written as it is shown, and so long that a second
/// copy of it for every key would be felt.
fn is_long_plain_text(source: &str, line: Range<usize>, shown: &Node) -> bool {
    shown.content().size() > LONG_PLAIN_TEXT
        && shown.child_count() == 1
        && shown.child(0).marks().is_empty()
        && shown.child(0).text().is_some_and(|text| {
            !text.contains('\n') && source[line].trim_matches([' ', '\t']) == text.trim_end()
        })
}

/// A block whose positions in `old` are spelled out as `added` new ones.
fn respelled(
    source: &str,
    block: &Block,
    node: Node,
    old: Range<usize>,
    added: usize,
    spelling: &TextMap,
    table: bool,
) -> Block {
    let moved = |at: usize| at - old.len() + added;
    let units = &block.text_map.units;
    let mut text = Vec::with_capacity(units.len() + spelling.units.len());
    let mut objects = Vec::new();
    for (i, unit) in units.iter().enumerate() {
        if unit.rich.start >= old.start && unit.rich.end <= old.end {
            continue;
        }
        let mut unit = unit.clone();
        if unit.rich.start >= old.start {
            unit.rich = moved(unit.rich.start)..moved(unit.rich.end);
        }
        if i < block.text_map.inline_start {
            text.push(unit);
        } else {
            objects.push(unit);
        }
    }
    let place = text.partition_point(|unit| unit.rich.start < old.start);
    text.splice(place..place, spelling.units.iter().cloned());
    let inline_start = text.len();
    text.extend(objects);
    let wiki = block
        .text_map
        .wiki
        .iter()
        .filter_map(|hit| {
            let mut hit = hit.clone();
            if hit.rich.start >= old.end {
                hit.rich = moved(hit.rich.start)..moved(hit.rich.end);
            } else if hit.rich.end > old.start {
                // Its whole spelling is visible here, and all of it opens the
                // page.
                let link = &hit.link.source;
                let units = &spelling.units;
                let from = units.partition_point(|unit| unit.source.start < link.start);
                let to = units.partition_point(|unit| unit.source.end <= link.end);
                let last = units.get(to.checked_sub(1)?)?;
                hit.rich = units.get(from)?.rich.start..last.rich.end;
            }
            Some(hit)
        })
        .collect();
    let empties = block.list_empty_offsets.as_deref().map(|offsets| {
        offsets
            .iter()
            .filter(|(at, _)| !(old.start..=old.end).contains(at))
            .map(|&(at, byte)| (if at > old.start { moved(at) } else { at }, byte))
            .collect()
    });
    let table_cells = if table {
        table_rows::moved_cells(block, source, &old, added)
    } else {
        Default::default()
    };
    Block {
        node,
        text_map: TextMap {
            units: text.into(),
            inline_start,
            wiki,
        },
        list_empty_offsets: empties,
        table_cells,
        source: block.source.clone(),
        ..blank(block)
    }
}

/// The bars of a row that is shown as text, and its line of alignments.
fn bars(source: &str, lines: &[Range<usize>], spelling: &TextMap) -> Vec<Range<usize>> {
    let mut syntax: Vec<Range<usize>> = Vec::new();
    let mut slashes = 0;
    for unit in spelling.units.iter() {
        let raw = source.get(unit.source.clone()).unwrap_or_default();
        let marks = lines
            .get(1)
            .is_some_and(|line| unit.source.start >= line.start);
        if (raw == "|" && slashes % 2 == 0) || marks && !raw.trim().is_empty() {
            match syntax.last_mut() {
                Some(last) if last.end == unit.rich.start => last.end = unit.rich.end,
                _ => syntax.push(unit.rich.clone()),
            }
        }
        slashes = if raw == "\\" { slashes + 1 } else { 0 };
    }
    syntax
}

/// A heading or list with nothing but its marker, while the caret is there.
fn lone_marker(
    doc: &Document,
    spot: Spot,
    low: usize,
    high: usize,
) -> Option<(usize, Range<usize>)> {
    let (block, marker) = match spot {
        Spot::Leaf(leaf) => {
            if !matches!(doc.blocks[leaf].kind, Kind::Heading { setext: false, .. }) {
                return None;
            }
            let start = doc.blocks[leaf].span.start;
            let rest = doc.source[start..].trim_start_matches('#');
            (leaf, start..doc.source.len() - rest.len())
        }
        Spot::EmptyItem(item) => {
            let list = doc.blocks[item].parent?;
            if doc.children(list).count() > 1 || doc.children(item).next().is_some() {
                return None;
            }
            (list, doc.head(item)?.marker.clone())
        }
        Spot::Blank(_) => return None,
    };
    (marker.end == line_end(doc.source, marker.end) && low >= marker.start && high <= marker.end)
        .then_some((block, marker))
}

fn physical_lines(source: &str, range: Range<usize>) -> Option<Vec<Range<usize>>> {
    let mut start = range.start;
    let lines = source.get(range)?.split('\n').map(|line| {
        let line = start..start + line.len();
        start = line.end + 1;
        line
    });
    Some(lines.collect())
}

/// The end of the lines without text below a block that can have code without a
/// second fence at its end. Whether they belong to it is for the parser to say.
fn below_open_code(source: &str, block: &Block) -> Option<usize> {
    let raw = source.get(block.source.clone())?;
    if !(raw.contains("```") || raw.contains("~~~"))
        || matches!(block.node.ty().name(), "paragraph" | "heading" | "table")
    {
        return None;
    }
    let end = line_end(source, block.source.end);
    let blank = |byte: &&u8| matches!(byte, b' ' | b'\t' | b'\n' | b'>');
    let rest = &source.as_bytes()[end..];
    let to = end + rest.iter().take_while(blank).count();
    if to == source.len() {
        Some(to)
    } else {
        source[..to].rfind('\n').filter(|&to| to > end)
    }
}

/// The text of the table cell around a selection. Its padding is not text,
/// except where the caret already stands behind typed spaces.
fn cell_at(source: &str, line: Range<usize>, low: usize, high: usize) -> Option<Range<usize>> {
    let text = source.get(line.clone())?;
    let pipes = cell::bars(text).into_iter().map(|bar| line.start + bar);
    let pipes: Vec<_> = pipes.collect();
    let space = [' ', '\t'];
    let before = pipes.iter().rev().find(|&&pipe| pipe < low);
    let after = pipes.iter().find(|&&pipe| pipe >= low);
    if before.is_none() && text.trim_start_matches(space).starts_with('|')
        || after.is_none()
            && before.is_some_and(|&pipe| source[pipe + 1..line.end].trim_matches(space).is_empty())
    {
        return None;
    }
    let start = before.map_or(line.start, |pipe| pipe + 1);
    let end = after.copied().unwrap_or(line.end);
    if high > end {
        return None;
    }
    let raw = &source[start..end];
    let from = start + raw.len() - raw.trim_start_matches(space).len();
    let to = start + raw.trim_end_matches(space).len();
    let (from, to) = if from >= to {
        let at = start + usize::from(raw.len() > 1);
        (at, at)
    } else {
        (from, to)
    };
    Some(from.min(low)..to.max(high))
}

fn quote_depth(source: &str, line: usize) -> usize {
    source[line..line_end(source, line)]
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'>'))
        .filter(|&b| b == b'>')
        .count()
}

/// The textblock around a position in `node`: where its content starts, and
/// the child path to it. Positions count from in front of `node`.
fn textblock(node: &Node, at: usize) -> Option<(usize, Vec<usize>)> {
    let mut node = node;
    let mut start = 1;
    let mut path = Vec::new();
    while !node.is_textblock() {
        let mut offset = start;
        let mut found = None;
        for (i, child) in node.content().iter().enumerate() {
            let end = offset + child.node_size();
            if offset < at && at < end {
                found = Some((i, offset, child));
                break;
            }
            offset = end;
        }
        let (i, offset, child) = found?;
        path.push(i);
        start = offset + 1;
        node = child;
    }
    (start..=start + node.content().size())
        .contains(&at)
        .then_some((start, path))
}

/// The child that holds a position, `depth` quotes deep.
fn child_at(node: &Node, at: usize, depth: usize) -> Option<(usize, Vec<usize>)> {
    let mut node = node;
    let mut start = 1;
    let mut path = Vec::new();
    let mut quotes = usize::from(node.ty().name() == "blockquote");
    loop {
        let mut offset = start;
        let mut found = None;
        for (i, child) in node.content().iter().enumerate() {
            let end = offset + child.node_size();
            if offset < at && at < end {
                found = Some((i, offset, child));
                break;
            }
            offset = end;
        }
        let (i, offset, child) = found?;
        path.push(i);
        if quotes == depth {
            return (node.ty().name() == "blockquote").then_some((offset, path));
        }
        quotes += usize::from(child.ty().name() == "blockquote");
        start = offset + 1;
        node = child;
    }
}

/// The place behind the block with this position, `depth` quotes deep.
fn behind(node: &Node, at: usize, depth: usize) -> Option<Parting> {
    let (start, mut path) = child_at(node, at, depth)?;
    let index = path.pop()?;
    let quote = path.iter().fold(node, |node, &i| node.child(i));
    Some(Parting {
        path,
        index: index + 1,
        start: start + quote.child(index).node_size(),
    })
}

fn with_leaf(node: &Node, path: &[usize], leaf: Node) -> Node {
    match path.split_first() {
        None => leaf,
        Some((&i, rest)) => node.copy(
            node.content()
                .replace_child(i, with_leaf(node.child(i), rest, leaf)),
        ),
    }
}

/// Inserts nodes in front of the child at the end of the path, and takes away
/// `gone` children from there on.
fn with_siblings(node: &Node, path: &[usize], new: &[Node], gone: usize) -> Option<Node> {
    let (&i, rest) = path.split_first()?;
    if rest.is_empty() {
        let mut children: Vec<_> = node.content().iter().cloned().collect();
        children.splice(i..i + gone, new.iter().cloned());
        return Some(node.copy(Fragment::from(children)));
    }
    let child = with_siblings(node.child(i), rest, new, gone)?;
    Some(node.copy(node.content().replace_child(i, child)))
}

/// Where two places of a display part.
struct Parting {
    /// The child path to the innermost node with both of them.
    path: Vec<usize>,
    /// Its child with the second place, and the position in front of it.
    index: usize,
    start: usize,
}

fn parting(node: &Node, first: usize, second: usize) -> Option<Parting> {
    let mut node = node;
    let mut start = 1;
    let mut path = Vec::new();
    loop {
        let mut offset = start;
        let mut mine = None;
        let mut other = None;
        for (i, child) in node.content().iter().enumerate() {
            let end = offset + child.node_size();
            if (offset..end).contains(&first) {
                mine = Some(i);
            }
            if (offset..end).contains(&second) {
                other = Some((i, offset, child));
            }
            offset = end;
        }
        let (index, start_of, child) = other?;
        if mine? != index {
            return Some(Parting {
                path,
                index,
                start: start_of,
            });
        }
        if child.is_textblock() || child.is_leaf() {
            return None;
        }
        path.push(index);
        start = start_of + 1;
        node = child;
    }
}

#[cfg(test)]
#[path = "focus_tests.rs"]
mod tests;
