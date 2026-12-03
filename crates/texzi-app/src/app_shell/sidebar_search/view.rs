use super::*;
use find_panel::Toggle;

fn option(
    s: &Rc<Shell>,
    which: Toggle,
    label: &'static str,
    name: &'static str,
) -> nsh_base::ButtonElement {
    let active = s.clone();
    let selected = move || match which {
        Toggle::Case => active.search_flags.get().options.case_sensitive,
        Toggle::Word => active.search_flags.get().options.whole_word,
        Toggle::Regex => active.search_flags.get().regex,
        Toggle::Selection => find_panel::sidebar_scope(&active).0,
    };
    let disabled = s.clone();
    let tint = selected.clone();
    let edge = selected.clone();
    let run = s.clone();
    center_action(nsh_base::button())
        .accessibility_label(name)
        .app_class(CONTROL_STATES)
        .border(border_width)
        .w(px(if which == Toggle::Selection {
            32.0
        } else {
            22.0
        }))
        .h(px(21.0))
        .px(px(0.0))
        .flex_shrink_0()
        .rounded(px(5.0))
        .selected(selected.clone())
        .border_color(move || {
            if edge() && border_width().0 <= 1.0 {
                color("iris-border")
            } else {
                quiet_control_edge()
            }
        })
        .bg(move || {
            color(if tint() {
                "selected-bg"
            } else {
                "control-face"
            })
        })
        .text_color(move || color(if selected() { "selected-text" } else { "ink-2" }))
        .disabled(move || {
            if disabled.root.with(Option::is_none)
                && !disabled
                    .current()
                    .is_some_and(|doc| doc.editable_body_ready())
            {
                return true;
            }
            if which != Toggle::Selection {
                return false;
            }
            let (on, available, _) = find_panel::sidebar_scope(&disabled);
            !on && !available
        })
        .child(text(label).text_size(px(10.5)))
        .on_press(move |_: &()| find_panel::sidebar_toggle(&run, which))
}

fn folder_search_button(label: &'static str, primary: bool) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .border(border_width)
        .border_color(quiet_control_edge)
        .bg(move || {
            if primary {
                color("iris")
            } else {
                recessed_surface()
            }
        })
        .text_color(move || color(if primary { "on-primary" } else { "ink-1" }))
        .when(!primary, |button| {
            button.hover(|style| {
                style
                    .bg(|| color("pill-hover"))
                    .text_color(|| color("accent-foreground"))
            })
        })
        .app_class("disabled:bg-(--control-face) disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring")
        .child(text(label).text_size(px(font_size("meta"))))
}

