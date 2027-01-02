use super::*;
use crate::origami::{center_action, input_focus};
use crate::origami_icons::{duotone_glyph, glyph, state_glyph};
use nsh_base::{
    editor::{EditorDecoration, EditorPosition, EditorRange},
    rich_editor::state::Decoration,
};
use texzi_document::Snapshot;
use texzi_search::Rope;

#[cfg(test)]
mod layout_tests;
mod lines;

fn input_foreground() -> Hsla {
    if tokens().number("workbench-high-contrast") == Some(1.0) {
        current_color("ink-1")
    } else {
        foreground()
    }
}

pub(in crate::app_shell) fn overlay(
    s: Rc<Shell>,
    doc: Rc<Document>,
    toolbar_inset: Memo<Points>,
) -> impl IntoElement {
    let observer = s.clone();
    let rich_doc = doc.clone();
    effect(move || {
        if active(&observer, &rich_doc)
            && rich_doc.displayed_rich()
            && let Some(api) = rich_doc.rich_reference.api::<RichEditorApi>()
            && let Some(range) = api.visible_document_range()
        {
            untracked(|| {
                if let Some(range) = rich_doc.gate.plain_range(range) {
                    viewport_changed(&observer, &rich_doc, range);
                }
            });
        }
    });
    let observer = s.clone();
    let rich_doc = doc.clone();
    effect(move || {
        observer.find_panel.marks_rev.get();
        if active(&observer, &rich_doc)
            && rich_doc.displayed_rich()
            && let Some(api) = rich_doc.rich_reference.api::<RichEditorApi>()
        {
            let st = &observer.find_panel;
            if !rich_doc
                .source
                .search_snapshot()
                .is_ok_and(|(snap, _)| st.version.get() == Some((snap.revision.0, true)))
            {
                api.set_external_decorations(Vec::new());
                return;
            }
            let current = st.current_mark.borrow().clone();
            let outline = current_color("apricot");
            let point_outline = outline.opacity(0.72);
            let mut marks = Vec::new();
            let mut points = Vec::new();
            // The matches count in the ordinary display. The place at the
            // caret can show its source, which moves what follows it.
            let mut spans = st.visible.borrow().clone();
            spans.retain(|range| Some(range) != current.as_ref());
            spans.extend(current.clone());
            let Some(shown) = rich_doc.gate.shown_ranges(&spans) else {
                return;
            };
            let current = current.and_then(|_| shown.last().cloned().flatten());
            for range in shown.iter().flatten() {
                if !range.is_empty() {
                    let style = highlight_class(Some(range) == current.as_ref());
                    marks.push(Decoration::inline(
                        range.start,
                        range.end,
                        [("class".into(), serde_json::json!(style))]
                            .into_iter()
                            .collect(),
                    ));
                } else if Some(range) != current.as_ref() {
                    points.push((range.start, point_outline));
                }
            }
            api.set_external_decorations_with_outline(marks, current.map(|r| (r, outline)), points);
        }
    });
    let show = s.clone();
    let bound = doc.clone();
    when(
        move || is_open(&show.panel.get()) && active(&show, &bound),
        move || {
            let s = s.clone();
            let doc = doc.clone();
            bindings(&s);
            let st = &s.find_panel;
            let query = st.query;
            let value = st.replacement;
            let input_ref = st.query_input;
            let r_comp = st.composing_replacement;
            let mode = s.panel;
            let status = st.status;
            let invalid = computed(move || status.with(|status| invalid_search_pattern(status)));
            let edit = s.clone();
            let preedit = s.clone();
            let submit = s.clone();
            let expand = s.clone();
            let prev = s.clone();
            let next = s.clone();
            let close = s.clone();
            let all = s.clone();
            let r_actions = s.clone();
            let scope = s.clone();
            let compact = signal(false);
            let query_focused = signal(false);
            let nav_width = move || px(if compact.get() { 22.0 } else { 27.0 });
            let mode_glyph = move || {
                if mode.get() == "replace" {
                    "⌄"
                } else {
                    "›"
                }
            };
            let field = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .basis(px(232.0))
                .flex_grow(1.0)
                .max_w(relative(1.0))
                .min_w(px(0.0))
                .gap(px(6.0))
                .child(
                    center_action(view())
                        .role(AccessibilityRole::Button)
                        .label(crate::i18n::text("find.toggleReplace"))
                        .focusable(true)
                        .accessibility_state(move || AccessibilityState {
                            expanded: Some(mode.get() == "replace"),
                            ..AccessibilityState::default()
                        })
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .rounded(px(7.0))
                        .app_class(CONTROL_STATES)
                        .child(text(mode_glyph))
                        .on_press(move |_: &()| {
                            if expand.panel.get() == "replace" {
                                expand.panel.set("find".into());
                            } else {
                                open(&expand, true);
                            }
                        }),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(4.0))
                        .px(px(5.0))
                        .bg(recessed_surface)
                        .border(move || {
                            if invalid.get() {
                                px(1.5)
                            } else {
                                border_width()
                            }
                        })
                        .border_color(move || {
                            if invalid.get() {
                                color("error-fg")
                            } else {
                                quiet_control_edge()
                            }
                        })
                        .hover(move |style| {
                            style.border_color(move || {
                                if invalid.get() {
                                    color("error-fg")
                                } else {
                                    quiet_divider_color()
                                }
                            })
                        })
                        .rounded(px(7.0))
                        .style_when(move || query_focused.get(), input_focus)
                        .child(
                            input()
                                .element_ref(&input_ref)
                                .auto_focus(true)
                                .label(crate::i18n::text("find.find"))
                                .placeholder(crate::i18n::text("find.find"))
                                .placeholder_color(secondary_foreground)
                                .basis(px(66.0))
                                .max_w(relative(1.0))
                                .flex_grow(1.0)
                                .min_w(px(0.0))
                                .h(px(27.0))
                                .px(px(2.0))
                                .text_color(input_foreground)
                                .text_size(px(font_size("label")))
                                .value(move || query.get())
                                .on_focus(move |_: &()| query_focused.set(true))
                                .on_blur(move |_: &()| query_focused.set(false))
                                .on_composition_change(move |e: &Composition| {
                                    let was = preedit.find_panel.composing_query.get();
                                    preedit.find_panel.composing_query.set(e.composing);
                                    if e.composing {
                                        preedit.find_panel.supersede();
                                    }
                                    if was && !e.composing {
                                        refresh(&preedit, Intent::Count, true);
                                    }
                                })
                                .on_change(move |v: &str| query_changed(&edit, v))
                                .on_submit(move |_: &str| navigate(&submit, false)),
                        )
                        .child(
                            text(move || match_count(&status.get()))
                                .min_w(px(0.0))
                                .max_w(relative(1.0))
                                .px(px(2.0))
                                .text_size(px(11.0))
                                .tabular_nums()
                                .app_class("font-semibold")
                                .text_color(|| color("success-fg")),
                        )
                        .child(toggle(
                            &s,
                            Toggle::Case,
                            "match-case",
                            crate::i18n::text("find.matchCase"),
                        ))
                        .child(toggle(
                            &s,
                            Toggle::Word,
                            "whole-word",
                            crate::i18n::text("find.wholeWord"),
                        ))
                        .child(toggle(
                            &s,
                            Toggle::Regex,
                            "regex",
                            crate::i18n::text("find.regularExpression"),
                        ))
                        .child(toggle(
                            &s,
                            Toggle::Selection,
                            "selection-filter",
                            crate::i18n::text("find.findInSelection"),
                        )),
                );
            let button_group = || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
            };
            let navigation = button_group()
                .child(
                    action(crate::i18n::text("find.selectAllMatches"))
                        .w(nav_width)
                        .child(text("≣"))
                        .on_press(move |_: &()| select_all(&all)),
                )
                .child(
                    action(crate::i18n::text("find.previous"))
                        .w(nav_width)
                        .child(glyph("arrow-up", 13.0))
                        .on_press(move |_: &()| navigate(&prev, true)),
                )
                .child(
                    action(crate::i18n::text("find.next"))
                        .w(nav_width)
                        .child(glyph("arrow-down", 13.0))
                        .on_press(move |_: &()| navigate(&next, false)),
                )
                .child(
                    action(crate::i18n::text("find.closeFind"))
                        .w(nav_width)
                        .child(text("×"))
                        .on_press(move |_: &()| close.close_panel()),
                );
            // Wrap the same mounted inputs and actions when their editor group narrows.
            let input_row = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(field)
                .child(navigation);
            let filtered = st.filtered;
            let filtered_doc = doc.clone();
            let rich_hint = doc.clone();
            let filtered_shell = s.clone();
            let controls = view()
                .relative()
                .w(px(metric("findWidth")))
                .max_w(relative(1.0))
                .role(AccessibilityRole::Group)
                .label(crate::i18n::text("find.findInDocument"))
                .px(px(10.0))
                .py(px(9.0))
                .gap(px(7.0))
                .on_layout(move |bounds: &Bounds<Points>| {
                    let next = bounds.size.width.0 < 330.0;
                    if compact.get_untracked() != next {
                        compact.set(next);
                    }
                })
                .child(crate::origami::local_glass_surface(px(13.0)))
                .child(input_row)
                .child(when(
                    move || rich_hint.displayed_rich(),
                    || text(crate::i18n::text("find.linesHint")).text_size(px(11.0)),
                ))
                .child(when(
                    move || mode.get() == "replace",
                    move || {
                        let s = r_actions.clone();
                        let replacement = s.clone();
                        let submit_replacement = s.clone();
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .pl(move || px(if compact.get() { 0.0 } else { 28.0 }))
                            .child(
                                input()
                                    .label(crate::i18n::text("find.replaceWith"))
                                    .placeholder(crate::i18n::text("find.replaceWith"))
                                    .basis(px(80.0))
                                    .flex_grow(1.0)
                                    .min_w(px(80.0))
                                    .max_w(relative(1.0))
                                    .h(px(29.0))
                                    .px(px(7.0))
                                    .bg(recessed_surface)
                                    .border(border_width)
                                    .border_color(quiet_control_edge)
                                    .hover(|style| style.border_color(quiet_divider_color))
                                    .rounded(px(7.0))
                                    .focus(input_focus)
                                    .placeholder_color(secondary_foreground)
                                    .text_color(input_foreground)
                                    .text_size(px(font_size("label")))
                                    .value(move || value.get())
                                    .on_composition_change(move |e: &Composition| {
                                        r_comp.set(e.composing)
                                    })
                                    .on_submit(move |_: &str| replace(&submit_replacement, false))
                                    .on_change(move |v: &str| {
                                        value.set(v.into());
                                        if replacement.find_panel.status.get() == "正在准备替换…"
                                        {
                                            replacement.find_panel.supersede();
                                            replacement.find_panel.status.set(
                                                crate::i18n::text("find.replacementUpdated").into(),
                                            );
                                        }
                                    }),
                            )
                            .child(replace_button(
                                crate::i18n::text("find.replaceCurrent"),
                                crate::i18n::text("find.replace"),
                                s.clone(),
                                "texzi.find.replaceOne",
                            ))
                            .child(replace_button(
                                crate::i18n::text("find.replaceAll"),
                                crate::i18n::text("find.replaceAll"),
                                s.clone(),
                                "texzi.find.replaceAll",
                            ))
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(4.0))
                        .pl(move || px(if compact.get() { 0.0 } else { 28.0 }))
                        .pr(px(4.0))
                        .text_color(crate::origami::local_glass_description("muted-readable"))
                        .text_size(px(11.0))
                        // Start the continuation row with the filter. Keeping the 404 DIP
                        // card leaves no room beside all four flags and the query input.
                        .child(lines::chip(&s, &doc))
                        .child(
                            text(move || {
                                crate::i18n::format(
                                    "find.scope",
                                    &[("scope", &scope.find_panel.scope_summary(&doc))],
                                )
                            })
                            .min_w(px(0.0))
                            .max_w(relative(1.0)),
                        )
                        .child(text(crate::i18n::text("find.enterNext")).flex_shrink_0()),
                )
                .child(when(
                    move || is_message(&status.get()),
                    move || {
                        view()
                            .flex_row()
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(move || {
                                if invalid.get() {
                                    color("error-fg")
                                } else {
                                    color("ink-1")
                                }
                            })
                            .child(when(
                                move || invalid.get(),
                                || {
                                    text("!")
                                        .accessible(false)
                                        .font_weight(FontWeight::SEMIBOLD)
                                },
                            ))
                            .child(
                                text(move || display_status(status.get()))
                                    .flex_1()
                                    .min_w(px(0.0)),
                            )
                    },
                ));
            view()
                .absolute()
                .top(move || toolbar_inset.get() + px(10.0))
                .left(px(metric("findInset")))
                .right(px(metric("findInset")))
                .items_end()
                .z_index(3)
                .pointer_events(PointerEvents::BoxNone)
                .style_when(
                    move || filtered.get(),
                    move |v| {
                        v.left(px(0.))
                            .right(px(0.))
                            .bottom(px(0.))
                            .top(move || toolbar_inset.get())
                            .bg(|| color("paper"))
                    },
                )
                .child(controls)
                .child(when(filtered, move || {
                    lines::projection(filtered_shell.clone(), filtered_doc.clone())
                }))
        },
    )
}

