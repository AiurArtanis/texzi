use super::*;
mod branch;

const COMPATIBILITY_COMMANDS: [&str; 2] =
    ["texzi.commandPalette.open", "texzi.navigation.quickOpen"];

const QUICK_ACTIONS: [&str; 4] = [
    "texzi.file.new",
    "texzi.file.open",
    "texzi.folder.open",
    "texzi.settings.open",
];

fn spotlight_commands() -> Vec<crate::native_menu::Command> {
    crate::native_menu::commands()
        .into_iter()
        .filter_map(|mut command| {
            if COMPATIBILITY_COMMANDS.contains(&command.id.as_str())
                || command.id == "texzi.navigation.spotlight"
            {
                return None;
            }
            command
                .keys
                .retain(|key| !key.chars().any(char::is_whitespace));
            Some(command)
        })
        .collect()
}

const RESULT_ROW_HEIGHT: f32 = 38.0;
const SPOTLIGHT_FOOTER_HEIGHT: f32 = 28.0;
const CARD_RADIUS: f32 = 13.0;
pub(super) const SCRIM_ID: &str = "texzi.spotlight.scrim";
pub(super) const CARD_ID: &str = "texzi.spotlight.card";
const SCOPE_HELP: &str = "Tab / Shift+Tab 切换范围";

pub(super) fn frosted_backdrop() -> bool {
    nsh_core::element::tokens().number("workbench-mica") == Some(1.0)
}

fn opaque_card() -> bool {
    nsh_core::element::tokens().number("shell-wash") != Some(1.0)
}

fn card_border() -> Points {
    px(if opaque_card() {
        metric("highContrastBorder")
    } else {
        1.0
    })
}

pub(super) fn card_paper() -> AdaptiveColor {
    let paper = color("paper");
    if opaque_card() {
        paper
    } else {
        AdaptiveColor::new(paper.light.alpha(0.86), paper.dark.alpha(0.88))
    }
}

fn result_path_style() -> nsh_core::element::Style {
    if nsh_core::element::tokens().number("workbench-high-contrast") == Some(1.0) {
        // Inherit WindowText or HighlightText from the projected Option.
        return Default::default();
    }
    let mut ink = color("ink-2");
    if !opaque_card() && !frosted_backdrop() {
        ink.light = ink.light.blend(color("ink-1").light.alpha(0.10));
    }
    nsh_core::element::StyleRefinement::default()
        .text_color(ink)
        .into()
}

fn card_surface() -> View {
    view()
        .test_id(CARD_ID)
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::None)
        .accessible(false)
        .rounded(px(CARD_RADIUS))
        .border(card_border)
        .border_color(|| {
            color(if opaque_card() {
                "ink-2"
            } else {
                "seam-strong"
            })
        })
        .bg(card_paper)
        .style_when(frosted_backdrop, |style| style.backdrop_blur(px(14.0)))
        .style_when(
            || !opaque_card(),
            |style| {
                style.shadow([nsh_core::BoxShadow {
                    offset_y: px(16.0),
                    blur: px(40.0),
                    spread: px(-8.0),
                    color: nsh_core::Color(0x00000040),
                    ..Default::default()
                }])
            },
        )
}

pub(super) fn scrim(shell: Rc<Shell>) -> View {
    view()
        .test_id(SCRIM_ID)
        .absolute()
        .inset(px(0.0))
        .window_drag(false)
        .accessible(false)
        .bg(|| {
            if frosted_backdrop() {
                AdaptiveColor::new(rgba(0xf8f9fd70), rgba(0x0e111a7a))
            } else {
                AdaptiveColor::new(rgba(0x181c2a33), rgba(0x06080e70))
            }
        })
        .style_when(frosted_backdrop, |style| {
            style.backdrop_blur(px(1.2)).backdrop_saturate(1.06)
        })
        .on_press(move || shell.close_panel())
}

fn results_height(height: f32, short: bool) -> f32 {
    let search = if short { 38.0 } else { 44.0 };
    let scopes = 37.0;
    (height - metric("spotTop") - search - scopes - SPOTLIGHT_FOOTER_HEIGHT - 12.0)
        .clamp(0.0, 256.0)
}

