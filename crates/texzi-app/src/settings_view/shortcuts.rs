use super::*;
use crate::shortcuts::{self, GROUPS, Shortcuts, defaults};

#[derive(Clone, PartialEq)]
pub(super) enum Recorder {
    Idle,
    Listening(&'static str, bool),
    Conflict(&'static str, Shortcuts, Shortcuts, String),
}

#[derive(Clone, PartialEq)]
pub(super) struct Row {
    id: &'static str,
    name: String,
    category: String,
    keys: String,
}

pub(super) fn matching(settings: &settings::Settings, term: &str) -> Vec<Row> {
    let map = settings.app_shortcuts();
    let commands = native_menu::commands();
    let mut rows = vec![];
    for &id in defaults().keys() {
        let (name, category) = if let Some(index) = GROUPS.iter().position(|&key| key == id) {
            (
                crate::i18n::format("shortcuts.focusGroup", &[("index", &(index + 1))]),
                crate::i18n::text("shortcuts.group").to_owned(),
            )
        } else if let Some(command) = commands.iter().find(|command| command.id == id) {
            let scope = if shortcuts::RICH.iter().any(|&(_, command)| command == id) {
                crate::i18n::text("shortcuts.rich")
            } else if let Some(tool) = shortcuts::body_tool(id) {
                use crate::toolbox_catalog::View;
                crate::i18n::text(match tool.view {
                    View::Plain => "shortcuts.plain",
                    View::Rich => "shortcuts.rich",
                    _ => "shortcuts.body",
                })
            } else if id == shortcuts::MODE {
                crate::i18n::text("shortcuts.markdown")
            } else if shortcuts::FIND.iter().any(|&(_, command)| command == id) {
                crate::i18n::text("shortcuts.find")
            } else {
                crate::i18n::text("shortcuts.window")
            };
            (command.name.clone(), format!("{} · {scope}", command.group))
        } else {
            (
                match id {
                    "texzi.find.replaceOne" => crate::i18n::text("shortcuts.replaceOne"),
                    "texzi.find.replaceAll" => crate::i18n::text("shortcuts.replaceAll"),
                    _ => id,
                }
                .to_owned(),
                crate::i18n::text("shortcuts.findReplace").into(),
            )
        };
        let mut keys = map.labels(id).join(" / ");
        if keys.is_empty() {
            keys = crate::i18n::text("shortcuts.unbound").into();
        }
        if [id, &name, &category, &keys]
            .iter()
            .any(|part| part.to_lowercase().contains(term))
        {
            rows.push(Row {
                id,
                name,
                category,
                keys,
            });
        }
    }
    rows.sort_by(|a, b| a.category.cmp(&b.category).then(a.name.cmp(&b.name)));
    rows
}

impl SettingsView {
    pub(in crate::app_shell) fn recording(&self) -> Option<&'static str> {
        match self.recorder.get() {
            Recorder::Listening(id, _) => Some(id),
            _ => None,
        }
    }
    /// Starts recording beside a toolbox row instead of in the settings page.
    /// A command that nothing registered cannot be bound.
    pub(in crate::app_shell) fn record_at(&self, id: &'static str, slot: (u8, u16)) {
        if defaults().contains_key(id)
            && !self.composing()
            && !self.transfer_pending.get_untracked()
        {
            self.recorder_slot.set(Some(slot));
            self.recorder.set(Recorder::Listening(id, false));
        }
    }
    pub(in crate::app_shell) fn recording_at(&self) -> Option<(&'static str, (u8, u16))> {
        let id = match self.recorder.get() {
            Recorder::Listening(id, _) | Recorder::Conflict(id, ..) => id,
            Recorder::Idle => return None,
        };
        Some((id, self.recorder_slot.get()?))
    }
    pub(in crate::app_shell) fn cancel_recording(&self) -> bool {
        if self.recorder.get_untracked() == Recorder::Idle {
            return false;
        }
        self.recorder_slot.set(None);
        self.recorder.set(Recorder::Idle);
        true
    }
    /// What to press, then the refused key or the command that owns it.
    pub(in crate::app_shell) fn recorder_prompt(
        self: Rc<Self>,
        settings: &Rc<settings::Settings>,
        id: &str,
    ) -> View {
        let name = crate::toolbox_catalog::tool_by_id(id).map_or("", |tool| tool.title());
        let listening = self.recording().is_some();
        view()
            .gap(px(4.0))
            .child(
                text(crate::i18n::format("toolbox.recording", &[("name", &name)]))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(font_size("label"))),
            )
            .child(listening.then(|| {
                text(crate::i18n::text("shortcuts.record"))
                    .text_size(px(font_size("meta")))
                    .accessibility_live_region(|| nsh_core::LiveRegion::Polite)
            }))
            .child(listening.then(|| {
                text(crate::i18n::text("shortcuts.clear"))
                    .text_size(px(font_size("meta")))
                    .text_color(secondary_foreground)
            }))
            .child(self.answer(settings))
    }

