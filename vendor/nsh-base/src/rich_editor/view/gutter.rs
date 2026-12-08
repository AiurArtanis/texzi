use super::{RichEditorProps, controller::Rv, folding, geometry::DOC};
use crate::{rich_editor::model::Node, theme};
use nsh_core::prelude::*;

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
    let geometry = rv.clone();
    let markers = computed(move || {
        if width(geometry.props) == px(0.0) {
            return Vec::new();
        }
        geometry.doc_rev.get();
        geometry.layout_rev.get();
        let number_blocks = geometry.props.number_projected_blocks.get();
        let (inset, viewport) = geometry.visible_viewport();
        let visible_top = geometry.scroll_y.get() + inset;
        let label_width = px(number_width(geometry.props.source_line_count.get()));
        let state = geometry.session.state();
        let (left, measured) = {
            let geo = geometry.geo.borrow();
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
                    let node = state.doc().node_at(position)?;
                    let fold = matches!(node.ty().name(), "heading" | "listItem" | "taskItem")
                        .then(|| geometry.fold_button(id))
                        .flatten()
                        .map(|closed| {
                            (
                                closed,
                                SharedString::from(folding::control_label(&node, closed)),
                            )
                        });
                    if number.is_none() && fold.is_none() {
                        return None;
                    }
                    let row = geometry
                        .session
                        .coords_at_pos(first_text_start(&node, position)?)?;
                    let top = row.origin.y + (row.size.height - px(ROW_HEIGHT)) * 0.5;
                    if row.bottom() <= visible_top
                        || row.origin.y >= visible_top + viewport.height
                        || (inset > px(0.0) && top + px(ROW_HEIGHT) <= visible_top)
                    {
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
                                    .accessibility_label(description)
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
