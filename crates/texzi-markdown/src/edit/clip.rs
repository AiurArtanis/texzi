//! The Markdown of a selection, ready to stand on its own somewhere else.
use super::tree::{Dialect, Document, Kind, Spot, is_blank, line_end, line_start};
use std::ops::Range;

/// How the source of a selection is cut out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clip {
    /// What opens the blocks that the selection begins in and goes on behind:
    /// list markers, quote signs, the hashes of a heading or a fence.
    pub lead: String,
    /// For every later line, the parts of it that only place it inside of a
    /// container that stays behind, from the start of the line.
    pub cuts: Vec<Vec<Range<usize>>>,
}

impl Clip {
    /// Applies to text whose lines are those of the selected source.
    pub fn apply(&self, text: &str) -> String {
        let mut clip = self.lead.clone();
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                clip.push('\n');
            }
            let mut kept = 0;
            let cuts = i.checked_sub(1).and_then(|i| self.cuts.get(i));
            for cut in cuts.into_iter().flatten() {
                clip.push_str(line.get(kept..cut.start).unwrap_or_default());
                kept = cut.end;
            }
            clip.push_str(line.get(kept..).unwrap_or_default());
        }
        clip
    }
}

/// Cuts the source between two places in text. `None` if that would read as
/// something else on its own: code without its fence is Markdown, and the end
/// of a table is no table.
///
/// A container around both ends stays behind. The blocks that the selection
/// begins in and leaves come along, with all that opens them. An item only
/// does so if the selection begins in its first block.
pub fn clip(source: &str, range: Range<usize>) -> Option<Clip> {
    source.get(range.clone())?;
    let doc = Document::parse(source, Dialect::Editor).ok()?;
    let block = |at| match doc.spot(at)? {
        Spot::Leaf(block) | Spot::EmptyItem(block) | Spot::Blank(block) => Some(block),
    };
    let (Some(first), Some(last)) = (block(range.start), block(range.end)) else {
        // A place without a structure of its own is copied as it is.
        return Some(Clip::default());
    };
    let path: Vec<_> = doc.ancestors(first).collect();
    let around: Vec<_> = doc.ancestors(last).collect();
    let shared = path.iter().position(|&i| {
        around.contains(&i)
            && doc.blocks[i].kind.is_container()
            && !matches!(doc.blocks[i].kind, Kind::List { .. })
    })?;
    let leaf = &doc.blocks[first];
    let line = line_start(source, range.start);
    let front = match leaf.kind {
        _ if range.start <= leaf.span.start => Front::Text,
        Kind::Code { fenced: true } if first != last && line > leaf.span.start => Front::Fence,
        Kind::Code { .. } => return None,
        // One cell is text. More of a table needs its header, and has it only
        // from the first cell on.
        Kind::Table if first != last => {
            let bar = &source[leaf.span.start..range.start];
            if !bar.bytes().all(|byte| matches!(byte, b'|' | b' ' | b'\t')) {
                return None;
            }
            Front::Marker(range.start)
        }
        Kind::Heading { setext: false, .. } if first != last => {
            Front::Marker(doc.region(first)[0].start.min(range.start))
        }
        _ => Front::Text,
    };
    let begins = |item: usize| {
        path.iter()
            .take_while(|&&block| block != item)
            .all(|&block| doc.children(doc.blocks[block].parent.unwrap_or(0)).next() == Some(block))
    };
    let stays = |i: usize| match path.iter().position(|&block| block == i) {
        Some(at) if at >= shared => true,
        _ => doc.blocks[i].kind == Kind::Item && !begins(i),
    };
    // The containers around the first block, from the outermost.
    let mut outer: Vec<_> = path
        .iter()
        .copied()
        .filter(|&i| doc.blocks[i].kind.is_container())
        .collect();
    outer.reverse();
    if outer[..]
        .iter()
        .any(|&i| doc.blocks[i].kind == Kind::Footnote && !stays(i))
    {
        return None;
    }
    // What the containers that come along write in front of a line. The line
    // that begins the selection opens its items, wherever their markers are.
    let prefix = |line: usize, opens: bool| {
        let mut text = String::new();
        let mut at = line;
        for &container in &outer {
            let end = doc.prefix_of(container, line, at);
            if !stays(container) {
                match (&doc.blocks[container].kind, doc.head(container)) {
                    (Kind::Item, Some(head)) if opens => {
                        let from = if text.is_empty() {
                            head.marker.start
                        } else {
                            head.indent
                        };
                        text.push_str(&source[from..head.body]);
                    }
                    (Kind::Quote, _) if opens => {
                        let sign = source[at..end].trim_start_matches([' ', '\t']);
                        text.push_str(if sign.is_empty() { "> " } else { sign });
                    }
                    _ => text.push_str(&source[at..end]),
                }
            }
            at = end;
        }
        text
    };
    let lead = match front {
        Front::Fence => {
            let top = line_start(source, leaf.span.start);
            let fence = &source[leaf.span.start..line_end(source, leaf.span.start)];
            format!("{}{fence}\n{}", prefix(top, true), prefix(line, false))
        }
        Front::Marker(end) => prefix(line, true) + &source[leaf.span.start..end],
        Front::Text if first == last => String::new(),
        Front::Text => prefix(line, true),
    };
    let mut cuts = Vec::new();
    let mut line = line_end(source, range.start) + 1;
    while line <= range.end {
        let end = line_end(source, line).min(range.end);
        let mut cut: Vec<Range<usize>> = Vec::new();
        let mut at = line;
        for &container in &outer {
            // Both ends are in the shared containers, and so is every line.
            if !around.contains(&container) && line > doc.last_line_end(container) {
                break;
            }
            let to = doc.prefix_of(container, line, at).min(end).max(at);
            if stays(container) && at < to {
                match cut.last_mut() {
                    Some(last) if last.end == at - line => last.end = to - line,
                    _ => cut.push(at - line..to - line),
                }
            }
            at = to;
        }
        cuts.push(cut);
        line = line_end(source, line) + 1;
    }
    let clip = Clip { lead, cuts };
    let expected = match leaf.kind {
        Kind::Heading { .. } if first == last => Kind::Paragraph,
        // A cell is text, and rows that are shown as source are rows.
        Kind::Table if first == last && range.start > leaf.span.start => Kind::Paragraph,
        Kind::Paragraph | Kind::Heading { .. } | Kind::Table | Kind::Code { .. } => leaf.kind,
        // An item or line without text, or a block that is shown as it is.
        _ => return Some(clip),
    };
    let mut frames: Vec<_> = outer
        .iter()
        .filter(|&&i| !stays(i))
        .map(|&i| doc.blocks[i].kind)
        .collect();
    frames.push(expected);
    opens_as(&clip.apply(&source[range]), &frames).then_some(clip)
}