fn spotlight_shortcut_cap(label: impl Into<SharedString>, spotlight: bool) -> View {
    shortcut_cap(label).when(spotlight, |cap| {
        cap.border_color(quiet_control_edge).bg(recessed_surface)
    })
}

fn spotlight_scopes(
    active: Signal<QuickScope>,
    composing: Signal<bool>,
    command: nsh_core::element::ComponentRef<nsh_base::Command>,
) -> impl IntoElement {
    view()
        .flex_row()
        .flex_wrap()
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(6.0))
        .gap(px(4.0))
        .children(
            [
                (QuickScope::All, crate::i18n::text("spotlight.all")),
                (QuickScope::Files, crate::i18n::text("spotlight.files")),
                (QuickScope::History, crate::i18n::text("spotlight.history")),
                (
                    QuickScope::Commands,
                    crate::i18n::text("spotlight.commands"),
                ),
            ]
            .into_iter()
            .map(|(scope, label)| {
                center_action(nsh_base::button())
                    .h(px(27.0))
                    .px(px(10.0))
                    .rounded_full()
                    .border(border_width)
                    .border_color(quiet_control_edge)
                    .bg(move || {
                        if active.get() == scope {
                            current_color("pill-active")
                        } else {
                            rgba(0).into()
                        }
                    })
                    .text_color(move || {
                        color(if active.get() == scope {
                            "selected-text"
                        } else {
                            "ink-2"
                        })
                    })
                    .app_class(CONTROL_STATES)
                    .selected(move || active.get() == scope)
                    .accessibility_label(crate::i18n::format(
                        "spotlight.scope",
                        &[("label", &label)],
                    ))
                    .child(text(label).text_size(px(font_size("meta"))))
                    .on_press(move |_: &()| {
                        if composing.get_untracked() {
                            return;
                        }
                        active.set(scope);
                        if let Some(api) = command.api::<nsh_base::CommandApi>() {
                            api.focus();
                        }
                    })
            }),
        )
}