pub(in crate::app_shell) fn panel(s: Rc<Shell>) -> impl IntoElement {
    let root = s.root;
    let query = s.search_query;
    let search_input = element_ref();
    let query_focused = signal(false);
    let input_shell = s.clone();
    let select = s.clone();
    let range = s.clone();
    let busy_shell = s.clone();
    let busy = move || {
        if root.with(Option::is_some) {
            busy_shell.searching.get()
        } else {
            find_panel::sidebar_pending(&busy_shell).0
        }
    };
    let submit = s.clone();
    let stop = s.clone();
    let details = signal(false);
    let status = s.clone();
    let detail = s.clone();
    let valid_details =
        move || folder_current(&detail) && detail.search_notice.with(|n| !n.budget.is_empty());
    let notice = s.search_notice;
    let message = computed(move || {
        if root.with(Option::is_none) {
            if !status.current().is_some_and(|d| d.editable_body_ready()) {
                return find_panel::sidebar_scope(&status).2;
            }
            return find_panel::sidebar_pending(&status).1;
        }
        if folder_current(&status) {
            notice.get().summary
        } else {
            "输入文字可搜索当前文件夹".into()
        }
    });
    let invalid = computed(move || message.with(|status| invalid_search_pattern(status)));
    view()
        .flex_1()
        .min_h(px(0.0))
        .px(px(9.0))
        .pt(px(2.0))
        .pb(px(10.0))
        .gap(px(6.0))
        .child(dynamic(move || {
            let path = root.get();
            let mode = range.clone();
            if let Some(path) = path {
                view()
                    .gap(px(2.0))
                    .child(
                        text(format!("范围：{}", root_name(&path)))
                            .label(format!("范围：{}", display_path(&path)))
                            .accessible(true)
                            .role(AccessibilityRole::Text)
                            .w_full()
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Middle)
                            .text_size(px(font_size("meta")))
                            .text_color(secondary_foreground),
                    )
                    .child(
                        text(move || mode.search_flags.get().description())
                            .text_size(px(font_size("meta")))
                            .text_color(secondary_foreground),
                    )
            } else {
                view().child(
                    text(move || format!("范围：{}", find_panel::sidebar_scope(&mode).2))
                        .number_of_lines(2)
                        .text_size(px(font_size("meta")))
                        .text_color(secondary_foreground),
                )
            }
        }))
        .child(
            view()
                .min_h(px(metric("field")))
                .flex_row()
                .flex_wrap()
                .items_center()
                .px(px(3.0))
                .gap(px(2.0))
                .rounded(px(8.0))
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
                .style_when(move || query_focused.get(), input_focus)
                .bg(recessed_surface)
                .child(dynamic(move || {
                    let edit = input_shell.clone();
                    let preedit = input_shell.clone();
                    let submit = input_shell.clone();
                    let folder = root.with(Option::is_some);
                    input()
                        .element_ref(&search_input)
                        .h(px(metric("field") - 2.0))
                        .flex_1()
                        .min_w(px(43.0))
                        .label(if folder {
                            "文件夹搜索文字"
                        } else {
                            "当前文件搜索文字"
                        })
                        .placeholder(if folder {
                            "搜索文件中的文字"
                        } else {
                            "搜索当前文件"
                        })
                        .value(move || query.get())
                        .on_focus(move |_: &()| query_focused.set(true))
                        .on_blur(move |_: &()| query_focused.set(false))
                        .on_change(move |v: &str| {
                            if !query.with(|q| q == v) {
                                query.set(v.into());
                                find_panel::sidebar_query_changed(&edit, v);
                            }
                        })
                        .on_composition_change(move |e: &Composition| {
                            find_panel::sidebar_composition(&preedit, e.composing)
                        })
                        .auto_focus(true)
                        .on_submit(move |_: &str| submit.search_folder())
                }))
                .child(option(&s, Toggle::Case, "Aa", "区分大小写"))
                .child(option(&s, Toggle::Word, "ab", "整词"))
                .child(option(&s, Toggle::Regex, ".*", "正则表达式"))
                .child(when(
                    move || root.with(Option::is_none),
                    move || option(&select, Toggle::Selection, "选区", "在选区中查找"),
                )),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(4.0))
                .child(when(
                    {
                        let busy = busy.clone();
                        move || !busy()
                    },
                    move || {
                        let run = submit.clone();
                        let available = submit.clone();
                        folder_search_button("开始搜索", true)
                            .disabled(move || {
                                query.with(String::is_empty)
                                    || (root.with(Option::is_none)
                                        && !available
                                            .current()
                                            .is_some_and(|d| d.editable_body_ready()))
                            })
                            .on_press(move |_: &()| run.search_folder())
                    },
                ))
                .child(when(busy, move || {
                    let run = stop.clone();
                    folder_search_button("取消搜索", false).on_press(move |_: &()| {
                        if root.with(Option::is_some) {
                            if let Some(flag) = run.search_cancel.borrow().as_ref() {
                                flag.store(true, Ordering::Release);
                                run.search_notice.set("正在取消目录搜索…".into());
                            }
                        } else {
                            find_panel::sidebar_cancel(&run);
                        }
                    })
                })),
        )
        .child(
            view()
                .flex_row()
                .gap(px(4.0))
                .text_size(px(font_size("meta")))
                .text_color(move || {
                    color(if invalid.get() {
                        "error-fg"
                    } else {
                        "muted-readable"
                    })
                })
                .child(when(
                    move || invalid.get(),
                    || {
                        text("!")
                            .accessible(false)
                            .font_weight(FontWeight::SEMIBOLD)
                    },
                ))
                .child(text(move || message.get()).flex_1().min_w(px(0.0))),
        )
        .child(scroll().flex_1().min_h(px(0.0)).child(grouped_results(&s)))
        .child(
            scroll()
                .max_h(relative(0.35))
                .child(
                    view()
                        .p(px(6.0))
                        .gap(px(3.0))
                        .child(when(valid_details, move || {
                            view()
                                .gap(px(2.0))
                                .child(
                                    text(move || notice.with(|n| n.counts.clone()))
                                        .text_size(px(font_size("meta"))),
                                )
                                .child(
                                    text(move || notice.with(|n| n.budget.clone()))
                                        .text_size(px(font_size("meta"))),
                                )
                                .child(scan_detail_button("文件夹搜索详情", details))
                                .child(when(details, move || {
                                    text(move || notice.with(|n| n.detail.clone()))
                                        .text_size(px(font_size("meta")))
                                }))
                        })),
                ),
        )
}

fn root_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(path))
}

