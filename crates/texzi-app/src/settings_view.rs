use super::{
    CHEVRON_DOWN_ICON, SEARCH_ICON, quiet_control_edge, quiet_divider_color, recessed_surface,
    secondary_foreground, shell_glyph,
};
use crate::origami::{
    CONTROL_STATES, PaletteId, border_width, center_action, color, font_size, input_focus, metric,
    palette_ribbon, palette_sample,
};
use crate::{i18n, native_menu, settings};
use nsh_core::{
    AccessibilityRole, PointerEvents,
    element::{input, scroll},
    prelude::*,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};

#[path = "settings_view/explorer_card.rs"]
mod explorer_card;
#[path = "settings_view/folder_rules.rs"]
mod folder_rules;
#[path = "settings_view/font_picker.rs"]
mod font_picker;
#[path = "settings_view/preferences.rs"]
mod preferences;
#[cfg(windows)]
#[path = "settings_view/win_b_card.rs"]
mod win_b_card;

const PALETTE_CARD_WIDTH: f32 = 100.0;
const PALETTE_CARD_GAP: f32 = 10.0;
const PALETTE_OPTIONS_WIDTH: f32 = 5.0 * PALETTE_CARD_WIDTH + 4.0 * PALETTE_CARD_GAP;
const CARD_RADIUS: f32 = 11.0;
pub(super) const CATEGORY_SCROLL_ID: &str = "texzi.settings.categories";

const CATEGORIES: &[&str] = &[
    "常用",
    "编辑器",
    "外观",
    "文件夹",
    "文件与恢复",
    "Markdown",
    "窗口与标签",
    "快捷键",
    "应用日志",
    "关于与更新",
];
const COMMON: &[&str] = &[
    settings::UI_LANGUAGE,
    settings::THEME,
    settings::PALETTE,
    settings::UI_ZOOM,
    settings::FONT_SIZE,
    settings::UI_FONT,
    settings::BODY_FONT,
    settings::FONT_FAMILY,
    settings::WRAP_TEXT,
    settings::LINE_NUMBERS,
    settings::MARKDOWN_VIEW,
    settings::AUTO_SAVE,
    settings::RESTORE,
];

#[path = "settings_view/shortcuts.rs"]
mod shortcut_editor;
use shortcut_editor::Recorder;

pub(super) struct SettingsView {
    section: Signal<&'static str>,
    query: Signal<String>,
    folder_scope: Signal<bool>,
    target: Signal<Option<&'static str>>,
    drafts: BTreeMap<&'static str, DraftInput>,
    viewport: ElementRef,
    viewport_laid_out: Signal<bool>,
    scroll_y: Signal<f32>,
    draft_focus: Signal<Option<&'static str>>,
    search_selection: Signal<Option<(u32, u32)>>,
    transfer_pending: Signal<bool>,
    transfer_epoch: Signal<u64>,
    tab_focused: Signal<bool>,
    field: ElementRef,
    pub search: ElementRef,
    composing_input: Signal<Option<&'static str>>,
    recorder: Signal<Recorder>,
    preferences: Signal<preferences::State>,
}

impl SettingsView {
    pub(super) fn open_updates(&self) {
        self.section.set("关于与更新");
        self.target.set(None);
        self.query.set(String::new());
    }

    pub fn new() -> Self {
        Self {
            section: signal(CATEGORIES[0]),
            query: signal(String::new()),
            folder_scope: signal(false),
            target: signal(None),
            drafts: settings::ENABLED
                .iter()
                .copied()
                .filter(|id| is_draft_input(id))
                .map(|id| {
                    (
                        id,
                        DraftInput {
                            draft: signal(None),
                            input: element_ref(),
                            selection: signal(None),
                        },
                    )
                })
                .collect(),
            viewport: element_ref(),
            viewport_laid_out: signal(false),
            scroll_y: signal(0.0),
            draft_focus: signal(None),
            search_selection: signal(None),
            transfer_pending: signal(false),
            transfer_epoch: signal(0),
            tab_focused: signal(false),
            field: element_ref(),
            search: element_ref(),
            composing_input: signal(None),
            recorder: signal(Recorder::Idle),
            preferences: signal(preferences::State::Idle),
        }
    }

    pub(super) fn locate(&self, id: &'static str) {
        let category = settings::definition(id)["category"].as_str().unwrap();
        self.section.set(category);
        self.target.set(Some(id));
        self.query.set(id.into());
    }

    pub(super) fn open_appearance(&self) {
        self.section.set(
            settings::definition(settings::THEME)["category"]
                .as_str()
                .unwrap(),
        );
        self.target.set(Some(settings::THEME));
        self.query.set(String::new());
    }

    pub(super) fn composing(&self) -> bool {
        self.composing_input.get().is_some()
    }

    pub(super) fn focus(&self) {
        self.search.focus();
    }

    pub(super) fn focus_target(&self) {
        if self.target.get_untracked().is_some() && self.field.node().is_some() {
            self.field.focus();
        } else {
            self.focus();
        }
    }

    pub(super) fn commit_font_size(
        &self,
        settings: &settings::Settings,
        root: Signal<Option<PathBuf>>,
    ) {
        if !self.can_apply(root) {
            return;
        }
        commit_field(
            settings,
            settings::FONT_SIZE,
            selected_root(self, root).as_deref(),
            self.drafts[settings::FONT_SIZE].draft,
        );
    }

    pub(super) fn discard_font_size_draft(&self) {
        self.drafts[settings::FONT_SIZE].draft.set(None);
    }

    pub(super) fn set_tab_focused(&self, focused: bool) {
        self.tab_focused.set(focused);
    }

    fn can_apply(&self, root: Signal<Option<PathBuf>>) -> bool {
        !self.transfer_pending.get() && (!self.folder_scope.get() || root.with(Option::is_some))
    }
}

pub(super) fn spotlight_entries() -> impl Iterator<Item = nsh_base::CommandItem> {
    settings::ENABLED.iter().map(|&id| {
        let name = setting_name(id);
        nsh_base::CommandItem::new(format!("setting:{id}"), format!("{name} · {id}"))
            .keywords([id])
            .group(i18n::text("common.settings"))
    })
}

const SEARCH_INPUT: &str = "search";

fn update_composition(input: Signal<Option<&'static str>>, id: &'static str, composing: bool) {
    if composing {
        input.set(Some(id));
    } else if input.get_untracked() == Some(id) {
        input.set(None);
    }
}

fn segment_panel() -> View {
    view()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .flex_row()
        .flex_wrap()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(9.0))
        .bg(recessed_surface)
}

fn choice_control(selected: impl Fn() -> bool + Clone + 'static) -> nsh_base::ButtonElement {
    let fill = selected.clone();
    let ink = selected.clone();
    let shadow = selected.clone();
    center_action(nsh_base::button())
        .h(px(25.0))
        .px(px(11.0))
        .app_class(
            "hover:bg-(--pill-hover) disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
        )
        .rounded(px(6.5))
        .style_when(
            move || shadow() && border_width().0 <= 1.0,
            |style| {
                style.shadow([nsh_core::BoxShadow {
                    offset_y: px(1.0),
                    blur: px(2.0),
                    color: nsh_core::Color(0x00000012),
                    ..Default::default()
                }])
            },
        )
        .style_when(fill, |style| style.bg(|| color("tab-active-bg")))
        .text_color(move || color(if ink() { "selected-text" } else { "ink-2" }))
        .selected(selected)
}

fn choice(
    label: impl Into<SharedString>,
    selected: impl Fn() -> bool + Clone + 'static,
) -> nsh_base::ButtonElement {
    let weight = selected.clone();
    choice_control(selected).child(
        text(label.into())
            .text_size(px(font_size("meta")))
            .style_when(weight, |style| style.font_weight(FontWeight::SEMIBOLD)),
    )
}

fn palette_choice(
    palette: PaletteId,
    selected: impl Fn() -> bool + Clone + 'static,
) -> nsh_base::RadioElement {
    let label = i18n::registry_text(&format!("palette.{}", palette.key()), palette.label());
    let chosen = selected.clone();
    let stroke = selected.clone();
    let checked = selected.clone();
    let paper = palette_sample(palette, "paper");
    let midpoint = nsh_core::geometry::percentage(0.5);
    let radius = px(10.0);
    center_action(nsh_base::radio())
        .checked(selected)
        .app_class(CONTROL_STATES)
        .relative()
        .rounded(radius)
        .bg(recessed_surface)
        .text_color(|| color("ink-1"))
        .w(px(PALETTE_CARD_WIDTH))
        .max_w(relative(1.0))
        .h(px(86.0))
        .p(|| px(7.0) + border_width())
        .gap(px(6.0))
        .accessibility_label(label)
        // Paint the selection stroke without changing the preview's content box.
        .child(
            view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .accessible(false)
                .rounded(radius)
                .border(move || if stroke() { px(2.0) } else { border_width() })
                .border_color(move || {
                    if chosen() {
                        color("iris")
                    } else {
                        quiet_control_edge()
                    }
                }),
        )
        .child(
            view()
                .bg_linear(deg(110.0))
                .gradient_from(paper.light)
                .gradient_from_position(midpoint)
                .gradient_to(paper.dark)
                .gradient_to_position(midpoint)
                .relative()
                .w_full()
                .h(px(48.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .border(border_width)
                .border_color(quiet_control_edge)
                .child(
                    image(crate::palette_icons::badge(palette))
                        .absolute()
                        .left(px(8.0))
                        .top(px(3.0))
                        .w(px(31.0))
                        .h(px(31.0))
                        .accessible(false),
                )
                .child(palette_ribbon(
                    view()
                        .absolute()
                        .left(px(8.0))
                        .right(px(8.0))
                        .bottom(px(7.0))
                        .h(px(3.0))
                        .rounded_full(),
                    palette,
                ))
                .child(when(checked, || {
                    view()
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .w(px(17.0))
                        .h(px(17.0))
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(|| color("iris"))
                        .text_color(|| color("on-primary"))
                        .accessible(false)
                        .child(text("✓").text_size(px(11.0)).font_weight(FontWeight::BOLD))
                })),
        )
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD),
        )
}

