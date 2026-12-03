//! Resolve reference resources only in the disposable import input. Original
//! reference spelling, labels and definitions remain authoritative source.
use markdown::mdast;
use std::ops::Range;

type SourceEdit = (Range<usize>, String);

fn overlay(source: &str, span: Range<usize>, mut edits: Vec<SourceEdit>) -> Option<String> {
    let mut raw = source.get(span.clone())?.to_owned();
    edits.sort_by_key(|(range, _)| range.start);
    let mut before = span.end;
    for (range, text) in edits.into_iter().rev() {
        if range.start < span.start || range.start > range.end || range.end > before {
            return None;
        }
        raw.replace_range(range.start - span.start..range.end - span.start, &text);
        before = range.start;
    }
    Some(raw)
}

pub(super) fn import_source(
    node: &mdast::Node,
    source: &str,
    definitions: &[&mdast::Definition],
) -> Option<String> {
    import_with_source_edits(node, source, definitions, Vec::new())
}

pub(super) fn import_with_source_edits(
    node: &mdast::Node,
    source: &str,
    definitions: &[&mdast::Definition],
    mut edits: Vec<SourceEdit>,
) -> Option<String> {
    fn walk(
        node: &mdast::Node,
        source: &str,
        definitions: &[&mdast::Definition],
        edits: &mut Vec<SourceEdit>,
    ) -> Option<()> {
        let reference = match node {
            mdast::Node::LinkReference(r) => {
                Some((&r.identifier, false, r.children.as_slice(), None))
            }
            mdast::Node::ImageReference(r) => {
                Some((&r.identifier, true, &[][..], Some(r.alt.as_str())))
            }
            _ => None,
        };
        if let Some((id, image, children, alt)) = reference {
            let def = definitions
                .iter()
                .find(|d| d.identifier.to_lowercase() == id.to_lowercase())?;
            let position = node.position()?;
            let label = if image {
                alt?.replace('\\', "\\\\")
                    .replace('[', "\\[")
                    .replace(']', "\\]")
            } else if let (Some(first), Some(last)) = (children.first(), children.last()) {
                let span = first.position()?.start.offset..last.position()?.end.offset;
                // The reference replaces the whole bracketed link. Apply a
                // table token within its label before resolving the outer link.
                let label_edits = edits
                    .extract_if(.., |(range, _)| {
                        range.start >= span.start && range.end <= span.end
                    })
                    .collect();
                overlay(source, span, label_edits)?
            } else {
                String::new()
            };
            let title = def
                .title
                .as_ref()
                .map(|t| format!(" \"{}\"", super::resources::title(t)))
                .unwrap_or_default();
            let url = super::resources::destination(&def.url)
                .replace('<', "%3C")
                .replace('>', "%3E");
            edits.push((
                position.start.offset..position.end.offset,
                format!("{}[{label}](<{url}>{title})", if image { "!" } else { "" }),
            ));
        } else if let Some(children) = node.children() {
            for child in children {
                walk(child, source, definitions, edits)?;
            }
        }
        Some(())
    }
    let p = node.position()?;
    walk(node, source, definitions, &mut edits)?;
    // A definition's displayed label is literal paragraph content. Shield
    // only its opening bracket in the disposable importer input.
    if let mdast::Node::Paragraph(p) = node
        && let Some(mdast::Node::Text(text)) = p.children.first()
        && quiet_core::paste::footnote_def(&text.value).is_some()
        && source.as_bytes().get(p.position.as_ref()?.start.offset) == Some(&b'[')
    {
        let at = p.position.as_ref()?.start.offset;
        edits.push((at..at, "\\".into()));
    }
    // mdast starts a fenced code span at the marker. The original opening
    // indentation still controls how much of each body line Markdown strips.
    let mut start = p.start.offset;
    if matches!(node, mdast::Node::Code(_)) {
        start -= super::top_level_fence_indent(source, start);
    }
    overlay(source, start..p.end.offset, edits)
}