// The find engine uses a canonical status grammar for counts and wrapping.
// Translate at the presentation boundary, after classification.
pub(in crate::app_shell) fn display_status(status: String) -> String {
    let key = match status.as_str() {
        "正在准备替换…" => Some("find.replacing"),
        "请输入查找文字" => Some("findJob.enterSearchText"),
        "正在查找…" => Some("find.inProgress"),
        "已找到匹配，正在计数…" => Some("find.pendingCount"),
        "查找线程已退出" => Some("find.workerExit"),
        "已取消查找" => Some("find.cancelled"),
        "正则查找超过 2 秒，已停止本次计算" => Some("find.timeout"),
        "搜索请求或结果超过资源额度" => Some("find.quota"),
        "无法传送只读搜索快照" => Some("find.staging"),
        "搜索快照的长度或 UTF-8 编码无效" => Some("find.invalidSubject"),
        "无法启动隔离搜索进程" => Some("find.launch"),
        "隔离搜索进程未能返回完整结果" => Some("find.incomplete"),
        _ => None,
    };
    if let Some(key) = key {
        return crate::i18n::text(key).to_owned();
    }
    // The isolated worker sends a fixed diagnostic envelope. Preserve the
    // engine's own text verbatim, including braces and the UTF-8 byte offset.
    if let Some((byte, detail)) = status
        .strip_prefix("正则表达式在字节 ")
        .and_then(|value| value.strip_suffix('）'))
        .and_then(|value| value.split_once(" 处有误（"))
        .filter(|(byte, _)| byte.parse::<usize>().is_ok())
    {
        return crate::i18n::format("find.invalidRegex", &[("byte", &byte), ("detail", &detail)]);
    }
    if let Some((pos, total, wrapped)) = result_count(&status) {
        let scope = match status.split_once(" · ").unwrap().0 {
            "正文" => "find.visible",
            "源码" => "find.source",
            _ => "find.selection",
        };
        let suffix = if wrapped {
            crate::i18n::text("find.wrapped")
        } else {
            ""
        };
        return format!("{} · {pos}/{total}{suffix}", crate::i18n::text(scope));
    }
    status
}

