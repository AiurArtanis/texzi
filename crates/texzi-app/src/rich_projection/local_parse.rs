//! Follows a change of the source without reading all of it again. The parser
//! gets the changed blocks with an unchanged neighbour on each side. If both
//! neighbours come out as they were, nothing beyond them can differ: the other
//! blocks keep their nodes and only move in the source.
use super::{
    Block, PendingBreak, Projection, frontmatter, line_end, line_start, table_rows,
    text_map::{TextMap, Unit},
};
use nsh_base::rich_editor::model::{Fragment, Node, Schema};
use std::ops::Range;
use texzi_markdown::mapping::shifted_range;

/// Wider windows to try before the whole document is read.
const ATTEMPTS: usize = 4;

#[cfg(test)]
thread_local! {
    /// How many changes were followed, and how many bytes the parser read.
    pub(crate) static FOLLOWED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// What differs between two texts.
#[derive(Clone, Copy)]
pub(super) struct Change {
    start: usize,
    old_end: usize,
    new_end: usize,
}

impl Change {
    pub(super) fn between(old: &str, new: &str) -> Self {
        const STEP: usize = 1024;
        let (old, new) = (old.as_bytes(), new.as_bytes());
        let steps = old.chunks_exact(STEP).zip(new.chunks_exact(STEP));
        let start = STEP * steps.take_while(|(a, b)| a == b).count();
        let bytes = old[start..].iter().zip(&new[start..]);
        let start = start + bytes.take_while(|(a, b)| a == b).count();
        let (a, b) = (&old[start..], &new[start..]);
        let steps = a.rchunks_exact(STEP).zip(b.rchunks_exact(STEP));
        let tail = STEP * steps.take_while(|(a, b)| a == b).count();
        let bytes = a[..a.len() - tail].iter().rev();
        let bytes = bytes.zip(b[..b.len() - tail].iter().rev());
        let tail = tail + bytes.take_while(|(a, b)| a == b).count();
        Self {
            start,
            old_end: old.len() - tail,
            new_end: new.len() - tail,
        }
    }

    /// Where the text of a range is now, and whether the change was in it.
    /// `None` if the change took away what was at one of its ends.
    pub(super) fn followed(&self, range: &Range<usize>) -> Option<(Range<usize>, bool)> {
        let moved = |at: usize| at + self.new_end - self.old_end;
        if range.end <= self.start {
            Some((range.clone(), false))
        } else if self.old_end <= range.start {
            Some((moved(range.start)..moved(range.end), false))
        } else {
            let inside = range.start < self.start && self.old_end < range.end;
            inside.then(|| (range.start..moved(range.end), true))
        }
    }

    /// The new range of something behind the change.
    fn moved(&self, range: &Range<usize>) -> Option<Range<usize>> {
        shifted_range(range, self.old_end, self.new_end)
    }
}

/// The neighbour that is no longer what it was.
enum Side {
    Before,
    Behind,
}

/// The parts of a document that other blocks refer to by name.
enum Names {
    /// These blocks, in their order.
    Blocks(Vec<usize>),
    /// Something else could define a name as well.
    Unknown,
}

impl Block {
    fn is_real(&self) -> bool {
        !self.source.is_empty()
    }

    /// Lists of one kind join over blank lines, and one source list can be
    /// shown as several. One that is shown as source counts as well.
    fn can_join(&self, source: &str) -> bool {
        if self.opaque {
            let first = source.as_bytes().get(self.source.start);
            return first.is_some_and(|b| matches!(b, b'-' | b'+' | b'*' | b'0'..=b'9'));
        }
        matches!(
            self.node.ty().name(),
            "bulletList" | "orderedList" | "taskList"
        )
    }

    /// Whether no line below can belong to this block.
    fn is_closed(&self, source: &str) -> bool {
        self.node.ty().name() == "heading" && !source[self.source.clone()].contains('\n')
    }

    fn moved(&self, old: usize, new: usize) -> Option<Self> {
        let mut block = self.clone();
        block.source = shifted_range(&self.source, old, new)?;
        block.text_map.shift_source_between(old, new)?;
        Some(block)
    }
}

impl Projection {
    /// The projection of another source, usually of this one after an edit.
    pub(crate) fn follow(
        &self,
        source: String,
        notes: Vec<usize>,
        pending: Option<PendingBreak>,
    ) -> Result<Self, String> {
        let mut next = self.follow_text(source, notes, pending)?;
        next.keep_places(self);
        Ok(next)
    }

    fn follow_text(
        &self,
        source: String,
        notes: Vec<usize>,
        pending: Option<PendingBreak>,
    ) -> Result<Self, String> {
        let schema = self.doc.ty().schema();
        if !notes.is_empty() || pending.is_some() {
            return Self::parse_session(schema, source, notes, pending);
        }
        let Some(blocks) = self.blocks_after_change(&source) else {
            return Self::parse_for_view(schema, source, None);
        };
        let nodes: Vec<_> = blocks.iter().map(|block| block.node.clone()).collect();
        let next = Self {
            source,
            doc: self.plain_doc().copy(Fragment::from(nodes)),
            blocks,
            opaque_free: Default::default(),
            paragraph_lines: Default::default(),
            handle_siblings: Default::default(),
            footnote_index: Default::default(),
            resources: Default::default(),
            authored_resources: Default::default(),
            link_names: self.link_names.next(),
            literal_footnotes: Vec::new(),
            unbound_atoms: Vec::new(),
            pending_break: None,
            focus: None,
            opened: Default::default(),
            identities: Default::default(),
            generated_spaces: Default::default(),
        };
        #[cfg(test)]
        next.assert_like_a_complete_import(&self.source);
        Ok(next)
    }

    fn blocks_after_change(&self, source: &str) -> Option<Vec<Block>> {
        let old = self.source.as_str();
        // Notes are numbered and resolved across the document.
        if !self.literal_footnotes.is_empty()
            || !self.unbound_atoms.is_empty()
            || self.pending_break.is_some()
            || source.contains("[^")
            || old.contains("[^")
        {
            return None;
        }
        let blocks = self.plain_blocks();
        let change = Change::between(old, source);
        // Properties end at their own last line. Without one, any later line
        // can still make the first line their opening.
        if blocks.first()?.frontmatter.is_some() {
            if change.start <= blocks[0].source.end {
                return None;
            }
        } else if frontmatter::opening_end(old).is_some()
            || frontmatter::opening_end(source).is_some()
        {
            return None;
        }
        let Names::Blocks(definitions) = names(&blocks, old, source) else {
            return None;
        };
        if let Some(blocks) = self.table_row_after_change(&blocks, change, source) {
            return Some(blocks);
        }
        let real_before = |at: usize| (0..at).rev().find(|&i| blocks[i].is_real());
        let real_from = |at: usize| (at..blocks.len()).find(|&i| blocks[i].is_real());
        let joins = |i: usize| blocks[i].can_join(old);
        // The changed blocks, with those that the change touches.
        let mut first = blocks.partition_point(|block| block.source.end < change.start);
        let mut last = blocks
            .partition_point(|block| block.source.start <= change.old_end)
            .max(first);
        for _ in 0..ATTEMPTS {
            let mut before = real_before(first);
            while let Some(i) = before
                && joins(i)
                && let Some(above) = real_before(i)
                && joins(above)
            {
                before = Some(above);
            }
            // Behind a block without a blank line, the next one can depend on
            // how it was read.
            let mut behind = real_from(last);
            while let Some(i) = behind
                && let Some(below) = real_from(i + 1)
                && (joins(i) && joins(below)
                    || !blocks[i].is_closed(old)
                        && old[blocks[i].source.end..blocks[below].source.start]
                            .matches('\n')
                            .count()
                            < 2)
            {
                behind = Some(below);
            }
            let start = before.map_or(0, |i| line_start(source, blocks[i].source.start));
            let end = match behind {
                Some(i) => {
                    let end = line_end(source, change.moved(&blocks[i].source)?.end);
                    // With the blank line below, if there is one.
                    let blank = source[end..].bytes().take(2).take_while(|&b| b == b'\n');
                    end + blank.count()
                }
                None => source.len(),
            };
            if (end - start) * 2 > source.len() && end - start > 4096
                || start == 0 && end == source.len()
            {
                return None;
            }
            // A new or lost definition can change any other block.
            let inner = |side: Option<usize>| side.map(|i| blocks[i].source.clone());
            let from = real_before(first)
                .and_then(|i| inner(Some(i)))
                .map_or(0, |range| range.end);
            let to = real_from(last)
                .and_then(|i| inner(Some(i)))
                .map_or(old.len(), |range| range.start);
            let new_to = (to + change.new_end).checked_sub(change.old_end)?;
            if old.get(from..to)?.contains("]:") || source.get(from..new_to)?.contains("]:") {
                return None;
            }
            let window = Window {
                old,
                source,
                blocks: &blocks,
                change,
                before,
                first,
                last,
                behind,
                range: start..end,
                definitions: &definitions,
            };
            match window.read(self.doc.ty().schema())? {
                Ok(blocks) => return Some(blocks),
                Err(Side::Before) => first = before?,
                Err(Side::Behind) => last = behind? + 1,
            }
        }
        None
    }
}

/// Whether the texts of a table have their places. One that is not found in the
/// source leaves the table without any. The heading has to have a text, or this
/// would not be known.
fn is_mapped(table: &Block) -> bool {
    let texts = table.text_map.parts().0;
    let first = texts.first().map(|unit| unit.rich.start);
    first.is_some_and(|at| at <= table.node.child(0).node_size())
}

/// The two lines at the top of a table and one other, read as a table.
struct Row {
    text: String,
    block: Block,
    /// Where the row begins: its place in the text and in the display.
    line: usize,
    rich: usize,
}

impl Row {
    fn read(schema: &Schema, heading: &str, line: &str) -> Option<Self> {
        let text = [heading, line].concat();
        #[cfg(test)]
        FOLLOWED.set({
            let (count, bytes) = FOLLOWED.get();
            (count, bytes + text.len())
        });
        let read = Projection::parse_notes(schema, text, Vec::new(), false, None, false).ok()?;
        let [block] = read.blocks.as_slice() else {
            return None;
        };
        if block.opaque || block.node.child_count() != 2 || !is_mapped(block) {
            return None;
        }
        Some(Self {
            block: block.clone(),
            line: heading.len(),
            rich: 1 + block.node.child(0).node_size(),
            text: read.source,
        })
    }

    fn node(&self) -> &Node {
        self.block.node.child(1)
    }

    /// The units of the row for its place in the table, texts and objects.
    fn units(&self, line: usize, rich: usize) -> Option<[Vec<Unit>; 2]> {
        let (texts, objects) = self.block.text_map.parts();
        let placed = |units: &[Unit]| -> Option<Vec<Unit>> {
            units
                .iter()
                .filter(|unit| unit.rich.start >= self.rich)
                .map(|unit| {
                    Some(Unit {
                        rich: shifted_range(&unit.rich, self.rich, rich)?,
                        source: shifted_range(&unit.source, self.line, line)?,
                    })
                })
                .collect()
        };
        Some([placed(texts)?, placed(objects)?])
    }
}

impl Projection {
    /// The blocks after a change inside one row of a table. The rows below the
    /// two lines at the top do not depend on each other, so only this one is
    /// read again. It has to come out as it was before the change.
    fn table_row_after_change(
        &self,
        blocks: &[&Block],
        change: Change,
        source: &str,
    ) -> Option<Vec<Block>> {
        let old = self.source.as_str();
        let at = blocks.partition_point(|block| block.source.end < change.start);
        let block = *blocks.get(at)?;
        let top = line_start(old, block.source.start);
        // A change can begin inside a character, between equal bytes.
        let (above, below) = old.as_bytes().split_at(change.start);
        let line = above.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
            ..change.start
                + below
                    .iter()
                    .position(|&b| b == b'\n')
                    .unwrap_or(below.len());
        if block.opaque
            || block.node.ty().name() != "table"
            || !block.text_map.wiki.is_empty()
            || !is_mapped(block)
            || line.start <= top
            || line.start >= block.source.end
            || change.old_end > line.end
        {
            return None;
        }
        let delimiter = line_end(old, top) + 1;
        let heading = top..line_end(old, delimiter.min(old.len())) + 1;
        let end = (line.end + change.new_end).checked_sub(change.old_end)?;
        let (was, is) = (old.get(line.clone())?, source.get(line.start..end)?);
        // Such a line is a row whatever its text is, and needs no definition.
        let plain = |row: &str| {
            let row = row.trim_end_matches([' ', '\t']);
            row.len() > 1
                && row.starts_with('|')
                && row.ends_with('|')
                && !row.contains(['[', '\n'])
        };
        if line.start < heading.end || !plain(was) || !plain(is) {
            return None;
        }
        let (schema, heading_text) = (self.doc.ty().schema(), &old[heading.clone()]);
        let before = Row::read(schema, heading_text, was)?;
        let after = Row::read(schema, heading_text, is)?;
        let (node, map) = (&block.node, &block.text_map);
        let index = 1 + old[heading.end..line.start].matches('\n').count();
        if !before.block.node.same_markup(node)
            || !after.block.node.same_markup(node)
            || before.block.node.child(0) != node.child(0)
            || after.block.node.child(0) != node.child(0)
            || node.maybe_child(index) != Some(before.node())
        {
            return None;
        }
        // All objects of a table have their places, or none has.
        let objects = |row: &Row| !row.block.text_map.parts().1.is_empty();
        if !before.block.text_map.has_objects_of(&before.block.node)
            || !after.block.text_map.has_objects_of(&after.block.node)
            || objects(&after) && !objects(&before) && !map.has_objects_of(node)
        {
            return None;
        }
        let rich = 1 + (0..index).map(|i| node.child(i).node_size()).sum::<usize>();
        let (gone, new) = (before.node().node_size(), after.node().node_size());
        let known = before.units(line.start, rich)?;
        let read = after.units(line.start, rich)?;
        let mut units = Vec::with_capacity(map.units.len() + read[0].len() + read[1].len());
        let (texts, objects) = map.parts();
        let mut ends = Vec::with_capacity(2);
        for ((all, known), read) in [texts, objects].into_iter().zip(&known).zip(read) {
            let first = all.partition_point(|unit| unit.rich.start < rich);
            let last = all.partition_point(|unit| unit.rich.start < rich + gone);
            if all[first..last] != known[..] {
                return None;
            }
            units.extend_from_slice(&all[..first]);
            units.extend(read);
            for unit in &all[last..] {
                units.push(Unit {
                    rich: shifted_range(&unit.rich, gone, new)?,
                    source: change.moved(&unit.source)?,
                });
            }
            ends.push(units.len());
        }
        // The last row can have blanks behind it, which are not the table's.
        let place = |row: &Row| line.start + row.block.source.end - row.line;
        let bottom = if block.source.end > line.end {
            block.source.end + change.new_end - change.old_end
        } else if place(&before) == block.source.end {
            place(&after)
        } else {
            return None;
        };
        let start = block.source.start;
        let changed = Block {
            source: start..bottom,
            node: node.copy(node.content().replace_child(index, after.node().clone())),
            table_cells: table_rows::with_row(
                block,
                (rich..rich + gone, new),
                (line.start - start..line.end - start, is.len()),
                (&after.block, &after.text, after.rich, after.line),
            ),
            text_map: TextMap {
                units: units.into(),
                inline_start: ends[0],
                wiki: Vec::new(),
            },
            ..block.clone()
        };
        #[cfg(test)]
        FOLLOWED.set({
            let (count, bytes) = FOLLOWED.get();
            (count + 1, bytes)
        });
        let mut next: Vec<_> = blocks[..at].iter().map(|&block| block.clone()).collect();
        next.push(changed);
        for block in &blocks[at + 1..] {
            next.push(block.moved(change.old_end, change.new_end)?);
        }
        Some(next)
    }
}

fn names(blocks: &[&Block], old: &str, source: &str) -> Names {
    let mut found = Vec::new();
    if !old.contains("]:") && !source.contains("]:") {
        return Names::Blocks(found);
    }
    for (i, block) in blocks.iter().enumerate() {
        let raw = &old[block.source.clone()];
        if !raw.contains("]:") || block.frontmatter.is_some() {
            continue;
        }
        if block.opaque && raw.starts_with('[') {
            found.push(i);
        } else if block.opaque
            || matches!(
                block.node.ty().name(),
                "bulletList" | "orderedList" | "taskList" | "blockquote"
            )
        {
            return Names::Unknown;
        }
    }
    Names::Blocks(found)
}

/// A stretch of the new source that begins and ends with unchanged blocks.
struct Window<'a> {
    old: &'a str,
    source: &'a str,
    blocks: &'a [&'a Block],
    change: Change,
    /// The first unchanged block of the window, the changed ones, and the last
    /// unchanged one.
    before: Option<usize>,
    first: usize,
    last: usize,
    behind: Option<usize>,
    range: Range<usize>,
    definitions: &'a [usize],
}

