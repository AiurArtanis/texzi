//! Revision-bound source entries mounted on the rich editor's real code card.
use crate::origami::{CONTROL_STATES, center_action, color, font_size};
use crate::rich_owner::ModeGate;
use nsh_base::rich_editor::{
    model::Node,
    view::{EditorSession, NodeView, NodeViewCx},
};
use nsh_core::{AccessibilityRole, EllipsizeMode, prelude::*};
use std::{rc::Rc, sync::Arc};

#[derive(Clone)]
struct RawBlockContext {
    gate: Rc<ModeGate>,
    owner: Owner,
    on_source: Rc<dyn Fn()>,
}

pub(crate) fn provide(gate: Rc<ModeGate>, owner: Owner, on_source: Rc<dyn Fn()>) {
    provide_context(RawBlockContext {
        gate,
        owner,
        on_source,
    });
}

pub(crate) fn install(session: &EditorSession) {
    let mut views = session.node_views();
    if views.get("codeBlock").is_none() {
        views.insert("codeBlock", Arc::new(CodeCard));
        session.set_node_views(views);
    }
}

struct CodeCard;

impl NodeView for CodeCard {
    fn editable_content_slot(&self) -> bool {
        true
    }

    fn create(&self, cx: &NodeViewCx, node: &Node) -> AnyElement {
        let language = node
            .attrs()
            .get("language")
            .and_then(serde_json::Value::as_str)
            .filter(|language| !language.is_empty())
            .map(str::to_owned);
        let diagram = crate::app_shell::viewer::inline(cx);
        let get_pos = cx.get_pos();
        let context = use_context::<RawBlockContext>();
        let tools = dynamic(move || {
            if let Some(context) = &context
                && let Some(action) = get_pos().and_then(|pos| context.gate.raw_block_at(pos))
            {
                let select = context.clone();
                let source = context.clone();
                let selected = action.clone();
                return Some(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .role(AccessibilityRole::Group)
                        .label(crate::i18n::format(
                            "rawBlock.protectedLine",
                            &[("line", &action.line)],
                        ))
                        .child(badge(crate::i18n::text("rawBlock.protectedSourceBlock")))
                        .child(
                            center_action(nsh_base::button())
                                .accessibility_label(crate::i18n::format(
                                    "rawBlock.selectLine",
                                    &[("line", &action.line)],
                                ))
                                .rounded(px(4.0))
                                .px(px(5.0))
                                .py(px(3.0))
                                .app_class(CONTROL_STATES)
                                .child(
                                    text(crate::i18n::text("rawBlock.selectEntireBlock"))
                                        .text_size(px(font_size("meta"))),
                                )
                                .on_press(move |_: &()| {
                                    select.owner.run(|| {
                                        match select.gate.select_raw_block(&selected) {
                                            Ok(()) => (select.on_source)(),
                                            Err(error) => select.gate.status.set(error),
                                        }
                                    })
                                }),
                        )
                        .child(
                            center_action(nsh_base::button())
                                .accessibility_label(crate::i18n::format(
                                    "rawBlock.editLine",
                                    &[("line", &action.line)],
                                ))
                                .rounded(px(4.0))
                                .px(px(5.0))
                                .py(px(3.0))
                                .app_class(CONTROL_STATES)
                                .child(
                                    text(crate::i18n::text("rawBlock.editInPlainText"))
                                        .text_size(px(font_size("meta"))),
                                )
                                .on_press(move |_: &()| {
                                    source
                                        .owner
                                        .run(|| match source.gate.edit_raw_block(&action) {
                                            Ok(()) => (source.on_source)(),
                                            Err(error) => source.gate.status.set(error),
                                        })
                                }),
                        )
                        .into_element(),
                );
            }
            language.clone().map(|tag| badge(tag).into_element())
        });
        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(view().flex_1().min_w(px(0.0)).children(cx.take_content()))
            .child(tools)
            .children(diagram)
            .into_element()
    }
}

fn badge(label: impl Into<SharedString>) -> impl IntoElement {
    text(label.into())
        .max_w(px(120.0))
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .bg(|| color("pill-hover"))
        .text_size(px(font_size("meta")))
        .text_color(|| color("muted-readable"))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
}
