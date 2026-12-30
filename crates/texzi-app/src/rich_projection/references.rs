//! Resolve reference resources only in the disposable import input. Original
//! reference spelling, labels and definitions remain authoritative source.
use markdown::mdast;
use std::{borrow::Cow, ops::Range};

pub(super) type Definitions<'a> =
    texzi_markdown::references::DefinitionIndex<&'a mdast::Definition>;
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

/// A parsed block as it is displayed: references stand for their targets, and
/// an item that starts with a list has an empty line in front of it. `None` if
/// a reference has no target.
pub(super) fn resolved<'a>(
    node: &'a mdast::Node,
    source: &str,
    definitions: &Definitions<'_>,
) -> Option<Cow<'a, mdast::Node>> {
    fn lead(item: &mdast::ListItem, source: &str) -> bool {
        matches!(item.children.first(), Some(mdast::Node::List(_)))
            && item.position.as_ref().is_some_and(|position| {
                let at = position.start.offset;
                super::list_items::empty_body(source, at, item.checked.is_some()).is_some()
            })
    }
    fn changes(node: &mdast::Node, source: &str) -> bool {
        match node {
            mdast::Node::LinkReference(_) | mdast::Node::ImageReference(_) => return true,
            mdast::Node::ListItem(item) if lead(item, source) => return true,
            _ => {}
        }
        node.children()
            .is_some_and(|children| children.iter().any(|child| changes(child, source)))
    }
    fn resolve(node: &mut mdast::Node, source: &str, definitions: &Definitions<'_>) -> Option<()> {
        if let Some(children) = node.children_mut() {
            for child in children {
                resolve(child, source, definitions)?;
            }
        }
        let target = |id: &str| {
            let definition = definitions.get(id)?;
            let url = definition.url.replace('<', "%3C").replace('>', "%3E");
            Some((url, definition.title.clone()))
        };
        match node {
            mdast::Node::LinkReference(reference) => {
                let (url, title) = target(&reference.identifier)?;
                *node = mdast::Node::Link(mdast::Link {
                    children: std::mem::take(&mut reference.children),
                    position: reference.position.take(),
                    url,
                    title,
                });
            }
            mdast::Node::ImageReference(reference) => {
                let (url, title) = target(&reference.identifier)?;
                *node = mdast::Node::Image(mdast::Image {
                    alt: std::mem::take(&mut reference.alt),
                    position: reference.position.take(),
                    url,
                    title,
                });
            }
            mdast::Node::ListItem(item) if lead(item, source) => {
                item.children.insert(
                    0,
                    mdast::Node::Paragraph(mdast::Paragraph {
                        children: Vec::new(),
                        position: None,
                    }),
                );
            }
            _ => {}
        }
        Some(())
    }
    if !changes(node, source) {
        return Some(Cow::Borrowed(node));
    }
    let mut node = node.clone();
    resolve(&mut node, source, definitions)?;
    Some(Cow::Owned(node))
}

pub(super) fn import_source(
    node: &mdast::Node,
    source: &str,
    definitions: &Definitions<'_>,
) -> Option<String> {
    import_with_source_edits(node, source, definitions, Vec::new())
}

pub(super) fn import_with_source_edits(
    node: &mdast::Node,
    source: &str,
    definitions: &Definitions<'_>,
    mut edits: Vec<SourceEdit>,
) -> Option<String> {
    fn walk(
        node: &mdast::Node,
        source: &str,
        definitions: &Definitions<'_>,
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
            let def = definitions.get(id)?;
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
        && texzi_markdown::footnote::definition(&text.value).is_some()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_images_use_first_definition_and_leave_unresolved_spelling_literal() {
        let raw = "[A][Id] ![B][ID] [C][unknown]\n\n[id]: first 'original'\n[ID]: second\n";
        let ast = super::super::parse_import_gfm(raw).unwrap();
        let children = ast.children().unwrap();
        let index = Definitions::from_iter(children.iter().filter_map(|node| match node {
            mdast::Node::Definition(d) => Some((d.identifier.as_str(), d)),
            _ => None,
        }));
        let block = &children[0];
        assert_eq!(
            import_source(block, raw, &index).as_deref(),
            Some("[A](<first> \"original\") ![B](<first> \"original\") [C][unknown]"),
        );
        // An actual parsed reference whose binding is unavailable must still
        // fail this overlay, while the parser's literal unknown reference stays text.
        assert_eq!(import_source(block, raw, &Definitions::default()), None);
    }
}
