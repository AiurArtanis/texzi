use super::*;
use crate::rich_owner::FrontmatterCard;
use crate::rich_projection::{FRONTMATTER_NODE, FrontmatterField, FrontmatterValue};
use nsh_base::rich_editor::{
    model::Node,
    view::{EditorSession, NodeView, NodeViewCx},
};

const RADIUS: f32 = 12.0;
const DOUBLE_COLUMN: f32 = 480.0;
const STACK_FIELD: f32 = 315.0;

#[derive(Clone, Copy)]
pub(super) struct State {
    collapsed: Signal<bool>,
    single_column: Signal<bool>,
    show_yaml: Signal<bool>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            collapsed: signal(false),
            single_column: signal(false),
            show_yaml: signal(false),
        }
    }
}

#[derive(Clone)]
struct CardContext {
    gate: Rc<ModeGate>,
    state: State,
    zen: Signal<bool>,
    may_sample: Rc<dyn Fn() -> bool>,
}

pub(super) fn provide(
    gate: Rc<ModeGate>,
    state: State,
    zen: Signal<bool>,
    may_sample: Rc<dyn Fn() -> bool>,
) {
    provide_context(CardContext {
        gate,
        state,
        zen,
        may_sample,
    });
}

pub(super) fn install(session: &EditorSession) {
    let mut views = session.node_views();
    if views.get(FRONTMATTER_NODE).is_none() {
        views.insert(FRONTMATTER_NODE, Arc::new(PropertiesView));
        session.set_node_views(views);
    }
}

struct PropertiesView;

impl NodeView for PropertiesView {
    fn create(&self, cx: &NodeViewCx, _: &Node) -> AnyElement {
        let get_pos = cx.get_pos();
        let context = use_context::<CardContext>();
        dynamic(move || {
            let context = context.as_ref()?;
            let data = context.gate.frontmatter_at(get_pos()?)?;
            Some(card(data, context.state, context.zen, context.may_sample.clone()).into_element())
        })
        .into_element()
    }
}

fn card(
    data: FrontmatterCard,
    state: State,
    zen: Signal<bool>,
    may_sample: Rc<dyn Fn() -> bool>,
) -> impl IntoElement {
    let width = signal(0.0_f32);
    let wide = computed(move || width.get() >= DOUBLE_COLUMN);
    let two_columns = computed(move || wide.get() && !state.single_column.get());
    let stacked_fields = computed(move || width.get() < STACK_FIELD);
    let raw_only = data.raw_only;
    let count = data.fields.len();
    let summary = summary(&data.fields);
    let has_summary = !summary.is_empty();
    let heading = element_ref();
    view()
        .relative()
        .w_full()
        .min_w(px(0.0))
        .mt(move || px(if zen.get() { 0.0 } else { 28.0 }))
        .role(AccessibilityRole::Region)
        .label("笔记属性")
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .child(local_glass_surface_when(px(RADIUS), move || may_sample()))
        .child(crate::origami::ribbon(
            view()
                .absolute()
                .top_0()
                .left(px(RADIUS))
                .right(px(RADIUS))
                .h(px(2.0))
                .rounded_full()
                .pointer_events(PointerEvents::None)
                .accessible(false),
        ))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .py(px(8.0))
                .child(
                    nsh_base::button()
                        .element_ref(&heading)
                        .min_w(px(0.0))
                        .min_h(px(28.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(4.0))
                        .rounded(px(6.0))
                        .app_class(CONTROL_STATES)
                        .accessibility_label(move || {
                            let action = if state.collapsed.get() {
                                "展开"
                            } else {
                                "折叠"
                            };
                            Some(SharedString::from(if raw_only {
                                format!("{action}笔记属性 · 仅原文预览")
                            } else {
                                format!("{action}笔记属性 · {count} 项")
                            }))
                        })
                        .on_press(move |_: &()| {
                            state.collapsed.update(|collapsed| *collapsed = !*collapsed);
                            if state.collapsed.get_untracked() {
                                heading.focus();
                            }
                        })
                        .child(
                            text(move || if state.collapsed.get() { "▸" } else { "▾" })
                                .text_color(|| color("iris")),
                        )
                        .child(text("笔记属性").font_weight(FontWeight::SEMIBOLD))
                        .child(
                            text(if raw_only {
                                "仅原文预览".into()
                            } else {
                                format!("{count} 项")
                            })
                            .text_size(px(font_size("meta")))
                            .text_color(|| color("muted-readable")),
                        ),
                )
                .child(when(
                    move || state.collapsed.get() && width.get() >= STACK_FIELD && has_summary,
                    move || chips(summary.clone()),
                ))
                .child(view().flex_1().min_w(px(0.0)))
                .child(when(
                    move || !state.collapsed.get() && !raw_only,
                    move || {
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(4.0))
                            .child(when(
                                move || wide.get() && !state.show_yaml.get(),
                                move || {
                                    action()
                                        .accessibility_label(move || {
                                            Some(SharedString::from(if state.single_column.get() {
                                                "切换笔记属性为双栏"
                                            } else {
                                                "切换笔记属性为单列"
                                            }))
                                        })
                                        .child(text(move || {
                                            if state.single_column.get() {
                                                "双栏"
                                            } else {
                                                "单列"
                                            }
                                        }))
                                        .on_press(move |_: &()| {
                                            state.single_column.update(|single| *single = !*single);
                                        })
                                },
                            ))
                            .child(
                                action()
                                    .accessibility_label(move || {
                                        Some(SharedString::from(if state.show_yaml.get() {
                                            "返回笔记属性"
                                        } else {
                                            "显示只读 YAML 原文"
                                        }))
                                    })
                                    .child(text(move || {
                                        if state.show_yaml.get() {
                                            "返回属性"
                                        } else {
                                            "{ } YAML"
                                        }
                                    }))
                                    .on_press(move |_: &()| {
                                        state.show_yaml.update(|show| *show = !*show);
                                    }),
                            )
                    },
                )),
        )
        .child(when(
            move || !state.collapsed.get(),
            move || {
                let data = data.clone();
                view()
                    .min_w(px(0.0))
                    .px(px(10.0))
                    .pb(px(10.0))
                    .child(dynamic(move || {
                        if raw_only || state.show_yaml.get() {
                            Some(raw_preview(data.raw.clone()).into_element())
                        } else {
                            Some(
                                properties(&data.fields, two_columns.get(), stacked_fields.get())
                                    .into_element(),
                            )
                        }
                    }))
            },
        ))
}