fn spotlight_match(label: &str, query: &str) -> impl IntoElement + use<> {
    let base = text("")
        .number_of_lines(2)
        .text_overflow(EllipsizeMode::Tail);
    let query = query.trim();
    if !query.is_empty() {
        // ASCII folding preserves byte offsets even when the title also contains CJK.
        let offset = if query.is_ascii() {
            label.to_ascii_lowercase().find(&query.to_ascii_lowercase())
        } else {
            label.find(query)
        };
        if let Some(start) = offset {
            let end = start + query.len();
            return base
                .child(text(label[..start].to_owned()))
                .child(
                    text(label[start..end].to_owned())
                        .text_color(|| color("warning-fg"))
                        .bg(|| color("apricot-soft"))
                        .underline()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(text(label[end..].to_owned()));
        }
    }
    base.child(text(label.to_owned()))
}

pub(super) fn quick_panel(s: Rc<Shell>, mode: &str, compact: bool) -> impl IntoElement + use<> {
    let query = s.palette_query;
    let scope = s.quick_scope;
    let all_miss = s.quick_all_miss;
    let panel = s.panel;
    let command = s.quick_command;
    let composing = s.quick_composing;
    let row_root = s.root;
    let files = quick_lists_files(mode);
    let spotlight = mode == "spotlight";
    let registry = if spotlight {
        spotlight_commands()
    } else if !files {
        crate::native_menu::commands()
    } else {
        Vec::new()
    };
    let candidates = s.clone();
    // Background scans may add or reorder rows while the same input is
    // focused. Give a path the same ID for this popup's lifetime.
    let candidate_ids = stored(std::collections::HashMap::<PathBuf, usize>::new());
    let file_candidates = computed(move || {
        let mut paths = std::collections::HashMap::<SharedString, PathBuf>::new();
        if !files {
            return (Vec::new(), Vec::new(), paths);
        }
        let active = scope.get();
        let docs = candidates.docs.get();
        let mut known = docs.iter().filter_map(|d| d.path.get()).collect::<Vec<_>>();
        let mut entries = docs
            .iter()
            .map(|d| {
                let id: SharedString = format!("file:{}", d.id).into();
                let display_path = d.path.get();
                let keywords = display_path
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                paths.extend(display_path.map(|path| (id.clone(), path)));
                // Keep the result name searchable and spoken with its extension.
                // The compact switcher has its own visual title below.
                nsh_base::CommandItem::new(id, tab_actions::file_list_title(&candidates, d))
                    .keywords(keywords)
                    .group(if !spotlight {
                        crate::i18n::text("spotlight.open")
                    } else if active == QuickScope::Files {
                        crate::i18n::text("spotlight.openFiles")
                    } else {
                        crate::i18n::text("spotlight.files")
                    })
            })
            .collect::<Vec<_>>();
        let root = candidates.root.get();
        let folder = candidates
            .current()
            .and_then(|doc| doc.path.get())
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .filter(|path| root.as_ref().is_some_and(|root| path.starts_with(root)))
            .or_else(|| root.clone());
        let mut history = Vec::new();
        let mut add = |path: PathBuf,
                       relative_label: Option<String>,
                       group: &'static str,
                       historical: bool| {
            if !historical {
                if known
                    .iter()
                    .any(|old| old.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
                {
                    return;
                }
                known.push(path.clone());
            }
            let index = candidate_ids.with(|ids| {
                let next = ids.len();
                *ids.entry(path.clone()).or_insert(next)
            });
            let prefix = if historical { "history" } else { "quick" };
            let id: SharedString = format!("{prefix}:{index}").into();
            let keyword = path.to_string_lossy().into_owned();
            let filename = path.file_name().map_or_else(
                || keyword.clone(),
                |name| name.to_string_lossy().into_owned(),
            );
            // Command exposes this label on the keyboard/pointer Option itself.
            // A workspace candidate carries its unique, root-relative label;
            // render_item can still show its basename and directory separately.
            let title = relative_label
                .unwrap_or_else(|| if spotlight { filename } else { keyword.clone() });
            paths.insert(id.clone(), path);
            let item = nsh_base::CommandItem::new(id, title)
                .keywords([keyword])
                .group(group);
            if historical {
                history.push(item)
            } else {
                entries.push(item)
            }
        };
        for path in candidates.recent.get() {
            add(
                path,
                None,
                if spotlight {
                    crate::i18n::text("spotlight.history")
                } else {
                    crate::i18n::text("spotlight.recentlyOpened")
                },
                spotlight,
            );
        }
        if candidates.quick_origin.get() == root {
            let indexed = candidates.quick_files.get();
            let in_folder =
                |file: &crate::quick_open::Candidate| file.path.parent() == folder.as_deref();
            if spotlight && active == QuickScope::Files {
                for file in indexed.iter().filter(|file| in_folder(file)) {
                    add(
                        file.path.clone(),
                        Some(file.display.clone()),
                        crate::i18n::text("spotlight.filesInFolder"),
                        false,
                    );
                }
                for file in indexed.iter().filter(|file| !in_folder(file)) {
                    add(
                        file.path.clone(),
                        Some(file.display.clone()),
                        crate::i18n::text("spotlight.workspaceFiles"),
                        false,
                    );
                }
            } else {
                for file in indexed {
                    add(
                        file.path,
                        Some(file.display),
                        if spotlight {
                            crate::i18n::text("spotlight.files")
                        } else {
                            crate::i18n::text("settings.source.folder")
                        },
                        false,
                    );
                }
            }
        }
        (entries, history, paths)
    });
    let settings = if spotlight {
        settings_view::spotlight_entries().collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let command_shell = s.clone();
    let icon_shell = s.clone();
    let run = s.clone();
    let cancel = s.clone();
    let search = s.clone();
    let notice = s.quick_notice;
    let scanning = s.quick_scanning;
    let scan_details = signal(false);
    let result_count = signal(None);
    let selection = selection_motion::Carried::new();
    // A new query or scope makes a new list: the bar is simply there.
    let listed = stored(None::<(String, QuickScope)>);
    let list = computed(move || (query.get(), scope.get()));
    effect(move || {
        let list = list.get();
        // A trip still being measured belongs to the rows of the last list.
        selection.relist();
        nsh_core::element::after_render(move || {
            listed.try_with(|listed| *listed = Some(list));
        });
    });
    let query_focused = signal(false);
    let window_shell = s.clone();
    let height = computed(move || window_shell.content_height());
    let short = computed(move || spotlight && height.get() < 330.0);
    let list_limit = move || {
        if spotlight {
            results_height(height.get(), short.get())
        } else {
            256.0
        }
    };
    let stop = s.clone();
    let glass_description = local_glass_description("muted-readable");
    let description = move || {
        if spotlight {
            color("muted-readable")
        } else {
            glass_description()
        }
    };
    let radius = px(if spotlight { CARD_RADIUS } else { 15.0 });
    let nested = branch::State::new();
    let expand = s.clone();
    let navigate = s.clone();
    let content = view()
        .rounded(radius)
        .overflow_hidden()
        .p(move || if spotlight { card_border() } else { border_width() })
        .child(
            nsh_base::command()
                .component_ref(&command)
                .horizontal(move || spotlight && nested.row.with(|row| row.as_ref().is_some_and(|id| {
                    branch::control(id).is_some()
                        || file_candidates.with(|(_, _, paths)| paths.contains_key(id))
                })))
                .child_active(move||nested.active())
                .on_navigate(move |id:&SharedString| if spotlight { nested.row.set(Some(id.clone())) })
                .on_highlight_change(move|id:&Option<SharedString>| {
                    if nested.row.get_untracked().is_some(){nested.row.set(id.clone())}
                    if spotlight {
                        let known = listed.with(|listed| list.with_untracked(|list| listed.as_ref() == Some(list)));
                        let (at, size) = selection_motion::inset(0.0, RESULT_ROW_HEIGHT, 6.0);
                        selection.select(id.clone(), !known, selection_motion::Target {
                            range: (f32::NEG_INFINITY, f32::INFINITY),
                            ..selection_motion::Target::new(at, size, RESULT_ROW_HEIGHT)
                        });
                    }
                })
                .on_expand(move |id:&SharedString|{
                    if !spotlight||composing.get_untracked()||nested.row.get_untracked().as_ref()!=Some(id){return;}
                    let page=if let Some(control) = branch::control(id) {
                        let Some(page) = control.expand(&expand) else { return; };
                        page
                    }
                    else if let Some(path)=file_candidates.with_untracked(|(_,_,paths)|paths.get(id).cloned()){
                        branch::Page::file(&expand,id,path)
                    }else{return};
                    nested.index.set(page.current.unwrap_or(0));
                    nested.page.set(Some(page));
                })
                .on_child_key(move|key:&SharedString|nested.key(&navigate,key))
                .clear_query_on_escape(!spotlight)
                .scope_page(move || spotlight.then(|| scope.get() as u32))
                .prefer_full_result_rows(move || short.get())
                .on_scope_page(move |backward: &bool| {
                    if panel.get_untracked() == "spotlight" {
                        nested.row.set(None);scope.set(scope.get_untracked().page(*backward));
                    }
                })
                .on_result_count_change(move |count: &u32| {
                    // Command reports the filtered count on every query and scope change.
                    // Check the merged rows (including any existing index) before asking for
                    // disk discovery. Consecutive misses share a single scan, even on error.
                    let miss = *count == 0 && scope.get_untracked() == QuickScope::All
                        && query.with_untracked(|text| {
                            let text = text.trim();
                            !text.is_empty() && !text.starts_with('>')
                        });
                    if all_miss.get_untracked() != miss {
                        all_miss.set(miss);
                    }
                    if result_count.get_untracked() != Some(*count) {
                        result_count.set(Some(*count));
                    }
                })
                .items(move || {
                    let mut registry=registry.clone();
                    command_shell.settings.app_shortcuts().apply(&mut registry);
                    if !files {
                        let folded = query.with(|query| query.trim().to_lowercase());
                        let mut items=palette_commands(&command_shell, &registry, &folded, false);
                        items.extend(templates::items(&command_shell));
                        items.extend(query.with(|q|bookmarks::items(&command_shell,q)));
                        return items;
                    }
                    let active = scope.get();
                    if !spotlight || active == QuickScope::Files {
                        return file_candidates.with(|(files, _, _)| files.clone());
                    }
                    if active == QuickScope::History {
                        return file_candidates.with(|(_, history, _)| history.clone());
                    }
                    let folded = query.with(|query| query.trim().to_lowercase());
                    let commands = palette_commands(&command_shell, &registry, &folded, true);
                    let mut items = Vec::new();
                    if active == QuickScope::All {
                        for id in QUICK_ACTIONS {
                            if let Some(item) = commands.iter().find(|item| item.id.as_ref() == id) {
                                let mut item = item.clone().group(crate::i18n::text("spotlight.quickActions"));
                                item.id = format!("action:{}", item.id).into();
                                items.push(item);
                            }
                        }
                        file_candidates.with(|(files, history, _)| {
                            items.extend(files.iter().cloned());
                            items.extend(history.iter().cloned());
                        });
                    }
                    items.extend(commands.into_iter()
                        .filter(|item| active != QuickScope::All || !QUICK_ACTIONS.contains(&item.id.as_ref()))
                        .map(|item| item.group(crate::i18n::text("spotlight.commands"))));
                    items.extend(templates::items(&command_shell));
                    items.extend(query.with(|q|bookmarks::items(&command_shell,q)));
                    items.extend(settings.iter().cloned().map(|item| item.group(crate::i18n::text("spotlight.commands"))));
                    items
                })
                .accessibility_label(match mode {
                    "spotlight" => crate::i18n::text("spotlight.filesCommandsOrSettings"),
                    "files" => crate::i18n::text("spotlight.fileResults"),
                    _ => crate::i18n::text("spotlight.commandResults"),
                })
                .query(move || Some(query.get().into()))
                .placeholder(match mode {
                    "spotlight" => crate::i18n::text("spotlight.searchFilesCommandsOrSettings"),
                    "files" => crate::i18n::text("spotlight.searchFilesForCommands"),
                    _ => crate::i18n::text("spotlight.searchCommandsByNameOrId"),
                })
                .auto_focus(true)
                .loading(move || {
                    files && scanning.get()
                        && (!spotlight || matches!(scope.get(), QuickScope::All | QuickScope::Files))
                })
                .search_class("h-8 flex-1 min-w-0")
                .search_style(move |style| style.placeholder_color(description))
                .search_bar_class(if spotlight { "" } else { INPUT_FOCUS_WITHIN })
                .search_bar_style(move |s| {
                    let s = s.h(px(if short.get() { 38.0 } else { 44.0 }))
                        .flex_row()
                        .items_center()
                        .px(px(if compact { 2.0 } else { 12.0 }))
                        .gap(px(8.0))
                        .rounded(px(12.0));
                    if spotlight {
                        // Reserve equal space at both edges so focus never
                        // moves the query or changes the list viewport.
                        s.border_t(px(2.0)).pb(px(2.0)).border_t_color(move || {
                            if query_focused.get() {
                                color("ring")
                            } else {
                                AdaptiveColor::TRANSPARENT
                            }
                        })
                    } else {
                        s.border_b(border_width).border_color(divider)
                    }
                })
                .when(spotlight || !compact, |command| {
                    let icon = if spotlight { COMMAND_ICON } else { SEARCH_ICON };
                    command.search_prefix(
                        view()
                            .when(spotlight, |slot| slot.test_id("texzi.spotlight.header-icon"))
                            .text_color(|| color("iris"))
                            .child(shell_glyph(icon, 16.0)),
                    )
                })
                .when(!compact, |command| command.search_suffix(spotlight_shortcut_cap("Esc", spotlight)))
                .search_accessibility_label(match mode {
                    "spotlight" => crate::i18n::registry_text("spotlight.title",SPOTLIGHT_LABEL),
                    "files" => crate::i18n::text("spotlight.searchFiles"),
                    _ => crate::i18n::text("spotlight.searchCommands"),
                })
                .list_style(move |style| style.max_h(px(list_limit())).min_h(px(0.0)))
                .item_class("focus:bg-sidebar-accent focus:text-sidebar-accent-foreground disabled:text-(--control-disabled)")
                .item_style(move |s| {
                    let row = s.mx(px(6.0)).px(px(8.0)).rounded(px(8.0));
                    if spotlight { row.h(px(RESULT_ROW_HEIGHT)) } else { row.py(px(6.0)) }
                })
                .group_style(|s| s.px(px(12.0)).py(px(4.0)).text_size(px(font_size("meta")))
                    .font_weight(FontWeight::SEMIBOLD).text_color(description))
                .render_item(move |entry: &nsh_base::CommandEntry| {
                    let row_id=entry.id.clone();
                    let cue = if spotlight && !entry.disabled {
                        let owner = icon_shell.clone();
                        let current = branch::control(&entry.id);
                        match current {
                            Some(control @ (branch::Control::Typewriter | branch::Control::Toggle(_))) => Some(
                                view().rounded_full().bg(|| color("iris-soft")).px(px(7.))
                                    .child(text(move || control.caption(&owner)))
                            ),
                            _ if current.is_some() || file_candidates.with_untracked(|(_, _, paths)| paths.contains_key(&entry.id)) => Some(
                                view().flex_row().gap(px(4.)).items_center()
                                    .child(current.map(|control| text(move || control.caption(&owner))
                                        .text_size(px(font_size("meta"))).number_of_lines(1)
                                        .max_w(px(if compact { 74. } else { 150. }))
                                        .text_overflow(EllipsizeMode::Tail)))
                                    .child(shell_glyph("chevron-right",14.))
                            ),
                            _ => None,
                        }
                    } else { None };
                    let is_setting = entry.id.starts_with("setting:");
                    let is_history = entry.id.starts_with("history:");
                    let is_file = entry.id.starts_with("file:") || entry.id.starts_with("quick:");
                    let command = entry.id.strip_prefix("action:").unwrap_or(entry.id.as_ref());
                    let glyph = if is_history {
                        "history"
                    } else if is_setting {
                        SETTINGS_ICON
                    } else if is_file {
                        FILES_ICON
                    } else {
                        crate::origami_icons::command_icon(command).unwrap_or("command")
                    };
                    let icon = if let Some(level) = crate::rich_commands::heading_level(command) {
                        crate::origami_icons::heading_glyph(level, 16.0)
                    } else if command == "texzi.sidebar.toggle" {
                        let shell = icon_shell.clone();
                        crate::origami_icons::state_glyph(glyph, 16.0, move || !shell.sidebar_actually_visible())
                    } else if let Some(mode) = writing_modes::Mode::ALL
                        .into_iter()
                        .find(|mode| mode.command() == command)
                    {
                        let shell = icon_shell.clone();
                        crate::origami_icons::state_glyph(mode.icon(), 16.0, move || {
                            shell.writing_mode_active(mode)
                        })
                    } else {
                        shell_glyph(glyph, if is_history || is_setting || is_file { 15.0 } else { 16.0 })
                    };
                    let caps = entry.shortcut.as_ref().map(|keys| {
                        keys.split(" / ").take(if compact { 1 } else { 3 })
                            .map(|key| spotlight_shortcut_cap(key.to_owned(), spotlight))
                            .collect::<Vec<_>>()
                    }).unwrap_or_default();
                    let target_path = file_candidates.with_untracked(|(_, _, paths)| paths.get(&entry.id).cloned());
                    let compact_title = if entry.id.starts_with("file:") {
                        let id = entry.id.strip_prefix("file:").and_then(|id| id.parse::<u64>().ok());
                        icon_shell.docs.with_untracked(|docs| docs.iter()
                            .find(|doc| Some(doc.id) == id)
                            .map(|doc| SharedString::from(tab_actions::short_title(&icon_shell, doc).0)))
                    } else { None };
                    let result_path = spotlight.then_some(target_path).flatten();
                    let label = result_path.as_deref().filter(|_| !entry.id.starts_with("file:"))
                        .and_then(Path::file_name)
                        .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
                        .or(compact_title)
                        .unwrap_or_else(|| entry.label.clone());
                    let path = result_path
                        .map(|path| {
                            let absolute = display_path(&path);
                            let parent = path.parent();
                            let visible = if is_history {
                                parent.map(display_path).unwrap_or_else(|| absolute.clone())
                            } else {
                                row_root.with_untracked(|root| {
                                    parent.and_then(|parent| root.as_deref().and_then(|root| parent.strip_prefix(root).ok()))
                                        .map(|relative| if relative.as_os_str().is_empty() { ".".into() } else { display_path(relative) })
                                        .or_else(|| parent.map(display_path))
                                        .unwrap_or_else(|| absolute.clone())
                                })
                            };
                            (visible, absolute)
                        });
                    let content = view();
                    let content = if spotlight {
                        selection.row(entry.id.clone(), content, || {
                            // Out to the edge of the list's row, past its
                            // padding and this border.
                            selection_motion::edge_bar()
                                .test_id("texzi.spotlight.selection")
                                .left(px(-9.0))
                        })
                    } else {
                        content
                    };
                    content
                        .flex_row()
                        .items_center()
                        .when(spotlight,|v|v.border(px(1.)).rounded(px(7.)).border_color(move||if nested.row.get().as_ref()==Some(&row_id){color("iris-border")}else{AdaptiveColor::TRANSPARENT}))
                        .min_h(px(if entry.disabled { 22.0 } else { 30.0 }))
                        .when(spotlight, |content| content.h(px(RESULT_ROW_HEIGHT)))
                        .gap(px(8.0))
                        .child(view().w(px(26.0)).h(px(if entry.disabled { 20.0 } else { 26.0 })).flex_shrink_0()
                            .items_center().justify_center().rounded(px(6.0))
                            .bg(|| color("iris-soft")).text_color(|| color("selected-text"))
                            .child(icon))
                        .child(view().min_w(px(0.0)).flex_1().child(dynamic(move || {
                            query.with(|query| spotlight_match(&label, query))
                        })))
                        .child(path.map(|(visible, absolute)| {
                            text(visible).label(absolute).accessible(true)
                                .max_w(px(if compact { 105.0 } else { 230.0 })).min_w(px(34.0))
                                .number_of_lines(1).text_overflow(EllipsizeMode::Head)
                                .text_size(px(font_size("meta"))).state_inline_style(result_path_style)
                        }))
                        .child(cue)
                        .child((!caps.is_empty()).then(|| {
                            view().flex_row().gap(px(3.0)).flex_shrink_0().children(caps)
                        }))
                })
                .empty(text(crate::i18n::text("spotlight.noMatches")).px(px(12.0)).py(px(3.0)).text_color(description))
                .on_query_focus(move |focused: &bool| {
                    query_focused.set(*focused);
                    if !focused {
                        composing.set(false);
                    }
                })
                .on_query_composition(move |active: &bool| {
                    composing.set(*active);
                })
                .on_query_change(move |q: &SharedString| {
                    nested.row.set(None);nested.page.set(None);
                    if let Some(command) = (files && !composing.get_untracked()).then(|| q.strip_prefix('>')).flatten() {
                        query.set(command.trim_start().to_owned());
                        if spotlight {
                            scope.set(QuickScope::Commands);
                        } else {
                            search.panel.set("commands".into());
                        }
                    } else {
                        query.set(q.to_string());
                    }
                })
                .on_select(move |id: &SharedString| {
                    if composing.get() || nested.active() {
                        return;
                    }
                    if let Some(action)=id.strip_prefix("template:"){
                        return templates::run(&run,action);
                    }
                    if let Some(action)=id.strip_prefix("reading:"){
                        return bookmarks::run(&run,action);
                    }
                    let command = id.strip_prefix("action:").unwrap_or(id);
                    if spotlight && matches!(command, "texzi.edit.selectAll" | "texzi.selection.line")
                        && (run.quick_focus_origin.borrow().as_ref().is_some_and(|origin| origin.rich)
                            || run.current().is_some_and(|doc| doc.displayed_rich()))
                    {
                        return run.run_spotlight_origin_command(command, crate::i18n::text("spotlight.selectionTargetChanged"));
                    }
                    if spotlight && command == crate::rich_links::OPEN_COMMAND {
                        return run.run_spotlight_origin_command(command, crate::i18n::text("spotlight.theEditorForThisLinkChanged"));
                    }
                    if spotlight
                        && crate::rich_commands::list_indent_direction(command).is_some()
                        && (run.quick_focus_origin.borrow().as_ref().is_some_and(|origin| origin.rich)
                            || run.current().is_some_and(|doc| doc.displayed_rich()))
                    {
                        return run.run_spotlight_origin_command(command, crate::i18n::text("spotlight.theEditorForThisListChanged"));
                    }
                    if spotlight && command=="texzi.find.openResultsAsDocument" {
                        run.hide_quick();
                        return results::open_remembered(&run);
                    }
                    let selected_path = file_candidates.with_untracked(|(_, _, paths)| paths.get(id).cloned());
                    run.hide_quick();
                    if let Some(id) = id.strip_prefix("file:").and_then(|s| s.parse::<u64>().ok()) {
                        if !run.focus_open_document(id) {
                            run.restore_editor_focus();
                        }
                    } else if let Some(path) = selected_path {
                        run.open(&path);
                        run.restore_editor_focus();
                    } else if let Some(setting) = id.strip_prefix("setting:") {
                        if let Some(setting) = settings::ENABLED.iter().copied().find(|item| *item == setting) {
                            run.run_checked("texzi.navigation.quickOpen", |shell| {
                                shell.settings_view.locate(setting);
                                shell.open_settings(true);
                            });
                        }
                    } else {
                        run.run(command);
                        if run.panel.get().is_empty()
                            && !run.modal.get()
                            && !run.current().is_some_and(|d| d.controls.open())
                        {
                            run.restore_editor_focus();
                        }
                    }
                })
                .on_cancel(move |_: &()| if nested.active(){nested.back(&cancel)}else{cancel.close_panel()}),
        )
        .child(spotlight.then(|| spotlight_scopes(scope, composing, command)))
        .child(spotlight.then(|| {
            view().flex_row().items_center().justify_between().gap(px(4.0))
                .h(px(SPOTLIGHT_FOOTER_HEIGHT)).px(px(12.0))
                .child(text(move || crate::i18n::format("spotlight.results",&[("count",&result_count.get().unwrap_or_default())]))
                    .text_color(description).text_size(px(font_size("meta"))).tabular_nums())
                .child(text(move || {
                    if matches!(scope.get(), QuickScope::All | QuickScope::Files)
                        && notice.with(|status| status.limited)
                    {
                        crate::i18n::text("spotlight.someResultsWereOmitted")
                    } else {
                        crate::i18n::registry_text("spotlight.scopeHelp",SCOPE_HELP)
                    }
                }).text_color(description).text_size(px(font_size("meta"))))
        }))
        .child((!spotlight).then(|| {
            view()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(6.0))
                .border_t(border_width)
                .border_color(|| color("chrome-edge"))
                .child(view().flex_row().flex_wrap().items_center().justify_between().gap(px(4.0))
                    .child(text(crate::i18n::text("spotlight.selectEnterOpenOrRunEsc"))
                        .text_color(description).text_size(px(font_size("meta"))))
                    .child(when(move || files && scanning.get(), move || {
                        let stop = stop.clone();
                        center_action(nsh_base::button()).flex_shrink_0()
                            .child(text(crate::i18n::text("spotlight.cancelFolderScan")).text_size(px(font_size("meta"))))
                            .on_press(move |_: &()| stop.cancel_quick(true))
                    })))
                .child(when(move || files && notice.with(|status| !status.summary.is_empty()), move || {
                    view().flex_row().items_center().gap(px(6.0))
                        .child(text(move || notice.with(|status| {
                            if status.counts.is_empty() {
                                status.summary.clone()
                            } else {
                                format!("{} · {}", status.summary, status.counts)
                            }
                        }))
                        .flex_1().min_w(px(0.0)).text_color(description).text_size(px(font_size("meta")))
                            .number_of_lines(1).text_overflow(EllipsizeMode::Tail))
                        .child(when(move || !short.get() && notice.with(|status| !status.detail.is_empty()),
                            move || scan_detail_button(crate::i18n::text("spotlight.folderScanDetails"), scan_details)))
                }))
                .child(when(
                    move || files && !short.get() && scan_details.get() && notice.with(|status| !status.detail.is_empty()),
                    move || scroll().max_h(px(90.0)).min_h(px(0.0)).child(
                        view().gap(px(3.0)).text_color(description).text_size(px(font_size("meta")))
                            .child(text(move || notice.with(|status| status.budget.clone())))
                            .child(text(move || notice.with(|status| status.detail.clone())))
                    ),
                ))
        }));
    // Clip the controls after the glass has sampled the surrounding workbench.
    view()
        .relative()
        .child(if spotlight {
            card_surface()
        } else {
            local_glass_surface(radius)
        })
        .child(
            content
                .accessibility_elements_hidden(move || nested.active())
                .style_when(
                    move || nested.active(),
                    |style| {
                        style
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .opacity(0.)
                            .pointer_events(PointerEvents::None)
                    },
                ),
        )
        .child(nested.view(s, height))
}