/// Whether the first block of a text is what it is where it comes from, with
/// the containers around it. Text can begin with what is a marker at the start
/// of a line.
fn opens_as(text: &str, expected: &[Kind]) -> bool {
    let Ok(doc) = Document::fragment(text) else {
        return false;
    };
    let Some(first) = doc.leaves().next() else {
        return doc.blocks.len() == 1;
    };
    let mut path: Vec<_> = doc.ancestors(first).collect();
    path.reverse();
    let list = |kind: &&Kind| !matches!(kind, Kind::List { .. });
    path[1..]
        .iter()
        .map(|&i| &doc.blocks[i].kind)
        .filter(list)
        .eq(expected.iter().filter(list))
}

/// What the first block has in front of the selected text.
enum Front {
    Text,
    /// Its own marker, which ends here: hashes, or the first bar.
    Marker(usize),
    Fence,
}

/// All of the heading around a place in its text, without what is around it.
pub fn heading_at(source: &str, at: usize) -> Option<String> {
    let doc = Document::parse(source, Dialect::Editor).ok()?;
    let Spot::Leaf(leaf) = doc.spot(at)? else {
        return None;
    };
    let block = &doc.blocks[leaf];
    if !matches!(block.kind, Kind::Heading { .. }) {
        return None;
    }
    let raw = &source[block.span.clone()];
    let mut lines = raw.split('\n');
    let mut heading = lines.next()?.to_owned();
    let mut line = line_end(source, block.span.start) + 1;
    for rest in lines {
        // The underline, and the text above it, can stand in a quote.
        heading.push('\n');
        heading.push_str(rest.get(doc.prefix_end(leaf, line) - line..)?);
        line += rest.len() + 1;
    }
    Some(heading)
}

/// The text of Markdown that is one heading and nothing else.
pub fn heading_text(markdown: &str) -> Option<&str> {
    let doc = Document::fragment(markdown).ok()?;
    let [_, heading] = doc.blocks.as_slice() else {
        return None;
    };
    if !matches!(heading.kind, Kind::Heading { .. }) {
        return None;
    }
    let text = doc.node(1)?.children()?;
    let (first, last) = (text.first()?.position()?, text.last()?.position()?);
    markdown.get(first.start.offset..last.end.offset)
}

/// Whether nothing but quote signs is on the line beside a range.
pub fn has_line_alone(source: &str, range: Range<usize>) -> bool {
    let sides = [
        &source[line_start(source, range.start)..range.start],
        &source[range.end..line_end(source, range.end)],
    ];
    sides
        .iter()
        .all(|text| is_blank(text.trim_start_matches([' ', '\t', '>'])))
}
