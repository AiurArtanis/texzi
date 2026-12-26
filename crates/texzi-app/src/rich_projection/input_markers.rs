//! Publish a typed block marker without reserializing the text after the caret.
use super::{Projection, SourceEdit};
use nsh_base::rich_editor::model::Node;
use std::ops::Range;

impl Projection {
    pub(crate) fn empty_exit(&self, next: &Node, index: usize) -> Option<(Vec<SourceEdit>, Self)> {
        let block = self.blocks.get(index)?;
        let before = &block.node;
        if block.opaque
            || self.doc.child_count() != next.child_count()
            || next.child(index).ty().name() != "paragraph"
            || next.child(index).content().size() != 0
        {
            return None;
        }
        let raw = self.source.get(block.source.clone())?;
        match before.ty().name() {
            "codeBlock" if before.content().size() == 0 => {
                let lines: Vec<_> = raw.lines().collect();
                if lines.len() < 2 || !super::fenced_input::is_pair(lines[0], lines.last()?) {
                    return None;
                }
            }
            "bulletList" | "orderedList" | "taskList" if before.child_count() == 1 => {
                let item = before.child(0);
                if item.child_count() != 1 || item.child(0).content().size() != 0 {
                    return None;
                }
            }
            _ => return None,
        }
        // mdast may end a marker span before trailing ASCII layout spaces.
        // Leave every separator and both neighboring authored blocks in place.
        let rest = self.source.get(block.source.end..)?;
        let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if !rest[spaces..].is_empty() && !rest[spaces..].starts_with('\n') {
            return None;
        }
        let range = block.source.start..block.source.end + spaces;
        for replacement in ["", "\n", "\n\n"] {
            let mut source = self.source.clone();
            source.replace_range(range.clone(), replacement);
            let Ok(p) = Self::parse_live(next, source) else {
                continue;
            };
            if &p.doc == next {
                return Some((vec![(range, replacement.into())], p));
            }
        }
        None
    }

