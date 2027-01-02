use super::{RichEditorProps, controller::Rv, folding, geometry::DOC};
use crate::{rich_editor::model::Node, theme};
use nsh_core::prelude::*;
use rustc_hash::FxHashMap;
use std::cell::RefCell;

const FOLD_WIDTH: f32 = 20.0;
const NUMBER_INSET: f32 = 4.0;
const ROW_HEIGHT: f32 = 20.0;

fn number_width(line_count: u32) -> f32 {
    if line_count == 0 {
        0.0
    } else {
        (line_count.ilog10() + 1).max(2) as f32 * 8.0 + NUMBER_INSET
    }
}

/// The width of the leading folding column and optional line number column.
pub fn source_gutter_width(line_count: u32) -> f32 {
    number_width(line_count) + FOLD_WIDTH
}

pub(super) fn width(props: RichEditorProps) -> Points {
    if crate::terminal::is_terminal() || !props.leading_block_gutter.get() {
        return px(0.0);
    }
    px(source_gutter_width(props.source_line_count.get()))
}

impl super::RichEditorApi {
    /// The source-number slot of the active paragraph, if it has one.
    /// Use the viewport's anchor and the gutter's first text row.
    pub fn paragraph_number_slot(&self) -> Option<f32> {
        let rv = &self.rv;
        if rv.props.source_line_count.get() == 0 || width(rv.props) == px(0.0) {
            return None;
        }
        rv.layout_rev.get();
        let state = self.selection_state();
        let selection = state.selection();
        let all;
        let anchor = if selection.is_all() {
            let (inset, size) = rv.visible_viewport();
            let pos =
                rv.all_selection_paragraph_anchor(state.doc(), rv.scroll_y.get() + inset, size)?;
            all = state.doc().resolve(pos).ok()?;
            &all
        } else {
            selection.resolved_anchor()
        };
        if !anchor.parent().is_textblock() {
            return None;
        }
        let text_start = anchor.start(anchor.depth);
        let numbered = rv.props.source_line_numbers.with(|marks| {
            (1..=anchor.depth).rev().any(|depth| {
                let pos = anchor.before(depth);
                u32::try_from(pos).is_ok_and(|key| {
                    marks
                        .binary_search_by_key(&key, |mark| mark.position)
                        .is_ok()
                }) && first_text_start(anchor.node(depth), pos) == Some(text_start)
            })
        });
        if !numbered {
            return None;
        }
        let geo = rv.geo.borrow();
        geo.text_box(geo.text_at(text_start)?)?;
        Some(geo.insets.get(&DOC)?.x.0)
    }
}

fn first_text_start(node: &Node, position: usize) -> Option<usize> {
    if node.is_textblock() {
        return Some(position + 1);
    }
    let mut first = None;
    node.descendants(&mut |child, inner, _, _| {
        if first.is_some() {
            return false;
        }
        if child.is_textblock() {
            first = Some(position + inner + 2);
            return false;
        }
        true
    });
    first
}

/// Finds the nodes at ascending positions without starting at the top for each.
struct Walk<'a> {
    children: std::slice::Iter<'a, Node>,
    /// The child that was reached, and where it begins.
    child: Option<&'a Node>,
    start: usize,
}

impl<'a> Walk<'a> {
    fn new(doc: &'a Node) -> Self {
        let mut children = doc.content().children().iter();
        Self {
            child: children.next(),
            children,
            start: 0,
        }
    }

    /// [`Node::node_at`] for a position that is not in front of the last one.
    fn node_at(&mut self, position: usize) -> Option<Node> {
        while let Some(child) = self.child
            && self.start + child.node_size() <= position
        {
            self.start += child.node_size();
            self.child = self.children.next();
        }
        let child = self.child?;
        match position.checked_sub(self.start)? {
            0 => Some(child.clone()),
            _ if child.is_text() => Some(child.clone()),
            inner => child.node_at(inner - 1),
        }
    }
}

