use super::*;
use crate::toolbox_catalog::{Tool, tool_by_id};
use crate::{i18n::text as tr, origami::PaletteId};
use tab_actions::Target;

/// A command and what selecting its result does.
type Runnable = (&'static Tool, Rc<dyn Fn()>);

/// Marks a shortcut recording that this page started.
const RECORDER: (u8, u16) = (u8::MAX, 0);

/// A text toolbox command, which can also be pinned or given a shortcut here.
pub(super) fn tool(id: &str) -> Option<&'static Tool> {
    tool_by_id(id.strip_prefix("action:").unwrap_or(id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Typewriter,
    Toggle(&'static str),
    Pick(&'static str),
}

pub(super) fn control(id: &str) -> Option<Control> {
    if id.strip_prefix("action:").unwrap_or(id) == crate::native_menu::TYPEWRITER_COMMAND {
        return Some(Control::Typewriter);
    }
    let setting = id.strip_prefix("setting:")?;
    let key = settings::ENABLED
        .iter()
        .copied()
        .find(|key| *key == setting)?;
    let spec = settings::definition(key);
    match spec["type"].as_str()? {
        "enum"
            if spec["options"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty()) =>
        {
            Some(Control::Pick(key))
        }
        "boolean" => Some(Control::Toggle(key)),
        _ => None,
    }
}

// Keep a folder override local. An inherited user/default preference
// remains a user preference and never silently creates a folder override.
fn preference(shell: &Shell, key: &str) -> (serde_json::Value, Option<PathBuf>) {
    let root = shell.root.get();
    let (value, source) = shell.settings.effective(key, root.as_deref());
    (value, root.filter(|_| source == "当前文件夹"))
}

fn options(key: &str) -> &'static [serde_json::Value] {
    settings::definition(key)["options"].as_array().unwrap()
}

fn label(key: &str, item: &'static serde_json::Value) -> &'static str {
    if key == settings::PALETTE {
        let id = PaletteId::from_key(item["value"].as_str().unwrap());
        return crate::i18n::registry_text(&format!("palette.{}", id.key()), id.label());
    }
    settings_view::option_label(key, item)
}

impl Control {
    pub(super) fn caption(self, shell: &Shell) -> &'static str {
        let enabled = match self {
            Self::Typewriter => shell.writing_mode_active(writing_modes::Mode::Typewriter),
            Self::Toggle(key) => preference(shell, key).0 == true,
            Self::Pick(key) => {
                let value = preference(shell, key).0;
                return options(key)
                    .iter()
                    .find(|o| o["value"] == value)
                    .map_or("", |o| label(key, o));
            }
        };
        tr(if enabled {
            "spotlight.branchOn"
        } else {
            "spotlight.branchOff"
        })
    }

    pub(super) fn expand(self, shell: &Rc<Shell>) -> Option<Page> {
        match self {
            Self::Typewriter => shell.toggle_writing_mode(writing_modes::Mode::Typewriter),
            Self::Toggle(key) => {
                let (value, root) = preference(shell, key);
                shell
                    .settings
                    .apply(key, root.as_deref(), Some((!value.as_bool()?).into()));
            }
            Self::Pick(key) => {
                let (value, scope) = preference(shell, key);
                let rows = options(key);
                return Some(Page {
                    heading: settings_view::setting_name(key).into(),
                    file: None,
                    command: None,
                    setting: Some((key, scope)),
                    current: rows.iter().position(|o| o["value"] == value),
                    rows: rows.iter().map(|o| ("", label(key, o))).collect(),
                });
            }
        }
        None
    }
}

#[derive(Clone)]
pub(super) struct Page {
    heading: String,
    file: Option<(PathBuf, Option<Target>, Option<PathBuf>)>,
    setting: Option<(&'static str, Option<PathBuf>)>,
    command: Option<Runnable>,
    pub(super) current: Option<usize>,
    rows: Vec<(&'static str, &'static str)>,
}
impl Page {
    pub(super) fn command(shell: &Shell, tool: &'static Tool, run: Rc<dyn Fn()>) -> Self {
        let pinned = shell.settings.toolbox_pins().contains(&tool.id);
        Self {
            heading: tool.title().into(),
            file: None,
            setting: None,
            command: Some((tool, run)),
            current: None,
            rows: vec![
                ("run", tr("toolbox.run")),
                ("shortcut", tr("toolbox.setShortcut")),
                (
                    "pin",
                    tr(if pinned {
                        "toolbox.unpin"
                    } else {
                        "toolbox.pin"
                    }),
                ),
            ],
        }
    }
    pub(super) fn file(shell: &Shell, id: &str, path: PathBuf) -> Self {
        let root = shell.root.get();
        let tab = id
            .strip_prefix("file:")
            .and_then(|s| s.parse().ok())
            .map(Target::Document)
            .or_else(|| {
                shell.docs.with(|docs| {
                    docs.iter()
                        .find(|d| d.path.get().as_ref() == Some(&path))
                        .map(|d| Target::Document(d.id))
                })
            });
        let mut rows = vec![
            ("open", tr("command.texzi.file.open")),
            ("full", tr("files.full")),
        ];
        let inside = root.as_ref().is_some_and(|r| path.starts_with(r));
        if inside {
            rows.push(("relative", tr("files.relative")));
        }
        if tab.is_some() || inside {
            rows.push(("reveal", tr("files.reveal")));
            rows.push(("rename", tr("files.rename")));
        }
        if let Some(tab) = tab {
            rows.push((
                "lock",
                tr(if shell.tab_actions.locked(tab) {
                    "tabactions.unlockTab"
                } else {
                    "tabactions.lockTab"
                }),
            ));
            rows.push(("split", tr("tabactions.splitRight")));
            rows.push(("close", tr("tabactions.closeTab")));
        }
        if tab.is_some() || inside {
            rows.push(("trash", tr("files.trash")));
        }
        Self {
            heading: display_path(&path),
            current: None,
            setting: None,
            command: None,
            file: Some((path, tab, root)),
            rows,
        }
    }
    fn execute(&self, s: &Rc<Shell>, index: usize) {
        let key = self.rows[index].0;
        let Some((path, tab, root)) = &self.file else {
            if let Some((id, scope)) = &self.setting
                && preference(s, id).1 == *scope
                && s.settings.apply(
                    id,
                    scope.as_deref(),
                    Some(options(id)[index]["value"].clone()),
                )
            {
                s.close_panel();
            }
            return;
        };
        s.hide_quick();
        if let Some(target @ Target::Document(id)) = *tab {
            if !s.docs.with(|docs| {
                docs.iter()
                    .any(|d| d.id == id && d.path.get().as_ref() == Some(path))
            }) || tab_actions::interactions_blocked(s)
            {
                s.explain(tr("files.error"), tr("files.changed"));
                return;
            }
            match key {
                "open" => {
                    if !s.focus_open_document(id) {
                        s.restore_editor_focus();
                    }
                    return;
                }
                "close" => return tab_actions::request_close(s, target),
                "lock" => {
                    s.tab_actions.toggle_lock(target);
                    s.restore_editor_focus();
                    return;
                }
                "split" => {
                    if tab_actions::split_available(s, target) {
                        s.request_tab_split(target, tab_drag::Edge::Right);
                    }
                    return;
                }
                _ => {}
            }
        }
        if tab.is_none() {
            if s.root.get() != *root || tab_actions::interactions_blocked(s) {
                s.explain(tr("files.error"), tr("files.changed"));
                return;
            }
            if key == "open" {
                s.open(path);
                s.restore_editor_focus();
                return;
            }
            if key == "full" && !root.as_ref().is_some_and(|r| path.starts_with(r)) {
                // Recent files outside the current root expose only their
                // displayed path. Never elevate them to workspace entries.
                let display = display_path(path);
                let shell = s.clone();
                s.owner.run(move || {
                    spawn(async move {
                        if !matches!(
                            nsh_core::element::set_clipboard(display).await,
                            nsh_core::element::ClipboardWrite::Written
                        ) {
                            shell.explain(
                                tr("files.error"),
                                tr("large.clipboardDidNotConfirmTheCopy"),
                            );
                        }
                    })
                });
                s.restore_editor_focus();
                return;
            }
        }
        file_actions::spotlight_file(s, path.clone(), *tab, root.clone(), key);
        if matches!(key, "full" | "relative" | "reveal") {
            s.restore_editor_focus();
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct State {
    pub page: Signal<Option<Page>>,
    pub index: Signal<usize>,
    pub row: Signal<Option<SharedString>>,
    pub list: ElementRef,
}
impl State {
    pub(super) fn new() -> Self {
        Self {
            page: signal_with(None, SignalEquals::Never),
            index: signal(0),
            row: signal(None),
            list: element_ref(),
        }
    }
    pub(super) fn active(self) -> bool {
        self.page.with(Option::is_some)
    }
    fn execute(self, s: &Rc<Shell>, page: &Page, index: usize) {
        let Some((tool, run)) = &page.command else {
            return page.execute(s, index);
        };
        match page.rows[index].0 {
            "run" => {
                self.page.set(None);
                run();
            }
            "shortcut" => s.settings_view.record_at(tool.id, RECORDER),
            _ => {
                s.settings.edit_toolbox_pins(|pins| {
                    if let Some(at) = pins.iter().position(|id| *id == tool.id) {
                        pins.remove(at);
                    } else {
                        pins.push(tool.id);
                    }
                });
                self.page.set(Some(Page::command(s, tool, run.clone())));
            }
        }
    }
    pub(super) fn back(self, s: &Shell) {
        self.page.set(None);
        if let Some(api) = s.quick_command.api::<nsh_base::CommandApi>() {
            api.focus();
        }
    }
    pub(super) fn key(self, s: &Rc<Shell>, key: &str) {
        let Some(page) = self.page.get_untracked() else {
            return;
        };
        let n = page.rows.len();
        let i = self.index.get_untracked();
        match key {
            "left" => self.back(s),
            "enter" => self.execute(s, &page, i),
            "up" | "down" => {
                let next = (i + if key == "up" { n - 1 } else { 1 }) % n;
                self.index.set(next);
                self.list.scroll_to(
                    nsh_core::geometry::point(px(0.), px(next as f32 * 32.)),
                    false,
                );
            }
            _ => {}
        }
    }
    pub(super) fn view(self, s: Rc<Shell>, height: Memo<f32>) -> impl IntoElement + use<> {
        dynamic(move || {
            self.page.get().map(|page| {
                let back = s.clone();
                let current = page.current;
                let command = page.command.as_ref().map(|(tool, _)| *tool);
                if command.is_some() {
                    let recorder = s.settings_view.clone();
                    cleanup(move || {
                        if untracked(|| recorder.recording_at())
                            .is_some_and(|(_, slot)| slot == RECORDER)
                        {
                            recorder.cancel_recording();
                        }
                    });
                }
                view()
                    .test_id("texzi.spotlight.branch")
                    .p(px(8.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                center_action(nsh_base::button())
                                    .h(px(32.))
                                    .px(px(6.))
                                    .accessibility_label(tr("spotlight.branchBack"))
                                    .child(text(tr("spotlight.branchBack")))
                                    .on_press(move |_: &()| self.back(&back)),
                            )
                            .child(
                                text(page.heading.clone())
                                    .flex_1()
                                    .min_w(px(0.))
                                    .number_of_lines(1)
                                    .text_overflow(EllipsizeMode::Middle),
                            ),
                    )
                    .child(
                        scroll()
                            .element_ref(&self.list)
                            .on_layout(move |b: &Bounds<Points>| {
                                let offset =
                                    (self.index.get_untracked() + 1) as f32 * 32. - b.size.height.0;
                                if offset > 0. {
                                    self.list.scroll_to(
                                        nsh_core::geometry::point(px(0.), px(offset)),
                                        false,
                                    );
                                }
                            })
                            .max_h(move || px((height.get() - 112.).max(40.)))
                            .child(
                                view().children(
                                    page.rows
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &(key, label))| {
                                            let settings = s.settings.clone();
                                            let keys = command.filter(|_| key == "shortcut");
                                            let run = s.clone();
                                            let action = page.clone();
                                            center_action(nsh_base::button())
                                                .w_full()
                                                .h(px(32.))
                                                .flex_row()
                                                .justify_start()
                                                .gap(px(8.))
                                                .px(px(8.))
                                                .rounded(px(7.))
                                                .border(px(1.))
                                                .border_color(move || {
                                                    if self.index.get() == i {
                                                        color("iris-border")
                                                    } else {
                                                        AdaptiveColor::TRANSPARENT
                                                    }
                                                })
                                                .bg(move || {
                                                    if self.index.get() == i {
                                                        color("selected-bg")
                                                    } else {
                                                        AdaptiveColor::TRANSPARENT
                                                    }
                                                })
                                                .selected(move || self.index.get() == i)
                                                .accessibility_label(label)
                                                .child(
                                                    view().w(px(16.)).child(
                                                        (current == Some(i)).then(|| {
                                                            shell_glyph("check-confirm", 16.)
                                                        }),
                                                    ),
                                                )
                                                .child(text(label))
                                                .child(keys.map(|tool| {
                                                    text(move || {
                                                        settings
                                                            .shortcut_hint(tool.id)
                                                            .unwrap_or_default()
                                                    })
                                                    .text_size(px(font_size("meta")))
                                                    .text_color(secondary_foreground)
                                                }))
                                                .on_press(move |_: &()| {
                                                    self.execute(&run, &action, i)
                                                })
                                        })
                                        .collect::<Vec<_>>(),
                                ),
                            ),
                    )
                    .child(command.map(|tool| {
                        let shell = s.clone();
                        dynamic(move || {
                            let view = shell.settings_view.clone();
                            (view.recording_at() == Some((tool.id, RECORDER))).then(|| {
                                nsh_core::element::view()
                                    .p(px(8.))
                                    .child(view.recorder_prompt(&shell.settings, tool.id))
                            })
                        })
                    }))
            })
        })
    }
}