    fn delimiter_edges<'a>(
        &self,
        delims: &'a serde_json::Value,
        close_end: usize,
    ) -> Option<([Range<usize>; 2], &'a str)> {
        let source =
            |i: usize| self.source_position(usize::try_from(delims.get(i)?.as_u64()?).ok()?);
        let left = source(0)?..source(1)?;
        let right = source(2)?..self.source_position(close_end)?;
        if left.end > right.start {
            return None;
        }
        Some(([left, right], delims.get(3)?.as_str()?))
    }

    /// A real input rule recognizes either a pair of delimiters, or a block
    /// marker ending at the newly typed caret. Its trailing content is not a
    /// rewrite target. Entering a fence can add its closer at the far edge.
    pub(crate) fn rule_scope(
        &self,
        target: &Node,
        meta: &serde_json::Value,
        caret: usize,
    ) -> Option<Vec<Range<usize>>> {
        let at = self.doc.resolve(caret).ok()?;
        if let Some(delimiters) = meta.get("quietDelimiter") {
            let (edges, _) = self.delimiter_edges(delimiters, caret)?;
            return Some(edges.into());
        }
        let end = self.source_position(caret)?;
        let index = at.index(0);
        let block = self.blocks.get(index)?;
        if block.opaque || at.parent().ty().name() != "paragraph" {
            return None;
        }
        let mut scopes = vec![block.source.start..end];
        if target
            .maybe_child(index)
            .is_some_and(|n| n.ty().name() == "codeBlock")
        {
            scopes.push(block.source.end..block.source.end);
        }
        Some(scopes)
    }

    /// An unmatched backtick becomes a code span even when the closing
    /// backtick is preceded by a backslash. Keep the typed checkpoint
    /// literal using an entity for only the new character.
    pub(crate) fn literal_code_close(
        &self,
        typed: &Node,
        meta: &serde_json::Value,
        caret: usize,
    ) -> Option<(Vec<SourceEdit>, Self)> {
        let ([_, close], marker) = self.delimiter_edges(meta.get("quietDelimiter")?, caret)?;
        if !matches!(marker, "`" | "``") {
            return None;
        }
        let insert = close.end..close.end;
        let mut raw = self.source.clone();
        raw.insert_str(insert.start, "&#96;");
        let verified = Self::parse_live(typed, raw).ok()?;
        (&verified.doc == typed).then(|| (vec![(insert, "&#96;".into())], verified))
    }

    // The rule for three dashes inserts the atom before the now-empty
    // paragraph. The first dash has already been escaped while typing.
    // Keep the empty paragraph in the Markdown, including on reopen.
    fn atom_input(
        &self,
        next: &Node,
        meta: &serde_json::Value,
        inserted: bool,
    ) -> Option<(Vec<SourceEdit>, Self)> {
        let from = usize::try_from(meta.get("from")?.as_u64()?).ok()?;
        if meta.get("from")? != meta.get("to")? {
            return None;
        }
        let end = from.checked_add(usize::from(inserted))?;
        let at = self.doc.resolve(end).ok()?;
        let index = at.index(0);
        let block = self.blocks.get(index)?;
        if block.opaque || at.depth != 1 || at.parent().ty().name() != "paragraph" {
            return None;
        }
        let target = next.maybe_child(index)?;
        let (range, replacement) = match meta.get("text")?.as_str()? {
            "-" if target.ty().name() == "horizontalRule"
                && next.child_count() == self.doc.child_count() + 1
                && at.parent_offset == at.parent().content().size() =>
            {
                let raw = self.source.get(block.source.clone())?;
                if raw.strip_prefix('\\').unwrap_or(raw) != if inserted { "---" } else { "--" } {
                    return None;
                }
                (block.source.clone(), "---\n\n")
            }
            ")" if target.ty().name() == "paragraph"
                && (0..target.child_count()).any(|i| target.child(i).ty().name() == "image") =>
            {
                let range = self.source_position(from)?..self.source_position(end)?;
                if inserted && !matches!(self.source.get(range.clone())?, "\\)" | "&#41;") {
                    return None;
                }
                (range, ")")
            }
            _ => return None,
        };
        let mut source = self.source.clone();
        source.replace_range(range.clone(), replacement);
        let verified = Self::parse_live(next, source).ok()?;
        (&verified.doc == next).then(|| (vec![(range, replacement.into())], verified))
    }

    pub(crate) fn rule_edits(
        &self,
        next: &Node,
        meta: &serde_json::Value,
        inserted: bool,
    ) -> Option<(Vec<SourceEdit>, Self)> {
        let Some(delims) = meta.get("quietDelimiter") else {
            if let Some(atom) = self.atom_input(next, meta, inserted) {
                return Some(atom);
            }
            if let Some(joined) = self.continued_marker(next, meta, inserted) {
                return Some(joined);
            }
            return self.input_marker_edits(next);
        };
        let from = usize::try_from(meta.get("from")?.as_u64()?).ok()?;
        let close_end = from.checked_add(usize::from(inserted))?;
        let ([left, right], marker) = self.delimiter_edges(delims, close_end)?;
        let exact = |raw: &str, expected: &str| {
            let mut rest = raw;
            for ch in expected.chars() {
                let Some(tail) = rest.strip_prefix('\\').unwrap_or(rest).strip_prefix(ch) else {
                    return false;
                };
                rest = tail;
            }
            rest.is_empty()
        };
        let before = if inserted {
            marker
        } else {
            marker.get(..marker.len().checked_sub(1)?)?
        };
        let right_raw = self.source.get(right.clone())?;
        let typed_code = match marker {
            "`" => inserted && right_raw == "&#96;",
            "``" => {
                let first = if inserted {
                    right_raw.strip_suffix("&#96;")?
                } else {
                    right_raw
                };
                first == "`" || (meta["encodedFirstTick"] == true && first == "&#96;")
            }
            _ => false,
        };
        if !exact(self.source.get(left.clone())?, marker)
            || !(exact(right_raw, before) || typed_code)
        {
            return None;
        }
        let (opening, closing) = if marker == "~" {
            ("<u>", "</u>")
        } else {
            (marker, marker)
        };
        let mut edits = vec![(left, opening.to_owned()), (right, closing.to_owned())];
        edits.retain(|(range, s)| self.source.get(range.clone()) != Some(s));
        let mut raw = self.source.clone();
        for (r, s) in edits.iter().rev() {
            raw.replace_range(r.clone(), s);
        }
        let projection = Self::parse_live(next, raw).ok()?;
        (&projection.doc == next).then_some((edits, projection))
    }

    // CommonMark coalesces adjacent bullet lists with the same marker even
    // across a blank line. Preserve that spelling, including a following
    // list's padding, instead of serializing two independent lists.
    pub(crate) fn join_neighbor_bullets(
        &self,
        from: usize,
        tr: &mut nsh_base::rich_editor::state::Transaction,
    ) {
        let Ok(at) = self.doc.resolve(from) else {
            return;
        };
        let index = at.index(0);
        if at.depth != 1
            || at.parent().ty().name() != "paragraph"
            || at.parent_offset != 1
            || tr.doc().child_count() != self.blocks.len()
            || tr.doc().child(index).ty().name() != "bulletList"
        {
            return;
        }
        let marker = at
            .parent()
            .child(0)
            .text()
            .and_then(|s| s.as_bytes().first())
            .copied();
        let same = |i: usize| {
            self.blocks.get(i).is_some_and(|block| {
                block.node.ty().name() == "bulletList"
                    && !block.opaque
                    && self.source[block.source.clone()]
                        .trim_start_matches(' ')
                        .as_bytes()
                        .first()
                        .copied()
                        == marker
            })
        };
        let seam = at.start(1) - 1;
        if same(index + 1) {
            let right = seam + tr.doc().child(index).node_size();
            if nsh_base::rich_editor::transform::can_join(tr.doc(), right) {
                let _ = tr.join(right, 1);
            }
        }
        if index > 0
            && same(index - 1)
            && nsh_base::rich_editor::transform::can_join(tr.doc(), seam)
        {
            let _ = tr.join(seam, 1);
        }
    }

    fn continued_marker(
        &self,
        next: &Node,
        meta: &serde_json::Value,
        inserted: bool,
    ) -> Option<(Vec<SourceEdit>, Self)> {
        if self.blocks.len() <= next.child_count() {
            return None;
        }
        let from = usize::try_from(meta.get("from")?.as_u64()?).ok()?;
        let at = self.doc.resolve(from).ok()?;
        let i = at.index(0);
        if at.depth == 1
            && at.parent().ty().name() == "paragraph"
            && at.parent_offset == 1
            && let Some(marker @ ('-' | '+' | '*')) =
                at.parent().maybe_child(0)?.text()?.chars().next()
        {
            let block = self.blocks.get(i)?;
            if block.opaque {
                return None;
            }
            let range = block.source.start..self.source_position(from + usize::from(inserted))?;
            let raw = self.source.get(range.clone())?;
            let tail = raw.strip_prefix('\\').unwrap_or(raw).strip_prefix(marker)?;
            if !matches!(tail, "" | " " | "&#32;") {
                return None;
            }
            let spelling = format!("{marker} ");
            let mut source = self.source.clone();
            source.replace_range(range.clone(), &spelling);
            let p = Self::parse_live(next, source).ok()?;
            return (&p.doc == next).then_some((vec![(range, spelling)], p));
        }
        if self.blocks.len() != next.child_count() + 1 {
            return None;
        }
        let old = self.blocks.get(i.checked_sub(1)?)?;
        let new = next.maybe_child(i - 1)?;
        if old.node.ty().name() != "orderedList"
            || new.ty() != old.node.ty()
            || new.child_count() != old.node.child_count() + 1
            || at.depth != 1
            || at.parent().ty().name() != "paragraph"
        {
            return None;
        }
        let prefix = at
            .parent()
            .content()
            .text_between(0, at.parent_offset, None, None);
        let digits = prefix.strip_suffix(['.', '。'])?;
        if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let block = self.blocks.get(i)?;
        if block.opaque {
            return None;
        }
        let target = self.source_position(from + usize::from(inserted))?;
        let range = block.source.start..target;
        let mut spelling = self.source.get(range.clone())?;
        spelling = spelling.strip_prefix(digits)?;
        spelling = spelling.strip_prefix('\\').unwrap_or(spelling);
        let sep = prefix.chars().last()?;
        spelling = spelling.strip_prefix(sep)?;
        if !matches!(spelling, "" | " " | "&#32;") {
            return None;
        }
        let replacement = format!("{digits}. ");
        let mut source = self.source.clone();
        source.replace_range(range.clone(), &replacement);
        let p = Self::parse_live(next, source).ok()?;
        (&p.doc == next).then_some((vec![(range, replacement)], p))
    }

    pub(crate) fn input_marker_edits(&self, next: &Node) -> Option<(Vec<SourceEdit>, Self)> {
        if self.blocks.len() != next.child_count() {
            return None;
        }
        let index = self
            .blocks
            .iter()
            .enumerate()
            .position(|(i, b)| &b.node != next.child(i))?;
        let block = &self.blocks[index];
        if block.opaque || block.node.child_count() == 0 {
            return None;
        }
        let raw = self.source.get(block.source.clone())?;
        let target = next.child(index);
        let kind = target.ty().name();
        let (paragraph, leader) = match (block.node.ty().name(), kind) {
            ("paragraph", _) => (&block.node, 0),
            // The host's wrapping rule can add a second quote. Restrict
            // the rewrite to the inner typed marker, not the outer prefix.
            ("blockquote", "blockquote")
                if block.node.child_count() == 1
                    && target.child_count() == 1
                    && target.child(0).ty().name() == "blockquote"
                    && raw.starts_with("> ") =>
            {
                (block.node.child(0), 2)
            }
            ("bulletList", "taskList")
                if block.node.child_count() == 1 && block.node.child(0).child_count() == 1 =>
            {
                let rest = raw.strip_prefix(['-', '+', '*'])?;
                let tail = rest.trim_start_matches([' ', '\t']);
                if tail.len() == rest.len() {
                    return None;
                }
                (block.node.child(0).child(0), raw.len() - tail.len())
            }
            _ => return None,
        };
        if paragraph.ty().name() != "paragraph" || paragraph.child_count() == 0 {
            return None;
        }
        let first = paragraph.child(0);
        if !first.marks().is_empty() {
            return None;
        }
        let visible = first.text()?;
        let marker = match kind {
            "heading" => {
                let level = usize::try_from(target.attrs().get("level")?.as_u64()?).ok()?;
                if !(1..=6).contains(&level) {
                    return None;
                }
                "#".repeat(level)
            }
            "orderedList" => {
                let length = visible.find(['.', '。'])?;
                let digits = visible.get(..length)?;
                let number: u64 = digits.parse().ok()?;
                if digits.len() > 9 || target.attrs().get("start")?.as_u64()? != number {
                    return None;
                }
                let separator = visible[length..].chars().next()?;
                format!("{digits}{separator}")
            }
            "blockquote" => visible
                .chars()
                .next()
                .filter(|c| matches!(c, '>' | '|' | '》'))?
                .to_string(),
            "taskList" if leader == 0 => ["[ ]", "[]", "【】"]
                .into_iter()
                .find(|s| visible.starts_with(s))?
                .to_owned(),
            "taskList" if leader > 0 => ["[ ]", "[x]", "[X]"]
                .into_iter()
                .find(|s| visible.starts_with(s))?
                .to_owned(),
            "bulletList" => visible
                .chars()
                .next()
                .filter(|c| matches!(c, '-' | '+' | '*'))?
                .to_string(),
            "codeBlock" => {
                let fence = ["```", "~~~"]
                    .into_iter()
                    .find(|s| visible.starts_with(s))?;
                let language = target
                    .attrs()
                    .get("language")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                format!("{fence}{language}")
            }
            _ => return None,
        };
        visible.strip_prefix(&marker)?;
        // Only consume the character spellings that we can identify as the typed marker.
        // The temporary literal paragraph can contain backslash-escaped punctuation.
        let mut rest = &raw[leader..];
        for ch in marker.chars() {
            if ch == ' '
                && let Some(tail) = rest.strip_prefix("&#32;")
            {
                rest = tail;
                continue;
            }
            if ch.is_ascii_punctuation() {
                rest = rest.strip_prefix('\\').unwrap_or(rest);
            }
            rest = rest.strip_prefix(ch)?;
        }
        // The trigger space may already belong to the preceding typing history entry.
        // A visible suffix that itself starts with a space must survive the conversion.
        let after_space = rest
            .strip_prefix(' ')
            .or_else(|| rest.strip_prefix("&#32;"));
        for tail in after_space.into_iter().chain(std::iter::once(rest)) {
            let end = block.source.end - tail.len();
            let prefix = block.source.start + leader..end;
            let mut edits = if kind == "codeBlock" {
                let close = &marker[..3];
                if tail.is_empty() {
                    vec![(prefix, format!("{marker}\n\n{close}"))]
                } else {
                    vec![
                        (prefix, format!("{marker}\n")),
                        (block.source.end..block.source.end, format!("\n{close}")),
                    ]
                }
            } else {
                let spelling = match kind {
                    "taskList" if leader == 0 => "- [ ] ".into(),
                    "blockquote" => "> ".into(),
                    "orderedList" => format!("{}. ", marker.trim_end_matches(['.', '。'])),
                    _ => format!("{marker} "),
                };
                vec![(prefix, spelling)]
            };
            edits
                .retain(|(range, replacement)| self.source.get(range.clone()) != Some(replacement));
            let mut candidate = self.source.clone();
            for (range, replacement) in edits.iter().rev() {
                candidate.replace_range(range.clone(), replacement);
            }
            if let Ok(projected) = Self::parse_live(next, candidate)
                && &projected.doc == next
            {
                return Some((edits, projected));
            }
        }
        None
    }
}