fn palette_choices(
    settings: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> impl IntoElement {
    let read = settings.clone();
    let selected = computed(move || read.palette());
    nsh_base::radio_group()
        .accessibility_label(i18n::text("settings.palette"))
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .gap(px(PALETTE_CARD_GAP))
        .children(PaletteId::ALL.into_iter().map(|palette| {
            let apply = settings.clone();
            let scope = state.clone();
            palette_choice(palette, move || selected.get() == palette).on_change(move |_: &bool| {
                if scope.can_apply(root) {
                    apply.apply(
                        settings::PALETTE,
                        selected_root(&scope, root).as_deref(),
                        Some(palette.key().into()),
                    );
                }
            })
        }))
}

pub(super) fn sidebar(state: Rc<SettingsView>, compact: bool) -> impl IntoElement {
    let section = state.section;
    let query = state.query;
    let target = state.target;
    let transfer_pending = state.transfer_pending;
    let labels = if compact {
        view().flex_row().items_center()
    } else {
        view()
    };
    let categories = labels
        .pl(px(if compact { 8.0 } else { 10.0 }))
        .pr(px(8.0))
        .gap(px(2.0))
        .children(CATEGORIES.iter().copied().map(move |category| {
            let icon = match category {
                "常用" => "settings-general",
                "编辑器" => "settings-editor",
                "外观" => "theme-palette",
                "文件夹" => "folder",
                "文件与恢复" => "settings-files",
                "Markdown" => "markdown-doc",
                "窗口与标签" => "layout-switch",
                "快捷键" => "keyboard",
                "应用日志" => "settings-logs",
                "关于与更新" => "update-download",
                _ => unreachable!(),
            };
            nsh_base::button()
                .disabled(transfer_pending)
                .h(px(if compact { 28.0 } else { 27.0 }))
                .accessibility_label(category_label(category))
                .flex_shrink_0()
                .px(px(10.0))
                .flex_row()
                .items_center()
                .justify_start()
                .gap(px(6.0))
                .rounded(px(7.0))
                .app_class(CONTROL_STATES)
                .bg(move || {
                    color(if section.get() == category {
                        "selected-bg"
                    } else {
                        "control-face"
                    })
                })
                .text_color(move || {
                    color(if section.get() == category {
                        "selected-text"
                    } else {
                        "ink-2"
                    })
                })
                .selected(move || section.get() == category)
                .child(
                    view()
                        .size(px(16.0))
                        .flex_shrink_0()
                        .child(crate::origami_icons::glyph(icon, 16.0)),
                )
                .child(text(category_label(category)).text_size(px(font_size("label"))))
                .on_press(move |_: &()| {
                    if transfer_pending.get_untracked() {
                        return;
                    }
                    section.set(category);
                    target.set(None);
                    query.set(String::new());
                })
        }));
    if compact {
        view()
            .h(px(44.0))
            .w_full()
            .flex_shrink_0()
            .justify_center()
            .bg(|| color("mica-sidebar"))
            .border_b(border_width)
            .border_color(quiet_divider_color)
            .child(
                scroll()
                    .horizontal()
                    .test_id(CATEGORY_SCROLL_ID)
                    .child(categories),
            )
    } else {
        view()
            .w(px(metric("sidebar")))
            .flex_shrink_0()
            .min_h(px(0.0))
            .bg(|| color("mica-sidebar"))
            .border_r(border_width)
            .border_color(quiet_divider_color)
            .child(
                text(i18n::text("settings.group"))
                    .pt(px(12.0))
                    .pb(px(6.0))
                    .px(px(16.0))
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(secondary_foreground)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(scroll().flex_1().child(categories))
    }
}

fn selected_root(state: &SettingsView, root: Signal<Option<PathBuf>>) -> Option<PathBuf> {
    if state.folder_scope.get() {
        root.get()
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
struct FieldDraft {
    root: Option<PathBuf>,
    text: String,
}

struct DraftInput {
    draft: Signal<Option<FieldDraft>>,
    input: ElementRef,
    selection: Signal<Option<(u32, u32)>>,
}

fn is_draft_input(id: &str) -> bool {
    !matches!(
        id,
        settings::BLITZ_SHORTCUT
            | settings::DEFAULT_ENCODING
            | settings::UI_FONT
            | settings::BODY_FONT
            | settings::FONT_FAMILY
    ) && matches!(
        settings::definition(id)["type"].as_str(),
        Some("integer" | "string")
    )
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Handoff {
    folder_scope: bool,
    category: String,
    query: String,
    target: Option<String>,
    drafts: BTreeMap<String, String>,
    focus: Option<String>,
    selection: Option<(u32, u32)>,
    scroll_y: f32,
}

impl SettingsView {
    pub(super) fn handoff(
        &self,
        workspace: Option<&Path>,
    ) -> Result<(Handoff, Option<PathBuf>), &'static str> {
        let scope = if self.folder_scope.get_untracked() {
            Some(workspace.ok_or(crate::i18n::text("settings.unavailableFolder"))?)
        } else {
            None
        };
        let mut drafts = BTreeMap::new();
        for (&id, field) in &self.drafts {
            if let Some(draft) = field.draft.get_untracked() {
                if draft.root.as_deref().map(Path::as_os_str) != scope.map(Path::as_os_str)
                    || (scope.is_some() && !settings::folder_supported(id))
                {
                    return Err(crate::i18n::text("settings.pendingChanges"));
                }
                drafts.insert(id.to_owned(), draft.text);
            }
        }
        let focus = self
            .draft_focus
            .get_untracked()
            .filter(|id| scope.is_none() || settings::folder_supported(id));
        let selection = focus.map_or(self.search_selection, |id| self.drafts[id].selection);
        let state = Handoff {
            folder_scope: scope.is_some(),
            category: self.section.get_untracked().to_owned(),
            query: self.query.get_untracked(),
            target: self.target.get_untracked().map(str::to_owned),
            drafts,
            focus: focus.map(str::to_owned),
            selection: selection.get_untracked(),
            scroll_y: self.scroll_y.get_untracked(),
        };
        Ok((state, scope.map(Path::to_owned)))
    }

    pub(super) fn receive_handoff(&self, handoff: &Handoff, workspace: Option<&Path>) -> bool {
        let Some(category) = CATEGORIES
            .iter()
            .copied()
            .find(|category| *category == handoff.category)
        else {
            return false;
        };
        let target = handoff
            .target
            .as_deref()
            .and_then(|id| settings::ENABLED.iter().copied().find(|known| *known == id));
        let focus = handoff
            .focus
            .as_deref()
            .and_then(|id| self.drafts.get_key_value(id).map(|(&key, _)| key));
        if handoff.folder_scope != workspace.is_some()
            || !handoff.scroll_y.is_finite()
            || handoff.scroll_y < 0.0
            || handoff.drafts.keys().any(|id| {
                !self.drafts.contains_key(id.as_str())
                    || (workspace.is_some() && !settings::folder_supported(id))
            })
            || (handoff.focus.is_some() && focus.is_none())
            || (workspace.is_some() && focus.is_some_and(|id| !settings::folder_supported(id)))
            || (handoff.target.is_some() && target.is_none())
        {
            return false;
        }
        self.section.set(category);
        self.query.set(handoff.query.clone());
        self.target.set(target);
        self.folder_scope.set(handoff.folder_scope);
        self.draft_focus.set(focus);
        focus
            .map_or(self.search_selection, |id| self.drafts[id].selection)
            .set(handoff.selection);
        self.scroll_y.set(handoff.scroll_y);
        for (&id, field) in &self.drafts {
            field
                .draft
                .set(handoff.drafts.get(id).cloned().map(|text| FieldDraft {
                    root: workspace.map(Path::to_owned),
                    text,
                }));
        }
        true
    }

    pub(super) fn set_transfer_pending(&self, pending: bool) {
        if pending {
            self.transfer_epoch
                .update(|epoch| *epoch = epoch.wrapping_add(1));
        }
        self.transfer_pending.set(pending);
    }

    pub(super) fn clear_handoff_drafts(&self) {
        for field in self.drafts.values() {
            let _ = field.draft.try_set(None);
            let _ = field.selection.try_set(None);
        }
        let _ = self.viewport_laid_out.try_set(false);
        let _ = self.scroll_y.try_set(0.0);
        let _ = self.draft_focus.try_set(None);
        let _ = self.search_selection.try_set(None);
    }

    pub(super) fn handoff_mounted(&self) -> bool {
        self.search.node().is_some()
            && self.viewport.node().is_some()
            && self.viewport_laid_out.get()
    }

    pub(super) fn focus_after_handoff(&self) {
        if let Some(id) = self.draft_focus.get_untracked()
            && let Some(field) = self.drafts.get(id)
            && field.input.node().is_some()
        {
            field.input.focus();
            if let Some((start, end)) = field.selection.get_untracked() {
                field.input.set_selection(start, end);
            }
        } else {
            self.focus_target();
            if let Some((start, end)) = self.search_selection.get_untracked() {
                self.search.set_selection(start, end);
            }
        }
    }

    pub(super) fn begin_tab_drag(&self) {
        self.transfer_epoch
            .update(|epoch| *epoch = epoch.wrapping_add(1));
    }
}

fn commit_field(
    settings: &settings::Settings,
    id: &'static str,
    current_root: Option<&std::path::Path>,
    draft: Signal<Option<FieldDraft>>,
) {
    let Some(pending) = draft.get_untracked() else {
        return;
    };
    if pending.root.as_deref() != current_root {
        draft.set(None);
        settings
            .error
            .set(Some(i18n::text("settings.scopeChanged").into()));
        return;
    }
    let value = pending.text.trim();
    let parsed = if settings::definition(id)["type"] == "integer" {
        value
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| value.into())
    } else {
        value.into()
    };
    if settings.apply(id, pending.root.as_deref(), Some(parsed)) {
        draft.set(None);
    }
}

// NSH supplies the drag and keyboard logic. The track needs a hit area
// independent of the visible rail, including at the two end stops.
pub(super) fn level_slider() -> nsh_base::SliderElement {
    nsh_base::slider()
        .track_style(|s| s.w_full().h(px(22.)).justify_center())
        .indicator_style(|s| {
            s.w_full()
                .h(px(4.))
                .rounded_full()
                .bg(|| color("muted-readable"))
        })
        .range_style(|s| s.rounded_full().bg(|| color("iris")))
        .thumb_class("focus-visible:ring-2 focus-visible:ring-(--ink-1) disabled:opacity-50")
        .thumb_style(|s| {
            s.size(px(14.))
                .rounded_full()
                .border(px(2.))
                .border_color(|| color("iris"))
                .bg(|| color("paper"))
        })
}

pub(super) fn level_ticks(
    lo: u8,
    hi: u8,
    range: impl Fn() -> (u8, u8) + Copy + 'static,
) -> impl IntoElement {
    view()
        .flex_row()
        .when(lo == hi, |v| v.justify_center())
        .when(lo != hi, |v| v.justify_between())
        .children((lo..=hi).map(move |level| {
            text(format!("H{level}"))
                .text_size(px(10.5))
                .text_color(move || {
                    let (start, end) = range();
                    color(if (start..=end).contains(&level) {
                        "ink-1"
                    } else {
                        "muted-readable"
                    })
                })
                .style_when(
                    move || {
                        let (start, end) = range();
                        level == start || level == end
                    },
                    |v| v.font_weight(FontWeight::BOLD),
                )
        }))
}

fn control(
    settings: Rc<settings::Settings>,
    id: &'static str,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> AnyElement {
    if id == settings::BLITZ_SHORTCUT {
        return win_b_card::shortcut_control(settings, state, root);
    }
    if matches!(
        id,
        settings::FONT_FAMILY | settings::BODY_FONT | settings::UI_FONT
    ) {
        return font_picker::control(settings, id, state, root);
    }
    let spec = settings::definition(id);
    if id == settings::OUTLINE_RANGE {
        let read = settings.clone();
        let drag = signal(None::<nsh_base::SliderValue>);
        let selected = computed(move || {
            let range = settings::outline_range(&read.effective(id, None).0).unwrap_or((1, 5));
            drag.get()
                .unwrap_or(nsh_base::SliderValue::Range(range.0 as f64, range.1 as f64))
        });
        let enabled = state.clone();
        let quick = |label: SharedString, value: Option<Value>| {
            let settings = settings.clone();
            let state = state.clone();
            let ready = state.clone();
            center_action(nsh_base::button())
                .min_h(px(20.0))
                .px(px(6.0))
                .rounded(px(4.0))
                .app_class(CONTROL_STATES)
                .text_color(secondary_foreground)
                .disabled(move || !ready.can_apply(root) || ready.folder_scope.get())
                .on_press(move |_: &()| {
                    if state.can_apply(root) && !state.folder_scope.get_untracked() {
                        settings.apply(id, None, value.clone());
                    }
                })
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .line_height(px(20.0))
                        .number_of_lines(1),
                )
        };
        let presets = view()
            .flex_row()
            .flex_wrap()
            .gap(px(4.))
            .mt(px(6.))
            .child(quick("H1–H6".into(), Some(serde_json::json!([1, 6]))))
            .child(quick(
                i18n::text("setting.markdown.outlineRange.reset").into(),
                None,
            ));
        return view()
            .w(px(210.))
            .max_w(relative(1.))
            .px(px(10.))
            .child(
                level_slider()
                    .min(1.)
                    .max(6.)
                    .step(1.)
                    .value(move || Some(selected.get()))
                    .accessibility_label(Some(SharedString::from(i18n::text("outline.lastLevel"))))
                    .start_accessibility_label(Some(SharedString::from(i18n::text(
                        "outline.firstLevel",
                    ))))
                    .disabled(move || !enabled.can_apply(root) || enabled.folder_scope.get())
                    .on_change(move |value: &nsh_base::SliderValue| drag.set(Some(*value)))
                    .on_change_end(move |value: &nsh_base::SliderValue| {
                        drag.set(None);
                        if state.can_apply(root) && !state.folder_scope.get() {
                            settings.apply(
                                id,
                                None,
                                Some(serde_json::json!([value.start() as u8, value.end() as u8])),
                            );
                        }
                    }),
            )
            .child(level_ticks(1, 6, move || {
                (selected.get().start() as u8, selected.get().end() as u8)
            }))
            .child(presets)
            .into_element();
    }
    if id == settings::PALETTE {
        return palette_choices(settings, state, root).into_element();
    }
    if matches!(
        id,
        settings::DEFAULT_ENCODING
            | settings::UI_ZOOM
            | settings::TAB_DISPLAY_WIDTH
            | settings::ORDERED_STYLE
            | settings::LIST_SPACING
    ) {
        return dynamic(move || {
            let scope = selected_root(&state, root);
            Some(dropdown_picker(
                id,
                settings.clone(),
                state.clone(),
                root,
                scope,
            ))
        })
        .into_element();
    }
    if let Some(field) = state.drafts.get(id) {
        let draft = field.draft;
        let input_ref = field.input;
        let selection = field.selection;
        let draft_focus = state.draft_focus;
        let transfer_pending = state.transfer_pending;
        let transfer_epoch = state.transfer_epoch;
        let composing = state.composing_input;
        cleanup(move || update_composition(composing, id, false));
        let show = settings.clone();
        let show_scope = state.clone();
        let edit_scope = state.clone();
        let watch_scope = state.clone();
        let enabled = state.clone();
        effect(move || {
            let active_root = selected_root(&watch_scope, root);
            if !transfer_pending.get_untracked()
                && draft
                    .get_untracked()
                    .is_some_and(|pending| pending.root != active_root)
            {
                draft.set(None);
            }
        });
        let tab_focused = state.tab_focused;
        let commit = Rc::new(move || {
            if state.can_apply(root) {
                commit_field(&settings, id, selected_root(&state, root).as_deref(), draft);
            }
        });
        let blur = commit.clone();
        return input()
            .element_ref(&input_ref)
            .disabled(move || !enabled.can_apply(root))
            .readonly(transfer_pending)
            .h(px(metric("field")))
            .w(px(if spec["type"] == "integer" {
                100.0
            } else {
                240.0
            }))
            .max_w(relative(1.0))
            .px(px(8.0))
            .bg(recessed_surface)
            .border(border_width)
            .border_color(quiet_control_edge)
            .rounded(px(7.0))
            .focus(input_focus)
            .label(setting_name(id))
            .value(move || {
                let active_root = selected_root(&show_scope, root);
                draft
                    .get()
                    .filter(|pending| pending.root == active_root)
                    .map(|pending| pending.text)
                    .unwrap_or_else(|| {
                        let value = show.effective(id, active_root.as_deref()).0;
                        value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_owned)
                    })
            })
            .on_change(move |value: &str| {
                if !edit_scope.can_apply(root) {
                    return;
                }
                draft.update(|pending| {
                    let draft = pending.get_or_insert_with(|| FieldDraft {
                        root: selected_root(&edit_scope, root),
                        text: String::new(),
                    });
                    draft.text = value.into();
                })
            })
            .on_focus(move |_: &()| draft_focus.set(Some(id)))
            .on_selection_change(move |value: &Selection| {
                if !transfer_pending.get_untracked() {
                    selection.set(Some((value.start, value.end)));
                }
            })
            .on_composition_change(move |event: &Composition| {
                update_composition(composing, id, event.composing)
            })
            .on_key_press(move |key: &str| {
                if key == "Escape"
                    && !transfer_pending.get_untracked()
                    && composing.get_untracked() != Some(id)
                    && draft.get_untracked().is_some()
                {
                    // Windows sends Escape before the Blur that would commit this draft.
                    draft.set(None);
                }
            })
            .on_submit(move |_: &str| commit())
            .on_blur(move |_: &()| {
                update_composition(composing, id, false);
                if transfer_pending.get_untracked() {
                    return;
                }
                let epoch = transfer_epoch.get_untracked();
                let seen = draft.get_untracked();
                let blur = blur.clone();
                spawn(async move {
                    let _ = next_frame().await;
                    if transfer_epoch.get_untracked() == epoch
                        && !tab_focused.get_untracked()
                        && draft.get_untracked() == seen
                    {
                        blur();
                    }
                });
            })
            .into_element();
    }
    segment_panel()
        .children(
            spec["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(move |option| {
                    let label = option_label(id, option);
                    let option_id = option["value"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| option["value"].to_string());
                    let caption =
                        i18n::registry_text(&format!("setting.{id}.caption.{option_id}"), label);
                    let value = option["value"].clone();
                    let selected = value.clone();
                    let apply = settings.clone();
                    let read = settings.clone();
                    let read_scope = state.clone();
                    let apply_scope = state.clone();
                    let is_selected = move || {
                        read.effective(id, selected_root(&read_scope, root).as_deref())
                            .0
                            == selected
                    };
                    choice(caption, is_selected)
                        .accessibility_label(label)
                        .disabled(apply_scope.transfer_pending)
                        .on_press(move |_: &()| {
                            if apply_scope.can_apply(root) {
                                apply.apply(
                                    id,
                                    selected_root(&apply_scope, root).as_deref(),
                                    Some(value.clone()),
                                );
                            }
                        })
                }),
        )
        .into_element()
}

