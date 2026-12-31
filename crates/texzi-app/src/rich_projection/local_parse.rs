//! Follows a change of the source without reading all of it again. The parser
//! gets the changed blocks with an unchanged neighbour on each side. If both
//! neighbours come out as they were, nothing beyond them can differ: the other
//! blocks keep their nodes and only move in the source.
use super::{Block, PendingBreak, Projection, frontmatter, line_end, line_start};
use nsh_base::rich_editor::model::Fragment;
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
struct Change {
    start: usize,
    old_end: usize,
    new_end: usize,
}

impl Change {
    fn between(old: &str, new: &str) -> Self {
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
            literal_footnotes: Vec::new(),
            unbound_atoms: Vec::new(),
            pending_break: None,
            focus: None,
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
    fn read(
        &self,
        schema: &nsh_base::rich_editor::model::Schema,
    ) -> Option<Result<Vec<Block>, Side>> {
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
