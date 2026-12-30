//! The Markdown of a selection, ready to stand on its own somewhere else.
use super::tree::{Dialect, Document, Kind, Spot, line_end};
use std::ops::Range;

/// How the source of a selection that spans several blocks is cut out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clip {
    /// Markers in front of the first line that belong to the selected items.
    pub lead: String,
    /// For every later line, how many bytes of it only place it inside a
    /// container that both ends share.
    pub shared: Vec<usize>,
}

impl Clip {
    /// Applies to text whose lines are those of the selected source.
    pub fn apply(&self, text: &str) -> String {
        let mut clip = self.lead.clone();
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                clip.push('\n');
            }
            let shared = i
                .checked_sub(1)
                .and_then(|i| self.shared.get(i))
                .copied()
                .unwrap_or(0);
            clip.push_str(line.get(shared..).unwrap_or(line));
        }
        clip
    }
}

/// `None` for text that needs nothing of the kind.
pub fn clip(source: &str, range: Range<usize>) -> Option<Clip> {
    source.get(range.clone())?;
    let doc = Document::parse(source, Dialect::Editor).ok()?;
    let block = |at| match doc.spot(at)? {
        Spot::Leaf(block) | Spot::EmptyItem(block) | Spot::Blank(block) => Some(block),
    };
    let (first, last) = (block(range.start)?, block(range.end)?);
    // The prefixes of the containers around `inside` on every later line.
    let prefixes = |inside: usize| {
        let mut lines = Vec::new();
        let mut line = line_end(source, range.start) + 1;
        while line <= range.end {
            let end = doc.prefix_end(inside, line).min(line_end(source, line));
            lines.push(end.min(range.end) - line);
            line = line_end(source, line) + 1;
        }
        lines
    };
    if first == last {
        let shared = prefixes(first);
        return shared.iter().any(|&bytes| bytes > 0).then(|| Clip {
            lead: String::new(),
            shared,
        });
    }
    let above: Vec<_> = doc.ancestors(last).collect();
    let path: Vec<_> = doc.ancestors(first).collect();
    let shared = path
        .iter()
        .position(|&i| above.contains(&i) && !matches!(doc.blocks[i].kind, Kind::List { .. }))?;
    // The selected part of the shared container, seen from inside it.
    let inside = *path.get(shared.checked_sub(1)?)?;
    let mut lead = String::new();
    // The outermost item of the selection that starts here keeps its marker,
    // and so do the items that start on the same line.
    let mut items: Vec<_> = path[..shared]
        .iter()
        .copied()
        .filter(|&i| doc.blocks[i].kind == Kind::Item)
        .collect();
    items.reverse();
    for (i, &item) in items.iter().enumerate() {
        let starts = path[..shared]
            .iter()
            .take_while(|&&block| block != item)
            .all(|&block| {
                doc.children(doc.blocks[block].parent.unwrap_or(0)).next() == Some(block)
            });
        if starts && let Some(head) = doc.head(item) {
            let from = if i == 0 {
                head.marker.start
            } else {
                head.indent
            };
            lead.push_str(&source[from..head.body]);
        }
    }
    Some(Clip {
        lead,
        shared: prefixes(inside),
    })
}