fn dropdown_picker(
    id: &'static str,
    prefs: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
    scope: Option<PathBuf>,
) -> impl IntoElement {
    let definition = settings::definition(id);
    let key = |option: &'static serde_json::Value| match &option["value"] {
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Number(value) => value.to_string(),
        _ => unreachable!("dropdown registry accepts only string and numeric values"),
    };
    let options = definition["options"].as_array().unwrap();
    let read = prefs.clone();
    let read_scope = scope.clone();
    let selected = computed(move || {
        let value = read.effective(id, read_scope.as_deref()).0;
        let option = options
            .iter()
            .find(|option| option["value"] == value)
            .expect("validated dropdown value");
        SharedString::from(key(option))
    });
    let choose = Rc::new(move |choice: &str| {
        if !state.can_apply(root) {
            return;
        }
        if selected_root(&state, root) != scope {
            prefs
                .error
                .set(Some(i18n::text("settings.choiceChanged").into()));
            return;
        }
        if let Some(option) = options.iter().find(|option| key(option) == choice) {
            prefs.apply(id, scope.as_deref(), Some(option["value"].clone()));
        }
    });
    let choose_from_picker = choose.clone();
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            nsh_base::select()
                .items(
                    options
                        .iter()
                        .map(|option| {
                            nsh_base::SelectItem::new(
                                key(option),
                                option_label(id, option),
                            )
                        })
                        .collect::<Vec<_>>(),
                )
                .accessibility_label(if id == settings::DEFAULT_ENCODING {
                    i18n::text("settings.encoding")
                } else {
                    setting_name(id)
                })
                .value(move || nsh_base::SelectValue::from(selected.get()))
                .offset(px(4.0))
                .margin(px(8.0))
                .popup_class(|| {
                    Some(SharedString::from(format!(
                        "rounded-[10px] border-[{}px] border-(--chrome-edge) bg-(--glass-solid) text-(--glass-label)",
                        border_width().0
                    )))
                })
                .list_class("max-h-64 p-1")
                .item_class(
                    "min-h-7 rounded-md px-2 py-1 text-xs selected:bg-sidebar-accent selected:text-sidebar-accent-foreground focus:bg-sidebar-accent focus:text-sidebar-accent-foreground disabled:text-(--control-disabled)",
                )
                .trigger(
                    view()
                        .min_h(px(31.0))
                        .min_w(px(128.0))
                        .max_w(relative(1.0))
                        .px(px(10.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .app_class(CONTROL_STATES)
                        .rounded(px(8.0))
                        .border(border_width)
                        .border_color(quiet_control_edge)
                        .bg(recessed_surface)
                        .child(
                            text(move || {
                                let value = selected.get();
                                options
                                    .iter()
                                    .find(|option| key(option) == value.as_ref())
                                    .map(|option| option_label(id, option))
                                    .unwrap_or_default()
                            })
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(shell_glyph(CHEVRON_DOWN_ICON, 12.0)),
                )
                .on_change(move |value: &Option<SharedString>| {
                    if let Some(value) = value {
                        choose_from_picker(value);
                    }
                }),
        )
        .children(
            [
                ("utf-8-bom", "UTF-8 BOM"),
                ("gb18030", "GB18030"),
                ("utf-16le", "UTF-16 LE"),
            ]
            .into_iter()
            .filter(move |_| id == settings::DEFAULT_ENCODING)
            .map(move |(value, label)| {
                let choose = choose.clone();
                choice_control(move || selected.get().as_ref() == value)
                    .h(px(24.0))
                    .px(px(5.0))
                    .child(text(label).text_size(px(11.0)))
                    .on_press(move |_: &()| choose(value))
            }),
        )
}

pub(super) fn setting_name(id: &str) -> &'static str {
    i18n::registry_text(
        &format!("setting.{id}.name"),
        settings::definition(id)["name"].as_str().unwrap(),
    )
}

fn setting_description(id: &str) -> &'static str {
    i18n::registry_text(
        &format!("setting.{id}.description"),
        settings::definition(id)["description"].as_str().unwrap(),
    )
}

