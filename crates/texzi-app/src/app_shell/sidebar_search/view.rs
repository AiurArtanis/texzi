use super::*;
use crate::origami_icons::state_glyph;
use find_panel::Toggle;

#[cfg(test)]
mod tests;

const SEARCH_HELP: &str = "查看搜索范围与匹配模式说明";
const PICK_SELECTION: &str = "请先在正文选择文字";
const QUERY_PROMPT: &str = "输入关键词后按 Enter 搜索";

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
    let icon_selected = selected.clone();
    let run = s.clone();
    let explain = s.clone();
    center_action(nsh_base::button())
        .accessibility_label(name)
        .when(which == Toggle::Selection, |button| {
            button.accessibility_hint(move || {
                let (active, available, _) = find_panel::sidebar_scope(&explain);
                let description = if active {
                    crate::i18n::text("search.clearSelectionScope")
                } else if available {
                    crate::i18n::text("search.searchSelectedTextOnly")
                } else {
                    crate::i18n::registry_text("search.selectFirst", PICK_SELECTION)
                };
                Some(SharedString::from(description))
            })
        })
        .app_class(CONTROL_STATES)
        .border(border_width)
        .w(px(if which == Toggle::Selection {
            40.0
        } else {
            28.0
        }))
        .h(px(28.0))
        .px(px(0.0))
        .flex_shrink_0()
        .rounded(px(5.0))
        .selected(selected.clone())
        .border_color(quiet_control_edge)
        .bg(move || {
            color(if tint() {
                "selected-bg"
            } else {
                "control-face"
            })
        })
        .text_color(move || color(if selected() { "selected-text" } else { "ink-2" }))
        .disabled(move || {
            if !folder_scope(&disabled)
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
        .child(if which == Toggle::Selection {
            text(label).text_size(px(10.5)).into_element()
        } else {
            state_glyph(label, 15.0, icon_selected).into_element()
        })
        .on_press(move |_: &()| find_panel::sidebar_toggle(&run, which))
}

pub(super) fn folder_search_button(label: &'static str, primary: bool) -> nsh_base::ButtonElement {
    search_action(primary).child(text(label).text_size(px(font_size("meta"))))
}

pub(super) fn search_action(primary: bool) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(30.0))
        .min_w(px(56.0))
        .flex_shrink_0()
        .px(px(8.0))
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
}

fn search_hint(content: impl IntoElement) -> nsh_base::TooltipElement {
    nsh_base::tooltip()
        .placement(Placement::Bottom)
        .align(Align::End)
        .child(
            view()
                .max_w(px(214.0))
                .p(px(8.0))
                .gap(px(5.0))
                .rounded(px(8.0))
                .border(border_width)
                .border_color(divider)
                .bg(|| color("paper"))
                .text_color(|| color("ink-1"))
                .text_size(px(font_size("meta")))
                .child(content),
        )
}

