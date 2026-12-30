//! Selection, paragraph and insertion tools of the text toolbox. Like typing,
//! each edit is one Store transaction planned against the current revision.
use super::*;
use std::sync::atomic::AtomicBool;

const MAX_EDIT_STOPS: usize = 64;
const PAIR_SCAN_BYTES: usize = 256 * 1024;

/// Places edited in this document, oldest first. Views of one document share
/// it, and every receipt moves the stops along with the text.
pub(super) struct EditTrail {
    stops: Vec<doc::SourceByte>,
    revision: doc::Revision,
    /// Stops at or after this index were already visited since the last edit.
    next: usize,
}

impl Default for EditTrail {
    fn default() -> Self {
        Self {
            stops: Vec::new(),
            revision: doc::Revision(0),
            next: 0,
        }
    }
}

impl EditTrail {
    pub(super) fn record(&mut self, receipt: &doc::Receipt) {
        if self.revision != receipt.previous {
            self.stops.clear();
        }
        self.revision = receipt.snapshot.revision;
        self.stops = std::mem::take(&mut self.stops)
            .into_iter()
            .filter_map(|stop| receipt.map_anchor(stop, doc::Affinity::After).ok())
            .collect();
        let body = &receipt.snapshot.body;
        let at = if receipt.is_bulk() {
            first_difference(&receipt.previous_body, body)
        } else {
            let mut shift = 0isize;
            let mut at = None;
            for delta in &receipt.forward {
                let start = delta.range.start.saturating_add_signed(shift);
                at = Some(start + delta.text.len());
                shift += delta.text.len() as isize - delta.range.len() as isize;
            }
            at
        };
        let Some(at) = at else { return };
        let line = |at| body.line_column(at).ok().map(|(line, _)| line);
        self.stops.retain(|stop| line(stop.offset) != line(at));
        self.stops.push(doc::SourceByte::at(&receipt.snapshot, at));
        let extra = self.stops.len().saturating_sub(MAX_EDIT_STOPS);
        self.stops.drain(..extra);
        self.next = self.stops.len();
    }

    fn previous(&mut self, revision: doc::Revision, caret: usize) -> Option<usize> {
        if self.revision != revision || self.stops.is_empty() {
            return None;
        }
        for _ in 0..self.stops.len() {
            self.next = self.next.checked_sub(1).unwrap_or(self.stops.len() - 1);
            let at = self.stops[self.next].offset;
            if at != caret {
                return Some(at);
            }
        }
        Some(caret)
    }
}

fn first_difference(before: &doc::Body, after: &doc::Body) -> Option<usize> {
    const LIMIT: usize = 32 * 1024 * 1024;
    let common = before
        .source()
        .bytes()
        .zip(after.source().bytes())
        .take(LIMIT)
        .take_while(|(a, b)| a == b)
        .count();
    let mut at = common.min(after.len_bytes());
    while after.source().get_byte_slice(..at).is_none() {
        at -= 1;
    }
    Some(at)
}

/// Order in which carets were added. It is valid for one revision only, since
/// an edit merges and moves the ranges.
#[derive(Default)]
pub(super) struct AddedCarets {
    revision: u64,
    ranges: Vec<(usize, usize)>,
}

impl AddedCarets {
    pub(super) fn record(
        &mut self,
        revision: u64,
        before: &doc::SelectionSet,
        after: &doc::SelectionSet,
    ) {
        let ranges = |set: &doc::SelectionSet| -> Vec<_> {
            set.selections
                .iter()
                .map(|s| (s.anchor.position.offset, s.head.position.offset))
                .collect()
        };
        let (before, after) = (ranges(before), ranges(after));
        if self.revision != revision
            || after.len() <= before.len()
            || !before.iter().all(|range| after.contains(range))
        {
            self.ranges.clear();
        }
        self.revision = revision;
        if after.len() > before.len() {
            let added = after.iter().filter(|range| !before.contains(range));
            self.ranges.extend(added);
        }
    }
}

/// Whether the text before `end` ends a line.
fn ends_with_break(body: &doc::Body, end: usize) -> bool {
    end > 0 && body.source().byte(end - 1) == b'\n'
}

/// The nonblank lines around `at`, without the last line's break.
pub(crate) fn paragraph_at(body: &doc::Body, at: usize) -> Option<Range<usize>> {
    let content = |line: usize| {
        let mut range = body.logical_line_bytes(line)?;
        let text = body.source().byte_slice(range.clone());
        if text.chars().all(char::is_whitespace) {
            return None;
        }
        if range.end > range.start && ends_with_break(body, range.end) {
            range.end -= 1;
        }
        Some(range)
    };
    let (line, _) = body.line_column(at).ok()?;
    let mut paragraph = content(line - 1)?;
    for before in (0..line - 1).rev() {
        let Some(range) = content(before) else { break };
        paragraph.start = range.start;
    }
    for after in line.. {
        let Some(range) = content(after) else { break };
        paragraph.end = range.end;
    }
    Some(paragraph)
}