pub(super) fn option_label(id: &str, option: &'static serde_json::Value) -> &'static str {
    let fallback = match option["label"].as_str().unwrap() {
        "on" => i18n::text("common.enabled"),
        "off" => i18n::text("common.disabled"),
        label => label,
    };
    let value = option["value"].as_str().unwrap_or_default();
    i18n::registry_text(&format!("setting.{id}.option.{value}"), fallback)
}

fn group_heading(label: &'static str, logs: bool) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(logs.then(|| crate::origami_icons::glyph("settings-logs", 20.0)))
        .child(
            text(label)
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(|| color("ink-1")),
        )
}

fn category_label(category: &'static str) -> &'static str {
    match category {
        "文件夹" => i18n::text("settings.category.folder"),
        "外观" => i18n::text("settings.category.appearance"),
        "编辑器" => i18n::text("settings.category.editor"),
        "文件与恢复" => i18n::text("settings.category.files"),
        "常用" => i18n::text("settings.category.general"),
        "Markdown" => i18n::text("settings.category.markdown"),
        "快捷键" => i18n::text("settings.category.shortcuts"),
        "应用日志" => i18n::text("log.open"),
        "关于与更新" => i18n::text("settings.category.updates"),
        "窗口与标签" => i18n::text("settings.category.windows"),
        _ => category,
    }
}

fn current_description(settings: &settings::Settings, id: &str) -> String {
    if id == settings::UI_ZOOM {
        let requested = settings.effective(id, None).0.as_u64().unwrap() as f32;
        let actual = super::window_metrics::ui_scale(settings) * 100.0;
        if actual + 0.01 < requested {
            return i18n::format(
                "settings.zoomLimited",
                &[("percent", &format!("{actual:.0}"))],
            );
        }
    }
    if id == settings::MARKDOWN_VIEW {
        let key = settings
            .shortcut_hint(crate::shortcuts::MODE)
            .unwrap_or_else(|| crate::i18n::text("shortcuts.unbound").to_owned());
        crate::i18n::format("setting.markdown.defaultView.description", &[("key", &key)])
    } else {
        setting_description(id).to_owned()
    }
}

// Deferred text in a scroll view may have a cached size but no flex
// baseline when reopening a category. Compute first-line ascents once per
// UI font/scale, with the same half-leading as DirectWrite's line boxes.
#[derive(Clone, Copy, PartialEq)]
struct HeaderInsets {
    title: Points,
    icon: Points,
    reset: Points,
    key: Points,
}

fn header_insets() -> HeaderInsets {
    use nsh_core::element::{font_scale, text_metrics, tokens};
    let palette = tokens();
    let family = nsh_core::css_font_families(
        palette
            .font("font-sans")
            .map_or("system-ui", |f| f.as_ref()),
    );
    let scale = font_scale();
    let baseline = |weight: u32, size: f32, height: f32, face: &str| {
        let font = format!("{weight} {}px {face}", size * scale);
        let m = text_metrics(&font, "Hg");
        (height * scale + m.ascent.0 - m.descent.0) / 2.0
    };
    let title = baseline(500, 13.5, 20.0, &family);
    let reset = baseline(400, 12.0, 20.0, &family);
    let key = baseline(600, 10.0, 20.0, "Cascadia Mono, Consolas, monospace");
    let common = title.max(reset).max(key);
    HeaderInsets {
        title: px(common - title),
        // Anchor the fixed glyph to the scaled first line, even when the header wraps.
        icon: px(common - title + (20.0 * scale - 16.0) / 2.0),
        reset: px(common - reset),
        key: px(common - key),
    }
}

fn reset_action(
    settings: Rc<settings::Settings>,
    id: &'static str,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> nsh_base::ButtonElement {
    let name = setting_name(id);
    center_action(nsh_base::button())
        .min_h(px(16.0))
        .px(px(4.0))
        .rounded(px(4.0))
        .app_class(CONTROL_STATES)
        .text_color(secondary_foreground)
        .accessibility_label(i18n::format("settings.resetSetting", &[("name", &name)]))
        .disabled(state.transfer_pending)
        .on_press(move |_: &()| {
            if state.can_apply(root)
                && settings.apply(id, selected_root(&state, root).as_deref(), None)
                && let Some(field) = state.drafts.get(id)
            {
                field.draft.set(None);
            }
        })
        .child(
            text(i18n::text("settings.resetThis"))
                .text_size(px(12.0))
                .line_height(px(20.0)),
        )
}

pub(super) const APPEARANCE_RESET_LABEL: &str = "恢复默认（柔光缎带 · 跟随系统）";

fn reset_appearance_action(
    settings: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .min_h(px(25.0))
        .px(px(7.0))
        .flex_row()
        .gap(px(4.0))
        .rounded(px(5.0))
        .app_class(CONTROL_STATES)
        .text_color(secondary_foreground)
        .accessibility_label(i18n::registry_text(
            "settings.resetAppearance",
            APPEARANCE_RESET_LABEL,
        ))
        .disabled(state.transfer_pending)
        .on_press(move |_: &()| {
            if state.can_apply(root) && selected_root(&state, root).is_none() {
                settings.reset_appearance();
            }
        })
        .child(crate::origami_icons::glyph("restore-draft", 14.0))
        .child(
            text(i18n::registry_text(
                "settings.resetAppearance",
                APPEARANCE_RESET_LABEL,
            ))
            .text_size(px(11.0)),
        )
}

fn row(
    settings: Rc<settings::Settings>,
    id: &'static str,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
    narrow: Signal<bool>,
    show_key: bool,
    insets: Memo<HeaderInsets>,
) -> impl IntoElement {
    let scope = state.clone();
    let can_edit =
        computed(move || settings::folder_supported(id) || selected_root(&scope, root).is_none());
    let inline_reset = !matches!(id, settings::THEME | settings::PALETTE);
    let palette_row = id == settings::PALETTE;
    let description_settings = settings.clone();
    let reset = settings.clone();
    let reset_scope = state.clone();
    let control_width = match id {
        settings::PALETTE => PALETTE_OPTIONS_WIDTH,
        settings::DEFAULT_ENCODING => 344.0,
        settings::AUTO_SAVE => 280.0,
        _ => 240.0,
    };
    view()
        .w_full()
        .py(px(14.0))
        .test_id("texzi.settings.row")
        .border_b(border_width)
        .border_color(quiet_divider_color)
        .flex_row()
        .gap(move || px(if narrow.get() { 10.0 } else { 24.0 }))
        .items_start()
        .justify_between()
        .when(state.target.get() == Some(id), |row| {
            row.element_ref(&state.field)
                .focusable(true)
                .role(AccessibilityRole::Group)
                .label(setting_name(id))
                .app_class("focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring")
        })
        .style_when(move || palette_row || narrow.get(), |style| style.flex_col())
        .style_when(move || inline_reset && !narrow.get(), |style| {
            style.min_h(px(75.0))
        })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .max_w(px(480.0))
                .style_when(move || palette_row || narrow.get(), |style| style.flex_none().basis(auto()).w_full())
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_start()
                        .gap(px(8.0))
                        .child((id == settings::THEME).then(|| crate::origami_icons::theme_switch_glyph(16.0).mt(move || insets.get().icon)))
                        .child((id == settings::UI_LANGUAGE).then(|| crate::origami_icons::glyph("ui-language", 16.0).mt(move || insets.get().icon)))
                        .child(
                            text(setting_name(id))
                                .mt(move || insets.get().title)
                                .max_w(relative(1.0))
                                .text_size(px(13.5))
                                .line_height(px(20.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(|| color("ink-1")),
                        )
                        .child(when(show_key, move || {
                            text(id)
                                .mt(move || insets.get().key)
                                .line_height(px(20.0))
                                .text_size(px(10.0))
                                .font_family("Cascadia Mono, Consolas, monospace")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(|| color("syn-kw"))
                        }))
                        .child(when(
                            move || inline_reset && can_edit.get(),
                            move || reset_action(reset.clone(), id, reset_scope.clone(), root).mt(move || insets.get().reset),
                        )),
                )
                .child(
                    text(move || current_description(&description_settings, id))
                        .pl(px(if matches!(id, settings::THEME | settings::UI_LANGUAGE) { 24.0 } else { 0.0 }))
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(|| color("ink-2")),
                )
        )
        .child(
            when(
                move || !can_edit.get(),
                || {
                    text(i18n::text("settings.userOnly"))
                        .text_size(px(12.0))
                        .text_color(secondary_foreground)
                },
            )
            .otherwise(move || {
                view()
                    .gap(px(6.0))
                    .w(px(control_width))
                    .max_w(relative(1.0))
                    .flex_shrink_0()
                    .items_end()
                    .style_when(move || palette_row || narrow.get(), |style| style.items_start())
                    .child(control(settings.clone(), id, state.clone(), root))
                    .child(palette_row.then(|| reset_appearance_action(settings.clone(), state.clone(), root)))
            }),
        )
}

pub(super) fn content(
    settings: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
    narrow: Signal<bool>,
    shell: Option<Rc<super::Shell>>,
) -> impl IntoElement {
    let composing = state.composing_input;
    let retired = state.clone();
    cleanup(move || {
        update_composition(composing, SEARCH_INPUT, false);
        retired.cancel_recording();
        retired.clear_handoff_drafts();
    });
    crate::i18n::chrome(move || {
        localized_content(settings.clone(), state.clone(), root, narrow, shell.clone())
    })
}

fn localized_content(
    settings: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
    narrow: Signal<bool>,
    shell: Option<Rc<super::Shell>>,
) -> impl IntoElement {
    let query = state.query;
    let target = state.target;
    let composing = state.composing_input;
    let transfer_pending = state.transfer_pending;
    let notice = settings.error;
    let rows = state.clone();
    let search = state.clone();
    let term = computed(move || query.with(|query| query.trim().to_lowercase()));
    let log_section = state.section;
    let has_history = shell.is_some();
    let user_scope = state.folder_scope;
    let search_preferences = computed(move || {
        let term = term.get();
        has_history
            && !user_scope.get()
            && log_section.get() != "快捷键"
            && !term.is_empty()
            && [
                "偏好迁移",
                "导入偏好",
                "导出偏好",
                "恢复备份",
                "personal preferences",
                "import preferences",
                "export preferences",
                "restore backup",
            ]
            .iter()
            .any(|label| label.contains(&term))
    });
    let search_folders = computed(move || {
        let term = term.get();
        has_history
            && log_section.get() != "快捷键"
            && !term.is_empty()
            && [
                "文件夹",
                "排除 glob 规则",
                "最大扫描文件数",
                "folder",
                "exclude globs",
                "maximum files to scan",
                "maxscanfiles",
                "excludeglobs",
            ]
            .iter()
            .any(|label| label.contains(&term))
    });
    let search_log = computed(move || {
        let term = term.get();
        has_history
            && log_section.get() != "快捷键"
            && !term.is_empty()
            && ("应用日志".contains(&term) || "application log".contains(&term))
    });
    let binding_settings = settings.clone();
    let results = computed(move || matching_rows(&search, &binding_settings, &term.get()));
    let recorder = state.clone();
    let search_recorder = state.clone();
    effect(move || {
        recorder.query.get();
        recorder.section.get();
        recorder.transfer_pending.get();
        recorder.cancel_recording();
    });
    let section = state.section;
    let show_explorer = computed(move || {
        section.get() == "窗口与标签" && term.with(String::is_empty) && target.get().is_none()
    });
    // On short clients keep the live search and category navigation.
    // Suppress the two duplicate headings before they consume the viewport.
    let metrics = settings.clone();
    let short = computed(move || {
        super::window_metrics::responsive_client_height()
            .is_some_and(|height| height / super::window_metrics::ui_scale(&metrics) < 410.0)
    });
    let retry_settings = settings.clone();
    let retry_scope = state.clone();
    let scroll_y = state.scroll_y;
    let draft_focus = state.draft_focus;
    let search_selection = state.search_selection;
    let viewport_laid_out = state.viewport_laid_out;
    // Borrow the outline width + offset from the page gutters. Keep the
    // content and vertical scroll coordinates unchanged inside the clip.
    let insets = computed(header_insets);
    let focus_gutter = px(4.0);
    let page = scroll()
        .mx(px(-focus_gutter.0))
        .test_id("texzi.settings.scroll")
        .element_ref(&state.viewport)
        .content_offset(point(px(0.0), px(scroll_y.get_untracked())))
        .on_layout(move |bounds: &Bounds<Points>| {
            viewport_laid_out.set(bounds.size.width.0 > 0.0 && bounds.size.height.0 > 0.0);
        })
        .on_scroll(move |event: &ScrollEvent| {
            let y = event.offset.y.0;
            if y.is_finite() && y >= 0.0 && scroll_y.get_untracked() != y {
                scroll_y.set(y);
            }
        });
    view()
        .size_full()
        .min_h(px(0.0))
        .items_center()
        .style_when(transfer_pending, |style| {
            style.pointer_events(PointerEvents::None)
        })
        .child(
            view()
                .w_full()
                .max_w(px(1040.0))
                .flex_1()
                .min_h(px(0.0))
                .px(move || px(if narrow.get() { 12.0 } else { 34.0 }))
                .pt(move || {
                    px(if short.get() {
                        4.0
                    } else if narrow.get() {
                        12.0
                    } else {
                        22.0
                    })
                })
                .pb(move || {
                    px(if short.get() {
                        4.0
                    } else if narrow.get() {
                        12.0
                    } else {
                        32.0
                    })
                })
                .child(
                    view()
                        .pb(move || px(if short.get() { 4.0_f32 } else { 10.0_f32 }))
                        .border_b(border_width)
                        .border_color(quiet_divider_color)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .style_when(move || narrow.get(), |style| style.flex_col().items_start())
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .flex_shrink_0()
                                .max_w(relative(1.0))
                                .items_center()
                                .gap(px(14.0))
                                .style_when(short, |style| style.hidden())
                                .child(
                                    text(i18n::text("common.settings"))
                                        .text_size(px(20.0))
                                        .line_height(px(28.0))
                                        .font_weight(FontWeight::SEMIBOLD),
                                ),
                        )
                        .child(
                            view()
                                .w(px(280.0))
                                .min_w(px(0.0))
                                .max_w(relative(1.0))
                                .h(px(metric("field")))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .px(px(10.0))
                                .rounded(px(9.0))
                                .bg(recessed_surface)
                                .style_when(move || narrow.get(), |style| style.w_full())
                                .focus_within(input_focus)
                                .child(shell_glyph(SEARCH_ICON, 14.0))
                                .child(
                                    input()
                                        .element_ref(&state.search)
                                        .auto_focus(!transfer_pending.get_untracked())
                                        .disabled(transfer_pending)
                                        .readonly(transfer_pending)
                                        .label(i18n::text("settings.search"))
                                        .placeholder(i18n::text("settings.searchHint"))
                                        .h_full()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(12.5))
                                        .value(move || query.get())
                                        .on_composition_change(move |event: &Composition| {
                                            update_composition(
                                                composing,
                                                SEARCH_INPUT,
                                                event.composing,
                                            )
                                        })
                                        .on_blur(move |_: &()| {
                                            update_composition(composing, SEARCH_INPUT, false)
                                        })
                                        .on_change(move |value: &str| {
                                            if !transfer_pending.get_untracked() {
                                                target.set(None);
                                                query.set(value.into());
                                            }
                                        })
                                        .on_focus(move |_: &()| {
                                            if !transfer_pending.get_untracked() {
                                                search_recorder.cancel_recording();
                                                draft_focus.set(None);
                                            }
                                        })
                                        .on_selection_change(move |value: &Selection| {
                                            if !transfer_pending.get_untracked() {
                                                search_selection
                                                    .set(Some((value.start, value.end)));
                                            }
                                        }),
                                )
                                .child(when(
                                    move || !term.get().is_empty(),
                                    move || {
                                        view()
                                            .flex_shrink_0()
                                            .px(px(7.0))
                                            .rounded_full()
                                            .bg(|| color("celadon-soft"))
                                            .border(border_width)
                                            .border_color(quiet_control_edge)
                                            .child(
                                                text(move || {
                                                    results.with(|results| {
                                                        i18n::format(
                                                            "settings.matches",
                                                            &[(
                                                                "count",
                                                                &(results.len()
                                                                    + usize::from(
                                                                        search_preferences.get(),
                                                                    )
                                                                    + usize::from(
                                                                        search_folders.get(),
                                                                    )
                                                                    + usize::from(
                                                                        search_log.get(),
                                                                    )),
                                                            )],
                                                        )
                                                    })
                                                })
                                                .text_color(|| color("success-fg"))
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .tabular_nums(),
                                            )
                                    },
                                )),
                        ),
                )
                .child(when(
                    move || notice.get().is_some(),
                    move || {
                        text(move || notice.get().unwrap_or_default())
                            .text_color(|| color("error-fg"))
                    },
                ))
                .child(dynamic(move || {
                    let scope = selected_root(&retry_scope, root);
                    let pending = retry_settings.pending_for_scope(scope.as_deref());
                    (!pending.is_empty()).then(|| {
                        view().flex_row().flex_wrap().gap(px(6.0)).children(
                            pending.into_iter().map(|entry| {
                                let settings = retry_settings.clone();
                                let state = retry_scope.clone();
                                let label = entry.label();
                                center_action(nsh_base::button())
                                    .child(text(label))
                                    .on_press(move |_: &()| {
                                        if state.can_apply(root) {
                                            settings.retry(
                                                &entry,
                                                selected_root(&state, root).as_deref(),
                                            );
                                        }
                                    })
                            }),
                        )
                    })
                }))
                .child(
                    // This sibling reserves the entire sticky strip once. The scroll
                    // viewport starts below it, including on restored offsets.
                    view()
                        .w_full()
                        .h(px(50.0))
                        .flex_shrink_0()
                        .test_id("texzi.settings.heading")
                        .style_when(short, |style| style.hidden())
                        .justify_center()
                        .bg(|| {
                            let paper = color("paper");
                            if nsh_core::element::tokens().number("shell-wash") == Some(1.0) {
                                AdaptiveColor::new(paper.light.alpha(0.86), paper.dark.alpha(0.88))
                            } else {
                                paper
                            }
                        })
                        .style_when(
                            || nsh_core::element::tokens().number("workbench-mica") == Some(1.0),
                            |style| style.backdrop_blur(px(14.0)),
                        )
                        .border_b(|| px(1.0))
                        .border_color(quiet_divider_color)
                        .child(dynamic(move || {
                            let category = section.get();
                            let filtered = !term.get().is_empty();
                            group_heading(
                                if filtered {
                                    i18n::text("settings.search")
                                } else {
                                    category_label(category)
                                },
                                !filtered && category == "应用日志",
                            )
                            .into_element()
                        })),
                )
                .child(
                    page.flex_1()
                        .min_h(px(0.0))
                        .child(view().px(focus_gutter).child(dynamic(move || {
                            let term = term.get();
                            let results = results.get();
                            let category = section.get();
                            let preferences = if term.is_empty() {
                                shell.is_some() && category == "常用" && !rows.folder_scope.get()
                            } else {
                                search_preferences.get()
                            };
                            let writing = shell.is_some()
                                && if term.is_empty() {
                                    category == "窗口与标签"
                                } else {
                                    [
                                        "写作模式",
                                        "打字机模式",
                                        "聚光灯模式",
                                        "禅模式",
                                        "writing modes",
                                        "typewriter mode",
                                        "spotlight mode",
                                        "zen mode",
                                    ]
                                    .iter()
                                    .any(|label| label.contains(&term))
                                };
                            let updates = shell.is_some()
                                && if term.is_empty() {
                                    category == "关于与更新"
                                } else {
                                    "关于与更新".contains(&term)
                                        || "检查更新".contains(&term)
                                        || "check for updates".contains(&term)
                                        || "about & updates".contains(&term)
                                };
                            let folders = shell.is_some()
                                && if term.is_empty() {
                                    category == "文件夹"
                                } else {
                                    search_folders.get()
                                };
                            let logs = shell.is_some()
                                && if term.is_empty() {
                                    category == "应用日志"
                                } else {
                                    search_log.get()
                                };
                            let blitz = matches!(results, SettingsRows::Bindings(_))
                                && (term.is_empty()
                                    || [
                                        setting_name(settings::BLITZ_SHORTCUT),
                                        settings::BLITZ_SHORTCUT,
                                        "ctrl+win+b",
                                    ]
                                    .iter()
                                    .any(|label| label.to_lowercase().contains(&term)));
                            if results.len() == 0
                                && !show_explorer.get()
                                && !preferences
                                && !writing
                                && !updates
                                && !logs
                                && !folders
                                && !blitz
                            {
                                return if term.is_empty() {
                                    text(i18n::text("settings.emptyCategory"))
                                        .text_color(secondary_foreground)
                                        .into_element()
                                } else {
                                    no_results(term, query, transfer_pending)
                                };
                            }
                            if let SettingsRows::Bindings(indices) = results {
                                let mut items = view().gap(px(6.0));
                                if blitz {
                                    items = items.child(row(
                                        settings.clone(),
                                        settings::BLITZ_SHORTCUT,
                                        rows.clone(),
                                        root,
                                        narrow,
                                        !term.is_empty(),
                                        insets,
                                    ));
                                    if let Some(shell) = &shell {
                                        let blitz = shell.blitz.clone();
                                        #[cfg(windows)]
                                        {
                                            items = items
                                                .child(win_b_card::WinBRecoveryCard::element(()));
                                            items = items.child(dynamic(move || {
                                                let (label, tone) =
                                                    blitz.shortcut_registration_message();
                                                text(label).text_color(move || color(tone))
                                            }));
                                        }
                                        #[cfg(not(windows))]
                                        {
                                            items = items.child(when(
                                                move || blitz.shortcut_available() == Some(false),
                                                || {
                                                    text(crate::i18n::text(
                                                        "settings.notRegistered",
                                                    ))
                                                    .text_color(|| color("warning-fg"))
                                                },
                                            ));
                                        }
                                    }
                                }
                                items = items.child(shortcut_editor::rows(
                                    rows.clone(),
                                    settings.clone(),
                                    indices,
                                    narrow,
                                ));
                                return items.into_element();
                            }
                            let SettingsRows::Fields(selected) = results else {
                                unreachable!()
                            };
                            let mut list = view();
                            // Keep the full set together on every page that used to show only
                            // one of the three fonts. Search and direct links stay filtered.
                            let mut fields = selected;
                            let fonts = term.is_empty()
                                && fields.iter().any(|id| font_picker::IDS.contains(id));
                            if fonts {
                                fields.retain(|id| !font_picker::IDS.contains(id));
                            }
                            let font_group = |mut list: View| {
                                list =
                                    list.child(group_heading(i18n::text("settings.fonts"), false));
                                for id in font_picker::IDS {
                                    list = list.child(row(
                                        settings.clone(),
                                        id,
                                        rows.clone(),
                                        root,
                                        narrow,
                                        false,
                                        insets,
                                    ));
                                }
                                list = list.child(font_picker::preview(
                                    settings.clone(),
                                    rows.clone(),
                                    root,
                                ));
                                list
                            };
                            let fonts_first = rows.section.get() == "编辑器";
                            if fonts && fonts_first {
                                list = font_group(list);
                            }
                            for id in fields {
                                list = list.child(row(
                                    settings.clone(),
                                    id,
                                    rows.clone(),
                                    root,
                                    narrow,
                                    !term.is_empty(),
                                    insets,
                                ));
                            }
                            if fonts && !fonts_first {
                                list = font_group(list);
                            }
                            if let Some(shell) = &shell {
                                if preferences {
                                    list = list.child(preferences::panel(shell, rows.clone()));
                                }
                                if folders {
                                    list = list.child(folder_rules::panel(shell, rows.clone()));
                                }
                                if logs {
                                    list = list.child(super::notifications::log::panel(
                                        shell.notifications.clone(),
                                    ));
                                }
                                if writing {
                                    list = list
                                        .child(super::writing_modes::settings_card(shell.clone()));
                                }
                                if updates {
                                    list = list.child(super::updates::card(shell.clone()));
                                }
                            }
                            list.child(
                                show_explorer
                                    .get()
                                    .then(|| explorer_card::ExplorerMenuCard::element(())),
                            )
                            .into_element()
                        }))),
                ),
        )
}

