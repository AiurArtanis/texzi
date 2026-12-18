//! One searchable subject for the property card and the ordinary rich-text body.
//! Card hits refer to a read-only widget. Only body hits have editor positions.
use super::super::frontmatter_card::{SearchContent, SearchTarget};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use texzi_markdown::rendered::RenderedText;
use texzi_search::{Rope, RopeBuilder, Scope};

pub(in crate::app_shell::find_panel) struct Request {
    pub content: Option<SearchContent>,
    pub selected_source: Option<Vec<Range<usize>>>,
}

struct Field {
    target: SearchTarget,
    display: Range<usize>,
    source: Range<usize>,
    // A quoted or decoded scalar can occupy a different span in the file.
    verbatim_start: Option<usize>,
}

pub(in crate::app_shell::find_panel) struct CardText {
    pub rope: Rope,
    pub body: Arc<RenderedText>,
    pub header: Range<usize>,
    body_start: usize,
    // None means raw YAML: its Rope slice shares the document's storage.
    fields: Option<Vec<Field>>,
}

pub(in crate::app_shell::find_panel) struct CardHit {
    pub target: SearchTarget,
    pub within: Range<usize>,
    pub source_byte: usize,
}

impl CardText {
    pub fn new(
        body: Arc<RenderedText>,
        source: &Rope,
        content: SearchContent,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let header = content.source;
        let raw = source
            .get_byte_slice(header.clone())
            .ok_or(crate::i18n::text("findCard.notePropertiesChanged"))?;
        let (mut rope, fields) = if let Some(segments) = content.segments {
            let mut builder = RopeBuilder::new();
            let mut fields = Vec::with_capacity(segments.len());
            let mut byte = 0;
            for segment in segments {
                if cancel.load(Ordering::Relaxed) {
                    return Err(crate::i18n::text("findCard.searchCanceled").into());
                }
                if segment.text.is_empty() {
                    continue;
                }
                let token = source
                    .get_byte_slice(segment.source.clone())
                    .ok_or(crate::i18n::text("findCard.propertySourceChanged"))?;
                let verbatim_start = if token == segment.text.as_str() {
                    Some(segment.source.start)
                } else if token.len_bytes() == segment.text.len() + 2
                    && token
                        .get_byte_slice(1..token.len_bytes() - 1)
                        .is_some_and(|s| s == segment.text.as_str())
                {
                    Some(segment.source.start + 1)
                } else {
                    None
                };
                let end = byte + segment.text.len();
                builder.append(&segment.text);
                // Disjoint ranges keep a query from matching across widget fields.
                builder.append("\n");
                fields.push(Field {
                    target: segment.target,
                    source: segment.source,
                    display: byte..end,
                    verbatim_start,
                });
                byte = end + 1;
            }
            (builder.finish(), Some(fields))
        } else {
            (Rope::from(raw), None)
        };
        if fields.is_none() {
            rope.append(Rope::from_str("\n"));
        }
        let body_start = rope.len_bytes();
        rope.append(body.rope().clone());
        Ok(Self {
            rope,
            body,
            header,
            body_start,
            fields,
        })
    }

    pub fn byte_at(&self, pos: usize, end: bool) -> usize {
        if pos == 0 {
            return 0;
        }
        self.body_start + self.body.byte_at(pos, end)
    }

    pub fn body_range(&self, hit: &Range<usize>) -> Option<Range<usize>> {
        let start = hit.start.checked_sub(self.body_start)?;
        let end = hit.end.checked_sub(self.body_start)?;
        Some(self.body.rich_at(start, false)?..self.body.rich_at(end, true)?)
    }

    pub fn card_hit(&self, hit: &Range<usize>) -> Option<CardHit> {
        if hit.start >= self.body_start || hit.is_empty() {
            return None;
        }
        if let Some(fields) = &self.fields {
            let index = fields.partition_point(|f| f.display.end <= hit.start);
            let field = fields.get(index)?;
            if hit.start < field.display.start || hit.end > field.display.end {
                return None;
            }
            let within = hit.start - field.display.start..hit.end - field.display.start;
            let source_byte = field
                .verbatim_start
                .map_or(field.source.start, |at| at + within.start);
            Some(CardHit {
                target: field.target,
                within,
                source_byte,
            })
        } else {
            if hit.end > self.header.len() {
                return None;
            }
            let line = self.rope.byte_to_line(hit.start);
            let start = self.rope.line_to_byte(line);
            let end = start + self.rope.line(line).len_bytes();
            Some(CardHit {
                target: SearchTarget::RawLine(line),
                within: hit.start - start..hit.end.min(end) - start,
                source_byte: self.header.start + hit.start,
            })
        }
    }

    pub fn scope(
        &self,
        body_ranges: Option<&[Range<usize>]>,
        source_ranges: Option<&[Range<usize>]>,
    ) -> Scope {
        let normalized = source_ranges.map(|ranges| Scope::selections(ranges.iter().cloned()));
        let source_ranges = normalized.as_ref().and_then(Scope::ranges);
        let mut visible = Vec::new();
        let mut include =
            |display: &Range<usize>, token: &Range<usize>, verbatim: Option<usize>| {
                let Some(ranges) = source_ranges else {
                    visible.push(display.clone());
                    return;
                };
                let first = ranges.partition_point(|r| r.end <= token.start);
                for selected in ranges[first..].iter().take_while(|r| r.start < token.end) {
                    if let Some(at) = verbatim {
                        let start = selected.start.max(at);
                        let end = selected.end.min(at + display.len());
                        if start < end {
                            visible.push(display.start + (start - at)..display.start + (end - at));
                        }
                    } else if selected.start <= token.start && token.end <= selected.end {
                        // A decoded token without a one-to-one map belongs to the
                        // selection only when that complete source token was selected.
                        visible.push(display.clone());
                    }
                }
            };
        match &self.fields {
            Some(fields) => {
                for field in fields {
                    include(&field.display, &field.source, field.verbatim_start);
                }
            }
            None => include(
                &(0..self.header.len()),
                &self.header,
                Some(self.header.start),
            ),
        }
        // RenderedText inserts a synthetic separator between the atom and the
        // next block. It is neither a YAML character nor part of the first paragraph.
        let first = self.body_start + usize::from(self.body.rope().get_char(0) == Some('\n'));
        match body_ranges {
            None => visible.push(first..self.rope.len_bytes()),
            Some(ranges) => {
                for r in ranges {
                    let start = self.byte_at(r.start, false).max(first);
                    let end = self.byte_at(r.end, true);
                    if start < end {
                        visible.push(start..end);
                    }
                }
            }
        }
        Scope::selections(visible)
    }
}