fn paragraph_error() -> String {
    crate::i18n::text("tool.noParagraph").into()
}

/// Innermost pair around the range that holds more than it, as the range
/// inside the pair.
pub(crate) fn enclosed(text: &str, start: usize, end: usize) -> Option<Range<usize>> {
    const PAIRS: [(char, char); 13] = [
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
        ('<', '>'),
        ('（', '）'),
        ('【', '】'),
        ('《', '》'),
        ('〈', '〉'),
        ('「', '」'),
        ('『', '』'),
        ('“', '”'),
        ('‘', '’'),
        ('〔', '〕'),
    ];
    let around = |open: char, close: char, start: usize, end: usize| {
        let mut depth = 0;
        let (at, _) = text[..start].char_indices().rev().find(|&(_, ch)| {
            if ch == close {
                depth += 1;
            } else if ch == open {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
            false
        })?;
        let mut depth = 0;
        let (to, _) = text[end..].char_indices().find(|&(_, ch)| {
            if ch == open {
                depth += 1;
            } else if ch == close {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
            false
        })?;
        Some((at, end + to))
    };
    let brackets = PAIRS.iter().filter_map(|&(open, close)| {
        let (mut at, mut to) = around(open, close, start, end)?;
        // The selection already fills this pair, so take the next one out.
        if (at + open.len_utf8(), to) == (start, end) {
            (at, to) = around(open, close, at, to + close.len_utf8())?;
        }
        Some(at + open.len_utf8()..to)
    });
    // The same mark opens and closes, so pair marks up from the line start.
    let line = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |at| end + at);
    let quotes = ['"', '\'', '`'].into_iter().filter_map(|mark| {
        if text[start..end].contains('\n') {
            return None;
        }
        let marks: Vec<_> = text[line..line_end]
            .match_indices(mark)
            .map(|(at, _)| line + at)
            .collect();
        marks
            .chunks_exact(2)
            .map(|pair| pair[0] + 1..pair[1])
            .find(|inside| inside.start <= start && end <= inside.end && *inside != (start..end))
    });
    brackets
        .chain(quotes)
        .min_by_key(|inside| inside.end - inside.start)
}

impl NativeView {
    pub(super) fn note_added_carets(
        &self,
        revision: u64,
        before: &doc::SelectionSet,
        after: &doc::SelectionSet,
    ) {
        self.added.borrow_mut().record(revision, before, after);
    }

    fn select_ranges(&self, ranges: Vec<(usize, usize)>, primary: usize) -> Result<(), String> {
        let s = self.snapshot()?;
        self.select(
            s.revision,
            s.view_epoch,
            ExternalSelections { ranges, primary },
        )?;
        self.fence();
        self.notify();
        Ok(())
    }

    pub(crate) fn select_paragraph(&self) -> Result<(), String> {
        let body = self.current_body().ok_or_else(paragraph_error)?;
        let s = self.snapshot()?;
        let ranges = s
            .selections
            .ranges
            .iter()
            .map(|&(a, b)| {
                let first = paragraph_at(&body, a.min(b))?;
                let last = paragraph_at(&body, a.max(b)).unwrap_or(first.clone());
                Some((first.start, last.end))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(paragraph_error)?;
        self.select_ranges(ranges, s.selections.primary)
    }

    pub(crate) fn select_enclosed(&self) -> Result<(), String> {
        let s = self.snapshot()?;
        let ranges = s
            .selections
            .ranges
            .iter()
            .map(|&(a, b)| {
                let (start, end) = (a.min(b), a.max(b));
                // A pair spanning more than this is not what a caret is "in".
                let from = s.rope.byte_to_char(start.saturating_sub(PAIR_SCAN_BYTES));
                let to = s
                    .rope
                    .byte_to_char((end + PAIR_SCAN_BYTES).min(s.rope.len_bytes()));
                let base = s.rope.char_to_byte(from);
                let text = s.rope.slice(from..to).to_string();
                enclosed(&text, start - base, end - base).map(|r| (base + r.start, base + r.end))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| crate::i18n::text("tool.noPair").to_owned())?;
        self.select_ranges(ranges, s.selections.primary)
    }

    /// Turns the primary selection into a rectangle. A caret or a one-line
    /// selection grows by one line, so repeating it extends the column.
    pub(crate) fn select_column(&self) -> Result<(), String> {
        let body = self.current_body().ok_or_else(paragraph_error)?;
        let s = self.snapshot()?;
        let at = |byte: usize| body.line_column(byte).map_err(err);
        let ranges = &s.selections.ranges;
        let (mut anchor, mut head) = {
            let &(a, h) = ranges.get(s.selections.primary).ok_or("没有主选区")?;
            (at(a)?, at(h)?)
        };
        if s.rectangular && ranges.len() > 1 {
            // Rows clip at short lines, so the widest row holds the columns.
            let rows = ranges
                .iter()
                .map(|&(a, h)| Ok((at(a)?, at(h)?)))
                .collect::<Result<Vec<_>, String>>()?;
            let left = rows.iter().map(|(a, _)| a.1).max().unwrap_or(1);
            let right = rows.iter().map(|(_, h)| h.1).max().unwrap_or(1);
            let first = rows.iter().map(|(a, _)| a.0).min().unwrap_or(anchor.0);
            let last = rows.iter().map(|(a, _)| a.0).max().unwrap_or(anchor.0);
            anchor = (first, left);
            head = (last + 1, right);
        } else if anchor.0 == head.0 {
            head.0 += 1;
        }
        let lines = anchor.0.min(head.0)..=anchor.0.max(head.0).min(body.logical_line_count());
        if lines.clone().count() < 2 {
            return Err(crate::i18n::text("tool.noLineBelow").into());
        }
        let selected = lines
            .map(|line| {
                let range = body.logical_line_bytes(line - 1)?;
                let text = body.source().byte_slice(range.clone());
                let breaks = usize::from(!range.is_empty() && ends_with_break(&body, range.end));
                let chars = text.len_chars() - breaks;
                let offset =
                    |column: usize| range.start + text.char_to_byte((column - 1).min(chars));
                Some((offset(anchor.1), offset(head.1)))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("行号超出文档")?;
        let primary = selected.len() - 1;
        self.select_rectangle(
            s.revision,
            s.view_epoch,
            ExternalSelections {
                ranges: selected,
                primary,
            },
            false,
        )?;
        self.fence();
        self.notify();
        Ok(())
    }

    pub(crate) fn remove_last_caret(&self) -> Result<(), String> {
        let s = self.snapshot()?;
        let mut ranges = s.selections.ranges;
        if ranges.len() < 2 {
            return Err(crate::i18n::text("tool.oneCaret").into());
        }
        let mut added = {
            let added = self.added.borrow();
            if added.revision == s.revision {
                added.ranges.clone()
            } else {
                Vec::new()
            }
        };
        added.retain(|range| ranges.contains(range));
        let newest = added.pop().unwrap_or(ranges[s.selections.primary]);
        ranges.retain(|range| *range != newest);
        let keep = if s.selections.primary < ranges.len() + 1 {
            added.last().copied()
        } else {
            None
        };
        let primary = keep
            .and_then(|range| ranges.iter().position(|other| *other == range))
            .unwrap_or(0);
        self.select_ranges(ranges, primary)?;
        *self.added.borrow_mut() = AddedCarets {
            revision: s.revision,
            ranges: added,
        };
        Ok(())
    }

    /// Byte offset of the edit before this caret, stepping back each call.
    pub(crate) fn previous_edit(&self) -> Option<(u64, usize)> {
        let (snapshot, _) = self.search_snapshot().ok()?;
        let s = self.snapshot().ok()?;
        let (_, caret) = *s.selections.ranges.get(s.selections.primary)?;
        let at = self
            .owner
            .edit_trail
            .borrow_mut()
            .previous(snapshot.revision, caret)?;
        Some((s.revision, at))
    }

    pub(crate) fn select_byte(&self, at: usize) -> Result<(), String> {
        self.select_ranges(vec![(at, at)], 0)
    }

    /// Swaps the paragraph with its neighbor. The blank lines between them and
    /// both paragraphs' line endings move with their own text.
    pub(crate) fn move_paragraph(&self, down: bool) -> Result<(), String> {
        let (snapshot, epoch) = self.ready_snapshot()?;
        let body = &snapshot.body;
        let (anchor, head) = self.primary()?;
        let current = paragraph_at(body, head).ok_or_else(paragraph_error)?;
        let (line, _) = body.line_column(current.start).map_err(err)?;
        let (last, _) = body.line_column(current.end).map_err(err)?;
        let neighbor = if down {
            (last..body.logical_line_count())
                .find_map(|line| paragraph_at(body, body.logical_line_bytes(line)?.start))
        } else {
            (0..line - 1)
                .rev()
                .find_map(|line| paragraph_at(body, body.logical_line_bytes(line)?.start))
        }
        .ok_or_else(|| {
            crate::i18n::text(if down {
                "tool.lastParagraph"
            } else {
                "tool.firstParagraph"
            })
            .to_owned()
        })?;
        let (first, second) = if down {
            (current.clone(), neighbor)
        } else {
            (neighbor, current.clone())
        };
        let gap = first.end..second.start;
        let target = if down {
            first.start + second.len() + gap.len()
        } else {
            first.start
        };
        let mut plan =
            doc::PreparedBulkBuilder::new(snapshot.clone(), Arc::new(AtomicBool::new(false)));
        plan.replace(
            first.start..second.end,
            [second, gap, first].map(doc::BulkPart::Original),
        )
        .map_err(err)?;
        let (changed, _) = self.submit_find_replace_at(epoch, plan.finish().map_err(err)?, None)?;
        if changed {
            let shift = |at: usize| target + at.clamp(current.start, current.end) - current.start;
            self.select_ranges(vec![(shift(anchor), shift(head))], 0)?;
        }
        Ok(())
    }

    /// Repeats the paragraph below itself, separated by one blank line.
    pub(crate) fn copy_paragraph(&self) -> Result<(), String> {
        let (snapshot, epoch) = self.ready_snapshot()?;
        let (_, head) = self.primary()?;
        let current = paragraph_at(&snapshot.body, head).ok_or_else(paragraph_error)?;
        let caret = current.end + 2 + head - current.start;
        let mut plan = doc::PreparedBulkBuilder::new(snapshot, Arc::new(AtomicBool::new(false)));
        plan.replace(
            current.end..current.end,
            [
                doc::BulkPart::Literal("\n\n"),
                doc::BulkPart::Original(current),
            ],
        )
        .map_err(err)?;
        self.submit_find_replace_at(epoch, plan.finish().map_err(err)?, None)?;
        self.select_byte(caret)
    }

    /// Rewrites each selection line by line, so its line breaks stay as they
    /// are, and keeps the results selected.
    pub(crate) fn transform_selections(&self, map: impl Fn(&str) -> String) -> Result<(), String> {
        let s = self.snapshot()?;
        let mut edits = Vec::new();
        let mut after = vec![(0, 0); s.selections.ranges.len()];
        let mut order: Vec<_> = (0..after.len()).collect();
        order.sort_by_key(|&index| {
            let (a, b) = s.selections.ranges[index];
            a.min(b)
        });
        let mut shift = 0isize;
        for index in order {
            let (a, h) = s.selections.ranges[index];
            let (start, end) = (a.min(h), a.max(h));
            let from = start.saturating_add_signed(shift);
            let text = s.rope.byte_slice(start..end).to_string();
            let mut at = start;
            for line in text.split_inclusive('\n') {
                let content = line.strip_suffix('\n').unwrap_or(line);
                let changed = map(content);
                if changed != content {
                    shift += changed.len() as isize - content.len() as isize;
                    edits.push((at..at + content.len(), changed));
                }
                at += line.len();
            }
            let to = end.saturating_add_signed(shift);
            after[index] = if a <= h { (from, to) } else { (to, from) };
        }
        if edits.is_empty() {
            return Ok(());
        }
        self.submit(s, edits, after)
    }

    /// Replaces every selection, or inserts at every caret.
    pub(crate) fn insert_at_carets(&self, text: &str) -> Result<(), String> {
        let s = self.snapshot()?;
        let mut order: Vec<_> = s.selections.ranges.iter().copied().enumerate().collect();
        order.sort_by_key(|&(_, (a, b))| a.min(b));
        let mut after = vec![(0, 0); order.len()];
        let mut edits = Vec::with_capacity(order.len());
        let mut shift = 0isize;
        for (index, (a, b)) in order {
            let range = a.min(b)..a.max(b);
            let end = range.start.saturating_add_signed(shift) + text.len();
            after[index] = (end, end);
            shift += text.len() as isize - range.len() as isize;
            edits.push((range, text.to_owned()));
        }
        self.submit(s, edits, after)
    }

    fn submit(
        &self,
        s: ExternalSnapshot,
        edits: Vec<(Range<usize>, String)>,
        ranges: Vec<(usize, usize)>,
    ) -> Result<(), String> {
        self.ready_snapshot()?;
        self.edit(
            s.revision,
            s.view_epoch,
            edits,
            ExternalSelections {
                primary: s.selections.primary,
                ranges,
            },
            ExternalEditKind::Other,
        )?;
        self.notify();
        Ok(())
    }

    fn ready_snapshot(&self) -> Result<(doc::Snapshot, u64), String> {
        if self.is_composing() {
            return Err("请先完成或取消中文组合".into());
        }
        self.search_snapshot()
    }

    fn primary(&self) -> Result<(usize, usize), String> {
        let s = self.snapshot()?.selections;
        s.ranges
            .get(s.primary)
            .copied()
            .ok_or_else(|| "没有主选区".into())
    }
}

#[cfg(test)]
mod tests;