#[derive(Clone, PartialEq)]
enum SettingsRows {
    Fields(Vec<&'static str>),
    Bindings(Vec<shortcut_editor::Row>),
}

impl SettingsRows {
    fn len(&self) -> usize {
        match self {
            Self::Fields(fields) => fields.len(),
            Self::Bindings(bindings) => bindings.len(),
        }
    }
}

fn matching_rows(state: &SettingsView, settings: &settings::Settings, term: &str) -> SettingsRows {
    if let Some(id) = state.target.get()
        && !term.is_empty()
    {
        return SettingsRows::Fields(vec![id]);
    }
    let category = state.section.get();
    if category == "快捷键" {
        return SettingsRows::Bindings(shortcut_editor::matching(settings, term));
    }
    SettingsRows::Fields(
        settings::ENABLED
            .iter()
            .copied()
            .filter(|id| {
                let spec = settings::definition(id);
                if term.is_empty() {
                    return if category == "常用" {
                        COMMON.contains(id)
                    } else {
                        spec["category"] == category
                    };
                }
                let description = if *id == settings::AUTO_SAVE {
                    spec["description"].as_str().unwrap().to_owned()
                } else {
                    current_description(settings, id)
                };
                [
                    *id,
                    setting_name(id),
                    spec["name"].as_str().unwrap(),
                    spec["description"].as_str().unwrap(),
                    &description,
                ]
                .iter()
                .any(|part| part.to_lowercase().contains(term))
            })
            .collect(),
    )
}

fn no_results(term: String, query: Signal<String>, pending: Signal<bool>) -> AnyElement {
    view()
        .gap(px(8.0))
        .items_start()
        .child(text(i18n::format(
            "settings.noMatches",
            &[("query", &term)],
        )))
        .child(
            center_action(nsh_base::button())
                .disabled(pending)
                .on_press(move |_: &()| {
                    if !pending.get_untracked() {
                        query.set(String::new());
                    }
                })
                .child(text(i18n::text("settings.clearSearch"))),
        )
        .into_element()
}

#[cfg(test)]
#[path = "settings_view/baseline_tests.rs"]
mod baseline_tests;

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static TRANSFERRED_SETTINGS: std::cell::RefCell<Option<(Rc<settings::Settings>, Rc<SettingsView>)>> = const { std::cell::RefCell::new(None) };
    }

    #[derive(Clone, PartialEq, Props)]
    struct SettingsHandoffProps {
        workspace: Option<String>,
    }

    #[component]
    fn SettingsHandoffFixture(props: SettingsHandoffProps) -> impl IntoElement {
        let workspace = props.workspace.map(PathBuf::from);
        let from = SettingsView::new();
        from.folder_scope.set(workspace.is_some());
        from.scroll_y.set(92.0);
        from.draft_focus.set(Some(settings::FONT_SIZE));
        from.drafts[settings::FONT_SIZE].selection.set(Some((1, 2)));
        from.drafts[settings::FONT_SIZE].draft.set(Some(FieldDraft {
            root: workspace.clone(),
            text: "23".into(),
        }));
        assert!(!from.drafts.contains_key(settings::BLITZ_SHORTCUT));
        let (before, scope) = from.handoff(workspace.as_deref()).unwrap();
        assert_eq!(scope, workspace);
        let wire = serde_json::to_vec(&before).unwrap();
        let received: Handoff = serde_json::from_slice(&wire).unwrap();
        let to = Rc::new(SettingsView::new());
        to.set_transfer_pending(true);
        if workspace.is_some() {
            assert!(!to.receive_handoff(&received, None));
        }
        assert!(to.receive_handoff(&received, workspace.as_deref()));
        assert!(
            to.handoff(workspace.as_deref())
                .is_ok_and(|state| state == (before.clone(), workspace.clone()))
        );
        assert!(!to.handoff_mounted());

        let mut invalid = received;
        let unsupported = if workspace.is_some() {
            settings::BLITZ_SHORTCUT
        } else {
            settings::DEFAULT_ENCODING
        };
        invalid
            .drafts
            .insert(unsupported.into(), "invalid scope".into());
        assert!(!to.receive_handoff(&invalid, workspace.as_deref()));
        assert!(
            to.handoff(workspace.as_deref())
                .is_ok_and(|state| state == (before, workspace.clone()))
        );
        from.drafts[settings::FONT_SIZE].draft.set(Some(FieldDraft {
            root: Some(PathBuf::from(r"C:\texzi-test\different-workspace")),
            text: "24".into(),
        }));
        assert!(from.handoff(workspace.as_deref()).is_err());
        assert_eq!(
            from.drafts[settings::FONT_SIZE].draft.get().unwrap().text,
            "24"
        );

        let preferences = Rc::new(settings::Settings::new());
        if let Some(scope) = workspace.as_deref() {
            assert!(preferences.apply(settings::FONT_SIZE, Some(scope), Some(20.into())));
        }
        TRANSFERRED_SETTINGS.set(Some((preferences.clone(), to.clone())));
        content(preferences, to, signal(workspace), signal(false), None)
    }

    fn check_settings_handoff_mount(workspace: Option<PathBuf>) {
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{
            ApproxTextEngine, Command, Core, MountItem,
            element::{Environment, Root},
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let window = size(px(840.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            window,
            os: nsh_core::platform::Os::Windows,
            ..Default::default()
        });
        let fixture_scope = workspace
            .as_deref()
            .map(|path| path.to_str().expect("UTF-8 test workspace").to_owned());
        core.mount_root(&Root::new::<SettingsHandoffFixture>(move || {
            SettingsHandoffProps {
                workspace: fixture_scope.clone(),
            }
        }));
        let mut items = Vec::new();
        settle_layout(&mut core, |item| items.push(item));
        let (preferences, view) = TRANSFERRED_SETTINGS.with(|value| value.take().unwrap());
        let state = view.clone();
        let (viewport, field) = inspect(&mut core, move || {
            assert!(state.handoff_mounted());
            (
                state.viewport.node().unwrap(),
                state.drafts[settings::FONT_SIZE].input.node().unwrap(),
            )
        });
        assert!(items.iter().any(|item| matches!(item, MountItem::Command {
            id, command: Command::ScrollTo { y, animated: false, .. }
        } if *id == viewport && *y == px(92.0))));
        assert!(
            items
                .iter()
                .any(|item| matches!(item, MountItem::InputValue { id, text, .. }
            if *id == field && text == "23"))
        );
        assert!(
            items
                .iter()
                .any(|item| matches!(item, MountItem::ViewProps { id, props }
            if *id == field && props.accessibility.state.disabled))
        );

        let state = view.clone();
        let scope = workspace.clone();
        let prefs = preferences.clone();
        inspect(&mut core, move || {
            state.commit_font_size(&prefs, signal(scope.clone()));
            assert_eq!(
                prefs.effective(settings::FONT_SIZE, None).0,
                Value::from(16)
            );
            assert_eq!(
                prefs.effective(settings::FONT_SIZE, scope.as_deref()).0,
                Value::from(if scope.is_some() { 20 } else { 16 })
            );
            assert_eq!(
                state.drafts[settings::FONT_SIZE].draft.get().unwrap(),
                FieldDraft {
                    root: scope,
                    text: "23".into()
                }
            );
            state.set_transfer_pending(false);
            state.focus_after_handoff();
        });
        items.clear();
        settle_layout(&mut core, |item| items.push(item));
        assert!(items.iter().any(|item| matches!(item, MountItem::Command { id, command: Command::Focus } if *id == field)));
        assert!(items.iter().any(|item| matches!(item, MountItem::Command {
            id, command: Command::SetSelection { start: 1, end: 2 }
        } if *id == field)));
        if let Some(scope) = workspace {
            inspect(&mut core, move || {
                // Losing the workspace never turns its draft into a user write.
                view.commit_font_size(&preferences, signal(None));
                assert_eq!(
                    preferences.effective(settings::FONT_SIZE, None).0,
                    Value::from(16)
                );
                assert!(view.drafts[settings::FONT_SIZE].draft.get().is_some());
                view.commit_font_size(&preferences, signal(Some(scope.clone())));
                assert_eq!(
                    preferences.effective(settings::FONT_SIZE, Some(&scope)).0,
                    Value::from(23)
                );
                assert_eq!(
                    preferences.effective(settings::FONT_SIZE, None).0,
                    Value::from(16)
                );
                assert!(view.drafts[settings::FONT_SIZE].draft.get().is_none());
            });
        }
    }

    #[test]
    fn a_settings_handoff_mounts_its_drafts_scroll_and_caret_without_applying_them() {
        check_settings_handoff_mount(None);
    }

    #[test]
    fn a_workspace_settings_handoff_restores_the_draft_and_commits_only_to_its_folder() {
        check_settings_handoff_mount(Some(PathBuf::from(r"C:\texzi-test\workspace-draft")));
    }

    #[derive(Clone, PartialEq, Props)]
    struct SettingsEscapeProps {
        path: String,
    }

    #[component]
    fn SettingsEscapeFixture(props: SettingsEscapeProps) -> impl IntoElement {
        let preferences = Rc::new(settings::Settings::update_fixture(PathBuf::from(
            props.path,
        )));
        let view = Rc::new(SettingsView::new());
        TRANSFERRED_SETTINGS.set(Some((preferences.clone(), view.clone())));
        control(preferences, settings::FONT_SIZE, view, signal(None))
    }

    #[component]
    fn OutlineRangeFixture() -> impl IntoElement {
        let preferences = Rc::new(settings::Settings::new());
        let state = Rc::new(SettingsView::new());
        TRANSFERRED_SETTINGS.set(Some((preferences.clone(), state.clone())));
        control(preferences, settings::OUTLINE_RANGE, state, signal(None))
    }

    #[test]
    fn outline_range_thumbs_adjust_independently_in_the_narrow_control() {
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{
            ApproxTextEngine, Core, EventKind, EventPayload, MountItem, PayloadValue, Size,
            element::Root,
        };
        for dark in [false, true] {
            let mut core = Core::new(ApproxTextEngine, Size::new(px(178.), px(120.)));
            core.set_tokens(crate::origami::initial_tokens());
            core.set_environment(nsh_core::element::Environment {
                dark,
                window: Size::new(px(178.), px(120.)),
                ..Default::default()
            });
            let mut parents = BTreeMap::new();
            let mut fills = BTreeMap::new();
            core.mount_root(&Root::new::<OutlineRangeFixture>(|| ()));
            let mut labels = BTreeMap::new();
            settle_layout(&mut core, |item| match item {
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(child, parent);
                }
                MountItem::ViewStyle { id, style } => {
                    fills.insert(id, style.background_color);
                }
                MountItem::ViewProps { id, props }
                    if props.accessibility.role == AccessibilityRole::Adjustable =>
                {
                    if let Some(label) = props.accessibility.label {
                        labels.insert(label.to_string(), id);
                    }
                }
                MountItem::AccessibilityLabel {
                    id,
                    label: Some(label),
                } => {
                    labels.insert(label.to_string(), id);
                }
                _ => {}
            });
            let (prefs, _) = TRANSFERRED_SETTINGS.take().unwrap();
            for (label, action, expected) in [
                ("大纲起始层级", "increment", (2, 5)),
                ("大纲末尾层级", "decrement", (2, 4)),
            ] {
                let thumb = labels[label];
                let bounds = core.measure(thumb).unwrap();
                let rail = parents[&thumb];
                let track = parents[&rail];
                assert!(bounds.frame.size.width.0 >= 14. && bounds.frame.size.height.0 >= 14.);
                assert!(core.measure(track).unwrap().frame.size.height.0 >= 22.);
                let bar = core.measure(rail).unwrap();
                assert!(bar.frame.size.width.0 > 100. && bar.frame.size.height.0 >= 4.);
                assert_ne!(fills[&rail].0 & 255, 0);
                assert_ne!(fills[&thumb].0 & 255, 0);
                assert_ne!(fills[&thumb], fills[&rail]);
                assert!(parents.iter().any(|(id, parent)| {
                    *parent == rail
                        && !labels.values().any(|label| label == id)
                        && fills
                            .get(id)
                            .is_some_and(|fill| fill.0 & 255 != 0 && *fill != fills[&rail])
                        && core
                            .measure(*id)
                            .is_some_and(|b| b.frame.size.width.0 > 30.)
                }));
                assert!(
                    bounds.page.x.0 >= 0. && bounds.page.x.0 + bounds.frame.size.width.0 <= 178.
                );
                assert!(core.component_event(
                    thumb,
                    EventKind::AccessibilityAction,
                    &EventPayload::Map(vec![("actionName", PayloadValue::Str(action.into()))])
                ));
                settle_layout(&mut core, |_| {});
                let read = prefs.clone();
                assert_eq!(
                    inspect(&mut core, move || settings::outline_range(
                        &read.effective(settings::OUTLINE_RANGE, None).0
                    )),
                    Some(expected)
                );
            }
            use nsh_core::{
                PointerType, ROOT_ID, TouchEvent, TouchPhase, TouchPoint, keymap::Keystroke,
            };
            for (label, step, key, moved) in [
                ("大纲起始层级", -1., "right", (1, 4)),
                ("大纲末尾层级", 1., "left", (2, 5)),
            ] {
                let thumb = labels[label];
                let rail = core.measure(parents[&thumb]).unwrap();
                let origin = core.measure(thumb).unwrap().page;
                let width = rail.frame.size.width.0;
                for (phase, timestamp) in [
                    (TouchPhase::Start, 0.),
                    (TouchPhase::Move, 16.),
                    (TouchPhase::End, 32.),
                ] {
                    let mut page = origin;
                    if phase != TouchPhase::Start {
                        page.x = px(page.x.0 + step * width / 5.);
                    }
                    core.component_event(
                        ROOT_ID,
                        EventKind::Touch,
                        &EventPayload::Touch(Box::new(TouchEvent {
                            phase,
                            timestamp,
                            points: vec![TouchPoint {
                                id: 1,
                                target: thumb,
                                path: vec![thumb],
                                page,
                                location: page,
                                changed: true,
                                pointer_type: PointerType::Mouse,
                                pressure: 0.5,
                                tilt_x: 0.,
                                tilt_y: 0.,
                            }],
                            modifiers: Default::default(),
                            activated: None,
                        })),
                    );
                    settle_layout(&mut core, |_| {});
                }
                let read = prefs.clone();
                assert_eq!(
                    inspect(&mut core, move || settings::outline_range(
                        &read.effective(settings::OUTLINE_RANGE, None).0
                    )),
                    Some(moved),
                    "{label} drag"
                );
                assert!(core.component_event(thumb, EventKind::Focus, &EventPayload::None));
                let mut keys = None;
                settle_layout(&mut core, |item| {
                    if let MountItem::Keymap(map) = item {
                        keys = Some(map)
                    }
                });
                let binding = keys
                    .unwrap()
                    .find(Keystroke::parse_with(key, false).unwrap(), false, false)
                    .fired()
                    .unwrap();
                assert!(core.component_event(
                    ROOT_ID,
                    EventKind::KeyCommand,
                    &EventPayload::Value(PayloadValue::Number(binding as f64))
                ));
                settle_layout(&mut core, |_| {});
                let read = prefs.clone();
                assert_eq!(
                    inspect(&mut core, move || settings::outline_range(
                        &read.effective(settings::OUTLINE_RANGE, None).0
                    )),
                    Some((2, 4)),
                    "{label} key"
                );
                assert!(core.component_event(thumb, EventKind::Blur, &EventPayload::None));
                settle_layout(&mut core, |_| {});
            }
        }
    }

    #[test]
    fn escape_cancels_a_mounted_number_draft_before_its_native_blur() {
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{
            ApproxTextEngine, Core, EventKind, EventPayload, MountItem, PayloadValue,
            element::{Environment, Root},
        };
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };

        let run = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("texzi-settings-escape-{run}"));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let original: &[u8] = br#"{"version":1,"user":{"editor.fontSize":16},"folders":{}}"#;
        fs::write(&path, original).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let window = size(px(400.0), px(200.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            window,
            os: nsh_core::platform::Os::Windows,
            ..Default::default()
        });
        let props = SettingsEscapeProps {
            path: path.to_str().unwrap().into(),
        };
        core.mount_root(&Root::new::<SettingsEscapeFixture>(move || props.clone()));
        settle_layout(&mut core, |_| {});
        let (preferences, view) = TRANSFERRED_SETTINGS.take().unwrap();
        let draft = view.drafts[settings::FONT_SIZE].draft;
        let field = inspect(&mut core, move || {
            view.drafts[settings::FONT_SIZE].input.node().unwrap()
        });
        let path_for_peer = path.clone();
        let peer = inspect(&mut core, move || {
            Rc::new(settings::Settings::update_fixture(path_for_peer))
        });
        let read_sizes = move |core: &mut Core<ApproxTextEngine>| {
            let (preferences, peer) = (preferences.clone(), peer.clone());
            inspect(core, move || {
                peer.refresh();
                [preferences, peer].map(|prefs| prefs.effective(settings::FONT_SIZE, None).0)
            })
        };
        let value = |text: &str, count| EventPayload::Text {
            text: text.into(),
            count,
        };

        assert!(core.component_event(field, EventKind::ChangeText, &value("24", 1)));
        for composing in [true, false] {
            // The first Escape during composition only ends IME composition.
            assert!(core.component_event(
                field,
                EventKind::CompositionChange,
                &EventPayload::Map(vec![("composing", PayloadValue::Bool(composing))])
            ));
        }
        settle_layout(&mut core, |_| {});
        assert_eq!(inspect(&mut core, move || draft.get().unwrap().text), "24");
        assert_eq!(fs::read(&path).unwrap().as_slice(), original);

        // With no composition, Windows enqueues the focused field's key and then Blur.
        let _ = core.component_event(
            field,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
        );
        assert!(core.component_event(field, EventKind::Blur, &EventPayload::None));
        let mut restored_value = false;
        settle_layout(&mut core, |item| {
            restored_value |= matches!(item, MountItem::InputValue { id, text, .. }
                if id == field && text == "16");
        });
        assert_eq!(
            fs::read(&path).unwrap().as_slice(),
            original,
            "Escape must not write the draft"
        );
        assert_eq!(read_sizes(&mut core), [Value::from(16), Value::from(16)]);
        assert!(inspect(&mut core, move || draft.get().is_none()));
        assert!(
            restored_value,
            "cancelled input must show the committed size"
        );

        for (count, number, event) in [(2, 20, EventKind::SubmitEditing), (3, 22, EventKind::Blur)]
        {
            let payload = value(&number.to_string(), count);
            assert!(core.component_event(field, EventKind::ChangeText, &payload));
            let submit = if event == EventKind::Blur {
                EventPayload::None
            } else {
                payload
            };
            assert!(core.component_event(field, event, &submit));
            settle_layout(&mut core, |_| {});
            assert_eq!(
                read_sizes(&mut core),
                [Value::from(number), Value::from(number)]
            );
        }
        drop(core);
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[derive(Clone, PartialEq, Props)]
    struct SettingsLayoutProps {
        narrow: bool,
    }

    #[derive(Clone, PartialEq, Props)]
    struct AppearanceLayoutProps {
        narrow: bool,
        setting: String,
    }

    #[component]
    fn AppearanceLayoutFixture(props: AppearanceLayoutProps) -> impl IntoElement {
        let settings = Rc::new(settings::Settings::new());
        let state = Rc::new(SettingsView::new());
        state.query.set(props.setting);
        let root = signal(Some(PathBuf::from(r"C:\texzi-test\settings-layout")));
        let categories = (!props.narrow).then(|| sidebar(state.clone(), false));
        view()
            .size_full()
            .flex_row()
            .child((!props.narrow).then(|| view().w(px(metric("rail"))).flex_shrink_0()))
            .child(categories)
            .child(
                view()
                    .min_w(px(0.0))
                    .flex_1()
                    .px(px(metric("splitGap") + 1.5))
                    .child(content(settings, state, root, signal(props.narrow), None)),
            )
    }

    #[test]
    fn settings_search_count_stays_in_the_field_and_theme_cards_wrap_in_narrow_layout() {
        use nsh_core::{
            ApproxTextEngine, Core, MountItem, Size,
            element::{Environment, Root},
            platform::Os,
        };
        use std::collections::BTreeMap;

        for (width, narrow, setting) in [
            (960.0, false, settings::PALETTE),
            (335.0, true, settings::PALETTE),
            (960.0, false, settings::THEME),
            (335.0, true, settings::THEME),
        ] {
            let size = Size::new(px(width), px(680.0));
            let mut core = Core::new(ApproxTextEngine, size);
            let mut environment = Environment::default();
            environment.os = Os::Windows;
            environment.window = size;
            core.set_environment(environment);
            core.mount_root(&Root::new::<AppearanceLayoutFixture>(move || {
                AppearanceLayoutProps {
                    narrow,
                    setting: setting.into(),
                }
            }));

            let mut labels = BTreeMap::new();
            let mut row = None;
            let mut heading = None;
            let mut borders = BTreeMap::new();
            for _ in 0..6 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewStyle { id, style } => {
                                borders.insert(id, style.borders);
                            }
                            MountItem::ViewProps { id, props } => {
                                if props.test_id.as_deref() == Some("texzi.settings.heading") {
                                    heading = Some(id);
                                }
                                if props.test_id.as_deref() == Some("texzi.settings.row") {
                                    row = Some(id);
                                }
                                if let Some(label) = props.accessibility.label {
                                    labels.insert(label.to_string(), id);
                                }
                            }
                            MountItem::AccessibilityLabel {
                                id,
                                label: Some(label),
                            } => {
                                labels.insert(label.to_string(), id);
                            }
                            MountItem::Text { id, text, .. }
                                if text.visible_text() == "1 项匹配" =>
                            {
                                labels.insert("1 项匹配".to_owned(), id);
                            }
                            _ => {}
                        }
                    }
                }
            }
            let measure = |label: &str| {
                core.measure(*labels.get(label).unwrap_or_else(|| {
                    panic!("missing {label} at {width} DIP, observed {labels:?}")
                }))
                .unwrap()
            };
            let strip = core.measure(heading.expect("the heading mounts")).unwrap();
            assert_eq!(strip.frame.size.height, px(50.0));
            assert!(
                core.measure(row.unwrap()).unwrap().page.y
                    >= strip.page.y + strip.frame.size.height
            );
            let edge = borders[&row.expect("the matched setting row mounts")].widths;
            assert_eq!(
                (edge.left, edge.right, edge.top),
                (px(0.0), px(0.0), px(0.0))
            );
            assert_eq!(edge.bottom, px(1.0));
            let search = measure(i18n::text("settings.search"));
            let count = measure("1 项匹配");
            assert!(!labels.contains_key("当前文件夹"));
            assert!(count.page.x.0 >= search.page.x.0 + search.frame.size.width.0);
            assert!(count.page.y.0 >= search.page.y.0);
            assert!(
                count.page.y.0 + count.frame.size.height.0
                    <= search.page.y.0 + search.frame.size.height.0
            );
            if setting == settings::PALETTE {
                let cards = PaletteId::ALL.map(|palette| measure(palette.label()));
                for card in &cards {
                    assert_eq!(card.frame.size.width, px(PALETTE_CARD_WIDTH));
                    assert!(
                        card.page.x.0 >= 0.0 && card.page.x.0 + card.frame.size.width.0 <= width
                    );
                }
                if narrow {
                    assert_eq!(cards[0].page.y, cards[1].page.y);
                    assert!(cards[2].page.y.0 > cards[1].page.y.0);
                    assert_eq!(cards[2].page.y, cards[3].page.y);
                    assert!(cards[4].page.y.0 > cards[3].page.y.0);
                } else {
                    assert!(cards.iter().all(|card| card.page.y == cards[0].page.y));
                }
            } else {
                let modes = ["跟随系统", "浅色", "深色"].map(measure);
                assert!(modes.iter().all(|mode| mode.page.y == modes[0].page.y));
                assert!(
                    modes.iter().all(|mode| mode.page.x.0 >= 0.0
                        && mode.page.x.0 + mode.frame.size.width.0 <= width)
                );
            }
        }
    }

    #[component]
    fn PaletteSelectionFixture() -> impl IntoElement {
        let settings = Rc::new(settings::Settings::new());
        let state = Rc::new(SettingsView::new());
        view()
            .size_full()
            .p(px(11.0))
            .child(palette_choices(settings, state, signal(None)))
    }

    #[test]
    fn selecting_each_palette_preserves_its_mounted_badge_geometry_and_image() {
        use nsh_core::{
            ApproxTextEngine, Checked, Core, EventKind, EventPayload, ImageOptions, ImageSource,
            MountItem, NodeId, ResizeMode, Size,
            element::{Environment, Root},
            platform::Os,
        };
        use std::collections::{BTreeMap, BTreeSet};

        #[derive(Default)]
        struct MountedPalettes {
            radios: BTreeMap<NodeId, (String, Option<Checked>, bool)>,
            parents: BTreeMap<NodeId, NodeId>,
            images: BTreeMap<NodeId, (ImageSource, ResizeMode, ImageOptions)>,
            marks: BTreeSet<NodeId>,
        }

        impl MountedPalettes {
            fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
                for _ in 0..6 {
                    core.run_component_tasks();
                    if let Some(batch) = core.commit() {
                        for item in batch.items {
                            match item {
                                MountItem::ViewProps { id, props }
                                    if props.accessibility.role == AccessibilityRole::Radio =>
                                {
                                    let a11y = props.accessibility;
                                    if let Some(label) = a11y.label {
                                        self.radios.insert(
                                            id,
                                            (
                                                label.to_string(),
                                                a11y.state.checked,
                                                a11y.state.selected,
                                            ),
                                        );
                                    }
                                }
                                MountItem::Insert { parent, child, .. } => {
                                    self.parents.insert(child, parent);
                                }
                                MountItem::Image {
                                    id,
                                    source,
                                    resize_mode,
                                    options,
                                } => {
                                    self.images.remove(&id);
                                    if let Some(source) = source {
                                        self.images.insert(id, (source, resize_mode, options));
                                    }
                                }
                                MountItem::Text { id, text, .. } => {
                                    self.marks.remove(&id);
                                    if text.visible_text() == "✓" {
                                        self.marks.insert(id);
                                    }
                                }
                                MountItem::Delete { id } => {
                                    self.radios.remove(&id);
                                    self.parents.remove(&id);
                                    self.images.remove(&id);
                                    self.marks.remove(&id);
                                }
                                _ => (),
                            }
                        }
                    }
                }
            }

            fn is_in(&self, child: NodeId, card: NodeId) -> bool {
                let mut node = child;
                while let Some(&parent) = self.parents.get(&node) {
                    if parent == card {
                        return true;
                    }
                    node = parent;
                }
                false
            }

            fn card(&self, palette: PaletteId) -> NodeId {
                self.radios
                    .iter()
                    .find_map(|(&id, (label, _, _))| (label == palette.label()).then_some(id))
                    .unwrap()
            }

            fn snapshot(
                &self,
                core: &Core<ApproxTextEngine>,
                palette: PaletteId,
            ) -> ([f32; 4], [f32; 4], ImageSource, ResizeMode, ImageOptions) {
                let card = self.card(palette);
                let frame = |id| {
                    let m = core.measure(id).expect("mounted palette frame");
                    [
                        m.page.x.0,
                        m.page.y.0,
                        m.frame.size.width.0,
                        m.frame.size.height.0,
                    ]
                };
                let mut images = self.images.iter().filter(|&(&id, _)| self.is_in(id, card));
                let (&id, (source, mode, options)) =
                    images.next().expect("the card's real badge image");
                assert!(images.next().is_none(), "one badge per card");
                (
                    frame(card),
                    frame(id),
                    source.clone(),
                    *mode,
                    options.clone(),
                )
            }
        }

        for pixel_ratio in [1.0, 1.25, 1.5] {
            let window = Size::new(px(640.0), px(240.0));
            let mut core = Core::new(ApproxTextEngine, window);
            core.set_environment(Environment {
                os: Os::Windows,
                window,
                pixel_ratio,
                ..Default::default()
            });
            core.mount_root(&Root::new::<PaletteSelectionFixture>(|| ()));
            let mut mounted = MountedPalettes::default();
            mounted.settle(&mut core);
            let original = PaletteId::ALL.map(|palette| mounted.snapshot(&core, palette));
            for (_, frame, _, _, _) in &original {
                for size in [frame[2], frame[3]] {
                    assert!(
                        (size - 31.0).abs() * pixel_ratio < 1.0,
                        "badge drawing size {frame:?} at {pixel_ratio}"
                    );
                }
            }

            // Every card is selected and deselected on the same mounted settings row.
            for chosen in PaletteId::ALL
                .into_iter()
                .skip(1)
                .chain([PaletteId::default()])
            {
                assert!(core.component_event(
                    mounted.card(chosen),
                    EventKind::Press,
                    &EventPayload::None
                ));
                mounted.settle(&mut core);
                for (
                    palette,
                    (before_card, before_badge, before_source, before_mode, before_options),
                ) in PaletteId::ALL.into_iter().zip(&original)
                {
                    let card = mounted.card(palette);
                    let (_, checked, selected) = mounted.radios[&card];
                    let active = chosen == palette;
                    assert_eq!(selected, active);
                    assert_eq!(
                        checked,
                        Some(if active {
                            Checked::True
                        } else {
                            Checked::False
                        })
                    );
                    assert_eq!(
                        mounted
                            .marks
                            .iter()
                            .filter(|&&id| core.measure(id).is_some() && mounted.is_in(id, card))
                            .count(),
                        usize::from(active)
                    );
                    let (after_card, after_badge, source, mode, options) =
                        mounted.snapshot(&core, palette);
                    assert_eq!(
                        after_card, *before_card,
                        "card {palette:?} at {pixel_ratio} after {chosen:?}"
                    );
                    assert_eq!(
                        after_badge, *before_badge,
                        "badge {palette:?} at {pixel_ratio} after {chosen:?}"
                    );
                    assert!(
                        source == *before_source
                            && mode == *before_mode
                            && options == *before_options,
                        "badge asset and drawing options changed for {palette:?}"
                    );
                }
            }
        }
    }

    #[component]
    fn DraftScopeFixture() -> impl IntoElement {
        let preferences = settings::Settings::new();
        let old_root = PathBuf::from(r"C:\texzi-test\original-folder");
        let view = SettingsView::new();
        view.folder_scope.set(true);
        let root = signal(Some(old_root.clone()));
        let draft = signal(Some(FieldDraft {
            root: selected_root(&view, root),
            text: "23".into(),
        }));
        root.set(None);
        commit_field(
            &preferences,
            settings::FONT_SIZE,
            selected_root(&view, root).as_deref(),
            draft,
        );
        assert!(draft.get().is_none());
        assert_eq!(
            preferences.effective(settings::FONT_SIZE, None).0,
            Value::from(16)
        );
        assert_eq!(
            preferences
                .effective(settings::FONT_SIZE, Some(&old_root))
                .0,
            Value::from(16)
        );
        assert!(preferences.error.get().is_some());
        draft.set(Some(FieldDraft {
            root: selected_root(&view, root),
            text: "19".into(),
        }));
        commit_field(&preferences, settings::FONT_SIZE, None, draft);
        assert_eq!(
            preferences.effective(settings::FONT_SIZE, None).0,
            Value::from(19)
        );
        text("")
    }

    #[test]
    fn closing_folder_does_not_commit_its_number_draft_to_user_settings() {
        use nsh_core::{ApproxTextEngine, Core, Size, element::Root};
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        core.mount_root(&Root::new::<DraftScopeFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
    }

    #[derive(Clone, PartialEq, Props)]
    struct FontChoiceProps {
        path: String,
    }

    #[component]
    fn FontChoiceFixture(props: FontChoiceProps) -> impl IntoElement {
        let preferences = Rc::new(settings::Settings::update_fixture(props.path.into()));
        let state = Rc::new(SettingsView::new());
        state.section.set("编辑器");
        content(preferences, state, signal(None), signal(false), None)
    }

    #[test]
    fn installed_font_menus_commit_independent_choices_and_reopen() {
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{
            ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Size,
            element::{Environment, Root},
            platform::Os,
        };
        let root = std::env::temp_dir().join(format!(
            "font-menus-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = root.join("settings.json");
        let mut selected = Vec::new();
        for key in font_picker::IDS {
            let size = Size::new(px(960.0), px(850.0));
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(Environment {
                os: Os::Windows,
                window: size,
                ..Default::default()
            });
            let file = path.to_str().unwrap().to_owned();
            core.mount_root(&Root::new::<FontChoiceFixture>(move || FontChoiceProps {
                path: file.clone(),
            }));
            let mut trigger = None;
            settle_layout(&mut core, |item| {
                if let MountItem::ViewProps { id, props } = item
                    && props.accessibility.role == AccessibilityRole::Combobox
                    && props.accessibility.label.as_deref() == Some(setting_name(key))
                {
                    trigger = Some(id);
                }
            });
            let trigger = trigger.unwrap();
            let frame = core.measure(trigger).unwrap().frame;
            assert!(core.component_event(trigger, EventKind::Layout, &EventPayload::Layout(frame)));
            assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
            let mut options = Vec::new();
            settle_layout(&mut core, |item| {
                if let MountItem::ViewProps { id, props } = item
                    && props.accessibility.role == AccessibilityRole::Option
                    && let Some(name) = props.accessibility.label
                    && &*name != i18n::text("settings.defaultFont")
                    && !name.is_empty()
                {
                    options.push((id, name.to_string()));
                }
            });
            let (id, title, family) = options
                .into_iter()
                .map(|(id, title)| {
                    let family = font_picker::family_for_option(key, &title);
                    (id, title, family)
                })
                .find(|(id, _, family)| {
                    core.measure(*id).is_some()
                        && !selected.iter().any(|(_, prior)| prior == family)
                })
                .expect("a distinct installed family in the opened menu");
            assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
            let mut chosen_title = None;
            settle_layout(&mut core, |item| {
                if let MountItem::ViewProps { props, .. } = item
                    && props.accessibility.role == AccessibilityRole::Combobox
                    && props.accessibility.label.as_deref() == Some(setting_name(key))
                {
                    chosen_title = props
                        .accessibility
                        .value
                        .and_then(|v| v.text)
                        .map(|v| v.to_string());
                }
            });
            assert_eq!(
                chosen_title.as_deref(),
                Some(title.as_str()),
                "{key} UIA choice"
            );
            eprintln!("{key} selected {title} => {family}");
            selected.push((key, family));
            let again = path.clone();
            let expected = selected.clone();
            inspect(&mut core, move || {
                let reopened = settings::Settings::update_fixture(again);
                for (id, family) in expected {
                    assert_eq!(reopened.effective(id, None).0, family);
                }
            });
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(root.join("settings.lock")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[component]
    fn FontGroupFixture(props: SettingsLayoutProps) -> impl IntoElement {
        let settings = Rc::new(settings::Settings::new());
        let state = Rc::new(SettingsView::new());
        state.section.set("编辑器");
        content(settings, state, signal(None), signal(props.narrow), None)
    }

    #[test]
    fn editor_settings_mount_all_three_font_controls_and_samples_together() {
        use nsh_core::{
            ApproxTextEngine, Core, MountItem, Size,
            element::{Environment, Root},
            platform::Os,
        };
        for (width, narrow) in [(960.0, false), (335.0, true)] {
            let size = Size::new(px(width), px(850.0));
            let mut core = Core::new(ApproxTextEngine, size);
            let mut environment = Environment::default();
            environment.os = Os::Windows;
            environment.window = size;
            core.set_environment(environment);
            core.mount_root(&Root::new::<FontGroupFixture>(move || {
                SettingsLayoutProps { narrow }
            }));
            let mut buttons = BTreeMap::new();
            let mut samples = BTreeMap::new();
            for _ in 0..6 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props }
                                if props.accessibility.role == AccessibilityRole::Combobox =>
                            {
                                if let Some(label) = props.accessibility.label {
                                    buttons.insert(label.to_string(), id);
                                }
                            }
                            MountItem::Text { id, text, .. } => {
                                samples.insert(text.text.to_string(), id);
                            }
                            _ => {}
                        }
                    }
                }
            }
            let mut top = -1.0;
            for id in font_picker::IDS {
                let rect = core.measure(buttons[setting_name(id)]).unwrap();
                assert!(rect.frame.size.width.0 > 0.0 && rect.page.x.0 >= 0.0);
                assert!(rect.page.x.0 + rect.frame.size.width.0 <= width + 0.5);
                assert!(rect.page.y.0 > top);
                top = rect.page.y.0;
            }
            for label in [
                "settings.preview.ui",
                "settings.preview.prose",
                "settings.preview.mono",
            ] {
                let rect = core.measure(samples[i18n::text(label)]).unwrap();
                assert!(rect.page.y.0 > top && rect.frame.size.height.0 > 0.0);
                top = rect.page.y.0;
            }
        }
    }

    #[component]
    fn DropdownFixture(props: AppearanceLayoutProps) -> impl IntoElement {
        let settings = Rc::new(settings::Settings::new());
        let view = Rc::new(SettingsView::new());
        view.locate(if props.setting == settings::UI_ZOOM {
            settings::UI_ZOOM
        } else if props.setting == settings::TAB_DISPLAY_WIDTH {
            settings::TAB_DISPLAY_WIDTH
        } else {
            settings::DEFAULT_ENCODING
        });
        content(settings, view, signal(None), signal(props.narrow), None)
    }

    #[test]
    fn default_encoding_combobox_contains_all_seven_real_encodings() {
        for (width, narrow) in [(800.0, false), (335.0, true)] {
            assert_dropdown_options(width, narrow, settings::DEFAULT_ENCODING, "新文件默认编码");
        }
    }

    #[test]
    fn ui_zoom_combobox_offers_all_eight_levels() {
        for (width, narrow) in [(800.0, false), (335.0, true)] {
            assert_dropdown_options(width, narrow, settings::UI_ZOOM, "UI 缩放");
        }
    }

    #[test]
    fn tab_display_width_combobox_contains_only_display_stops() {
        for (width, narrow) in [(800.0, false), (335.0, true)] {
            assert_dropdown_options(width, narrow, settings::TAB_DISPLAY_WIDTH, "Tab 显示宽度");
        }
    }

    fn assert_dropdown_options(
        width: f32,
        narrow: bool,
        setting: &'static str,
        name: &'static str,
    ) {
        use nsh_core::{
            ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Size,
            element::{Environment, Root},
            platform::Os,
        };
        let size = Size::new(px(width), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        core.set_environment(environment);
        core.mount_root(&Root::new::<DropdownFixture>(move || {
            AppearanceLayoutProps {
                narrow,
                setting: setting.to_owned(),
            }
        }));
        let mut trigger = None;
        let mut description = None;
        for _ in 0..5 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props }
                            if props.accessibility.role == AccessibilityRole::Combobox
                                && props.accessibility.label.as_deref() == Some(name) =>
                        {
                            trigger = Some(id);
                        }
                        MountItem::Text { id, text, .. }
                            if text.text == setting_description(setting) =>
                        {
                            description = Some(id);
                        }
                        _ => {}
                    }
                }
            }
        }
        let trigger = trigger.unwrap();
        let bounds = core.measure(trigger).unwrap();
        assert!(bounds.page.x.0 >= 0.0 && bounds.page.x.0 + bounds.frame.size.width.0 <= width);
        if narrow {
            let description = core.measure(description.unwrap()).unwrap();
            assert!(
                bounds.page.y.0 - description.page.y.0 - description.frame.size.height.0 >= 8.0,
                "the control must start below the wrapped setting description"
            );
        }
        assert!(core.component_event(
            trigger,
            EventKind::Layout,
            &EventPayload::Layout(bounds.frame)
        ));
        assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
        let mut labels = std::collections::BTreeSet::new();
        for _ in 0..6 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { props, .. } => {
                            if let Some(label) = props.accessibility.label {
                                labels.insert(label.to_string());
                            }
                        }
                        MountItem::AccessibilityLabel {
                            label: Some(label), ..
                        } => {
                            labels.insert(label.to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
        let expected = settings::definition(setting)["options"].as_array().unwrap();
        if setting == settings::TAB_DISPLAY_WIDTH {
            let stops = labels
                .iter()
                .filter_map(|label| label.parse::<usize>().ok())
                .collect::<Vec<_>>();
            assert_eq!(stops, [1, 2, 4]);
            assert_eq!(expected.len(), 3);
        } else if setting == settings::UI_ZOOM {
            assert_eq!(expected.len(), 8);
        } else {
            assert_eq!(expected.len(), 7);
        }
        for expected in expected {
            let label = expected["label"].as_str().unwrap();
            assert!(
                labels.contains(label),
                "missing {label} at {width} DIP; observed {labels:?}"
            );
        }
    }
}