struct MarkerNode {
    node: Node,
    text_start: usize,
}

#[derive(Default)]
struct MarkerNodes {
    document: Option<Node>,
    revision: u64,
    mounted: FxHashMap<(u64, usize), Option<MarkerNode>>,
}

impl MarkerNodes {
    fn prepare(
        &mut self,
        doc: &Node,
        revision: u64,
        mounted_count: usize,
        mounted: impl Fn(u64) -> bool,
    ) {
        // The session can publish a document before this view takes its state.
        if self.revision != revision || self.document.as_ref().is_none_or(|n| !n.ptr_eq(doc)) {
            self.document = Some(doc.clone());
            self.revision = revision;
            self.mounted.clear();
        } else if self.mounted.len() >= mounted_count.saturating_mul(2) {
            self.mounted.retain(|&(id, _), _| mounted(id));
        }
    }

    fn get(
        &mut self,
        id: u64,
        position: usize,
        load: impl FnOnce() -> Option<Node>,
    ) -> Option<&MarkerNode> {
        self.mounted
            .entry((id, position))
            .or_insert_with(|| {
                let node = load()?;
                let text_start = first_text_start(&node, position)?;
                Some(MarkerNode { node, text_start })
            })
            .as_ref()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct LineLabel {
    source: u32,
    block: Option<u32>,
}

impl LineLabel {
    fn caption(self) -> String {
        self.block.unwrap_or(self.source).to_string()
    }

    fn description(self) -> String {
        match self.block {
            Some(block) => format!("富文第 {block} 行，源码第 {} 行", self.source),
            None => format!("源码第 {} 行", self.source),
        }
    }
}

#[derive(Clone, PartialEq)]
struct Marker {
    id: u64,
    top: Points,
    left: Points,
    label_width: Points,
    number: Option<LineLabel>,
    fold: Option<(bool, SharedString)>,
}

pub(super) fn layer(rv: Rv) -> impl IntoElement {
    let revision_signal = super::table::overlay_revision(&rv, rv.layout_rev.read_only(), None);
    let geometry = rv.clone();
    let nodes = RefCell::new(MarkerNodes::default());
    let markers = computed(move || {
        if width(geometry.props) == px(0.0) {
            return Vec::new();
        }
        let revision = geometry.doc_rev.get();
        revision_signal.get();
        let number_blocks = geometry.props.number_projected_blocks.get();
        geometry.props.outline_folding.get();
        let (inset, viewport) = geometry.visible_viewport();
        let visible_top = geometry.scroll_y.get() + inset;
        let label_width = px(number_width(geometry.props.source_line_count.get()));
        let state = geometry.session.state();
        let mut nodes = nodes.borrow_mut();
        let (left, measured) = {
            let geo = geometry.geo.borrow();
            nodes.prepare(state.doc(), revision, geo.frames.len(), |id| {
                geo.frames.contains_key(&id)
            });
            let Some(inset) = geo.insets.get(&DOC) else {
                return Vec::new();
            };
            let tree = geometry.tree.borrow();
            let mut measured: Vec<_> = geo
                .frames
                .keys()
                .filter_map(|&id| tree.pos(id).map(|position| (id, position)))
                .collect();
            measured.sort_by_key(|&(_, position)| position);
            (inset.x, measured)
        };
        let mut walk = Walk::new(state.doc());
        geometry.props.source_line_numbers.with(|numbers| {
            measured
                .into_iter()
                .filter_map(|(id, position)| {
                    let number = u32::try_from(position)
                        .ok()
                        .and_then(|pos| numbers.binary_search_by_key(&pos, |n| n.position).ok())
                        .map(|index| LineLabel {
                            source: numbers[index].line,
                            block: number_blocks.then(|| (index + 1) as u32),
                        });
                    let MarkerNode { node, text_start } = nodes.get(id, position, || {
                        let tree = geometry.tree.borrow();
                        if !tree.regular_tables.is_empty() {
                            let geo = geometry.geo.borrow();
                            let parent = |key| geo.frames.get(&key).and_then(|entry| entry.0);
                            if let Some(grid) = parent(id).and_then(|p| {
                                tree.regular_tables
                                    .get(&p)
                                    .or_else(|| tree.regular_tables.get(&parent(p)?))
                            }) && let Some(node) = grid.marker_node(state.doc(), position)
                            {
                                return Some(node);
                            }
                        }
                        walk.node_at(position)
                    })?;
                    let folds = matches!(node.ty().name(), "heading" | "listItem" | "taskItem");
                    if number.is_none() && !folds {
                        return None;
                    }
                    let row = geometry.session.coords_at_pos(*text_start)?;
                    let top = row.origin.y + (row.size.height - px(ROW_HEIGHT)) * 0.5;
                    if row.bottom() <= visible_top
                        || row.origin.y >= visible_top + viewport.height
                        || (inset > px(0.0) && top + px(ROW_HEIGHT) <= visible_top)
                    {
                        return None;
                    }
                    // Only a row in view needs its button.
                    let fold = folds
                        .then(|| geometry.fold_button(id))
                        .flatten()
                        .map(|closed| {
                            (
                                closed,
                                SharedString::from(folding::control_label(node, closed)),
                            )
                        });
                    if number.is_none() && fold.is_none() {
                        return None;
                    }
                    Some(Marker {
                        id,
                        top,
                        left,
                        label_width,
                        number,
                        fold,
                    })
                })
                .collect()
        })
    });
    view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::BoxNone)
        .child(each(
            markers,
            |marker: &Marker| marker.id,
            move |marker, _| {
                let toggle = rv.clone();
                let id = marker.get_untracked().id;
                view()
                    .absolute()
                    .top(move || marker.get().top)
                    .left(move || marker.get().left)
                    .w(move || marker.get().label_width + px(FOLD_WIDTH))
                    .h(px(ROW_HEIGHT))
                    .flex_row()
                    .pointer_events(PointerEvents::BoxNone)
                    .child(
                        view()
                            .w(move || marker.get().label_width)
                            .h_full()
                            .pr(px(NUMBER_INSET))
                            .items_end()
                            .justify_center()
                            .pointer_events(PointerEvents::BoxNone)
                            .child(when(
                                move || marker.with(|marker| marker.number.is_some()),
                                move || {
                                    let description = move || {
                                        marker.with(|m| {
                                            m.number.map(LineLabel::description).unwrap_or_default()
                                        })
                                    };
                                    text(move || {
                                        marker.with(|m| {
                                            m.number.map(LineLabel::caption).unwrap_or_default()
                                        })
                                    })
                                    .test_id("rich-editor-source-line")
                                    .label(description)
                                    .tooltip(crate::tooltip().child(text(description)))
                                    .font_family("Cascadia Mono, Consolas, monospace")
                                    .text_color(move || {
                                        tokens()
                                            .color("muted-readable")
                                            .unwrap_or(theme().muted_foreground)
                                    })
                                    .text_size(px(11.0))
                                },
                            )),
                    )
                    .child(when(
                        move || marker.with(|marker| marker.fold.is_some()),
                        move || {
                            let toggle = toggle.clone();
                            crate::button()
                                .test_id("rich-editor-leading-fold")
                                .w(px(FOLD_WIDTH))
                                .h(px(ROW_HEIGHT))
                                .items_center()
                                .justify_center()
                                .cursor(Cursor::Pointer)
                                .accessibility_label(move || {
                                    marker.with(|marker| {
                                        marker
                                            .fold
                                            .as_ref()
                                            .map(|(_, label)| label.clone())
                                            .unwrap_or_default()
                                    })
                                })
                                .on_press(move |_: &()| toggle.toggle_fold(id))
                                .child(
                                    text(move || {
                                        if marker.with(|marker| {
                                            marker.fold.as_ref().is_some_and(|(closed, _)| *closed)
                                        }) {
                                            "▸"
                                        } else {
                                            "▾"
                                        }
                                    })
                                    .accessible(false)
                                    .pointer_events(PointerEvents::None)
                                    .text_size(px(12.0)),
                                )
                        },
                    ))
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::{
        extensions::starter,
        formats::{DocFormat, MarkdownFormat},
    };
    use std::cell::Cell;

    #[test]
    fn a_walk_finds_the_node_at_each_position() {
        let markdown = "# Heading\n\nSoft\nline ![i](p.png) x\n\n---\n\n- Item\n  - Nested\n\n\
            | A | B |\n| - | - |\n| X |  |\n\n```\ncode\n```\n\nEnd";
        let schema = starter::schema();
        let doc = MarkdownFormat::default().parse(&schema, markdown).unwrap();
        for step in 1..5 {
            let mut walk = Walk::new(&doc);
            for position in (0..=doc.content().size() + 1).step_by(step) {
                let found = walk.node_at(position);
                assert_eq!(found, doc.node_at(position), "{position}");
                // The same position again is no way back.
                assert_eq!(walk.node_at(position), found);
            }
        }
    }

    #[test]
    fn marker_nodes_match_uncached_positions_and_only_lookup_measured_blocks() {
        for paragraphs in [300, 301] {
            let markdown = format!(
                "# Heading\n\nSoft\nline\n\n- Item\n  - Nested\n\n| A | B |\n| - | - |\n| X | Y |\n\n{}",
                "Next paragraph.\n\n".repeat(paragraphs)
            );
            let format = MarkdownFormat::default();
            let schema = starter::schema();
            let doc = format.parse(&schema, &markdown).unwrap();
            let mut positions = Vec::new();
            doc.descendants(&mut |node, position, _, _| {
                if !node.is_text() {
                    positions.push(position);
                }
                true
            });
            let mounts: Vec<_> = positions.into_iter().enumerate().collect();
            let cache = &mut MarkerNodes::default();
            let lookups = Cell::new(0);
            let check =
                |cache: &mut MarkerNodes, doc: &Node, revision, frames: &[(usize, usize)]| {
                    cache.prepare(doc, revision, frames.len(), |id| {
                        frames.iter().any(|&(mounted, _)| mounted as u64 == id)
                    });
                    for &(id, position) in frames {
                        let uncached = doc.node_at(position).and_then(|node| {
                            first_text_start(&node, position).map(|start| (node, start))
                        });
                        let actual = cache.get(id as u64, position, || {
                            lookups.set(lookups.get() + 1);
                            doc.node_at(position)
                        });
                        assert_eq!(
                            actual.map(|marker| (&marker.node, marker.text_start)),
                            uncached.as_ref().map(|(node, start)| (node, *start))
                        );
                    }
                };
            const MOUNTED: usize = 24;
            let first = &mounts[..MOUNTED];
            check(cache, &doc, 1, first);
            check(cache, &doc, 1, first);
            assert_eq!(lookups.get(), MOUNTED);
            for frames in mounts.chunks_exact(MOUNTED).skip(1) {
                let before = lookups.get();
                check(cache, &doc, 1, frames);
                check(cache, &doc, 1, frames);
                assert_eq!(lookups.get() - before, MOUNTED);
                assert!(cache.mounted.len() <= 2 * MOUNTED);
            }
            let absent = &[(usize::MAX, doc.content().size())];
            let before = lookups.get();
            check(cache, &doc, 1, absent);
            check(cache, &doc, 1, absent);
            assert_eq!(lookups.get() - before, 1, "cache the missing node too");
            check(cache, &doc, 2, absent);
            assert_eq!(
                lookups.get() - before,
                2,
                "a new revision clears old lookups"
            );
            let edited = format
                .parse(&schema, &format!("Prefix.\n\n{markdown}"))
                .unwrap();
            check(cache, &edited, 2, absent);
            assert_eq!(lookups.get() - before, 3, "the session may publish first");
        }
    }
}