    fn answer(self: Rc<Self>, settings: &Rc<settings::Settings>) -> View {
        let row = view().gap(px(5.0));
        match self.recorder.get() {
            Recorder::Conflict(_, before, after, details) => {
                let (confirm, cancel) = (self.clone(), self);
                let target = settings.clone();
                row.child(text(details).text_color(|| color("warning-fg")))
                    .child(
                        view()
                            .flex_row()
                            .child(
                                button(crate::i18n::text("shortcuts.replace").into(), move || {
                                    if !confirm.transfer_pending.get_untracked()
                                        && confirm.cancel_recording()
                                    {
                                        target.save_shortcuts(&before, &after);
                                    }
                                })
                                .test_id("texzi.shortcuts.replace"),
                            )
                            .child(
                                button(crate::i18n::text("shortcuts.cancel").into(), move || {
                                    cancel.cancel_recording();
                                })
                                .test_id("texzi.shortcuts.cancel"),
                            ),
                    )
            }
            Recorder::Listening(_, true) => row.child(
                text(crate::i18n::text("shortcuts.invalid")).text_color(|| color("warning-fg")),
            ),
            _ => row,
        }
    }

    fn propose(&self, settings: &settings::Settings, id: &'static str, keys: Vec<String>) {
        if self.transfer_pending.get_untracked() {
            return;
        }
        let before = settings.app_shortcuts();
        let (next, conflicts) = before.assign(id, keys);
        if conflicts.is_empty() {
            self.cancel_recording();
            settings.save_shortcuts(&before, &next);
        } else {
            let commands = matching(settings, "");
            let details = conflicts
                .into_iter()
                .map(|(owner, key)| {
                    let name = commands
                        .iter()
                        .find(|row| row.id == owner)
                        .map_or(owner, |row| row.name.as_str());
                    crate::i18n::format(
                        "shortcuts.conflict",
                        &[("key", &native_menu::shortcut_label(&key)), ("name", &name)],
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            self.recorder
                .set(Recorder::Conflict(id, before, next, details));
        }
    }
    pub(in crate::app_shell) fn record(&self, settings: &settings::Settings, key: &str) {
        let Some(id) = self.recording() else { return };
        if self.composing() || self.transfer_pending.get_untracked() {
            return;
        }
        match key {
            "escape" => {
                self.cancel_recording();
            }
            "backspace" => self.propose(settings, id, vec![]),
            _ if shortcuts::allowed(id, key) => self.propose(settings, id, vec![key.into()]),
            _ => self.recorder.set(Recorder::Listening(id, true)),
        }
    }
}
/// Names each binding that waits for a decision and the command in its way.
fn conflict_notes(settings: &settings::Settings) -> Vec<String> {
    let conflicts = settings.app_shortcuts().conflicts();
    if conflicts.is_empty() {
        return Vec::new();
    }
    let rows = matching(settings, "");
    let name = |id: &str| {
        rows.iter()
            .find(|row| row.id == id)
            .map_or(id, |row| row.name.as_str())
            .to_owned()
    };
    conflicts
        .into_iter()
        .map(|conflict| {
            let owner = conflict.owner.map(name).unwrap_or_default();
            crate::i18n::format(
                match (conflict.owner, conflict.saved) {
                    (None, _) => "shortcuts.savedInvalid",
                    (_, true) => "shortcuts.savedTaken",
                    (_, false) => "shortcuts.defaultTaken",
                },
                &[
                    ("name", &name(conflict.id)),
                    ("key", &native_menu::shortcut_label(&conflict.key)),
                    ("owner", &owner),
                ],
            )
        })
        .collect()
}

pub(super) fn keycap(bound: bool) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(26.0))
        .max_w(relative(1.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(if bound {
            "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        } else {
            "border-dashed italic focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        })
        .bg(move || if bound {recessed_surface()} else {AdaptiveColor::TRANSPARENT})
        .when(!bound, |chip| {
            chip.border(px(1.0))
                .border_color(quiet_divider_color)
                .text_color(secondary_foreground)
        })
        .hover(|style| {
            style
                .bg(|| color("selected-bg"))
                .text_color(|| color("selected-text"))
        })
}

fn button(label: String, press: impl Fn() + 'static) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .app_class(CONTROL_STATES)
        .min_h(px(28.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .accessibility_label(label.clone())
        .child(text(label).text_size(px(font_size("label"))))
        .on_press(move |_: &()| press())
}

pub(super) fn rows(
    state: Rc<SettingsView>,
    settings: Rc<settings::Settings>,
    rows: Vec<Row>,
    narrow: Signal<bool>,
) -> View {
    let all = settings.clone();
    let reset_all = state.clone();
    let mut list = view().gap(px(6.0)).child(
        view()
            .flex_row()
            .items_center()
            .child(
                text(crate::i18n::text("shortcuts.clear"))
                    .flex_1()
                    .text_size(px(font_size("meta")))
                    .text_color(secondary_foreground),
            )
            .child(
                button(crate::i18n::text("shortcuts.resetAll").into(), move || {
                    if reset_all.transfer_pending.get_untracked() {
                        return;
                    }
                    reset_all.cancel_recording();
                    all.save_shortcuts(&all.app_shortcuts(), &Shortcuts::default());
                })
                .test_id("texzi.shortcuts.resetAll"),
            ),
    );
    let notes = conflict_notes(&settings);
    if !notes.is_empty() {
        list = list.child(
            view()
                .gap(px(3.0))
                .children(notes.into_iter().map(|note| {
                    text(note)
                        .text_size(px(font_size("meta")))
                        .text_color(|| color("warning-fg"))
                }))
                .test_id("texzi.shortcuts.conflicts"),
        );
    }
    let status = state.recorder.get();
    for Row {
        id,
        name,
        category,
        keys,
    } in rows
    {
        let listen = state.clone();
        let reset = state.clone();
        let target = settings.clone();
        let active = matches!(status, Recorder::Listening(owner, _) if owner == id);
        let caption = if active {
            crate::i18n::text("shortcuts.record").into()
        } else {
            keys
        };
        let mut row = view()
            .gap(px(5.0))
            .py(px(14.0))
            .border_b(border_width)
            .border_color(quiet_divider_color)
            .child(
                view()
                    .style_when(
                        move || !narrow.get(),
                        |style| style.flex_row().items_center(),
                    )
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                text(name.clone())
                                    .text_size(px(13.5))
                                    .line_height(px(20.0))
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(
                                text(category)
                                    .text_color(|| color("ink-2"))
                                    .line_height(px(19.0))
                                    .text_size(px(12.5)),
                            ),
                    )
                    .child(
                        view()
                            .style_when(
                                move || !narrow.get(),
                                |style| style.flex_row().items_center(),
                            )
                            .gap(px(4.0))
                            .child(
                                keycap(active || caption != i18n::text("shortcuts.unbound"))
                                    .child(
                                        text(caption.clone())
                                            .number_of_lines(1)
                                            .text_overflow(nsh_core::EllipsizeMode::Tail)
                                            .text_size(px(font_size("label"))),
                                    )
                                    .child(
                                        nsh_base::tooltip()
                                            .child(text(caption.clone()).max_w(px(320.0))),
                                    )
                                    .on_press(move |_: &()| {
                                        if !listen.composing()
                                            && !listen.transfer_pending.get_untracked()
                                        {
                                            listen.recorder_slot.set(None);
                                            listen.recorder.set(Recorder::Listening(id, false));
                                        }
                                    })
                                    .accessibility_label(format!("{name} · {caption}"))
                                    .test_id(&format!("texzi.shortcuts.record.{id}")),
                            )
                            .child(
                                button(crate::i18n::text("shortcuts.reset").into(), move || {
                                    reset.propose(&target, id, defaults()[id].clone())
                                })
                                .accessibility_label(format!(
                                    "{} · {name}",
                                    crate::i18n::text("shortcuts.reset")
                                ))
                                .test_id(&format!("texzi.shortcuts.reset.{id}")),
                            ),
                    ),
            );
        if matches!(&status, Recorder::Listening(owner, true) | Recorder::Conflict(owner, ..) if *owner == id)
        {
            row = row.child(state.clone().answer(&settings));
        }
        list = list.child(row);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    const GO: &str = "texzi.navigation.gotoLine";
    thread_local! {
        static VERIFIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[component]
    fn RecordingFixture() -> impl IntoElement {
        let view = SettingsView::new();
        let settings = settings::Settings::new();
        view.recorder.set(Recorder::Listening(GO, false));
        view.composing_input.set(Some(SEARCH_INPUT));
        for key in ["ctrl+j", "backspace", "escape"] {
            view.record(&settings, key);
            assert_eq!(view.recording(), Some(GO));
            assert_eq!(settings.shortcut_hint(GO).as_deref(), Some("Ctrl+G"));
        }
        view.composing_input.set(None);
        view.record(&settings, "a");
        assert_eq!(view.recording(), Some(GO));
        view.record(&settings, "ctrl+alt+j");
        assert_eq!(view.recording(), None);
        assert_eq!(matching(&settings, "ctrl+alt+j")[0].id, GO);
        assert!(matching(&settings, "ctrl+g").is_empty());
        assert!(matching(&settings, "转到").iter().any(|row| row.id == GO));
        assert!(matching(&settings, "texzi.settings.keybindings").is_empty());
        VERIFIED.set(true);
        nsh_core::element::view()
    }

    #[test]
    fn custom_shortcuts_recording_preserves_composition_and_searches_the_saved_keys() {
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, size(px(960.), px(640.)));
        VERIFIED.set(false);
        core.mount_root(&nsh_core::element::Root::new::<RecordingFixture>(|| ()));
        core.commit();
        assert!(VERIFIED.get());
    }
}