fn header(s: &Rc<Shell>) -> impl IntoElement {
    let scope = s.clone();
    let folder = computed(move || folder_scope(&scope));
    let flags = s.search_flags;
    let help = s.search_help;
    let close = s.clone();
    let count = s.hits;
    let explain = s.clone();
    let label = crate::i18n::registry_text("search.help", SEARCH_HELP);
    view()
        .flex_shrink_0()
        .gap(px(4.0))
        .child(
            view()
                .h(px(36.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(
                    text(move || {
                        if folder.get() {
                            crate::i18n::text("titlemenu.folderSearch")
                        } else {
                            crate::i18n::text("shell.searchCurrentFile")
                        }
                    })
                    .role(AccessibilityRole::Text)
                    .accessible(true)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD),
                )
                .child(when(
                    move || folder.get(),
                    move || {
                        text(move || {
                            count.with(|rows| {
                                crate::i18n::format("search.count", &[("count", &rows.len())])
                            })
                        })
                        .number_of_lines(1)
                        .text_size(px(10.0))
                        .text_color(secondary_foreground)
                        .max_w(px(50.))
                        .px(px(4.))
                        .rounded(px(5.))
                        .bg(recessed_surface)
                    },
                ))
                .child(
                    icon_button_base(26.0)
                        .accessibility_label(label)
                        .child(search_hint(text(label)))
                        .selected(move || help.get())
                        .on_press(move |_: &()| help.update(|open| *open = !*open))
                        .child(crate::origami_icons::glyph("info-help", 15.0)),
                )
                .child(dynamic(move || {
                    let close = close.clone();
                    let label = if folder.get() {
                        crate::i18n::text("search.closeFolderSearch")
                    } else {
                        crate::i18n::text("search.closeFileSearch")
                    };
                    icon_button_base(26.0)
                        .accessibility_label(label)
                        .child(search_hint(text(label)))
                        .child(crate::origami_icons::glyph("close", 14.0))
                        .on_press(move |_: &()| close.close_panel())
                })),
        )
        .child(when(
            move || help.get(),
            move || {
                let explain = explain.clone();
                scroll().max_h(px(150.0)).child(
                    view()
                        .gap(px(4.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .border(border_width)
                        .border_color(quiet_control_edge)
                        .bg(|| color("paper-subtle"))
                        .text_size(px(font_size("meta")))
                        .text_color(secondary_foreground)
                        .child(text(move || {
                            if let Some(root) = explain.root.get().filter(|_| folder.get()) {
                                let rules = explain.settings.folder_rules(&root);
                                let globs = rules.exclude_globs.join(", ");
                                crate::i18n::format(
                                    "search.rules",
                                    &[("max", &rules.max_scan_files), ("globs", &globs)],
                                )
                            } else {
                                crate::i18n::text("search.searchTheWholeDocumentOrPlainText")
                                    .to_owned()
                            }
                        }))
                        .child(text(move || {
                            crate::i18n::format(
                                "search.flags",
                                &[("flags", &flags.get().description())],
                            )
                        })),
                )
            },
        ))
}

// A current-file preview is independent from the match already selected in
// the editor (for example by F3). Merely counting results never arms Enter.
type LocalPreview = Signal<Option<(PathBuf, Range<usize>)>>;

fn step_preview(s: &Rc<Shell>, backwards: bool, local: LocalPreview) {
    if s.search_composing.get_untracked() {
        return;
    }
    let (rows, selected) = if folder_current(s) {
        (s.hits.get_untracked(), s.sidebar_selected)
    } else if let Some((rows, _)) = find_panel::sidebar_rows(s) {
        (rows, local)
    } else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let current = selected.get_untracked();
    let at = rows.iter().position(|hit| {
        current
            .as_ref()
            .is_some_and(|(path, range)| hit.path == *path && hit.source_match == *range)
    });
    let i = match (at, backwards) {
        (Some(i), true) => i.saturating_sub(1),
        (Some(i), false) => (i + 1).min(rows.len() - 1),
        (None, true) => rows.len() - 1,
        (None, false) => 0,
    };
    selected.set(Some((rows[i].path.clone(), rows[i].source_match.clone())));
}

fn jump_preview(s: &Rc<Shell>, local: LocalPreview) -> bool {
    if s.search_composing.get_untracked() {
        return false;
    }
    if !folder_scope(s) {
        let Some((path, range)) = local.get_untracked() else {
            return false;
        };
        local.set(None);
        if let Some((rows, choose)) = find_panel::sidebar_rows(s)
            && let Some(hit) = rows
                .iter()
                .find(|h| h.path == path && h.source_match == range)
        {
            choose(hit);
        }
        // A stale pending row cannot fall through to a different document.
        return true;
    }
    if !folder_current(s) {
        return false;
    }
    let Some((path, range)) = s.sidebar_selected.get_untracked() else {
        return false;
    };
    let Some(hit) = s.hits.with_untracked(|hits| {
        hits.iter()
            .find(|hit| hit.path == path && hit.source_match == range)
            .cloned()
    }) else {
        return false;
    };
    open_folder_result(s, &hit);
    true
}

fn scope_segments(s: &Rc<Shell>) -> impl IntoElement {
    view()
        .h(px(29.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(recessed_surface)
        .children(
            [
                (
                    SearchScope::CurrentFile,
                    crate::i18n::text("search.currentFile"),
                ),
                (SearchScope::Folder, crate::i18n::text("search.folder")),
            ]
            .into_iter()
            .map(|(choice, label)| {
                let chosen = s.clone();
                let active = move || folder_scope(&chosen) == (choice == SearchScope::Folder);
                let mark = active.clone();
                let tint = active.clone();
                let run = s.clone();
                let root = s.root;
                let composing = s.search_composing;
                center_action(nsh_base::button())
                    .accessibility_label(label)
                    .test_id(if choice == SearchScope::Folder {
                        "search.scope.folder"
                    } else {
                        "search.scope.current"
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(25.0))
                    .rounded(px(5.0))
                    .app_class(CONTROL_STATES)
                    .selected(mark)
                    .bg(move || {
                        if tint() {
                            color("pill-active")
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .text_color(move || color(if active() { "selected-text" } else { "ink-2" }))
                    .disabled(move || {
                        composing.get()
                            || (choice == SearchScope::Folder && root.with(Option::is_none))
                    })
                    .child(text(label).text_size(px(font_size("meta"))))
                    .on_press(move |_: &()| {
                        if !composing.get()
                            && (choice != SearchScope::Folder || root.with(Option::is_some))
                        {
                            run.search_scope.set(choice);
                        }
                    })
            }),
        )
}

fn scope_summary(s: &Rc<Shell>) -> impl IntoElement {
    let scope = s.clone();
    dynamic(move || {
        let (name, full, kind, scoped) =
            if let Some(path) = scope.root.get().filter(|_| folder_scope(&scope)) {
                (
                    root_name(&path),
                    display_path(&path),
                    crate::i18n::text("search.folder"),
                    false,
                )
            } else if let Some(doc) = scope.current() {
                let name = doc.name();
                let full = doc
                    .path
                    .with(|path| path.as_deref().map(display_path))
                    .unwrap_or_else(|| name.clone());
                if doc.editable_body_ready() {
                    (
                        name,
                        full,
                        crate::i18n::text("search.entireDocument"),
                        find_panel::sidebar_scope(&scope).0,
                    )
                } else {
                    (name, full, crate::i18n::text("search.readOnlyPages"), false)
                }
            } else {
                (
                    String::new(),
                    String::new(),
                    crate::i18n::text("search.noActiveFile"),
                    false,
                )
            };
        let scope_label = if scoped {
            find_panel::sidebar_scope_lines(&scope).map_or_else(
                || crate::i18n::text("search.selectionPending").into(),
                |n| crate::i18n::format("search.selectionLines", &[("n", &n)]),
            )
        } else {
            kind.to_owned()
        };
        view()
            .min_h(px(20.0))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .text_color(secondary_foreground)
            .text_size(px(font_size("meta")))
            .child((!name.is_empty()).then(|| {
                text(name)
                    .role(AccessibilityRole::Text)
                    .accessible(true)
                    .label(full)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Middle)
            }))
            .child(
                text(scope_label)
                    .role(AccessibilityRole::Text)
                    .accessible(true)
                    .flex_shrink_0()
                    .number_of_lines(1)
                    .when(scoped, |label| {
                        label
                            .px(px(5.0))
                            .rounded(px(4.0))
                            .bg(|| color("selected-bg"))
                            .text_color(|| color("selected-text"))
                    }),
            )
    })
}

fn query_field(
    s: &Rc<Shell>,
    available: Memo<bool>,
    invalid: Memo<bool>,
    local: LocalPreview,
) -> impl IntoElement {
    let scope_shell = s.clone();
    let folder = computed(move || folder_scope(&scope_shell));
    let query = s.search_query;
    let search_input = s.folder_search_input;
    let query_focused = signal(false);
    let input_shell = s.clone();
    let clear = s.clone();
    let arrows = s.clone();
    let hits = s.hits;
    let composing = s.search_composing;
    view()
        .w_full()
        .h(px(32.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(px(3.0))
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
        .capture_keys(move || {
            if query_focused.get()
                && !composing.get()
                && (if folder.get() {
                    hits.with(|rows| !rows.is_empty())
                } else {
                    available.get() && query.with(|q| !q.is_empty())
                })
            {
                nsh_core::KeyCapture::keys(
                    ["up", "down"]
                        .map(|key| nsh_core::keymap::Keystroke::parse_with(key, false).unwrap()),
                )
            } else {
                nsh_core::KeyCapture::None
            }
        })
        .on_key_down(move |event: &nsh_core::KeyEvent| {
            if event.default_prevented && matches!(event.key.as_ref(), "ArrowUp" | "ArrowDown") {
                step_preview(&arrows, event.key.as_ref() == "ArrowUp", local);
            }
        })
        .style_when(move || query_focused.get(), input_focus)
        .bg(recessed_surface)
        .child(dynamic(move || {
            let edit = input_shell.clone();
            let preedit = input_shell.clone();
            let submit = input_shell.clone();
            let in_folder = folder.get();
            let auto_focus = !input_shell.zen_window.restoring_folder_search();
            input()
                .element_ref(&search_input)
                .pl(px(10.0))
                .h(px(28.0))
                .flex_1()
                .min_w(px(0.0))
                .label(if in_folder {
                    crate::i18n::text("search.folderSearchQuery")
                } else {
                    crate::i18n::text("search.fileSearchQuery")
                })
                .placeholder(if in_folder {
                    crate::i18n::text("search.searchWithinFiles")
                } else {
                    crate::i18n::text("search.searchThisFile")
                })
                .disabled(move || !available.get())
                .readonly(move || !available.get())
                .value(move || query.get())
                .on_focus(move |_: &()| query_focused.set(true))
                .on_blur(move |_: &()| query_focused.set(false))
                .on_change(move |value: &str| {
                    if !query.with(|q| q == value) {
                        query.set(value.into());
                        find_panel::sidebar_query_changed(&edit, value);
                    }
                })
                .on_composition_change(move |event: &Composition| {
                    find_panel::sidebar_composition(&preedit, event.composing)
                })
                .auto_focus(auto_focus)
                .on_submit(move |_: &str| {
                    if available.get() && !composing.get() && !jump_preview(&submit, local) {
                        submit.search_folder();
                    }
                })
        }))
        .child(when(
            move || query.with(|value| !value.is_empty()),
            move || {
                let clear = clear.clone();
                center_action(nsh_base::button())
                    .accessibility_label(crate::i18n::text("search.clearSearch"))
                    .app_class(CONTROL_STATES)
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_shrink_0()
                    .rounded(px(5.0))
                    .disabled(move || composing.get())
                    .child(text("×").text_size(px(14.0)))
                    .on_press(move |_: &()| {
                        if !composing.get() {
                            query.set(String::new());
                            find_panel::sidebar_query_changed(&clear, "");
                            search_input.focus();
                        }
                    })
            },
        ))
}

fn operations(s: &Rc<Shell>, busy: Memo<bool>, available: Memo<bool>) -> impl IntoElement {
    let scope_shell = s.clone();
    let folder = computed(move || folder_scope(&scope_shell));
    let select = s.clone();
    let submit = s.clone();
    let stop = s.clone();
    let query = s.search_query;
    let composing = s.search_composing;
    view()
        .flex_shrink_0()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .gap(px(4.0))
                .child(option(
                    s,
                    Toggle::Case,
                    "match-case",
                    crate::i18n::text("find.matchCase"),
                ))
                .child(option(
                    s,
                    Toggle::Word,
                    "whole-word",
                    crate::i18n::text("search.wholeWord"),
                ))
                .child(option(
                    s,
                    Toggle::Regex,
                    "regex",
                    crate::i18n::text("find.regularExpression"),
                ))
                .child(when(
                    move || !folder.get(),
                    move || {
                        let show = select.clone();
                        view()
                            .flex_shrink_0()
                            .tooltip(
                                search_hint(text(crate::i18n::registry_text(
                                    "search.selectFirst",
                                    PICK_SELECTION,
                                )))
                                .disabled(move || {
                                    let (active, available, _) = find_panel::sidebar_scope(&show);
                                    active || available
                                }),
                            )
                            .child(option(
                                &select,
                                Toggle::Selection,
                                crate::i18n::text("search.selection"),
                                crate::i18n::text("search.findInSelection"),
                            ))
                    },
                )),
        )
        .child(when(
            move || !busy.get(),
            move || {
                let run = submit.clone();
                folder_search_button(crate::i18n::text("search.search"), true)
                    .accessibility_label(crate::i18n::text("search.search"))
                    .disabled(move || {
                        !available.get() || query.with(String::is_empty) || composing.get()
                    })
                    .on_press(move |_: &()| run.search_folder())
            },
        ))
        .child(when(
            move || busy.get(),
            move || {
                let run = stop.clone();
                folder_search_button(crate::i18n::text("common.cancel"), false)
                    .accessibility_label(crate::i18n::text("search.cancelSearch"))
                    .on_press(move |_: &()| {
                        if folder.get() {
                            if let Some(flag) = run.search_cancel.borrow().as_ref() {
                                flag.store(true, Ordering::Release);
                                run.search_notice
                                    .set(crate::i18n::text("search.cancelingFolderSearch").into());
                            }
                        } else {
                            find_panel::sidebar_cancel(&run);
                        }
                    })
            },
        ))
}

pub(in crate::app_shell) fn panel(s: Rc<Shell>) -> impl IntoElement {
    let replace = s.folder_replace.clone();
    let scope_shell = s.clone();
    let folder = computed(move || folder_scope(&scope_shell));
    let query = s.search_query;
    let availability = s.clone();
    let available = computed(move || {
        folder.get()
            || availability
                .current()
                .is_some_and(|doc| doc.editable_body_ready())
    });
    let task = s.clone();
    let busy = computed(move || {
        if folder.get() {
            task.searching.get()
        } else {
            find_panel::sidebar_pending(&task).0
        }
    });
    let details = signal(false);
    let status = s.clone();
    let detail = s.clone();
    let valid_details = computed(move || {
        folder_current(&detail) && detail.search_notice.with(|n| !n.budget.is_empty())
    });
    let notice = s.search_notice;
    let message = computed(move || {
        if !available.get() {
            return find_panel::sidebar_scope(&status).2;
        }
        if query.with(String::is_empty) {
            return crate::i18n::registry_text("search.prompt", QUERY_PROMPT).into();
        }
        if !folder.get() {
            return find_panel::sidebar_pending(&status).1;
        }
        if folder_current(&status) {
            let notice = notice.get();
            if notice.no_matches {
                return crate::i18n::text("folderSearch.zero").into();
            }
            return notice.summary;
        }
        String::new()
    });
    let invalid = computed(move || message.with(|status| invalid_search_pattern(status)));
    let local = signal(None::<(PathBuf, Range<usize>)>);
    let selected = s.sidebar_selected;
    let file_matches = move || !folder.get() && selected.with(Option::is_some);
    let shortcuts = s.settings.clone();
    view()
        .flex_1()
        .min_h(px(0.0))
        .px(px(9.0))
        .pb(px(10.0))
        .gap(px(6.0))
        .child(header(&s))
        .child(scope_segments(&s))
        .child(scope_summary(&s))
        .child(query_field(&s, available, invalid, local))
        .child(operations(&s, busy, available))
        .child(results::actions(s.clone()))
        .child(replace.view(&s))
        .child(
            view()
                .rounded(px(10.))
                .px(px(6.))
                .py(px(3.))
                .app_class(CONTROL_STATES)
                .on_press(move |_: &()| {
                    if valid_details.get() {
                        details.update(|v| *v = !*v)
                    }
                })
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
                .child(
                    text(move || find_panel::display_status(message.get()))
                        .flex_1()
                        .min_w(px(0.0)),
                ),
        )
        .child(when(file_matches, move || {
            let settings = shortcuts.clone();
            dynamic(move || {
                let hint = |id| {
                    settings
                        .shortcut_hint(id)
                        .unwrap_or_else(|| crate::i18n::text("shortcuts.unbound").to_owned())
                };
                let next = hint("texzi.find.next");
                let previous = hint("texzi.find.previous");
                text(format!("{next} / {previous}"))
                    .role(AccessibilityRole::Text)
                    .accessible(true)
                    .label(crate::i18n::format(
                        "search.f3NextShiftF3Previous",
                        &[("next", &next), ("previous", &previous)],
                    ))
                    .text_size(px(font_size("meta")))
                    .text_color(secondary_foreground)
            })
        }))
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(grouped_results(&s, replace, local)),
        )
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
                                .child(scan_detail_button(
                                    crate::i18n::text("search.folderSearchDetails"),
                                    details,
                                ))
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

fn grouped_results(
    s: &Rc<Shell>,
    replace: super::replace::Controller,
    local: LocalPreview,
) -> impl IntoElement {
    let results = s.clone();
    let selected = s.sidebar_selected;
    dynamic(move || {
        let root = results.root.get().filter(|_| folder_scope(&results));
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
                        let target = (hit.path.clone(), hit.source_match.clone());
                        if s.sidebar_selected
                            .with_untracked(|selection| selection.as_ref() == Some(&target))
                        {
                            open_folder_result(s, hit);
                        } else {
                            s.sidebar_selected.set(Some(target));
                            s.folder_search_input.focus();
                        }
                    }
                }),
            )
        } else {
            let (hits, choose) = find_panel::sidebar_rows(&results)?;
            // Reset with the owning index on document, mode, scope or query changes.
            cleanup(move || {
                let _ = local.try_set(None);
            });
            (
                hits,
                Rc::new(move |s, hit| {
                    let target = (hit.path.clone(), hit.source_match.clone());
                    if local.with_untracked(|selected| selected.as_ref() == Some(&target)) {
                        local.set(None);
                        choose(hit);
                    } else if !s.search_composing.get_untracked() {
                        local.set(Some(target));
                        s.folder_search_input.focus();
                    }
                }),
            )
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
        let replace = replace.clone();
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
                    let memory = matches
                        .first()
                        .and_then(|hit| hit.stamp.as_ref())
                        .is_some_and(|stamp| stamp.draft.is_some());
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
                                            text(crate::i18n::format(
                                                "search.count",
                                                &[("count", &count)],
                                            ))
                                            .flex_shrink_0()
                                            .text_color(secondary_foreground)
                                            .text_size(px(font_size("meta")))
                                            .number_of_lines(1),
                                        ),
                                )
                                .child(memory.then(|| {
                                    text(crate::i18n::text("replaceFiles.draft"))
                                        .text_size(px(font_size("meta")))
                                        .text_color(secondary_foreground)
                                }))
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
                            let folder_hit = root.is_some();
                            let is_preview = move || {
                                let chosen = if folder_hit { selected } else { local };
                                chosen.with(|v| {
                                    v.as_ref().is_some_and(|(p, r)| {
                                        *p == picked_path && *r == picked_range
                                    })
                                })
                            };
                            let is_picked = {
                                let is_preview = is_preview.clone();
                                let target = (hit.path.clone(), hit.source_match.clone());
                                move || {
                                    is_preview()
                                        || (!folder_hit
                                            && local.with(Option::is_none)
                                            && selected.with(|v| v.as_ref() == Some(&target)))
                                }
                            };
                            let marker = is_picked.clone();
                            let row_selected = is_picked.clone();
                            let active_hit = is_picked.clone();
                            let preview = is_preview;
                            let jump = open.clone();
                            let target = hit.clone();
                            let destination = shell.clone();
                            view()
                                .w_full()
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .bg(move || {
                                            color(if row_selected() {
                                                "selected-bg"
                                            } else {
                                                "paper"
                                            })
                                        })
                                        .child(
                                            view()
                                                .w(px(2.5))
                                                .h(px(19.0))
                                                .flex_shrink_0()
                                                .rounded(px(1.0))
                                                .bg(move || {
                                                    if marker() {
                                                        color("iris")
                                                    } else {
                                                        AdaptiveColor::TRANSPARENT
                                                    }
                                                }),
                                        )
                                        .child(root.as_ref().map(|_| replace.check(&hit)))
                                        .child(
                                            nsh_base::button()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .min_h(px(27.0))
                                                .selected(is_picked)
                                                .w_full()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .pr(px(6.0))
                                                .py(px(3.0))
                                                .app_class(CONTROL_STATES)
                                                .accessibility_label(crate::i18n::format(
                                                    "folderSearch.hit",
                                                    &[
                                                        ("path", &display_path(relative)),
                                                        ("line", &hit.line),
                                                        ("column", &hit.column),
                                                        ("text", &hit.text),
                                                    ],
                                                ))
                                                .child(
                                                    text(hit.line.to_string())
                                                        .w(px(28.0))
                                                        .flex_shrink_0()
                                                        .number_of_lines(1)
                                                        .text_overflow(EllipsizeMode::Head)
                                                        .tabular_nums()
                                                        .text_size(px(font_size("meta")))
                                                        .text_color(secondary_foreground),
                                                )
                                                .child(
                                                    text("")
                                                        .child(text(
                                                            hit.text[..hit.matched.start]
                                                                .to_owned(),
                                                        ))
                                                        .child(
                                                            text(if !hit.matched.is_empty() {
                                                                hit.text[hit.matched.clone()]
                                                                    .to_owned()
                                                            } else if hit.source_match.is_empty() {
                                                                "│".into()
                                                            } else {
                                                                "↵".into()
                                                            })
                                                            .bg(move || {
                                                                color(if active_hit() {
                                                                    "active-hit-bg"
                                                                } else {
                                                                    "apricot-soft"
                                                                })
                                                            })
                                                            .text_color(|| color("warning-fg"))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .underline(),
                                                        )
                                                        .child(text(
                                                            hit.text[hit.matched.end..].to_owned(),
                                                        ))
                                                        .min_w(px(0.0))
                                                        .flex_1()
                                                        .text_size(px(font_size("meta")))
                                                        .font_family(
                                                            "Cascadia Mono, Consolas, monospace",
                                                        )
                                                        .number_of_lines(2)
                                                        .text_overflow(EllipsizeMode::Tail),
                                                )
                                                .on_press(move |_: &()| open(&shell, &hit)),
                                        ),
                                )
                                .child(when(preview, move || {
                                    let open = jump.clone();
                                    let shell = destination.clone();
                                    let hit = target.clone();
                                    let (before, after) = hit.adjacent.clone().unwrap_or_default();
                                    view()
                                        .test_id("texzi.search.preview")
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .gap(px(3.0))
                                        .bg(|| color("paper-subtle"))
                                        .text_size(px(font_size("meta")))
                                        .child(
                                            text(before)
                                                .number_of_lines(1)
                                                .text_color(secondary_foreground),
                                        )
                                        .child(text(hit.text.clone()).number_of_lines(2))
                                        .child(
                                            text(after)
                                                .number_of_lines(1)
                                                .text_color(secondary_foreground),
                                        )
                                        .child(
                                            folder_search_button(
                                                crate::i18n::text("search.jump"),
                                                false,
                                            )
                                            .on_press(move |_: &()| open(&shell, &hit)),
                                        )
                                }))
                        }))
                })),
        )
    })
}
