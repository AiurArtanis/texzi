//! Obsidian-style tags in a single visible, non-code text leaf.
//! This only returns ranges, never a rewrite or an index of other files.
use std::ops::Range;

fn tags(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.match_indices('#').filter_map(move |(at, _)| {
        if let Some(prev) = text[..at].chars().next_back()
            && !prev.is_whitespace()
            && !matches!(
                prev,
                '(' | '['
                    | '{'
                    | '"'
                    | '\''
                    | '（'
                    | '【'
                    | '「'
                    | '『'
                    | '，'
                    | '、'
                    | '。'
                    | '：'
                    | '“'
            )
        {
            return None;
        }
        let body = &text[at + 1..];
        let end = body.find(|c: char| !is_part(c)).unwrap_or(body.len());
        let name = &body[..end];
        if name.split('/').any(str::is_empty)
            || !name
                .chars()
                .any(|c| c.is_alphabetic() || matches!(c, '_' | '-'))
        {
            return None;
        }
        Some(at..at + 1 + end)
    })
}

fn is_part(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/') || {
        use unicode_properties::{GeneralCategory::*, UnicodeGeneralCategory};
        matches!(
            c.general_category(),
            NonspacingMark | SpacingMark | EnclosingMark
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_tags_keep_lexical_boundaries_and_whole_segments() {
        let s = "#项目 #项目/子项 #a_2-3 #e\u{301} 【#📄】 #123 #2/3 #a//b #/b #c/ x#word https://x/#xy \\#转义 （#𠀀） # 标题";
        assert_eq!(
            tags(s).map(|r| &s[r]).collect::<Vec<_>>(),
            ["#项目", "#项目/子项", "#a_2-3", "#e\u{301}", "#𠀀"]
        );
    }
}

impl super::Projection {
    pub(crate) fn tags(&self) -> Vec<Range<usize>> {
        let mut spans = Vec::new();
        if !self.source.contains('#') {
            return spans;
        }
        let mut base = 0;
        for block in &self.blocks {
            let start = base;
            base += block.node.node_size();
            if block.opaque || !self.source[block.source.clone()].contains('#') {
                continue;
            }
            block.node.descendants(&mut |node, pos, parent, _| {
                let Some(text) = node.text() else {
                    return !node.ty().spec().code;
                };
                if parent.is_none_or(|p| p.ty().name() != "paragraph")
                    || node
                        .marks()
                        .iter()
                        .any(|m| matches!(m.ty.name(), "code" | "link"))
                {
                    return false;
                }
                let mut previous = 0;
                let mut units = pos + 1;
                for range in tags(text) {
                    units += text[previous..range.start].encode_utf16().count();
                    previous = range.start;
                    let Some(mapped) = block.text_map.unit_at(units) else {
                        continue;
                    };
                    // The editor decodes escapes and entities. A tag must
                    // have a literal hash and a contiguous authored body.
                    if self.source.get(mapped.source.clone()) != Some("#")
                        || !self.source[mapped.source.start..].starts_with(&text[range.clone()])
                    {
                        continue;
                    }
                    let from = start + units;
                    spans.push(from..from + text[range].encode_utf16().count());
                }
                false
            });
        }
        spans
    }
}

impl super::Projection {
    /// A lone # at the start of a paragraph would become a heading. Only
    /// reclaim the escape when this very view just generated it and the
    /// following input makes the entire paragraph a literal tag.
    pub(crate) fn finish_tag_start(
        &self,
        caret: usize,
        target: &super::Node,
        applied: &[super::Transaction],
    ) -> Option<(super::SourceEdit, Self)> {
        let [tr] = applied else { return None };
        let [step] = tr.steps.as_slice() else {
            return None;
        };
        let step = step.as_any().downcast_ref::<super::ReplaceStep>()?;
        if step.from != caret || step.to != caret || step.slice.content.child_count() != 1 {
            return None;
        }
        let tail = step.slice.content.child(0).text()?;
        let text = format!("#{tail}");
        if !tags(&text).any(|r| r == (0..text.len())) {
            return None;
        }
        let end = self.source_position(caret)?;
        let range = end.checked_sub(2)?..end;
        if self.source.get(range.clone()) != Some("\\#") {
            return None;
        }
        let mut raw = self.source.clone();
        raw.replace_range(range.clone(), &text);
        let projection = Self::parse_live(target, raw).ok()?;
        (&projection.doc == target).then_some(((range, text), projection))
    }
}