fn action() -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(26.0))
        .px(px(7.0))
        .flex_shrink_0()
        .rounded(px(5.0))
        .border(border_width)
        .border_color(|| color("chrome-edge"))
        .bg(|| color("paper"))
        .text_size(px(font_size("meta")))
        .app_class(CONTROL_STATES)
}

fn raw_preview(raw: String) -> impl IntoElement {
    scroll()
        .label("只读 YAML 原文")
        .max_h(px(210.0))
        .min_h(px(0.0))
        .rounded(px(7.0))
        .border(border_width)
        .border_color(|| color("chrome-edge"))
        .bg(|| color("paper"))
        .child(
            text(raw)
                .px(px(10.0))
                .py(px(7.0))
                .app_class("font-mono")
                .text_size(px(12.0))
                .line_height(px(19.2)),
        )
}

fn properties(
    fields: &[FrontmatterField],
    two_columns: bool,
    stacked: bool,
) -> impl IntoElement + use<> {
    let mut rows = Vec::new();
    let mut pending = None;
    for field in fields {
        if !two_columns || matches!(&field.value, FrontmatterValue::Complex) {
            if let Some(first) = pending.take() {
                rows.push(property_pair(first, None).into_element());
            }
            rows.push(property(field, stacked).into_element());
        } else if let Some(first) = pending.take() {
            rows.push(property_pair(first, Some(field)).into_element());
        } else {
            pending = Some(field);
        }
    }
    if let Some(first) = pending {
        rows.push(property_pair(first, None).into_element());
    }
    view().min_w(px(0.0)).gap(px(2.0)).children(rows)
}

fn property_pair(
    first: &FrontmatterField,
    second: Option<&FrontmatterField>,
) -> impl IntoElement + use<> {
    view()
        .flex_row()
        .gap(px(14.0))
        .child(view().flex_1().min_w(px(0.0)).child(property(first, false)))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .children(second.map(|field| property(field, false))),
        )
}

fn property(field: &FrontmatterField, stacked: bool) -> impl IntoElement + use<> {
    let value = match &field.value {
        FrontmatterValue::Unset => hint("未赋值").into_element(),
        FrontmatterValue::Scalar(value) if value.is_empty() => hint("空字符串").into_element(),
        FrontmatterValue::Scalar(value) => text(value.clone()).into_element(),
        FrontmatterValue::List(values) if values.is_empty() => hint("空列表").into_element(),
        FrontmatterValue::List(values) => chips(values.clone()).into_element(),
        FrontmatterValue::Complex => hint("复杂值 · 查看 { } YAML").into_element(),
    };
    view()
        .min_w(px(0.0))
        .min_h(px(29.0))
        .when(!stacked, |row| row.flex_row().items_start())
        .gap(px(if stacked { 2.0 } else { 8.0 }))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(|| color("glass-solid"))
        .text_size(px(font_size("label")))
        .child(
            text(field.key.clone())
                .when(!stacked, |key| {
                    key.w(px(96.0)).max_w(relative(0.42)).flex_shrink_0()
                })
                .text_color(|| color("muted-readable")),
        )
        .child(
            view()
                .min_w(px(0.0))
                .when(!stacked, |value| value.flex_1())
                .child(value),
        )
}

fn hint(label: &'static str) -> impl IntoElement {
    text(label).text_color(|| color("muted-readable"))
}

fn chips(values: Vec<String>) -> impl IntoElement {
    view()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0))
        .children(values.into_iter().map(|value| {
            text(value)
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .px(px(5.0))
                .py(px(2.0))
                .rounded_full()
                .bg(|| color("iris-soft"))
                .text_color(|| color("ink-1"))
                .text_size(px(font_size("meta")))
        }))
}

fn summary(fields: &[FrontmatterField]) -> Vec<String> {
    fields
        .iter()
        .filter(|field| {
            matches!(
                field.key.to_ascii_lowercase().as_str(),
                "category" | "categories" | "tag" | "tags" | "分类" | "标签"
            )
        })
        .flat_map(|field| match &field.value {
            FrontmatterValue::Scalar(value) => std::slice::from_ref(value),
            FrontmatterValue::List(values) => values,
            FrontmatterValue::Unset | FrontmatterValue::Complex => &[],
        })
        .filter(|value| !value.is_empty() && value.chars().take(25).count() <= 24)
        .take(4)
        .cloned()
        .collect()
}