fn grouped_results(s: &Rc<Shell>) -> impl IntoElement {
    let results = s.clone();
    let selected = s.sidebar_selected;
    dynamic(move || {
        let root = results.root.get();
        let (hits, choose): (Vec<SearchHit>, Rc<dyn Fn(&Rc<Shell>, &SearchHit)>) = if root.is_some()
        {
            if !folder_current(&results) {
                return None;
            }
            let origin = results.search_origin.get()?;
            let generation = results.search_generation.get();
            (
                results.hits.get(),
                Rc::new(move |s, hit| {
                    if generation == s.search_generation.get()
                        && folder_current(s)
                        && s.search_origin.with(|v| v.as_ref() == Some(&origin))
                    {
                        open_folder_result(s, hit);
                    }
                }),
            )
        } else {
            let (hits, choose) = find_panel::sidebar_rows(&results)?;
            (hits, Rc::new(move |_, hit| choose(hit)))
        };
        if hits.is_empty() {
            return None;
        }
        let mut files: Vec<(PathBuf, Vec<SearchHit>)> = Vec::new();
        for hit in hits {
            if let Some((path, matches)) = files.last_mut()
                && *path == hit.path
            {
                matches.push(hit);
            } else {
                files.push((hit.path.clone(), vec![hit]));
            }
        }
        Some(
            view()
                .gap(px(8.0))
                .children(files.into_iter().map(|(path, matches)| {
                    let relative = root
                        .as_ref()
                        .and_then(|r| path.strip_prefix(r).ok())
                        .unwrap_or_else(|| path.file_name().map(Path::new).unwrap_or(&path));
                    let title = relative
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| display_path(relative));
                    let count = matches.len();
                    let parent = relative
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                        .map(display_path)
                        .or_else(|| root.as_deref().map(root_name));
                    view()
                        .rounded(px(8.0))
                        .border(border_width)
                        .border_color(divider)
                        .bg(|| color("paper"))
                        .child(
                            view()
                                .gap(px(2.0))
                                .px(px(6.0))
                                .py(px(4.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(file_kind(relative).map(file_type_chip))
                                        .child(
                                            text(title)
                                                .label(display_path(&path))
                                                .accessible(true)
                                                .role(AccessibilityRole::Text)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .number_of_lines(1)
                                                .text_overflow(EllipsizeMode::Middle)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(font_size("label"))),
                                        )
                                        .child(
                                            text(format!("{count} 处"))
                                                .flex_shrink_0()
                                                .text_color(secondary_foreground)
                                                .text_size(px(font_size("meta")))
                                                .number_of_lines(1),
                                        ),
                                )
                                .child(parent.map(|parent| {
                                    text(parent)
                                        .w_full()
                                        .text_color(secondary_foreground)
                                        .text_size(px(font_size("meta")))
                                        .number_of_lines(1)
                                        .text_overflow(EllipsizeMode::Middle)
                                })),
                        )
                        .children(matches.into_iter().map(|hit| {
                            let shell = results.clone();
                            let open = choose.clone();
                            let picked_path = hit.path.clone();
                            let picked_range = hit.source_match.clone();
                            let is_picked = move || {
                                selected.with(|v| {
                                    v.as_ref().is_some_and(|(p, r)| {
                                        *p == picked_path && *r == picked_range
                                    })
                                })
                            };
                            nsh_base::button()
                                .min_h(px(27.0))
                                .selected(is_picked.clone())
                                .bg(move || {
                                    color(if is_picked() { "selected-bg" } else { "paper" })
                                })
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(6.0))
                                .py(px(3.0))
                                .border_t(border_width)
                                .border_color(divider)
                                .app_class(CONTROL_STATES)
                                .accessibility_label(format!(
                                    "{} 第 {} 行第 {} 列，{}",
                                    display_path(relative),
                                    hit.line,
                                    hit.column,
                                    hit.text
                                ))
                                .child(
                                    text(hit.line.to_string())
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .tabular_nums()
                                        .text_size(px(font_size("meta")))
                                        .text_color(secondary_foreground),
                                )
                                .child(
                                    text("")
                                        .child(text(hit.text[..hit.matched.start].to_owned()))
                                        .child(
                                            text(if !hit.matched.is_empty() {
                                                hit.text[hit.matched.clone()].to_owned()
                                            } else if hit.source_match.is_empty() {
                                                "│".into()
                                            } else {
                                                "↵".into()
                                            })
                                            .bg(|| color("apricot-soft"))
                                            .text_color(|| color("warning-fg"))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .underline(),
                                        )
                                        .child(text(hit.text[hit.matched.end..].to_owned()))
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .text_size(px(font_size("meta")))
                                        .font_family("Cascadia Mono, Consolas, monospace")
                                        .number_of_lines(2)
                                        .text_overflow(EllipsizeMode::Tail),
                                )
                                .on_press(move |_: &()| open(&shell, &hit))
                        }))
                })),
        )
    })
}