fn result_count(status: &str) -> Option<(&str, &str, bool)> {
    let (scope, rest) = status.split_once(" · ")?;
    if !matches!(scope, "正文" | "源码" | "选区") {
        return None;
    }
    let (numbers, wrapped) = rest
        .strip_suffix(" · 已回绕")
        .map_or((rest, false), |numbers| (numbers, true));
    let (current, total) = numbers.split_once('/')?;
    Some((current, total, wrapped))
}

fn is_message(status: &str) -> bool {
    result_count(status).map_or_else(
        || {
            !matches!(
                status,
                "" | "请输入查找文字" | "正在查找…" | "已找到匹配，正在计数…"
            )
        },
        |(_, _, wrapped)| wrapped,
    )
}

fn match_count(status: &str) -> String {
    if let Some((matches, total, _)) = result_count(status) {
        return format!("{matches} / {total}");
    }
    match status {
        "正在查找…" => crate::i18n::text("find.searching").into(),
        "已找到匹配，正在计数…" => crate::i18n::text("find.counting").into(),
        _ => String::new(),
    }
}

fn replace_button(
    label: &'static str,
    caption: &'static str,
    s: Rc<Shell>,
    id: &'static str,
) -> impl IntoElement {
    let shell = s.clone();
    let disabled = computed(move || shell.find_panel.is_replace_blocked());
    let primary = id == "texzi.find.replaceAll";
    center_action(nsh_base::button())
        .accessibility_label(label)
        .disabled(move || disabled.get())
        .h(px(27.0))
        .px(px(9.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .bg(move || {
            color(if primary && !disabled.get() {
                "iris"
            } else {
                "paper-subtle"
            })
        })
        .border(border_width)
        .border_color(quiet_control_edge)
        .text_color(move || {
            color(if disabled.get() {
                "control-disabled"
            } else if primary {
                "on-primary"
            } else {
                "control-text"
            })
        })
        .hover(move |style| {
            style
                .bg(move || {
                    color(if disabled.get() {
                        "paper-subtle"
                    } else if primary {
                        "iris"
                    } else {
                        "pill-hover"
                    })
                })
                .text_color(move || {
                    color(if disabled.get() {
                        "control-disabled"
                    } else if primary {
                        "on-primary"
                    } else {
                        "accent-foreground"
                    })
                })
        })
        .app_class(
            "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
        )
        .child(text(caption).text_size(px(11.5)))
        .on_press(move |_: &()| s.run(id))
}

fn action(label: &'static str) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .accessibility_label(label)
        .w(px(22.0))
        .h(px(27.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .app_class(CONTROL_STATES)
}

fn toggle(
    s: &Rc<Shell>,
    which: Toggle,
    icon: &'static str,
    name: &'static str,
) -> impl IntoElement {
    let run = s.clone();
    let flag = match which {
        Toggle::Case => s.find_panel.case,
        Toggle::Word => s.find_panel.word,
        Toggle::Regex => s.find_panel.regex,
        Toggle::Selection => s.find_panel.scoped,
    };
    let available = s.find_panel.has_scope;
    action(name)
        .w(px(if which == Toggle::Selection {
            30.0
        } else {
            22.0
        }))
        .h(px(19.0))
        .rounded(px(5.0))
        .border(border_width)
        .border_color(move || {
            if flag.get() && border_width().0 <= 1.0 {
                color("iris-border")
            } else {
                quiet_control_edge()
            }
        })
        .selected(move || flag.get())
        .disabled(move || which == Toggle::Selection && !flag.get() && !available.get())
        .accessibility_hint(if which == Toggle::Selection {
            crate::i18n::text("find.selectTextToLimitTheSearchScope")
        } else {
            name
        })
        .bg(move || {
            if flag.get() {
                color("selected-bg")
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .text_color(move || {
            color(
                if which == Toggle::Selection && !flag.get() && !available.get() {
                    "control-disabled"
                } else if flag.get() {
                    "selected-text"
                } else {
                    "ink-2"
                },
            )
        })
        .child(if which == Toggle::Selection {
            duotone_glyph(icon, 14.0).into_element()
        } else {
            state_glyph(icon, 14.0, move || flag.get()).into_element()
        })
        .on_press(move |_: &()| change(&run, which))
}

fn bindings(s: &Rc<Shell>) {
    let shell = s.clone();
    effect(move || {
        if !is_open(&shell.panel.get()) {
            return;
        }
        for (key, command) in [
            ("escape", "texzi.find.close"),
            ("shift+escape", "texzi.find.close"),
            ("shift+enter", "texzi.find.previous"),
        ]
        .into_iter()
        .map(|(key, id)| (key.to_owned(), id))
        .chain({
            let bindings = shell.settings.app_shortcuts();
            crate::shortcuts::FIND.iter().flat_map(move |&(_, id)| {
                bindings.0[id].clone().into_iter().map(move |key| (key, id))
            })
        }) {
            let s = shell.clone();
            on_key_with(
                &key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    pass_through: command == "texzi.find.close",
                    ..Default::default()
                },
                move |_| {
                    if !is_open(&s.panel.get()) || s.escape_blocked() || s.find_panel.editing() {
                        return;
                    }
                    s.run(command);
                },
            );
        }
    });
}

/// Editor offsets are UTF-16 columns in a logical line. Converting with the
/// measured Rope avoids reading the full line, including very long lines.
fn byte(rope: &Rope, p: EditorPosition) -> usize {
    if p.line as usize >= rope.len_lines() {
        return rope.len_bytes();
    }
    let start = rope.line_to_char(p.line as usize);
    let end = if p.line as usize + 1 < rope.len_lines() {
        rope.line_to_char(p.line as usize + 1)
    } else {
        rope.len_chars()
    };
    let u = (rope.char_to_utf16_cu(start) + p.column as usize).min(rope.char_to_utf16_cu(end));
    rope.char_to_byte(rope.utf16_cu_to_char(u))
}
pub(in crate::app_shell) fn position(rope: &Rope, byte: usize) -> EditorPosition {
    let c = rope.byte_to_char(byte.min(rope.len_bytes()));
    let line = rope.char_to_line(c);
    EditorPosition::new(
        line as u32,
        (rope.char_to_utf16_cu(c) - rope.char_to_utf16_cu(rope.line_to_char(line))) as u32,
    )
}
pub(super) fn visible_band(doc: &Document, snap: &Snapshot) -> Option<Range<usize>> {
    if doc.displayed_rich() {
        let api = doc.rich_reference.api::<RichEditorApi>()?;
        return doc.gate.plain_range(api.visible_document_range()?);
    }
    let range = doc.reference.api::<EditorApi>()?.visible_range();
    Some(byte(snap.body.source(), range.start)..byte(snap.body.source(), range.end))
}
pub(in crate::app_shell) fn source_viewport(s: &Rc<Shell>, doc: &Rc<Document>, range: EditorRange) {
    if !active(s, doc) {
        return;
    }
    if let Ok((snap, _)) = doc.source.search_snapshot() {
        viewport_changed(
            s,
            doc,
            byte(snap.body.source(), range.start)..byte(snap.body.source(), range.end),
        );
    }
}
fn viewport_changed(s: &Rc<Shell>, doc: &Rc<Document>, range: Range<usize>) {
    if *s.find_panel.viewport.borrow() == range {
        return;
    }
    s.find_panel.viewport.replace(range);
    note_present(s, doc);
    request_marks(s, doc, false);
}
pub(super) fn request_marks(s: &Rc<Shell>, doc: &Rc<Document>, immediate: bool) {
    let st = &s.find_panel;
    st.stop_viewport();
    let Some(index) = st.index.borrow().clone() else {
        return;
    };
    let generation = st.generation.get();
    let n = st.viewport_number.get();
    let range = st.viewport.borrow().clone();
    let weak = Rc::downgrade(s);
    let doc = doc.clone();
    let owner = s.owner;
    owner.run(|| {
        set_timeout(
            Duration::from_millis(if immediate { 0 } else { 30 }),
            move || {
                let Some(s) = weak.upgrade() else { return };
                if !valid(&s, &doc, generation) || s.find_panel.viewport_number.get() != n {
                    return;
                }
                let cancel = Arc::new(AtomicBool::new(false));
                s.find_panel.viewport_cancel.replace(Some(cancel.clone()));
                spawn(async move {
                    let result = blocking(move || {
                        index
                            .visible(range, &cancel)
                            .map(|v| to_view(&index, v.iter()))
                    })
                    .await;
                    if valid(&s, &doc, generation)
                        && s.find_panel.viewport_number.get() == n
                        && let Ok(Ok(ranges)) = result
                    {
                        s.find_panel.visible.replace(ranges);
                        s.find_panel.marks_rev.update(|v| *v += 1);
                    }
                });
            },
        )
    });
}
fn highlight_class(current: bool) -> &'static str {
    if current {
        "bg-(--apricot-soft) underline decoration-(--apricot) decoration-2"
    } else {
        "bg-(--apricot-soft) underline decoration-(--apricot) decoration-1"
    }
}
pub(super) fn note_present(s: &Shell, doc: &Rc<Document>) {
    let st = &s.find_panel;
    let Some(start) = st.started.get() else {
        return;
    };
    let request = st.generation.get();
    if st.frame_probe.get() == Some(request) || !active(s, doc) {
        return;
    }
    let view = st.viewport.borrow();
    let intersects = |r: &Range<usize>| r.start <= view.end && r.end >= view.start;
    if !st.visible.borrow().iter().any(intersects)
        && !st.current_mark.borrow().as_ref().is_some_and(intersects)
    {
        return;
    }
    st.frame_probe.set(Some(request));
    st.metric("visible_marks_ready", 1);
    let flag = st.cancel.borrow().clone();
    let field = st.query_input;
    let probe_start = std::time::Instant::now();
    // This mounted input belongs to the same visible AppWindow as the marks.
    // The composite editor may have no native node of its own.
    s.owner.run(|| {
        spawn(async move {
            let presented = wait_for_editor_frame(field).await;
            if presented && flag.is_some_and(|c| !c.load(Ordering::Acquire)) {
                log::info!(
                    "TEXZI_FIND event=first_presentation_upper request={request} elapsed_us={} probe_us={}",
                    start.elapsed().as_micros(), probe_start.elapsed().as_micros()
                );
            }
        })
    });
}
pub(in crate::app_shell) fn source_marks(s: &Shell, doc: &Rc<Document>) -> Vec<EditorDecoration> {
    if !active(s, doc) || doc.displayed_rich() {
        return Vec::new();
    }
    let st = &s.find_panel;
    st.marks_rev.get();
    let Ok((snapshot, _)) = doc.source.search_snapshot() else {
        return Vec::new();
    };
    if st.version.get() != Some((snapshot.revision.0, false)) {
        return Vec::new();
    }
    let rope = snapshot.body.source();
    let current = st.current_mark.borrow();
    let ranges = st.visible.borrow();
    let outline = current_color("apricot");
    let point_outline = outline.opacity(0.72);
    let code = super::super::code_overlays(doc.source_syntax());
    ranges
        .iter()
        .filter(|r| Some(*r) != current.as_ref())
        .chain(current.iter())
        .map(|r| {
            let mut d = EditorDecoration::default();
            let is_current = Some(r) == current.as_ref();
            let from = position(rope, r.start);
            let to = position(rope, r.end);
            d.range = EditorRange::new(from, to);
            if !r.is_empty() {
                d.class = Some(
                    if code {
                        super::super::code_hit_class(is_current)
                    } else {
                        highlight_class(is_current)
                    }
                    .into(),
                );
            }
            if is_current || r.is_empty() {
                d.outline_color = Some(if is_current { outline } else { point_outline });
            }
            d
        })
        .collect()
}

#[test]
fn ui_language_preserves_search_classification_and_worker_details() {
    use crate::i18n::Language;
    let runtime = nsh_core::element::Runtime::default();
    let _guard = runtime.enter();
    let locale = nsh_core::prelude::global::<Language>();
    let invalid = "正则表达式在字节 9 处有误（missing {byte}）";
    let count = "选区 · 2/3 · 已回绕";
    for language in [Language::Chinese, Language::English, Language::Chinese] {
        locale.set(language);
        assert!(invalid_search_pattern(invalid));
        assert!(!invalid_search_pattern(count));
        assert_eq!(match_count(count), "2 / 3");
        let (error, wrapped) = match language {
            Language::English => (
                "Invalid regular expression at byte 9 (missing {byte})",
                "Selection · 2/3 · Wrapped",
            ),
            Language::Chinese => (invalid, count),
        };
        assert_eq!(display_status(invalid.into()), error);
        assert_eq!(display_status(count.into()), wrapped);
        assert_eq!(display_status("文件夹{byte}.md".into()), "文件夹{byte}.md");
    }
}
