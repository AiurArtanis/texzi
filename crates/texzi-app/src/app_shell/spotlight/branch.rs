use super::*;
use crate::{i18n::text as tr, origami::PaletteId};
use tab_actions::Target;

pub(super) const PALETTE: &str = "setting:appearance.palette";
pub(super) fn toggle(id: &str) -> bool {
    id.strip_prefix("action:").unwrap_or(id) == crate::native_menu::TYPEWRITER_COMMAND
}
pub(super) fn palette_label(id: PaletteId) -> &'static str {
    crate::i18n::registry_text(&format!("palette.{}", id.key()), id.label())
}

#[derive(Clone)]
pub(super) struct Page {
    heading: String,
    file: Option<(PathBuf, Option<Target>, Option<PathBuf>)>,
    rows: Vec<(&'static str, &'static str)>,
}
impl Page {
    pub(super) fn theme() -> Self {
        Self {
            heading: crate::i18n::registry_text("setting.appearance.palette.name", "主题配色")
                .into(),
            file: None,
            rows: PaletteId::ALL
                .into_iter()
                .map(|id| (id.key(), palette_label(id)))
                .collect(),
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
            file: Some((path, tab, root)),
            rows,
        }
    }
    fn execute(&self, s: &Rc<Shell>, index: usize) {
        let key = self.rows[index].0;
        let Some((path, tab, root)) = &self.file else {
            s.settings.apply(settings::PALETTE, None, Some(key.into()));
            s.close_panel();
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
            "enter" => page.execute(s, i),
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
                let palette = s.settings.palette().key();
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
                            .max_h(move || px((height.get() - 112.).max(40.)))
                            .child(
                                view().children(
                                    page.rows
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &(key, label))| {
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
                                                    view().w(px(16.)).child((key == palette).then(
                                                        || shell_glyph("check-confirm", 16.),
                                                    )),
                                                )
                                                .child(text(label))
                                                .on_press(move |_: &()| action.execute(&run, i))
                                        })
                                        .collect::<Vec<_>>(),
                                ),
                            ),
                    )
            })
        })
    }
}
