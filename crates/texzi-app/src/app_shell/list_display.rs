//! Rich-only layout. Source positions come from the current immutable projection.
use super::*;
use crate::rich_projection::Projection;
use nsh_base::rich_editor::view::RichEditorClasses;

pub(super) fn classes(shell: &Shell, doc: &Document, size: f32, zen: bool) -> RichEditorClasses {
    let mut classes = crate::app::rich_classes_with_inset(size, "", zen);
    let mode = shell.preference(settings::ORDERED_STYLE);
    classes.ordered_list_style = mode
        .as_str()
        .map(|value| SharedString::from(value.to_owned()));
    let spacing = shell.preference(settings::LIST_SPACING);
    let numbered = shell.preference(settings::HEADING_NUMBERS) == true;
    apply_rhythm(
        &mut classes,
        size,
        spacing.as_str().unwrap_or("moderate"),
        shell.tab_display_width(),
    );
    if (numbered || spacing != "loose")
        && let Some(snapshot) = doc.source.body_snapshot()
    {
        doc.gate.with_visible_projection(snapshot.revision.0, |p| {
            if spacing != "loose" {
                let items = blank_items(p);
                classes.loose_list_items = (!items.is_empty()).then_some(items);
            }
            if numbered {
                classes.heading_numbers = Some(heading_numbers(p));
            }
        });
    }
    classes
}

fn apply_rhythm(classes: &mut RichEditorClasses, size: f32, spacing: &str, tab: u32) {
    let (leading, item, nested, paragraph) = match spacing {
        "compact" => (1.38, 3., 4., 8.),
        "loose" => (1.65, 10., 10., 12.),
        _ => (1.48, 5., 6., 11.),
    };
    let scale = size / crate::origami::font_size("richBody");
    let gap = |axis: &str, n: f32| format!("{axis}-[{:.2}px]", n * scale);
    if let Some(nodes) = &mut classes.nodes {
        for key in ["listItem", "taskItem"] {
            nodes.insert(
                key.into(),
                format!("{} leading-[{:.2}px]", gap("mb", item), leading * size),
            );
        }
        for key in ["bulletList", "orderedList", "taskList"] {
            nodes.insert(
                key.into(),
                format!("{} mt-0 {}", gap("pl", 22.), gap("mb", paragraph)),
            );
        }
    }
    if let Some(contexts) = &mut classes.block_contexts {
        contexts.insert("documentParagraph".into(), gap("mb", paragraph));
        contexts.insert(
            "nestedList".into(),
            format!("{} {} mb-0", gap("pl", list_step(tab)), gap("mt", nested)),
        );
        contexts.insert("subsequentListParagraph".into(), gap("mt", paragraph));
    }
}

/// How far a list is indented in another one, by the display width of a tab
/// (#349): 20, 26 and 38 for 1, 2 and 4. There is always room for the marker.
fn list_step(tab: u32) -> f32 {
    14. + 6. * tab as f32
}

/// Count siblings of the actual parent. Skipped levels never synthesize ancestors.
#[derive(Default)]
pub(super) struct HeadingPath {
    path: Vec<(u8, usize)>,
    next_root: usize,
}

impl HeadingPath {
    pub(super) fn push(&mut self, level: u8) -> String {
        while self.path.last().is_some_and(|&(depth, _)| depth >= level) {
            self.path.pop();
        }
        let counter = self
            .path
            .last_mut()
            .map_or(&mut self.next_root, |(_, count)| count);
        *counter += 1;
        let mut number = self.next_root.to_string();
        for (_, count) in &self.path {
            number.push('.');
            number.push_str(&count.to_string());
        }
        self.path.push((level, 0));
        number
    }
}

fn heading_numbers(p: &Projection) -> std::collections::BTreeMap<String, String> {
    let mut path = HeadingPath::default();
    let mut numbers = std::collections::BTreeMap::new();
    p.doc.descendants(&mut |node, pos, _, _| {
        if node.ty().name() == "heading"
            && let Some(level) = node.attrs().get("level").and_then(|v| v.as_u64())
        {
            numbers.insert(pos.to_string(), path.push(level as u8));
        }
        !node.is_textblock() && node.ty().name() != "table"
    });
    numbers
}

#[test]
fn numbering_counts_real_siblings_even_when_levels_skip_or_repeat() {
    let mut path = HeadingPath::default();
    assert_eq!(
        [2, 4, 6, 3, 2, 1, 4].map(|level| path.push(level)),
        ["1", "1.1", "1.1.1", "1.2", "2", "3", "3.1"]
    );
    let manager = crate::rich_projection::manager();
    let source = "# Intro\n\n### Repeat\n\n### Repeat\n\n####### Text\n";
    let p = Projection::parse(manager.schema(), source.to_owned()).unwrap();
    let numbers = heading_numbers(&p);
    assert_eq!(numbers.len(), 3);
    assert_eq!(numbers["0"], "1");
    assert!(numbers.values().any(|s| s == "1.2"));
    assert_eq!(p.source, source);
}

fn blank_items(p: &Projection) -> Vec<u32> {
    let mut positions = Vec::new();
    let mut base = 0;
    for block in &p.blocks {
        if matches!(
            block.node.ty().name(),
            "orderedList" | "bulletList" | "taskList"
        ) && !block.opaque
        {
            block.node.descendants(&mut |node, pos, _, index| {
                if index > 0
                    && matches!(node.ty().name(), "listItem" | "taskItem")
                    && let Some(byte) = block.unique_text_source(pos + 3)
                    && let Some(before) = p.source.get(block.source.start..byte)
                    && let Some((prior, _)) = before.rsplit_once('\n')
                    && prior
                        .rsplit('\n')
                        .next()
                        .is_some_and(|line| line.trim().is_empty())
                    && let Ok(rich) = u32::try_from(base + pos + 1)
                {
                    positions.push(rich);
                }
                !node.is_textblock()
            });
        }
        base += block.node.node_size();
    }
    positions
}

#[test]
fn blank_list_gaps_preserve_crlf_and_skip_visual_continuations() {
    let manager = crate::rich_projection::manager();
    for eol in ["\n", "\r\n"] {
        let source = [
            "before",
            "",
            "3. first",
            "   continuation",
            "",
            "4. second",
            "5. third",
            "",
            "after",
        ]
        .join(eol);
        let p = Projection::parse(manager.schema(), source.clone()).unwrap();
        assert_eq!(
            blank_items(&p),
            vec![(p.blocks[0].node.node_size() + 1 + p.blocks[1].node.child(0).node_size()) as u32]
        );
        assert_eq!(p.source, source);
    }
}
