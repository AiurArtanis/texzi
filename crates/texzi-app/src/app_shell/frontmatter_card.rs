use super::*;
use crate::rich_owner::FrontmatterCard;
use crate::rich_projection::{FRONTMATTER_NODE, FrontmatterField, FrontmatterValue};
use nsh_base::rich_editor::{
    model::Node,
    view::{EditorSession, NodeView, NodeViewCx},
};
use nsh_core::{RevealOptions, ScrollAlignment, element::Text};

const RADIUS: f32 = 12.0;
const DOUBLE_COLUMN: f32 = 480.0;
const STACK_FIELD: f32 = 315.0;
const RAW_LINE_HEIGHT: f32 = 19.2;
const RAW_VIEW_HEIGHT: f32 = 210.0;

#[derive(Clone, Copy)]
pub(super) struct State {
    collapsed: Signal<bool>,
    single_column: Signal<bool>,
    show_yaml: Signal<bool>,
    width: Signal<f32>,
    search_hit: Signal<Option<SearchMark>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            collapsed: signal(false),
            single_column: signal(false),
            show_yaml: signal(false),
            width: signal(0.0),
            search_hit: signal(None),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchVisibility {
    Fields,
    Summary,
    Raw,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchTarget {
    Key(usize),
    Scalar(usize),
    Chip(usize, usize),
    RawLine(usize),
}

#[derive(Clone, PartialEq, Eq)]
struct SearchMark {
    target: SearchTarget,
    bytes: Range<usize>,
}

pub(super) struct SearchContent {
    pub source: Range<usize>,
    pub segments: Option<Vec<SearchSegment>>,
}

pub(super) struct SearchSegment {
    pub target: SearchTarget,
    pub text: String,
    pub source: Range<usize>,
}

pub(super) fn search_visibility(doc: &Document) -> Option<SearchVisibility> {
    let raw_only = doc.gate.frontmatter_raw_only()?;
    let state = doc.frontmatter;
    Some(if state.collapsed.get() {
        if raw_only || state.width.get() < STACK_FIELD {
            SearchVisibility::Hidden
        } else {
            SearchVisibility::Summary
        }
    } else if raw_only || state.show_yaml.get() {
        SearchVisibility::Raw
    } else {
        SearchVisibility::Fields
    })
}

pub(super) fn search_content(
    doc: &Document,
    visibility: SearchVisibility,
) -> Option<SearchContent> {
    if search_visibility(doc) != Some(visibility) {
        return None;
    }
    let needs_fields = matches!(
        visibility,
        SearchVisibility::Fields | SearchVisibility::Summary
    );
    let (source, fields) = doc.gate.frontmatter_search_data(needs_fields)?;
    let segments = match visibility {
        SearchVisibility::Hidden => Some(Vec::new()),
        SearchVisibility::Raw => None,
        SearchVisibility::Summary => Some(summary(&fields).collect()),
        SearchVisibility::Fields => {
            let mut segments = Vec::new();
            for (index, field) in fields.iter().enumerate() {
                segments.push(SearchSegment {
                    target: SearchTarget::Key(index),
                    text: field.key.clone(),
                    source: field.key_source.clone(),
                });
                segments.extend(field_values(index, field));
            }
            Some(segments)
        }
    };
    Some(SearchContent { source, segments })
}

pub(super) fn reveal(doc: &Document, target: &SearchTarget, range: Range<usize>) -> bool {
    let Some(visibility) = search_visibility(doc) else {
        return false;
    };
    if range.is_empty()
        || !matches!(
            (visibility, target),
            (SearchVisibility::Raw, SearchTarget::RawLine(_))
                | (
                    SearchVisibility::Fields,
                    SearchTarget::Key(_) | SearchTarget::Scalar(_) | SearchTarget::Chip(..)
                )
                | (
                    SearchVisibility::Summary,
                    SearchTarget::Scalar(_) | SearchTarget::Chip(..)
                )
        )
    {
        return false;
    }
    let Some(editor) = doc.rich_reference.api::<RichEditorApi>() else {
        return false;
    };
    // Frontmatter is the first block and may be outside the mounted viewport.
    editor.set_scroll_top(0.0);
    doc.frontmatter.search_hit.set(Some(SearchMark {
        target: *target,
        bytes: range,
    }));
    true
}

pub(super) fn clear_search_hit(doc: &Document) {
    doc.frontmatter.search_hit.set(None);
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
    let width = state.width;
    let wide = computed(move || width.get() >= DOUBLE_COLUMN);
    let two_columns = computed(move || wide.get() && !state.single_column.get());
    let stacked_fields = computed(move || width.get() < STACK_FIELD);
    let raw_only = data.raw_only;
    let count = data.fields.len();
    let summary: Vec<_> = summary(&data.fields)
        .map(|item| (item.target, item.text))
        .collect();
    let has_summary = !summary.is_empty();
    let heading = element_ref();
    view()
        .relative()
        .w_full()
        .min_w(px(0.0))
        .mt(move || px(if zen.get() { 0.0 } else { 28.0 }))
        .role(AccessibilityRole::Region)
        .label(crate::i18n::text("properties.noteProperties"))
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .child(crate::origami::frontmatter_glass_surface(
            px(RADIUS),
            move || may_sample(),
        ))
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
                                crate::i18n::text("properties.expand")
                            } else {
                                crate::i18n::text("properties.collapse")
                            };
                            Some(SharedString::from(if raw_only {
                                crate::i18n::format("properties.rawLabel", &[("action", &action)])
                            } else {
                                crate::i18n::format(
                                    "properties.label",
                                    &[("action", &action), ("count", &count)],
                                )
                            }))
                        })
                        .on_press(move |_: &()| {
                            state.search_hit.set(None);
                            state.collapsed.update(|collapsed| *collapsed = !*collapsed);
                            if state.collapsed.get_untracked() {
                                heading.focus();
                            }
                        })
                        .child(
                            text(move || if state.collapsed.get() { "▸" } else { "▾" })
                                .text_color(|| color("iris")),
                        )
                        .child(
                            text(crate::i18n::text("properties.noteProperties"))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            text(if raw_only {
                                crate::i18n::text("properties.sourcePreviewOnly").into()
                            } else {
                                crate::i18n::format("properties.items", &[("count", &count)])
                            })
                            .text_size(px(font_size("meta")))
                            .text_color(|| color("muted-readable")),
                        ),
                )
                .child(when(
                    move || state.collapsed.get() && width.get() >= STACK_FIELD && has_summary,
                    move || chips(summary.clone(), state),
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
                                                crate::i18n::text(
                                                    "properties.switchPropertiesToTwoColumns",
                                                )
                                            } else {
                                                crate::i18n::text(
                                                    "properties.switchPropertiesToOneColumn",
                                                )
                                            }))
                                        })
                                        .child(text(move || {
                                            if state.single_column.get() {
                                                crate::i18n::text("properties.twoColumns")
                                            } else {
                                                crate::i18n::text("properties.oneColumn")
                                            }
                                        }))
                                        .on_press(move |_: &()| {
                                            state.single_column.update(|single| *single = !*single);
                                        })
                                },
                            ))
                            .child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(26.0))
                                    .px(px(7.0))
                                    .flex_shrink_0()
                                    .flex_row()
                                    .gap(px(4.0))
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(5.0))
                                    .border(border_width)
                                    .border_color(|| color("chrome-edge"))
                                    .bg(|| color("paper"))
                                    .app_class(CONTROL_STATES)
                                    .style_when(
                                        move || state.show_yaml.get(),
                                        |style| style.bg(|| color("pill-active")),
                                    )
                                    .accessibility_state(move || nsh_core::AccessibilityState {
                                        selected: state.show_yaml.get(),
                                        ..Default::default()
                                    })
                                    .label(move || {
                                        if state.show_yaml.get() {
                                            crate::i18n::text("properties.backToProperties")
                                        } else {
                                            crate::i18n::text("properties.viewReadOnlyYaml")
                                        }
                                    })
                                    .child(super::shell_glyph("yaml-frontmatter", 14.0))
                                    .child(text("YAML").text_size(px(font_size("meta"))))
                                    .on_press(move |_: &()| {
                                        state.search_hit.set(None);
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
                            Some(raw_preview(data.raw.clone(), state).into_element())
                        } else {
                            Some(
                                properties(
                                    &data.fields,
                                    two_columns.get(),
                                    stacked_fields.get(),
                                    state,
                                )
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

fn raw_lines(raw: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut lines = Vec::new();
    let mut endings = raw.match_indices(['\r', '\n']).peekable();
    while let Some((end, ending)) = endings.next() {
        lines.push(start..end);
        start = end + 1;
        if ending == "\r" && endings.peek() == Some(&(start, "\n")) {
            endings.next();
            start += 1;
        }
    }
    lines.push(start..raw.len());
    lines
}

fn raw_preview(raw: String, state: State) -> impl IntoElement {
    let lines = Rc::new(raw_lines(&raw));
    let scalar_lines = Rc::new(yaml_scalar_lines(&raw, &lines));
    let count = lines.len();
    let raw: Rc<str> = raw.into();
    let list = element_ref();
    effect(move || {
        let Some(SearchMark {
            target: SearchTarget::RawLine(line),
            ..
        }) = state.search_hit.get()
        else {
            return;
        };
        spawn(async move {
            let _ = next_frame().await;
            if state.search_hit.with_untracked(|hit| {
                hit.as_ref()
                    .is_some_and(|hit| hit.target == SearchTarget::RawLine(line))
            }) {
                list.scroll_to_index(line as u32, Percentage(0.25), px(0.0), false);
            }
        });
    });
    virtual_list(
        move || count,
        move |at: Position| {
            let raw = raw.clone();
            let lines = lines.clone();
            let scalar_lines = scalar_lines.clone();
            dynamic(move || {
                let index = at.index();
                let line = raw.get(lines.get(index)?.clone())?;
                Some(
                    yaml_preview_line(line, index, state, scalar_lines[index])
                        .min_h(px(RAW_LINE_HEIGHT))
                        .px(px(10.0))
                        .app_class("font-mono")
                        .text_size(px(12.0))
                        .line_height(px(RAW_LINE_HEIGHT)),
                )
            })
        },
    )
    .element_ref(&list)
    .label(crate::i18n::text("properties.readOnlyYaml"))
    .h(px(
        (count as f32 * RAW_LINE_HEIGHT + 2.0).min(RAW_VIEW_HEIGHT)
    ))
    .min_h(px(0.0))
    .rounded(px(7.0))
    .border(border_width)
    .border_color(|| color("chrome-edge"))
    .bg(|| color("paper"))
}

fn yaml_scalar_lines(raw: &str, lines: &[Range<usize>]) -> Vec<bool> {
    // The first nonblank continuation establishes indentation when the
    // indicator omitted an explicit width. Blank lines do not end a scalar.
    let mut scalar: Option<(usize, Option<usize>)> = None;
    lines
        .iter()
        .map(|range| {
            let line = &raw[range.clone()];
            let indent = line.bytes().take_while(|&byte| byte == b' ').count();
            if let Some((base, width)) = scalar.as_mut() {
                if line.trim().is_empty() {
                    return true;
                }
                if indent >= width.unwrap_or(*base + 1) {
                    width.get_or_insert(indent);
                    return true;
                }
            }
            scalar = yaml_scalar_indicator(line, indent);
            false
        })
        .collect()
}

fn yaml_scalar_indicator(line: &str, indent: usize) -> Option<(usize, Option<usize>)> {
    let body = &line[indent..];
    let (base, value) = if let Some(rest) = body.strip_prefix("- ") {
        if rest.starts_with(['|', '>']) {
            (indent, rest)
        } else {
            let colon = yaml_roles(line)
                .into_iter()
                .find(|(span, role)| *role == YamlRole::Punctuation && &line[span.clone()] == ":")?
                .0;
            (indent + 2, line.get(colon.end..)?.trim_start())
        }
    } else if body.starts_with(['|', '>']) {
        (indent, body)
    } else {
        if body.starts_with(['{', '[']) {
            return None;
        }
        let colon = yaml_roles(line)
            .into_iter()
            .find(|(span, role)| *role == YamlRole::Punctuation && &line[span.clone()] == ":")?
            .0;
        (indent, line.get(colon.end..)?.trim_start())
    };
    let tail = value.strip_prefix(['|', '>'])?;
    let (indicators, suffix) = tail.split_at(tail.find(char::is_whitespace).unwrap_or(tail.len()));
    let suffix = suffix.trim_start();
    if !suffix.is_empty() && !suffix.starts_with('#') {
        return None;
    }
    let mut width = None;
    let mut chomp = false;
    for byte in indicators.bytes() {
        match byte {
            b'1'..=b'9' if width.is_none() => width = Some(base + usize::from(byte - b'0')),
            b'+' | b'-' if !chomp => chomp = true,
            _ => return None,
        }
    }
    Some((base, width))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum YamlRole {
    Key,
    Value,
    Punctuation,
    Comment,
}

impl YamlRole {
    fn token(self) -> &'static str {
        match self {
            Self::Key => "syn-kw",
            Self::Value => "syn-str",
            Self::Punctuation => "number-readable",
            Self::Comment => "comment-readable",
        }
    }
}

// The preview is a byte-preserving display of the existing raw projection.
// Its local lexical colors never parse or serialize authored YAML.
fn yaml_roles(line: &str) -> Vec<(Range<usize>, YamlRole)> {
    use YamlRole::*;
    if matches!(line.trim_end(), "---" | "...") {
        return vec![(0..line.len(), Comment)];
    }
    let mut characters = line.char_indices().peekable();
    let mut parts = Vec::new();
    let mut plain = 0;
    let mut previous = None;
    let mut mapping_start = true;
    let mut flow = Vec::new();
    while let Some((at, ch)) = characters.next() {
        let role = match ch {
            '#' if previous.is_none_or(char::is_whitespace) => {
                if plain < at {
                    parts.push((plain..at, Value));
                }
                parts.push((at..line.len(), Comment));
                return parts;
            }
            '\'' | '"'
                if previous.is_none_or(|c: char| c.is_whitespace() || "[{,:".contains(c)) =>
            {
                while let Some((_, next)) = characters.next() {
                    if next == '\\' && ch == '"' {
                        characters.next();
                    } else if next == ch {
                        if ch == '\'' && characters.peek().is_some_and(|(_, c)| *c == ch) {
                            characters.next();
                        } else {
                            break;
                        }
                    }
                }
                previous = Some(ch);
                continue;
            }
            ':' if mapping_start
                && characters
                    .peek()
                    .is_none_or(|(_, c)| c.is_whitespace() || "[{".contains(*c))
                && !line[plain..at].trim().is_empty() =>
            {
                parts.push((plain..at, Key));
                parts.push((at..at + 1, Punctuation));
                plain = at + 1;
                mapping_start = false;
                previous = Some(ch);
                continue;
            }
            '[' | '{' => {
                flow.push(ch);
                mapping_start = ch == '{';
                Punctuation
            }
            ']' | '}' => {
                flow.pop();
                mapping_start = false;
                Punctuation
            }
            ',' if !flow.is_empty() => {
                mapping_start = flow.last() == Some(&'{');
                Punctuation
            }
            '-' if previous.is_none_or(char::is_whitespace)
                && line[..at].trim().is_empty()
                && characters.peek().is_some_and(|(_, c)| c.is_whitespace()) =>
            {
                Punctuation
            }
            _ => {
                previous = Some(ch);
                continue;
            }
        };
        if plain < at {
            parts.push((plain..at, Value));
        }
        parts.push((at..at + ch.len_utf8(), role));
        plain = at + ch.len_utf8();
        previous = Some(ch);
    }
    if plain < line.len() {
        parts.push((plain..line.len(), Value));
    }
    parts
}

#[cfg(test)]
#[test]
fn yaml_preview_uses_original_ranges_for_flow_keys_quoted_values_and_comments() {
    let source = "标题: { '键:名': \"带#字\", 地址: https://example.org/x#hash } # 备注";
    let roles = yaml_roles(source);
    assert_eq!(
        roles
            .iter()
            .map(|(range, _)| &source[range.clone()])
            .collect::<String>(),
        source
    );
    assert_eq!(
        roles
            .iter()
            .filter_map(
                |(range, role)| (*role == YamlRole::Key).then(|| source[range.clone()].trim())
            )
            .collect::<Vec<_>>(),
        ["标题", "'键:名'", "地址"],
    );
    assert_eq!(
        roles
            .last()
            .map(|(range, role)| (&source[range.clone()], *role)),
        Some(("# 备注", YamlRole::Comment))
    );
    assert_eq!(raw_lines("---\r\n标题: 主文\r\n---"), [0..3, 5..19, 21..24]);
}

#[cfg(test)]
#[test]
fn yaml_block_scalars_keep_colons_and_hashes_as_values_until_the_dedent() {
    let source = "---\r\nliteral: |2- # header comment\r\n  x: # literal symbols\r\n  - item: still a scalar\n\r\nnext: normal # comment\nfolded: >+\r\n    title: # folded text\n    # literal line\n  next_key: normal\r\n---";
    let lines = raw_lines(source);
    let scalars = yaml_scalar_lines(source, &lines);
    let value_lines = lines
        .iter()
        .zip(scalars)
        .filter_map(|(range, scalar)| scalar.then(|| &source[range.clone()]))
        .collect::<Vec<_>>();
    assert_eq!(
        value_lines,
        [
            "  x: # literal symbols",
            "  - item: still a scalar",
            "",
            "    title: # folded text",
            "    # literal line"
        ]
    );
    assert!(
        yaml_roles("next: normal # comment")
            .iter()
            .any(|(_, role)| *role == YamlRole::Comment)
    );
    assert_eq!(yaml_scalar_indicator("  - >", 2), Some((2, None)));
    assert_eq!(
        yaml_scalar_indicator("  - item: >2+", 2),
        Some((4, Some(6)))
    );
}

fn yaml_fragment(value: &str, role: YamlRole, matched: bool) -> Text {
    text(value.to_owned())
        .text_color(move || color(role.token()))
        .when(role == YamlRole::Key, |part| {
            part.font_weight(FontWeight::BOLD)
        })
        .style_when(
            move || {
                role == YamlRole::Punctuation
                    && tokens().number("workbench-high-contrast") == Some(1.0)
            },
            |part| part.font_weight(FontWeight::SEMIBOLD),
        )
        .when(matched, |part| {
            part.bg(|| color("apricot-soft"))
                .text_color(|| color("warning-fg"))
                .underline()
        })
}

fn yaml_preview_line(line: &str, index: usize, state: State, scalar: bool) -> Text {
    let line = line.to_owned();
    let roles = if scalar {
        vec![(0..line.len(), YamlRole::Value)]
    } else {
        yaml_roles(&line)
    };
    text("").label(line.clone()).child(dynamic(move || {
        let matched = state.search_hit.with(|hit| {
            hit.as_ref()
                .filter(|hit| {
                    hit.target == SearchTarget::RawLine(index)
                        && line.get(hit.bytes.clone()).is_some()
                })
                .map(|hit| hit.bytes.clone())
        });
        let mut composed = text("");
        for (span, role) in &roles {
            let intersection = matched
                .as_ref()
                .map(|hit| span.start.max(hit.start)..span.end.min(hit.end))
                .filter(|overlap| !overlap.is_empty());
            if let Some(overlap) = intersection {
                for (range, matched) in [
                    (span.start..overlap.start, false),
                    (overlap.clone(), true),
                    (overlap.end..span.end, false),
                ] {
                    if !range.is_empty() {
                        composed = composed.child(yaml_fragment(&line[range], *role, matched));
                    }
                }
            } else {
                composed = composed.child(yaml_fragment(&line[span.clone()], *role, false));
            }
        }
        composed
    }))
}

fn properties(
    fields: &[FrontmatterField],
    two_columns: bool,
    stacked: bool,
    state: State,
) -> impl IntoElement + use<> {
    let mut rows = Vec::new();
    let mut pending = None;
    for (index, field) in fields.iter().enumerate() {
        if !two_columns || matches!(&field.value, FrontmatterValue::Complex) {
            if let Some(first) = pending.take() {
                rows.push(property_pair(first, None, state).into_element());
            }
            rows.push(property(index, field, stacked, state).into_element());
        } else if let Some(first) = pending.take() {
            rows.push(property_pair(first, Some((index, field)), state).into_element());
        } else {
            pending = Some((index, field));
        }
    }
    if let Some(first) = pending {
        rows.push(property_pair(first, None, state).into_element());
    }
    view().min_w(px(0.0)).gap(px(2.0)).children(rows)
}

fn property_pair(
    (index, first): (usize, &FrontmatterField),
    second: Option<(usize, &FrontmatterField)>,
    state: State,
) -> impl IntoElement + use<> {
    view()
        .flex_row()
        .gap(px(14.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(property(index, first, false, state)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .children(second.map(|(i, field)| property(i, field, false, state))),
        )
}

fn property(
    index: usize,
    field: &FrontmatterField,
    stacked: bool,
    state: State,
) -> impl IntoElement + use<> {
    let value = match &field.value {
        FrontmatterValue::Unset => hint("未赋值").into_element(),
        FrontmatterValue::Scalar(value) if value.is_empty() => hint("空字符串").into_element(),
        FrontmatterValue::Scalar(value) => {
            search_text(value.clone(), SearchTarget::Scalar(index), state).into_element()
        }
        FrontmatterValue::List(values) if values.is_empty() => hint("空列表").into_element(),
        FrontmatterValue::List(values) => chips(
            values
                .iter()
                .enumerate()
                .map(|(item, value)| (SearchTarget::Chip(index, item), value.clone()))
                .collect(),
            state,
        )
        .into_element(),
        FrontmatterValue::Complex => hint("复杂值 · 查看 { } YAML").into_element(),
    };
    view()
        .min_w(px(0.0))
        .min_h(px(29.0))
        .when(!stacked, |row| row.flex_row().items_start())
        .gap(px(if stacked { 2.0 } else { 4.0 }))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(|| color("glass-solid"))
        .text_size(px(font_size("label")))
        .child(
            text("")
                .child(search_text(
                    field.key.clone(),
                    SearchTarget::Key(index),
                    state,
                ))
                .child(text("："))
                .when(!stacked, |key| key.max_w(relative(0.42)).flex_shrink_0())
                .text_color(|| color("muted-readable")),
        )
        .child(
            view()
                .min_w(px(0.0))
                .when(!stacked, |value| value.flex_1())
                .child(value),
        )
}

fn highlighted_text(value: String, target: SearchTarget, state: State) -> Text {
    let bytes = computed(move || {
        state.search_hit.with(|hit| {
            hit.as_ref()
                .filter(|hit| hit.target == target)
                .map(|hit| hit.bytes.clone())
        })
    });
    text("").label(value.clone()).child(dynamic(move || {
        let Some(range) = bytes
            .get()
            .filter(|range| value.get(range.clone()).is_some())
        else {
            return text(value.clone()).into_element();
        };
        text("")
            .child(text(value[..range.start].to_owned()))
            .child(
                text(value[range.clone()].to_owned())
                    .bg(|| color("apricot-soft"))
                    .text_color(|| color("warning-fg"))
                    .underline(),
            )
            .child(text(value[range.end..].to_owned()))
            .into_element()
    }))
}

fn search_text(value: String, target: SearchTarget, state: State) -> Text {
    let element = element_ref();
    effect(move || {
        if state
            .search_hit
            .with(|hit| hit.as_ref().is_some_and(|hit| hit.target == target))
        {
            spawn(async move {
                let _ = next_frame().await;
                if state
                    .search_hit
                    .with_untracked(|hit| hit.as_ref().is_some_and(|hit| hit.target == target))
                {
                    element.reveal(
                        RevealOptions::default()
                            .vertical(ScrollAlignment::Nearest)
                            .animated(false),
                    );
                }
            });
        }
    });
    highlighted_text(value, target, state).element_ref(&element)
}

fn hint(label: &'static str) -> impl IntoElement {
    text(label).text_color(|| color("muted-readable"))
}

fn chips(values: Vec<(SearchTarget, String)>, state: State) -> impl IntoElement {
    view()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0))
        .children(values.into_iter().map(|(target, value)| {
            search_text(value, target, state)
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

fn field_values(
    index: usize,
    field: &FrontmatterField,
) -> impl Iterator<Item = SearchSegment> + '_ {
    let (values, is_list): (&[String], bool) = match &field.value {
        FrontmatterValue::Scalar(value) => (std::slice::from_ref(value), false),
        FrontmatterValue::List(values) => (values, true),
        FrontmatterValue::Unset | FrontmatterValue::Complex => (&[], false),
    };
    values
        .iter()
        .zip(&field.value_sources)
        .enumerate()
        .filter(|(_, (value, _))| !value.is_empty())
        .map(move |(item, (value, source))| SearchSegment {
            target: if is_list {
                SearchTarget::Chip(index, item)
            } else {
                SearchTarget::Scalar(index)
            },
            text: value.clone(),
            source: source.clone(),
        })
}

fn summary(fields: &[FrontmatterField]) -> impl Iterator<Item = SearchSegment> + '_ {
    fields
        .iter()
        .enumerate()
        .filter(|(_, field)| {
            matches!(
                field.key.to_ascii_lowercase().as_str(),
                "category" | "categories" | "tag" | "tags" | "分类" | "标签"
            )
        })
        .flat_map(|(index, field)| field_values(index, field))
        .filter(|item| item.text.chars().take(25).count() <= 24)
        .take(4)
}
