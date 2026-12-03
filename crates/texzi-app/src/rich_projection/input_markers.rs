//! Publish a typed block marker without reserializing the text after the caret.
use super::{Projection, SourceEdit};
use nsh_base::rich_editor::model::Node;

impl Projection {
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
            "blockquote" => ">".to_owned(),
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
                vec![(prefix, format!("{marker} "))]
            };
            edits
                .retain(|(range, replacement)| self.source.get(range.clone()) != Some(replacement));
            let mut candidate = self.source.clone();
            for (range, replacement) in edits.iter().rev() {
                candidate.replace_range(range.clone(), replacement);
            }
            if let Ok(projected) = Self::parse(next.ty().schema(), candidate)
                && &projected.doc == next
            {
                return Some((edits, projected));
            }
        }
        None
    }
}