impl Window<'_> {
    /// All blocks of the new source, or the side that has to be read as well.
    fn read(&self, schema: &Schema) -> Option<Result<Vec<Block>, Side>> {
        let Self {
            blocks,
            change,
            range,
            ..
        } = self;
        // Definitions keep their order, because the first of a name counts.
        let known = |inside: &dyn Fn(usize) -> bool| -> String {
            let named = self.definitions.iter().filter(|&&i| inside(i));
            named
                .map(|&i| format!("{}\n\n", &self.old[blocks[i].source.clone()]))
                .collect()
        };
        let mut text = known(&|i| self.before.is_some_and(|before| i < before));
        let lead = text.len();
        text.push_str(&self.source[range.clone()]);
        let below = known(&|i| self.behind.is_some_and(|behind| i > behind));
        if !below.is_empty() {
            text.push_str("\n\n");
            text.push_str(&below);
        }
        #[cfg(test)]
        FOLLOWED.set({
            let (count, bytes) = FOLLOWED.get();
            (count + 1, bytes + text.len())
        });
        let read = Projection::parse_notes(schema, text, Vec::new(), false, None, range.start == 0)
            .ok()?
            .blocks;
        let place = |range: &Range<usize>| shifted_range(range, self.range.start, lead);
        let same = |read: &Block, old: &Block, source: &Range<usize>| {
            place(source).as_ref() == Some(&read.source)
                && read.opaque == old.opaque
                && read.node == old.node
        };
        // The unchanged blocks above, from the top of the window.
        let mut at = 0;
        let mut kept = vec![None; read.len()];
        let mut from = 0;
        if let Some(before) = self.before {
            for (i, old) in (before..self.first)
                .map(|i| (i, blocks[i]))
                .filter(|(_, b)| b.is_real())
            {
                let start = place(&old.source)?.start;
                let found =
                    (at..read.len()).find(|&j| read[j].is_real() && read[j].source.start >= start);
                let Some(found) = found.filter(|&j| same(&read[j], old, &old.source)) else {
                    return Some(Err(Side::Before));
                };
                if i == before {
                    from = found;
                }
                kept[found] = Some((i, false));
                at = found + 1;
            }
        }
        // Those below, from its end.
        let mut to = read.len();
        if let Some(behind) = self.behind {
            let mut end = read.len();
            for (i, old) in (self.last..=behind)
                .rev()
                .map(|i| (i, blocks[i]))
                .filter(|(_, b)| b.is_real())
            {
                let source = change.moved(&old.source)?;
                let start = place(&source)?.start;
                let found = (at..end)
                    .rev()
                    .find(|&j| read[j].is_real() && read[j].source.start <= start);
                let Some(found) = found.filter(|&j| same(&read[j], old, &source)) else {
                    return Some(Err(Side::Behind));
                };
                if i == behind {
                    to = found + 1;
                }
                kept[found] = Some((i, true));
                end = found;
            }
        }
        let mut next = Vec::with_capacity(blocks.len() + read.len());
        next.extend(
            blocks[..self.before.unwrap_or(0)]
                .iter()
                .map(|&block| block.clone()),
        );
        for (j, block) in read.into_iter().enumerate().take(to).skip(from) {
            next.push(match kept[j] {
                Some((i, true)) => blocks[i].moved(change.old_end, change.new_end)?,
                Some((i, false)) => blocks[i].clone(),
                None => block.moved(lead, range.start)?,
            });
        }
        let rest = self.behind.map_or(blocks.len(), |behind| behind + 1);
        for block in &blocks[rest..] {
            next.push(block.moved(change.old_end, change.new_end)?);
        }
        Some(Ok(next))
    }
}

#[cfg(test)]
#[path = "local_parse_tests.rs"]
mod tests;
