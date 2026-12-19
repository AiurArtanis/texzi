use super::*;
use crate::quick_open::FolderRules;

#[derive(Clone)]
struct PendingRules {
    before: FolderRules,
    limit: String,
    patterns: String,
}
type Drafts = Rc<std::cell::RefCell<BTreeMap<PathBuf, PendingRules>>>;

const EXAMPLES: [&str; 4] = [
    "notes/readme.md",
    "data/nested/dump.json",
    "dist/app.bundle.js",
    "docs/v070.md",
];

pub(super) fn panel(
    shell: &Rc<super::super::Shell>,
    state: Rc<SettingsView>,
) -> impl IntoElement + use<> {
    let history = shell.workspace_history;
    let current = shell.root;
    let prefs = shell.settings.clone();
    let selected = signal(None::<PathBuf>);
    let drafts = Drafts::default();
    dynamic(move || {
        let mut folders = history.get();
        if let Some(root) = current.get() {
            folders.retain(|p| !p.as_os_str().eq_ignore_ascii_case(root.as_os_str()));
            folders.insert(0, root);
        }
        let Some(active) = selected
            .get()
            .filter(|path| folders.contains(path))
            .or_else(|| folders.first().cloned())
        else {
            return text(i18n::text("folders.empty"))
                .text_color(secondary_foreground)
                .into_element();
        };
        let buttons = folders.into_iter().map(|path| {
            let name = super::super::display_path(&path);
            let picked = path == active;
            let ready = state.clone();
            nsh_base::button()
                .accessibility_label(name.clone())
                .selected(picked)
                .h(px(30.0))
                .w_full()
                .px(px(8.0))
                .rounded(px(6.0))
                .justify_center()
                .app_class(CONTROL_STATES)
                .bg(move || {
                    color(if picked {
                        "selected-bg"
                    } else {
                        "control-face"
                    })
                })
                .text_color(move || color(if picked { "selected-text" } else { "ink-2" }))
                .child(nsh_base::tooltip().child(text(name.clone()).max_w(px(420.0))))
                .child(
                    text(name)
                        .number_of_lines(1)
                        .text_overflow(nsh_core::EllipsizeMode::Middle),
                )
                .on_press(move |_: &()| {
                    if !ready.composing() && !ready.transfer_pending.get_untracked() {
                        selected.set(Some(path.clone()))
                    }
                })
        });
        view()
            .gap(px(8.0))
            .child(
                scroll()
                    .max_h(px(120.0))
                    .child(view().gap(px(2.0)).children(buttons)),
            )
            .child(editor(prefs.clone(), active, state.clone(), drafts.clone()))
            .into_element()
    })
}

fn editor(
    prefs: Rc<settings::Settings>,
    path: PathBuf,
    state: Rc<SettingsView>,
    drafts: Drafts,
) -> impl IntoElement {
    // Switching roots must not apply, discard or retarget another root's edits.
    let persisted = prefs.folder_rules(&path);
    let initial = drafts
        .borrow()
        .get(&path)
        .cloned()
        .unwrap_or_else(|| PendingRules {
            limit: persisted.max_scan_files.to_string(),
            patterns: persisted.exclude_globs.join("\n"),
            before: persisted,
        });
    let before = initial.before;
    let limit = signal(initial.limit);
    let patterns = signal(initial.patterns);
    let remember = {
        let before = before.clone();
        let drafts = drafts.clone();
        let path = path.clone();
        move || {
            drafts.borrow_mut().insert(
                path.clone(),
                PendingRules {
                    before: before.clone(),
                    limit: limit.get_untracked(),
                    patterns: patterns.get_untracked(),
                },
            );
        }
    };
    let draft = computed(move || FolderRules {
        max_scan_files: limit.with(|s| s.trim().parse().unwrap_or(0)),
        exclude_globs: patterns.with(|s| {
            s.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        }),
    });
    let composing = state.composing_input;
    let disabled = state.transfer_pending;
    let remember_reset = remember.clone();
    let field = move |label: &'static str, value: Signal<String>, multi: bool| {
        let remember = remember.clone();
        input()
            .label(i18n::text(label))
            .test_id(label)
            .multiline(multi)
            .submit_behavior(if multi {
                nsh_core::SubmitBehavior::Newline
            } else {
                nsh_core::SubmitBehavior::Submit
            })
            .h(px(if multi { 82.0 } else { 32.0 }))
            .w_full()
            .px(px(10.0))
            .bg(recessed_surface)
            .border(border_width)
            .border_color(quiet_control_edge)
            .rounded(px(7.0))
            .focus(input_focus)
            .value(move || value.get())
            .readonly(disabled)
            .on_composition_change(move |event: &Composition| {
                update_composition(composing, label, event.composing)
            })
            .on_blur(move |_: &()| update_composition(composing, label, false))
            .on_change(move |v: &str| {
                if !disabled.get_untracked() {
                    value.set(v.into());
                    remember();
                }
            })
    };
    cleanup(move || {
        for key in ["folders.limit", "folders.globs"] {
            update_composition(composing, key, false);
        }
    });
    let save = state.clone();
    view()
        .gap(px(8.0))
        .child(text(super::super::display_path(&path)).font_weight(FontWeight::SEMIBOLD))
        .child(text(i18n::text("folders.limit")))
        .child(field("folders.limit", limit, false))
        .child(text(i18n::text("folders.globs")))
        .child(
            text(i18n::text("folders.hint"))
                .text_size(px(12.0))
                .text_color(secondary_foreground),
        )
        .child(field("folders.globs", patterns, true))
        .child(dynamic(move || {
            let Some(policy) = draft.get().compile() else {
                return text(i18n::text("folders.invalid"))
                    .text_color(|| color("warning-fg"))
                    .into_element();
            };
            view()
                .gap(px(4.0))
                .child(text(i18n::text("folders.preview")))
                .children(EXAMPLES.map(|example| {
                    let label = if policy.pruned(Path::new(example)) {
                        "folders.excluded"
                    } else {
                        "folders.included"
                    };
                    text(format!("{example}  ·  {}", i18n::text(label))).text_size(px(12.0))
                }))
                .into_element()
        }))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .child(explorer_card::action(
                    i18n::text("folders.save"),
                    move || {
                        if !save.composing() && !disabled.get_untracked() {
                            let pending = drafts.borrow_mut().remove(&path);
                            if !prefs.save_folder_rules(&path, &before, &draft.get_untracked())
                                && let Some(pending) = pending
                            {
                                drafts.borrow_mut().insert(path.clone(), pending);
                            }
                        }
                    },
                ))
                .child(explorer_card::action(
                    i18n::text("shortcuts.reset"),
                    move || {
                        if !state.composing() && !disabled.get_untracked() {
                            limit.set(FolderRules::default().max_scan_files.to_string());
                            patterns.set(String::new());
                            remember_reset();
                        }
                    },
                )),
        )
}
